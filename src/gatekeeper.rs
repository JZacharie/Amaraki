use crate::dragonfly::DragonflyClient;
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

const GATEKEEPER_REDIS_PREFIX: &str = "amaraki:gatekeeper:pending:";
const GATEKEEPER_PENDING_TTL_SECS: u64 = 3600;

#[derive(Clone)]
pub struct GatekeeperStore {
    pending: Arc<RwLock<HashMap<String, PendingValidation>>>,
    dragonfly: Option<DragonflyClient>,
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

        let dragonfly = DragonflyClient::from_env();
        if dragonfly.is_some() {
            info!(
                "[GATEKEEPER] 🐉 Persistance état court terme Dragonfly activée (TTL={}s)",
                GATEKEEPER_PENDING_TTL_SECS
            );
        }

        Self {
            pending: Arc::new(RwLock::new(HashMap::new())),
            dragonfly,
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
        if let Some(val) = self.pending.read().await.get(key).cloned() {
            return Some(val);
        }
        if let Some(ref df) = self.dragonfly {
            let rkey = format!("{}{}", GATEKEEPER_REDIS_PREFIX, key);
            if let Some(raw) = df.get(&rkey).await {
                if let Ok(parsed) = serde_json::from_str::<PendingValidation>(&raw) {
                    self.pending
                        .write()
                        .await
                        .insert(key.to_string(), parsed.clone());
                    return Some(parsed);
                }
            }
        }
        None
    }

    pub async fn set_pending(&self, key: String, val: PendingValidation) {
        if let Some(ref df) = self.dragonfly {
            let rkey = format!("{}{}", GATEKEEPER_REDIS_PREFIX, key);
            if let Ok(raw) = serde_json::to_string(&val) {
                df.set_ex(&rkey, &raw, GATEKEEPER_PENDING_TTL_SECS).await;
            }
        }
        let mut lock = self.pending.write().await;
        lock.insert(key, val);
    }

    pub async fn remove_pending(&self, key: &str) -> Option<PendingValidation> {
        if let Some(ref df) = self.dragonfly {
            let rkey = format!("{}{}", GATEKEEPER_REDIS_PREFIX, key);
            df.del(&rkey).await;
        }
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

    /// Maps any legacy narrow agent name to the consolidated "Small Mob, Broad Agents" persona
    /// while preserving specialized domain agents (`leclerc`, `alexa`, `mail`, `deezer`).
    pub fn canonical_broad_agent(agent_name: &str) -> &'static str {
        let lower = agent_name.trim().to_lowercase();
        match lower.as_str() {
            "opencode-leclerc" | "leclerc-agent" => "opencode-leclerc",
            "opencode-alexa" | "alexa-agent" => "opencode-alexa",
            "antigravity-mail" | "opencode-mail" | "mail-agent" => "antigravity-mail",
            "opencode-deezer" | "deezer-agent" => "opencode-deezer",
            "architect-inception"
            | "agent-product-owner"
            | "agent-kusanagi-tech-scout"
            | "opencode-mnemosyne"
            | "agent-code-reviewer"
            | "worker-google"
            | "antigravity-cli"
            | "agent-test-antigravity" => "architect-inception",
            "verifier-operations"
            | "opencode-cluster-remediator"
            | "agent-k8s-diagnostician"
            | "agent-prod-readiness"
            | "opencode-openobserve"
            | "agent-daily-reporter"
            | "agent-daily-digest"
            | "agent-incident-responder" => "verifier-operations",
            _ => "builder-construction",
        }
    }

    /// Minimal fallback intent router (used only when Mnemosyne semantic selection is unavailable).
    /// Routes toward the consolidated Small Mob, Broad Agents (`architect-inception`,
    /// `builder-construction`, `verifier-operations`) plus specialized domain agents.
    pub fn analyze_intent(text: &str) -> (String, String) {
        let lower = text.to_lowercase();
        let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).collect();

        // 1. Specialized domain agents (external personal / MCP tools)
        if lower.contains("opencode-alexa")
            || lower.contains("alexa-agent")
            || lower.contains("alexa")
        {
            return (
                "opencode-alexa".to_string(),
                "consulter et gérer la liste de courses Amazon Alexa via alexa-mcp".to_string(),
            );
        }
        if lower.contains("opencode-leclerc")
            || lower.contains("leclerc-agent")
            || lower.contains("leclerc")
            || lower.contains("drive")
        {
            return (
                "opencode-leclerc".to_string(),
                "consulter le statut du panier Leclerc Drive, préparer ou valider la liste de courses"
                    .to_string(),
            );
        }
        if lower.contains("antigravity-mail")
            || lower.contains("opencode-mail")
            || lower.contains("mail-agent")
            || lower.contains("mail")
            || lower.contains("courriel")
            || lower.contains("gmail")
            || lower.contains("inbox")
            || words.contains(&"bal")
        {
            return (
                "antigravity-mail".to_string(),
                "consulter la boîte Gmail, filtrer les urgences et produire une synthèse"
                    .to_string(),
            );
        }
        if lower.contains("opencode-deezer")
            || lower.contains("deezer-agent")
            || lower.contains("deezer")
            || lower.contains("deemix")
            || lower.contains("mpacer")
            || lower.contains("playlist")
            || lower.contains("musique")
            || lower.contains("chanson")
            || lower.contains("lyrics")
            || lower.contains("paroles")
        {
            return (
                "opencode-deezer".to_string(),
                "gérer les téléchargements Deezer/Deemix, la déduplication, les paroles (.lrc) et le classement Jellyfin"
                    .to_string(),
            );
        }

        // 2. Broad AI-DLC Phase Personas
        if lower.contains("architect-inception")
            || lower.contains("inception")
            || lower.contains("cadrage")
            || lower.contains("architecture")
            || lower.contains("spec")
            || lower.contains("prd")
            || lower.contains("backlog")
            || lower.contains("triage")
            || lower.contains("prioris")
            || lower.contains("review")
            || lower.contains("revue")
            || lower.contains("mnemosyne")
            || lower.contains("documentation")
        {
            return (
                "architect-inception".to_string(),
                "cadrer l'architecture, spécifier la solution et préparer le plan AI-DLC (Inception)"
                    .to_string(),
            );
        }

        if lower.contains("verifier-operations")
            || lower.contains("operations")
            || lower.contains("k8s")
            || lower.contains("pod")
            || lower.contains("cluster")
            || lower.contains("incident")
            || lower.contains("panne")
            || lower.contains("openobserve")
            || lower.contains("prod")
            || lower.contains("drp")
            || lower.contains("jo3")
            || lower.contains("rapport quotidien")
            || lower.contains("quoi de neuf")
        {
            return (
                "verifier-operations".to_string(),
                "vérifier, diagnostiquer et opérer le cluster, la QA et la mise en production (Operations)"
                    .to_string(),
            );
        }

        if lower.contains("builder-construction")
            || lower.contains("construction")
            || words.contains(&"code")
            || words.contains(&"pr")
            || lower.contains("issue")
            || lower.contains("dev")
            || lower.contains("impl")
            || lower.contains("fix")
        {
            return (
                "builder-construction".to_string(),
                "implémenter, tester et livrer la fonctionnalité ou le correctif (Construction)"
                    .to_string(),
            );
        }

        let prompt_preview = if text.chars().count() > 80 {
            let truncated: String = text.chars().take(77).collect();
            format!("{}...", truncated)
        } else {
            text.to_string()
        };
        (
            "builder-construction".to_string(),
            format!(
                "exécuter l'instruction suivante : « {} »",
                prompt_preview.trim()
            ),
        )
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
    fn test_canonical_broad_agent_mapping() {
        assert_eq!(
            GatekeeperStore::canonical_broad_agent("agent-product-owner"),
            "architect-inception"
        );
        assert_eq!(
            GatekeeperStore::canonical_broad_agent("agent-code-reviewer"),
            "architect-inception"
        );
        assert_eq!(
            GatekeeperStore::canonical_broad_agent("agent-dev-frontend"),
            "builder-construction"
        );
        assert_eq!(
            GatekeeperStore::canonical_broad_agent("agent-dev-backend"),
            "builder-construction"
        );
        assert_eq!(
            GatekeeperStore::canonical_broad_agent("agent-ishikawa"),
            "builder-construction"
        );
        assert_eq!(
            GatekeeperStore::canonical_broad_agent("opencode-cluster-remediator"),
            "verifier-operations"
        );
        assert_eq!(
            GatekeeperStore::canonical_broad_agent("agent-prod-readiness"),
            "verifier-operations"
        );
        assert_eq!(
            GatekeeperStore::canonical_broad_agent("opencode-leclerc"),
            "opencode-leclerc"
        );
        assert_eq!(
            GatekeeperStore::canonical_broad_agent("opencode-alexa"),
            "opencode-alexa"
        );
        assert_eq!(
            GatekeeperStore::canonical_broad_agent("antigravity-mail"),
            "antigravity-mail"
        );
        assert_eq!(
            GatekeeperStore::canonical_broad_agent("opencode-deezer"),
            "opencode-deezer"
        );
    }

    #[test]
    fn test_analyze_intent_routing() {
        // Specialized domain agents preserved
        let (agent, _) = GatekeeperStore::analyze_intent("opencode-leclerc: ajoute du café");
        assert_eq!(agent, "opencode-leclerc");

        let (agent, _) =
            GatekeeperStore::analyze_intent("ajoute des fruits au panier du drive leclerc");
        assert_eq!(agent, "opencode-leclerc");

        let (agent, _) =
            GatekeeperStore::analyze_intent("antigravity-mail: résume les mails d'hier");
        assert_eq!(agent, "antigravity-mail");

        let (agent, _) =
            GatekeeperStore::analyze_intent("check ma bal et dis moi s'il y a une urgence");
        assert_eq!(agent, "antigravity-mail");

        let (agent, _) = GatekeeperStore::analyze_intent("ajoute cette playlist Deezer");
        assert_eq!(agent, "opencode-deezer");

        // Broad AI-DLC personas
        let (agent, _) = GatekeeperStore::analyze_intent(
            "architect-inception: rédige les specs et le cadrage d'architecture",
        );
        assert_eq!(agent, "architect-inception");

        let (agent, _) = GatekeeperStore::analyze_intent("fais une review du code de la PR");
        assert_eq!(agent, "architect-inception");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "fais un triage du backlog et identifie les priorités des issues",
        );
        assert_eq!(agent, "architect-inception");

        let (agent, _) = GatekeeperStore::analyze_intent("vérifie les pods du cluster k8s");
        assert_eq!(agent, "verifier-operations");

        let (agent, _) = GatekeeperStore::analyze_intent(
            "lance un audit passage en prod Go/No-Go sur le service pylos",
        );
        assert_eq!(agent, "verifier-operations");

        let (agent, _) =
            GatekeeperStore::analyze_intent("quoi de neuf sur les 24 dernières heures");
        assert_eq!(agent, "verifier-operations");

        let (agent, _) =
            GatekeeperStore::analyze_intent("implémente le composant UI de filtre sur Iris");
        assert_eq!(agent, "builder-construction");

        let (agent, _) =
            GatekeeperStore::analyze_intent("builder-construction: implémente l'endpoint API");
        assert_eq!(agent, "builder-construction");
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
        assert_eq!(agent, "builder-construction");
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
