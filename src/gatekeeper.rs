use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{error, info, warn};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingValidation {
    pub channel: String,
    pub thread_ts: String,
    pub user: Option<String>,
    pub agent_name: String,
    pub action_summary: String,
    pub full_prompt: String,
    pub awaiting_clarification: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct GatekeeperStore {
    pending: Arc<RwLock<HashMap<String, PendingValidation>>>,
    http_client: reqwest::Client,
    whisper_url: String,
    whisper_api_key: Option<String>,
    whisper_model: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum UserValidationIntent {
    Yes,
    No,
    Stop,
    NewInstruction(String),
}

impl GatekeeperStore {
    pub fn new() -> Self {
        let whisper_api_key = std::env::var("WHISPER_API_KEY")
            .or_else(|_| std::env::var("GROQ_API_KEY"))
            .ok()
            .filter(|k| !k.trim().is_empty());

        let whisper_url = std::env::var("WHISPER_URL").unwrap_or_else(|_| {
            if whisper_api_key.is_some() {
                "https://api.groq.com/openai/v1/audio/transcriptions".to_string()
            } else {
                "http://whisperx-http.whisperx.svc.cluster.local:8080/asr".to_string()
            }
        });

        let whisper_model = std::env::var("WHISPER_MODEL").unwrap_or_else(|_| {
            if whisper_api_key.is_some() || whisper_url.contains("groq.com") {
                "whisper-large-v3-turbo".to_string()
            } else {
                "whisper-1".to_string()
            }
        });

        if whisper_api_key.is_some() {
            info!(
                "[GATEKEEPER] 🎙️ Service STT configuré avec API externe ({}) | Modèle: {}",
                whisper_url, whisper_model
            );
        } else {
            info!(
                "[GATEKEEPER] 🎙️ Service STT configuré sur endpoint local ({}) | Modèle: {}",
                whisper_url, whisper_model
            );
        }

        Self {
            pending: Arc::new(RwLock::new(HashMap::new())),
            http_client: reqwest::Client::new(),
            whisper_url,
            whisper_api_key,
            whisper_model,
        }
    }

    /// Key for an ongoing thread or channel interaction
    pub fn make_key(channel: &str, thread_ts: Option<&str>) -> String {
        match thread_ts {
            Some(ts) if !ts.trim().is_empty() => format!("{}:{}", channel, ts.trim()),
            _ => channel.to_string(),
        }
    }

    pub async fn get_pending(&self, key: &str) -> Option<PendingValidation> {
        let lock = self.pending.read().await;
        lock.get(key).cloned()
    }

    pub async fn set_pending(&self, key: String, val: PendingValidation) {
        let mut lock = self.pending.write().await;
        lock.insert(key, val);
    }

    pub async fn remove_pending(&self, key: &str) -> Option<PendingValidation> {
        let mut lock = self.pending.write().await;
        lock.remove(key)
    }

    /// Check if a message meets activation triggers:
    /// 1. Direct mention (@amaraki or keyword amaraki)
    /// 2. Active participation in an existing thread
    /// 3. Media file (audio/video)
    /// 4. Message from Joe in the AI Slack channel
    #[allow(clippy::too_many_arguments)]
    pub async fn should_trigger(
        &self,
        event_type: &str,
        text: &str,
        channel: &str,
        user_id: &str,
        thread_ts: Option<&str>,
        has_media: bool,
        slack: Option<&crate::slack::SlackNotifier>,
    ) -> bool {
        // Condition 0: Message direct (DM / IM) dans l'onglet messages
        if channel.starts_with('D') {
            return true;
        }

        // Condition 1: Direct app_mention event
        if event_type == "app_mention" {
            return true;
        }

        // Condition 1b: Contains direct mention or keyword @amaraki / amaraki
        let lower = text.to_lowercase();
        if lower.contains("amaraki") || lower.contains("aramaki") {
            return true;
        }

        // Condition 2: Active thread already in validation/discussion
        let key = Self::make_key(channel, thread_ts);
        {
            let lock = self.pending.read().await;
            if lock.contains_key(&key) {
                return true;
            }
        }

        // Condition 3: Audio or video media shared
        if has_media {
            return true;
        }

        // Condition 4: Messages sur le canal AI de Slack (texte ou audio) ou venant de Joe
        if let Some(s) = slack {
            if s.is_ai_channel(channel).await {
                info!(
                    "[GATEKEEPER] 🎯 Message intercepté sur le canal AI '{}' (user: '{}') -> activation de l'agent",
                    channel, user_id
                );
                return true;
            }
            if s.is_joe_user(user_id).await {
                info!(
                    "[GATEKEEPER] 🎯 Message de Joe intercepté (canal: '{}', user: '{}') -> activation de l'agent",
                    channel, user_id
                );
                return true;
            }
        } else {
            let is_ai = channel.eq_ignore_ascii_case("ai")
                || channel.contains("ai")
                || std::env::var("SLACK_AI_CHANNEL_ID")
                    .map(|c| {
                        c.split(',')
                            .any(|ch| ch.trim().eq_ignore_ascii_case(channel))
                    })
                    .unwrap_or(false);
            let is_joe = user_id.eq_ignore_ascii_case("joe")
                || user_id.eq_ignore_ascii_case("joseph")
                || std::env::var("SLACK_JOE_USER_ID")
                    .map(|u| {
                        u.split(',')
                            .any(|us| us.trim().eq_ignore_ascii_case(user_id))
                    })
                    .unwrap_or(false);
            if is_ai || is_joe {
                return true;
            }
        }

        false
    }

    /// Parse user reply for validation (Oui, Non, Stop)
    pub fn parse_validation(text: &str) -> UserValidationIntent {
        let trimmed = text.trim().to_lowercase();
        // Remove trailing punctuation or emojis
        let cleaned = trimmed.trim_matches(|c: char| !c.is_alphanumeric()).trim();

        match cleaned {
            "oui" | "yes" | "o" | "ok" | "daccord" | "d'accord" | "vasy" | "vas-y"
            | "confirmer" | "go" => UserValidationIntent::Yes,
            "non" | "no" | "n" | "nope" | "pas daccord" | "pas d'accord" => {
                UserValidationIntent::No
            }
            "stop" | "annuler" | "cancel" | "abandonner" | "arreter" | "arrête" | "quitter" => {
                UserValidationIntent::Stop
            }
            _ => UserValidationIntent::NewInstruction(text.trim().to_string()),
        }
    }

    /// Formulate 1-2 sentence synthetic summary of the action and select the external agent
    pub fn analyze_intent(text: &str) -> (String, String) {
        let lower = text.to_lowercase();
        let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).collect();

        // 0. Détection d'un nom d'agent explicitement ciblé
        if lower.contains("opencode-alexa") || lower.contains("alexa-agent") {
            let agent = "opencode-alexa".to_string();
            let summary =
                "consulter et gérer la liste de courses Amazon Alexa via alexa-mcp".to_string();
            return (agent, summary);
        }
        if lower.contains("opencode-leclerc") || lower.contains("leclerc-agent") {
            let agent = "opencode-leclerc".to_string();
            let summary = "consulter le statut du panier Leclerc Drive, préparer ou valider la liste de courses".to_string();
            return (agent, summary);
        }
        if lower.contains("antigravity-mail")
            || lower.contains("opencode-mail")
            || lower.contains("mail-agent")
        {
            let agent = "antigravity-mail".to_string();
            let summary = "consulter la boîte Gmail, filtrer les urgences et produire une synthèse"
                .to_string();
            return (agent, summary);
        }
        if lower.contains("opencode-deezer") || lower.contains("deezer-agent") {
            let agent = "opencode-deezer".to_string();
            let summary = "consulter les playlists Deezer synchronisées par M-Pacer et préparer leur transfert USB".to_string();
            return (agent, summary);
        }
        if lower.contains("agent-code-reviewer") || lower.contains("code-reviewer") {
            let agent = "agent-code-reviewer".to_string();
            let summary =
                "analyser le code source et proposer des optimisations techniques".to_string();
            return (agent, summary);
        }
        if lower.contains("opencode-cluster-remediator")
            || lower.contains("cluster-remediator")
            || lower.contains("remediateur")
            || lower.contains("remediator")
            || lower.contains("k8s-remediator")
        {
            let agent = "opencode-cluster-remediator".to_string();
            let summary =
                "diagnostiquer et appliquer les corrections sur le cluster jo3 via GitOps et Kubernetes"
                    .to_string();
            return (agent, summary);
        }
        if lower.contains("agent-issue-delivery")
            || lower.contains("issue-delivery")
            || lower.contains("issue prioris")
            || lower.contains("prochaine issue")
            || ((lower.contains("issue") || lower.contains("qa"))
                && (lower.contains("une à une")
                    || lower.contains("une a une")
                    || lower.contains("bout en bout")
                    || lower.contains("bout-en-bout")
                    || lower.contains("valide en qa")
                    || lower.contains("mise en prod")))
        {
            let agent = "agent-issue-delivery".to_string();
            let summary =
                "sélectionner 1 issue priorisée, la développer, la valider en QA (amaraki-qa), nettoyer et ouvrir la PR de mise en prod"
                    .to_string();
            return (agent, summary);
        }
        if lower.contains("agent-daily-reporter")
            || lower.contains("daily-reporter")
            || lower.contains("quoi de neuf")
            || lower.contains("24 dernières heures")
            || lower.contains("24 dernieres heures")
            || lower.contains("rapport quotidien")
            || lower.contains("reporting quotidien")
        {
            let agent = "agent-daily-reporter".to_string();
            let summary =
                "produire le reporting factuel quotidien multi-dépôts des 24 dernières heures"
                    .to_string();
            return (agent, summary);
        }
        if lower.contains("agent-dev-frontend")
            || lower.contains("dev-frontend")
            || ((lower.contains("frontend")
                || lower.contains("gui")
                || lower.contains("interface"))
                && (lower.contains("dev")
                    || lower.contains("impl")
                    || lower.contains("crée")
                    || lower.contains("cree")
                    || lower.contains("fix")
                    || lower.contains("composant")))
        {
            let agent = "agent-dev-frontend".to_string();
            let summary =
                "développer ou corriger une fonctionnalité GUI / Frontend avec tests et accessibilité"
                    .to_string();
            return (agent, summary);
        }
        if lower.contains("agent-dev-backend")
            || lower.contains("dev-backend")
            || ((lower.contains("backend") || lower.contains("api") || lower.contains("postgres"))
                && (lower.contains("dev")
                    || lower.contains("impl")
                    || lower.contains("crée")
                    || lower.contains("cree")
                    || lower.contains("fix")))
        {
            let agent = "agent-dev-backend".to_string();
            let summary =
                "développer ou corriger une fonctionnalité Backend / API / Data avec TDD et sécurité"
                    .to_string();
            return (agent, summary);
        }
        if lower.contains("agent-product-owner")
            || lower.contains("product-owner")
            || lower.contains("product owner")
            || ((lower.contains("issue") || lower.contains("backlog") || lower.contains("priorit"))
                && (lower.contains("prioris")
                    || lower.contains("classifi")
                    || lower.contains("triage")
                    || lower.contains("organis")
                    || lower.contains("statut")
                    || lower.contains("cross-projet")
                    || lower.contains("dépendance")
                    || lower.contains("dependance")))
        {
            let agent = "agent-product-owner".to_string();
            let summary =
                "analyser, prioriser par dépendances, classifier et rafraîchir le statut des issues cross-projets JZacharie"
                    .to_string();
            return (agent, summary);
        }
        if lower.contains("agent-kusanagi-tech-scout")
            || lower.contains("kusanagi-tech-scout")
            || lower.contains("tech-scout")
            || lower.contains("news kusanagi")
            || lower.contains("news de kusanagi")
            || lower.contains("kusanagi news")
            || lower.contains("veille techno")
            || (lower.contains("kusanagi")
                && (lower.contains("news") || lower.contains("nouveaut")))
            || ((lower.contains("nouveaut") || lower.contains("tester dans le cluster"))
                && (lower.contains("cluster")
                    || lower.contains("propos")
                    || lower.contains("impl")))
        {
            let agent = "agent-kusanagi-tech-scout".to_string();
            let summary =
                "analyser les news Kusanagi, identifier les nouveautés testables sur jo3 et proposer des POC sur #ai"
                    .to_string();
            return (agent, summary);
        }
        if lower.contains("agent-prod-readiness")
            || lower.contains("prod-readiness")
            || lower.contains("go/no-go")
            || lower.contains("go no-go")
            || lower.contains("go-no-go")
            || lower.contains("passage en prod")
            || lower.contains("mise en prod")
            || lower.contains("checklist prod")
            || lower.contains("cartographie")
            || lower.contains("synoptique")
            || lower.contains("plan de reprise")
            || words.contains(&"drp")
            || lower.contains("pentest")
            || lower.contains("test de charge")
            || lower.contains("load test")
        {
            let agent = "agent-prod-readiness".to_string();
            let summary =
                "auditer la préparation à la production (cartographie, résilience, observabilité, DRP, dérives, sécurité) et rendre un verdict Go / No-Go"
                    .to_string();
            return (agent, summary);
        }
        if lower.contains("agent-k8s-diagnostician") || lower.contains("k8s-diagnostician") {
            let agent = "agent-k8s-diagnostician".to_string();
            let summary =
                "diagnostiquer l'état des pods, la dérive GitOps et les anomalies silencieuses du cluster Kubernetes"
                    .to_string();
            return (agent, summary);
        }
        if lower.contains("opencode-openobserve")
            || lower.contains("openobserve")
            || lower.contains("open-observe")
        {
            let agent = "opencode-openobserve".to_string();
            let summary =
                "consulter et analyser les logs, métriques et traces sur OpenObserve".to_string();
            return (agent, summary);
        }
        if lower.contains("opencode-mnemosyne") || lower.contains("mnemosyne-agent") {
            let agent = "opencode-mnemosyne".to_string();
            let summary =
                "interroger la base documentaire Mnemosyne RAG et produire une synthèse sourcée"
                    .to_string();
            return (agent, summary);
        }
        if lower.contains("agent-incident-responder") || lower.contains("incident-responder") {
            let agent = "agent-incident-responder".to_string();
            let summary =
                "coordonner l'investigation et la réponse à l'incident critique".to_string();
            return (agent, summary);
        }
        let is_pr_update_request = lower.contains("antigravity-pr-updater")
            || [
                "mettre à jour les pr",
                "mets à jour les pr",
                "mettre a jour les pr",
                "mets a jour les pr",
                "mise à jour des pr",
                "mise a jour des pr",
                "update pr",
                "update les pr",
                "update des pr",
                "update de mes pr",
                "mettre à jour mes projets",
                "mets à jour mes projets",
                "mettre a jour mes projets",
                "mets a jour mes projets",
                "mise à jour de mes projets",
                "mise a jour de mes projets",
                "update de mes projets",
                "update mes projets",
                "update de mes projet",
                "update mes projet",
                "rebase pr",
                "merge pr",
            ]
            .iter()
            .any(|p| lower.contains(p))
            || ((lower.contains("pull request")
                || words.contains(&"pr")
                || lower.contains("projet")
                || lower.contains("github"))
                && [
                    "update",
                    "mettre à jour",
                    "mets à jour",
                    "mettre a jour",
                    "mets a jour",
                    "mise à jour",
                    "mise a jour",
                    "synchronise",
                    "rebase",
                ]
                .iter()
                .any(|v| lower.contains(v)));

        if is_pr_update_request {
            let agent = "antigravity-pr-updater".to_string();
            let summary = "cloner jo3, helmscharts et les dépôts GitHub de JZacharie pour mettre à jour les Pull Requests et projets via Antigravity CLI".to_string();
            return (agent, summary);
        }

        let is_agy_dev_request = lower.contains("antigravity-dev")
            || [
                "lancer un dev",
                "lance un dev",
                "lancer des dev",
                "lance des dev",
                "dev avec antigravity",
                "coder avec antigravity",
                "développe avec antigravity",
                "developpe avec antigravity",
                "clone jo3",
                "clone helms",
                "cloner jo3",
                "cloner helms",
            ]
            .iter()
            .any(|p| lower.contains(p));

        if is_agy_dev_request {
            let agent = "antigravity-dev".to_string();
            let summary = "exécuter un développement autonome avec Antigravity CLI sur les dépôts GitHub de JZacharie (jo3, helmscharts, projets)".to_string();
            return (agent, summary);
        }

        if lower.contains("agent-test-antigravity")
            || lower.contains("antigravity-test")
            || lower.contains("test-antigravity")
            || lower.contains("antigravity-cli")
            || lower.contains("antigravity")
            || lower.contains("agy")
            || lower.contains("worker-google")
            || lower.contains("worker google")
            || lower.contains("workers google")
            || lower.contains("worker de type google")
            || lower.contains("workers de type google")
            || lower.contains("agent google")
            || lower.contains("agents google")
            || lower.contains("google worker")
            || lower.contains("google workers")
            || lower.contains("google agent")
        {
            let agent = if lower.contains("agent-test")
                || lower.contains("antigravity-test")
                || lower.contains("test-antigravity")
                || ((lower.contains("test") || lower.contains("teste"))
                    && (lower.contains("agy") || lower.contains("antigravity")))
            {
                "agent-test-antigravity".to_string()
            } else if lower.contains("worker-google") {
                "worker-google".to_string()
            } else {
                "antigravity-cli".to_string()
            };
            let summary = "exécuter la mission via l'agent Antigravity CLI (agy) de la Section 9 (compte: joseph.zacharie.ai3@gmail.com, secours: joseph.zacharie@gmail.com)".to_string();
            return (agent, summary);
        }

        // 1. Amazon Alexa & Liste de courses Alexa (avant Leclerc car "courses" est partagé)
        if lower.contains("alexa") || lower.contains("amazon") {
            let agent = "opencode-alexa".to_string();
            let summary =
                "consulter et gérer la liste de courses Amazon Alexa via alexa-mcp".to_string();
            return (agent, summary);
        }

        // 1b. Leclerc Drive & Courses
        if lower.contains("leclerc")
            || lower.contains("panier")
            || lower.contains("course")
            || lower.contains("courses")
            || lower.contains("drive")
        {
            let agent = "opencode-leclerc".to_string();
            let summary = "consulter le statut du panier Leclerc Drive, vérifier son contenu, préparer ou valider la liste de courses".to_string();
            return (agent, summary);
        }

        // 2. Mail & Urgences Mails
        if lower.contains("mail")
            || lower.contains("email")
            || lower.contains("courriel")
            || lower.contains("urgence")
            || lower.contains("urgent")
            || lower.contains("inbox")
            || lower.contains("gmail")
            || lower.contains("boite aux lettres")
            || lower.contains("boîte aux lettres")
            || lower.contains("messagerie")
            || words.contains(&"bal")
        {
            let agent = "antigravity-mail".to_string();
            let summary = "consulter la boîte Gmail de Joseph ZACHARIE, filtrer les urgences depuis la veille 18h et produire une synthèse concise".to_string();
            return (agent, summary);
        }

        // 3. Musique, Deezer & M-Pacer
        if lower.contains("deezer")
            || lower.contains("mpacer")
            || lower.contains("musique")
            || lower.contains("music")
            || lower.contains("playlist")
            || lower.contains("mp3")
            || lower.contains("album")
            || lower.contains("morceau")
            || lower.contains("chanson")
            || lower.contains("artiste")
            || lower.contains("écouter")
            || lower.contains("ecouter")
        {
            let agent = "opencode-deezer".to_string();
            let summary = "consulter les playlists Deezer de Joseph via M-Pacer, en détailler le contenu et préparer la copie MP3 par USB".to_string();
            return (agent, summary);
        }

        // 4. Mnemosyne RAG & Base documentaire / Wiki
        if lower.contains("mnemosyne")
            || lower.contains("rag")
            || lower.contains("recherche documentaire")
            || lower.contains("base de connaissances")
            || lower.contains("base documentaire")
            || lower.contains("documentation")
        {
            let agent = "opencode-mnemosyne".to_string();
            let summary = "rechercher dans la base documentaire Mnemosyne RAG et synthétiser les informations pertinentes".to_string();
            return (agent, summary);
        }

        // 5. Diagnostic & Remédiation Kubernetes / Pods / Cluster jo3
        if lower.contains("k8s")
            || lower.contains("pod")
            || lower.contains("cluster")
            || lower.contains("crash")
            || lower.contains("anomalie")
            || lower.contains("log")
            || lower.contains("corrige")
            || lower.contains("correction")
            || lower.contains("remedie")
            || lower.contains("répare")
            || lower.contains("repare")
            || lower.contains("jo3")
        {
            let agent = "opencode-cluster-remediator".to_string();
            let summary =
                "diagnostiquer l'état du cluster jo3, analyser les anomalies et appliquer les corrections nécessaires"
                    .to_string();
            return (agent, summary);
        }

        // 6. Code Review & analyse de code
        if words.contains(&"code")
            || lower.contains("revue")
            || lower.contains("review")
            || words.contains(&"pr")
            || words.contains(&"git")
            || lower.contains("refactor")
        {
            let agent = "agent-code-reviewer".to_string();
            let summary = "analyser le code source et proposer des optimisations techniques et architecturales".to_string();
            return (agent, summary);
        }

        // 5. Incidents & alertes critiques
        if lower.contains("incident")
            || lower.contains("alerte")
            || lower.contains("secours")
            || lower.contains("panne")
        {
            let agent = "agent-incident-responder".to_string();
            let summary =
                "coordonner l'investigation et la réponse à l'incident critique".to_string();
            return (agent, summary);
        }

        // 6. Default / Agent général
        let agent = "agent-code-reviewer".to_string();
        let prompt_preview = if text.chars().count() > 80 {
            let truncated: String = text.chars().take(77).collect();
            format!("{}...", truncated)
        } else {
            text.to_string()
        };
        let summary = format!(
            "exécuter l'instruction suivante : « {} »",
            prompt_preview.trim()
        );
        (agent, summary)
    }

    /// Download media from Slack and submit to Whisper for transcription
    pub async fn transcribe_slack_media(
        &self,
        download_url: &str,
        slack_token: Option<&str>,
        filename: &str,
    ) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        info!(
            "[GATEKEEPER] 📥 Téléchargement média Slack ({}) depuis {}",
            filename, download_url
        );

        let mut req = self.http_client.get(download_url);
        if let Some(token) = slack_token {
            req = req.bearer_auth(token);
        }

        let audio_bytes = req.send().await?.bytes().await?;
        info!(
            "[GATEKEEPER] 🎙️ {} octets récupérés, envoi vers le module de transcription {}",
            audio_bytes.len(),
            self.whisper_url
        );

        let mime = if filename.ends_with(".m4a") {
            "audio/m4a"
        } else if filename.ends_with(".wav") {
            "audio/wav"
        } else if filename.ends_with(".ogg") {
            "audio/ogg"
        } else if filename.ends_with(".mp4") {
            "video/mp4"
        } else {
            "audio/mpeg"
        };

        // Build multipart request compatible with both OpenAI Whisper and WhisperX ASR
        let part1 = reqwest::multipart::Part::bytes(audio_bytes.to_vec())
            .file_name(filename.to_string())
            .mime_str(mime)?;

        let mut form = reqwest::multipart::Form::new()
            .part("file", part1)
            .text("model", self.whisper_model.clone())
            .text("language", "fr");

        if self.whisper_api_key.is_none() {
            let part2 = reqwest::multipart::Part::bytes(audio_bytes.to_vec())
                .file_name(filename.to_string())
                .mime_str(mime)?;
            form = form.part("audio_file", part2);
        }

        let mut req_builder = self.http_client.post(&self.whisper_url).multipart(form);
        if let Some(ref key) = self.whisper_api_key {
            req_builder = req_builder.bearer_auth(key);
        }

        let resp = req_builder.send().await?;

        let status = resp.status();
        if status.is_success() {
            let val: serde_json::Value = resp.json().await?;
            if let Some(text) = val.get("text").and_then(|t| t.as_str()) {
                if !text.trim().is_empty() {
                    info!("[GATEKEEPER] ✅ Transcription réussie : \"{}\"", text);
                    return Ok(text.trim().to_string());
                }
            }
            if let Some(segments) = val.get("segments").and_then(|s| s.as_array()) {
                let joined: String = segments
                    .iter()
                    .filter_map(|s| s.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join(" ");
                if !joined.trim().is_empty() {
                    info!(
                        "[GATEKEEPER] ✅ Transcription segments réussie : \"{}\"",
                        joined
                    );
                    return Ok(joined.trim().to_string());
                }
            }
            warn!("[GATEKEEPER] ⚠️ Transcription vide retournée par le service STT");
            Err(anyhow::anyhow!("Transcription vide retournée par le service STT").into())
        } else {
            let err_body = resp.text().await.unwrap_or_default();
            error!(
                "[GATEKEEPER] ❌ Échec de transcription HTTP ({}) : {}",
                status, err_body
            );
            Err(anyhow::anyhow!("Échec HTTP {} du service STT : {}", status, err_body).into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_should_trigger_conditions() {
        let gatekeeper = GatekeeperStore::new();

        // 1. Direct mention
        assert!(
            gatekeeper
                .should_trigger("app_mention", "hello", "C123", "U_OTHER", None, false, None)
                .await
        );
        assert!(
            gatekeeper
                .should_trigger(
                    "message",
                    "hello amaraki",
                    "C123",
                    "U_OTHER",
                    None,
                    false,
                    None
                )
                .await
        );

        // 2. Audio/video media
        assert!(
            gatekeeper
                .should_trigger("message", "voice", "C123", "U_OTHER", None, true, None)
                .await
        );

        // 3. DM
        assert!(
            gatekeeper
                .should_trigger("message", "hello", "D12345", "U_OTHER", None, false, None)
                .await
        );

        // 4. Any text message in AI channel (even from unknown user ID or Joe ID)
        assert!(
            gatekeeper
                .should_trigger(
                    "message",
                    "check ma bal et dis moi s'il y a une urgence",
                    "ai",
                    "U29TP96P8",
                    None,
                    false,
                    None
                )
                .await
        );
        assert!(
            gatekeeper
                .should_trigger(
                    "message",
                    "relance le pod traefik",
                    "ai",
                    "joe",
                    None,
                    false,
                    None
                )
                .await
        );
        assert!(
            gatekeeper
                .should_trigger(
                    "message",
                    "fais les courses",
                    "ai",
                    "joseph",
                    None,
                    false,
                    None
                )
                .await
        );
        assert!(
            gatekeeper
                .should_trigger(
                    "message",
                    "n'importe quel texte",
                    "ai",
                    "unknown_user",
                    None,
                    false,
                    None
                )
                .await
        );

        // 5. Other user without keyword on non-DM channel should NOT trigger
        assert!(
            !gatekeeper
                .should_trigger(
                    "message",
                    "coucou tout le monde",
                    "general",
                    "user1",
                    None,
                    false,
                    None
                )
                .await
        );
    }

    #[test]
    fn test_analyze_intent_routing() {
        // Direct agent target
        let (agent, _) = GatekeeperStore::analyze_intent("opencode-leclerc: ajoute du café");
        assert_eq!(agent, "opencode-leclerc");

        let (agent, _) =
            GatekeeperStore::analyze_intent("antigravity-mail: résume les mails d'hier");
        assert_eq!(agent, "antigravity-mail");

        let (agent, _) = GatekeeperStore::analyze_intent("opencode-mail: résume les mails d'hier");
        assert_eq!(agent, "antigravity-mail");

        // Keywords
        let (agent, _) =
            GatekeeperStore::analyze_intent("ajoute des fruits au panier du drive leclerc");
        assert_eq!(agent, "opencode-leclerc");

        let (agent, _) = GatekeeperStore::analyze_intent("regarde si j'ai reçu un mail urgent");
        assert_eq!(agent, "antigravity-mail");

        let (agent, _) =
            GatekeeperStore::analyze_intent("check ma bal et dis moi s'il y a une urgence");
        assert_eq!(agent, "antigravity-mail");

        let (agent, _) = GatekeeperStore::analyze_intent("vérifie les pods du cluster k8s");
        assert_eq!(agent, "opencode-cluster-remediator");

        let (agent, _) = GatekeeperStore::analyze_intent("corrige le cluster jo3 avec opencode");
        assert_eq!(agent, "opencode-cluster-remediator");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "opencode-cluster-remediator: répare les pods en erreur",
        );
        assert_eq!(agent, "opencode-cluster-remediator");

        let (agent, _) = GatekeeperStore::analyze_intent("fais une review du code de la PR");
        assert_eq!(agent, "agent-code-reviewer");

        // Deezer / musique (M-Pacer)
        let (agent, _) = GatekeeperStore::analyze_intent("opencode-deezer: liste mes playlists");
        assert_eq!(agent, "opencode-deezer");

        let (agent, _) = GatekeeperStore::analyze_intent("ajoute cette playlist Deezer");
        assert_eq!(agent, "opencode-deezer");

        let (agent, _) =
            GatekeeperStore::analyze_intent("prépare la musique pour le transfert USB");
        assert_eq!(agent, "opencode-deezer");

        // Mnemosyne RAG
        let (agent, _) =
            GatekeeperStore::analyze_intent("opencode-mnemosyne: cherche la doc sur k8s");
        assert_eq!(agent, "opencode-mnemosyne");

        // Antigravity CLI & Test
        let (agent, _) = GatekeeperStore::analyze_intent("antigravity-cli: vérifie le dépôt jo3");
        assert_eq!(agent, "antigravity-cli");

        let (agent, _) =
            GatekeeperStore::analyze_intent("lance un test avec agy pour valider le profil");
        assert_eq!(agent, "agent-test-antigravity");

        let (agent, _) =
            GatekeeperStore::analyze_intent("lance un worker de type google pour analyser jo3");
        assert_eq!(agent, "antigravity-cli");

        let (agent, _) =
            GatekeeperStore::analyze_intent("appelle les workers google pour tester le cluster");
        assert_eq!(agent, "antigravity-cli");

        let (agent, _) =
            GatekeeperStore::analyze_intent("worker-google: valide les manifestes k8s");
        assert_eq!(agent, "worker-google");

        let (agent, _) =
            GatekeeperStore::analyze_intent("mets à jour les PR de mes projets github JZacharie");
        assert_eq!(agent, "antigravity-pr-updater");

        let (agent, _) = GatekeeperStore::analyze_intent("lance les update de mes projets");
        assert_eq!(agent, "antigravity-pr-updater");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "antigravity-pr-updater: rebase les pull requests de jo3 et helmscharts",
        );
        assert_eq!(agent, "antigravity-pr-updater");

        // Production Readiness & K8s Diagnostician
        let (agent, _) = GatekeeperStore::analyze_intent(
            "lance un audit passage en prod Go/No-Go sur le service pylos",
        );
        assert_eq!(agent, "agent-prod-readiness");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "génère la cartographie synoptique et vérifie le DRP du cluster",
        );
        assert_eq!(agent, "agent-prod-readiness");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "agent-k8s-diagnostician: vérifie les états incohérents et la dérive",
        );
        assert_eq!(agent, "agent-k8s-diagnostician");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "regarde les news de kusanagi et propose des nouveautés à tester dans le cluster",
        );
        assert_eq!(agent, "agent-kusanagi-tech-scout");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "agent-product-owner: priorise et classifie les issues cross-projets JZacharie",
        );
        assert_eq!(agent, "agent-product-owner");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "fais un triage du backlog et identifie les priorités des issues avec leurs dépendances",
        );
        assert_eq!(agent, "agent-product-owner");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "quoi de neuf sur les 24 dernières heures sur mes dépôts ?",
        );
        assert_eq!(agent, "agent-daily-reporter");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "agent-dev-frontend: implémente le composant UI de filtre sur Iris",
        );
        assert_eq!(agent, "agent-dev-frontend");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "agent-dev-backend: implémente l'endpoint API sur Pylos",
        );
        assert_eq!(agent, "agent-dev-backend");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "agent-issue-delivery: prends l'issue prioritaire, valide en QA et ouvre la PR de mise en prod",
        );
        assert_eq!(agent, "agent-issue-delivery");

        let (agent, _) = GatekeeperStore::analyze_intent("lance un dev avec antigravity sur Pylos");
        assert_eq!(agent, "antigravity-dev");

        let (agent, _) =
            GatekeeperStore::analyze_intent("lancer des dev avec antigravity sur mon system");
        assert_eq!(agent, "antigravity-dev");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "antigravity-dev: clone jo3 et helmscharts et ajoute une feature",
        );
        assert_eq!(agent, "antigravity-dev");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "cherche dans la base documentaire et la documentation du cluster",
        );
        assert_eq!(agent, "opencode-mnemosyne");
    }

    #[test]
    fn test_analyze_intent_alexa_and_utf8_safety() {
        let (agent, _) =
            GatekeeperStore::analyze_intent("opencode-alexa: consulte ma liste de courses");
        assert_eq!(agent, "opencode-alexa");

        let (agent, _) =
            GatekeeperStore::analyze_intent("ajoute du lait sur ma liste de courses Alexa");
        assert_eq!(agent, "opencode-alexa");

        let (agent, _) = GatekeeperStore::analyze_intent("fais les courses au drive Leclerc");
        assert_eq!(agent, "opencode-leclerc");

        let utf8_prompt = "é".repeat(120);
        let (agent, summary) = GatekeeperStore::analyze_intent(&utf8_prompt);
        assert_eq!(agent, "agent-code-reviewer");
        assert!(summary.contains("..."));
    }

    #[test]
    fn test_make_key_and_parse_validation() {
        assert_eq!(GatekeeperStore::make_key("C123", None), "C123");
        assert_eq!(GatekeeperStore::make_key("C123", Some("  ")), "C123");
        assert_eq!(
            GatekeeperStore::make_key("C123", Some(" 1700.1 ")),
            "C123:1700.1"
        );

        assert_eq!(
            GatekeeperStore::parse_validation("Oui !"),
            UserValidationIntent::Yes
        );
        assert_eq!(
            GatekeeperStore::parse_validation("d'accord."),
            UserValidationIntent::Yes
        );
        assert_eq!(
            GatekeeperStore::parse_validation("Non"),
            UserValidationIntent::No
        );
        assert_eq!(
            GatekeeperStore::parse_validation("Annuler!"),
            UserValidationIntent::Stop
        );
        assert_eq!(
            GatekeeperStore::parse_validation("  fais plutôt un rebase "),
            UserValidationIntent::NewInstruction("fais plutôt un rebase".to_string())
        );
    }

    #[tokio::test]
    async fn test_pending_store_and_should_trigger() {
        let store = GatekeeperStore::new();
        let key = GatekeeperStore::make_key("C999", Some("123.45"));

        // Unrelated message does not trigger
        assert!(
            !store
                .should_trigger(
                    "message",
                    "bonjour tout le monde",
                    "C999",
                    "U1",
                    Some("123.45"),
                    false,
                    None
                )
                .await
        );

        // DM, app_mention, keyword, media trigger
        assert!(
            store
                .should_trigger("message", "salut", "D12345", "U1", None, false, None)
                .await
        );
        assert!(
            store
                .should_trigger("app_mention", "salut", "C999", "U1", None, false, None)
                .await
        );
        assert!(
            store
                .should_trigger(
                    "message",
                    "hey Aramaki check",
                    "C999",
                    "U1",
                    None,
                    false,
                    None
                )
                .await
        );
        assert!(
            store
                .should_trigger("message", "", "C999", "U1", None, true, None)
                .await
        );

        // Pending thread triggers, then stops triggering after removal
        store
            .set_pending(
                key.clone(),
                PendingValidation {
                    channel: "C999".to_string(),
                    thread_ts: "123.45".to_string(),
                    user: Some("U1".to_string()),
                    agent_name: "antigravity-dev".to_string(),
                    action_summary: "summary".to_string(),
                    full_prompt: "prompt".to_string(),
                    awaiting_clarification: false,
                    created_at: Utc::now(),
                },
            )
            .await;
        assert!(store.get_pending(&key).await.is_some());
        assert!(
            store
                .should_trigger("message", "oui", "C999", "U1", Some("123.45"), false, None)
                .await
        );
        assert!(store.remove_pending(&key).await.is_some());
        assert!(store.get_pending(&key).await.is_none());
    }
}
