use serde::Serialize;
use tracing::{error, info};

#[derive(Clone)]
pub struct GradiumTts {
    client: reqwest::Client,
    api_key: Option<String>,
    voice_id: String,
    url: String,
}

#[derive(Serialize)]
struct TtsRequest<'a> {
    text: &'a str,
    voice_id: &'a str,
    output_format: &'a str,
    only_audio: bool,
}

impl GradiumTts {
    pub fn new() -> Self {
        let api_key = std::env::var("GRADIUM_API_KEY")
            .ok()
            .filter(|k| !k.trim().is_empty());

        let voice_id =
            std::env::var("GRADIUM_VOICE_ID").unwrap_or_else(|_| "ZvbRby2gYSWbfLyP".to_string());

        let url = std::env::var("GRADIUM_URL")
            .unwrap_or_else(|_| "https://api.gradium.ai/api/post/speech/tts".to_string());

        if api_key.is_some() {
            info!(
                "[TTS] ✅ Gradium TTS actif (voix: '{}', url: '{}')",
                voice_id, url
            );
        } else {
            info!("[TTS] ℹ️ GRADIUM_API_KEY non configuré (synthèse vocale désactivée)");
        }

        Self {
            client: reqwest::Client::new(),
            api_key,
            voice_id,
            url,
        }
    }

    pub fn is_configured(&self) -> bool {
        self.api_key.is_some()
    }

    pub fn voice_id(&self) -> &str {
        &self.voice_id
    }

    /// Extrait uniquement le contenu utile d'un compte-rendu d'agent pour la synthèse vocale
    /// (retire les logs horodatés `[2026-...][TAG]`, les lignes Git `==>`, les notes `Pour info` et les métadonnées de volume).
    pub fn extract_useful_for_speech(raw: &str) -> String {
        let mut kept = Vec::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            // Logs horodatés ou tags techniques
            if (trimmed.starts_with('[') && trimmed.contains("Z]"))
                || trimmed.contains("[AGY_AUTH]")
                || trimmed.contains("[AGY_FALLBACK]")
                || trimmed.contains("[AGENT_FALLBACK]")
                || trimmed.contains("[GIT_PUSH_CHECK]")
                || trimmed.starts_with("==>")
                || trimmed.starts_with("✅ Succès du push")
                || trimmed.starts_with("========================================")
            {
                continue;
            }
            // Notes secondaires "(Pour info, ...)"
            let lower = trimmed.to_lowercase();
            if lower.starts_with("*(pour info") || lower.starts_with("(pour info") {
                continue;
            }
            // Pied de page métriques/volume
            if lower.starts_with("volume analysé") || lower.starts_with("volume analyse") {
                continue;
            }
            kept.push(trimmed);
        }
        kept.join(" ")
    }

    /// Nettoie et prépare le texte pour une diction naturelle (retrait du markdown, code blocks, etc.)
    pub fn clean_text_for_speech(raw: &str) -> String {
        let mut text = raw.to_string();

        // 1. Remplacement des blocs de code ```...``` par un résumé audio concis
        while let Some(start) = text.find("```") {
            if let Some(end) = text[start + 3..].find("```") {
                let actual_end = start + 3 + end + 3;
                text.replace_range(
                    start..actual_end,
                    " détail technique disponible dans le fil. ",
                );
            } else {
                text.replace_range(start.., "");
                break;
            }
        }

        // 2. Nettoyage des liens Markdown [titre](url) -> titre
        while let Some(start) = text.find('[') {
            if let Some(mid) = text[start..].find("](") {
                let actual_mid = start + mid;
                if let Some(end) = text[actual_mid..].find(')') {
                    let actual_end = actual_mid + end + 1;
                    let title = text[start + 1..actual_mid].to_string();
                    text.replace_range(start..actual_end, &title);
                    continue;
                }
            }
            break;
        }

        // 3. Suppression des mentions Slack <@U...> ou <#C...>
        let mut cleaned = String::with_capacity(text.len());
        let mut in_bracket = false;
        for ch in text.chars() {
            if ch == '<' {
                in_bracket = true;
            } else if ch == '>' && in_bracket {
                in_bracket = false;
            } else if !in_bracket {
                cleaned.push(ch);
            }
        }

        // 4. Retrait des astérisques, tildes, backticks et puces
        let cleaned = cleaned
            .replace(['*', '`', '_', '~', '#'], "")
            .replace("•", "-");

        // 5. Retrait des émojis courants pour éviter que le TTS ne tente de les prononcer bizarrement
        let cleaned: String = cleaned
            .chars()
            .filter(|&c| {
                let u = c as u32;
                // Exclut les blocs d'émoticônes et symboles divers
                !(0x1F300..=0x1FAFF).contains(&u) && !(0x2600..=0x27BF).contains(&u)
            })
            .collect();

        // 6. Retrait des parenthèses vides laissées par la suppression d'émojis (ex: "(🔴)" -> "()")
        let cleaned = cleaned.replace("()", "").replace("( )", "");

        // 7. Compactage des espaces multiples
        let mut result = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        result = result.replace(" .", ".").replace(" ,", ",");

        // Limite à ~450 caractères pour garder la réponse vocale percutante et rapide (UTF-8 safe)
        if result.chars().count() > 450 {
            let mut truncated: String = result.chars().take(450).collect();
            if let Some(last_period) = truncated.rfind(['.', '!', '?']) {
                truncated.truncate(last_period + 1);
            } else {
                truncated.push('.');
            }
            result = truncated;
        }

        result
    }

    /// Synthétise un texte en audio WAV via l'API Gradium
    pub async fn synthesize(
        &self,
        text: &str,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        let api_key = match &self.api_key {
            Some(k) => k,
            None => {
                return Err("GRADIUM_API_KEY non disponible".into());
            }
        };

        let speech_text = Self::clean_text_for_speech(text);
        if speech_text.trim().is_empty() {
            return Err("Texte vide après nettoyage pour TTS".into());
        }

        let payload = TtsRequest {
            text: &speech_text,
            voice_id: &self.voice_id,
            output_format: "wav",
            only_audio: true,
        };

        info!(
            "[TTS] 🗣️ Synthèse vocale Gradium en cours (voix: {}, {} car): \"{}\"",
            self.voice_id,
            speech_text.chars().count(),
            if speech_text.chars().count() > 60 {
                let preview: String = speech_text.chars().take(57).collect();
                format!("{}...", preview)
            } else {
                speech_text.clone()
            }
        );

        let resp = self
            .client
            .post(&self.url)
            .header("x-api-key", api_key)
            .header("Content-Type", "application/json")
            .json(&payload)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = resp.text().await.unwrap_or_default();
            error!("[TTS] ❌ Échec API Gradium (HTTP {}): {}", status, err_body);
            return Err(format!("Gradium TTS failed with HTTP {}: {}", status, err_body).into());
        }

        let bytes = resp.bytes().await?;
        info!(
            "[TTS] 🎶 Audio généré avec succès (taille: {} octets)",
            bytes.len()
        );
        Ok(bytes.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_text_for_speech() {
        let raw = "🏁 *Chef Amaraki* : Mission terminée pour `agent-test`!\n```\nresult = 42\n```\nConsultez [Wiki](https://wiki.org) ou <@U12345> • Bravo! 🎉";
        let cleaned = GradiumTts::clean_text_for_speech(raw);
        assert!(!cleaned.contains("```"));
        assert!(!cleaned.contains("result = 42"));
        assert!(!cleaned.contains('*'));
        assert!(!cleaned.contains('`'));
        assert!(!cleaned.contains("https://"));
        assert!(!cleaned.contains("<@U12345>"));
        assert!(cleaned.contains("Chef Amaraki"));
        assert!(cleaned.contains("Wiki"));
        assert!(cleaned.contains("détail technique"));
    }

    #[test]
    fn test_default_voice_and_config() {
        let tts = GradiumTts::new();
        assert_eq!(tts.voice_id(), "ZvbRby2gYSWbfLyP");
    }

    #[test]
    fn test_clean_text_for_speech_utf8_truncation_no_panic() {
        let raw = "é".repeat(600);
        let cleaned = GradiumTts::clean_text_for_speech(&raw);
        assert!(cleaned.chars().count() <= 451);
        assert!(cleaned.ends_with('.'));
    }

    #[test]
    fn test_extract_useful_for_speech_filters_logs_and_metadata() {
        let raw = "[2026-12-02T13:22:50Z] [AGY_AUTH] 🔑 Session Google OAuth détectée pour joseph.zacharie.ai3@gmail.com sur PVC.\n\
⚠️ [2026-12-02T13:22:51Z] [AGY_FALLBACK] Bascule automatique\n\
Aucune urgence critique (🔴) ni action requise aujourd'hui (🟡) parmi les **11 emails non lus** reçus depuis hier 18h CET (uniquement des newsletters, promotions, avis clients et notifications Facebook ⚪).\n\n\
*(Pour info, avant 18h hier entre 16h21 et 16h37 CET : 3 alertes de connexion/sécurité Google/Cloudflare, Gandi et Netim, ainsi qu'un changement de salle EcoleDirecte.)*\n\n\
Volume analysé : 11 emails depuis hier 18h CET (26 au total depuis le 01/12) | Exécution : 02/12/2026 à 13h23 UTC | **Rien d'autre ne bloque.**\n\
[2026-12-02T13:23:55Z] [GIT_PUSH_CHECK] 📤 Vérification des modifications pour les dépôts inscriptibles...\n\
==> Aucune modification dans [wiki]";

        let useful = GradiumTts::extract_useful_for_speech(raw);
        assert_eq!(
            useful,
            "Aucune urgence critique (🔴) ni action requise aujourd'hui (🟡) parmi les **11 emails non lus** reçus depuis hier 18h CET (uniquement des newsletters, promotions, avis clients et notifications Facebook ⚪)."
        );

        let speech = GradiumTts::clean_text_for_speech(&useful);
        assert!(!speech.contains("AGY_AUTH"));
        assert!(!speech.contains("Pour info"));
        assert!(!speech.contains("Volume analysé"));
        assert!(!speech.contains("GIT_PUSH_CHECK"));
        assert!(!speech.contains("()"));
        assert!(speech.contains("11 emails non lus"));
    }
}
