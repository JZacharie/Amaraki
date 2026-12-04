use crate::gatekeeper::GatekeeperStore;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tracing::{debug, info, warn};

const DEFAULT_MNEMOSYNE_URL: &str = "http://mnemosyne.mnemosyne.svc.cluster.local:8080";
const DEFAULT_CONSULT_TIMEOUT_MS: u64 = 180;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentSelectionResult {
    pub agent_name: String,
    pub action_summary: String,
    pub source: String,
    pub sensitivity_level: String,
    pub allowed: bool,
    pub reason: Option<String>,
}

#[derive(Clone)]
pub struct MnemosyneClient {
    base_url: String,
    consult_client: reqwest::Client,
    decision_client: reqwest::Client,
    api_key: Option<String>,
}

impl Default for MnemosyneClient {
    fn default() -> Self {
        Self::new()
    }
}

impl MnemosyneClient {
    pub fn new() -> Self {
        let base_url = std::env::var("MNEMOSYNE_URL")
            .ok()
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| DEFAULT_MNEMOSYNE_URL.to_string());

        let timeout_ms = std::env::var("MNEMOSYNE_CONSULT_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&ms| ms > 0)
            .unwrap_or(DEFAULT_CONSULT_TIMEOUT_MS);

        Self::with_url_and_timeout(base_url, Duration::from_millis(timeout_ms))
    }

    pub fn with_url_and_timeout(base_url: impl Into<String>, consult_timeout: Duration) -> Self {
        let consult_client = reqwest::Client::builder()
            .timeout(consult_timeout)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let decision_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let api_key = std::env::var("AMARAKI_API_KEY")
            .ok()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());

        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            consult_client,
            decision_client,
            api_key,
        }
    }

    /// Consults Mnemosyne (`GET /api/v1/search?q=<task>&type=capabilities&limit=5`)
    /// with a short timeout (< 200ms) to verify agent capabilities, rules, and sensitivity.
    /// Falls back gracefully to the local static intent analyzer if Mnemosyne is unreachable or slow.
    pub async fn consult_for_task(
        &self,
        task: &str,
        requested_agent: Option<&str>,
    ) -> AgentSelectionResult {
        let encoded_query = url_encode_query(task);
        let search_url = format!(
            "{}/api/v1/search?q={}&type=capabilities&limit=5",
            self.base_url, encoded_query
        );

        let mut req = self.consult_client.get(&search_url);
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }

        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                match resp.json::<serde_json::Value>().await {
                    Ok(body) => {
                        if let Some(selected) =
                            Self::evaluate_search_response(&body, task, requested_agent)
                        {
                            info!(
                                "[MNEMOSYNE] 🧠 Consultation réussie: agent='{}', allowed={}, sensitivity='{}'",
                                selected.agent_name, selected.allowed, selected.sensitivity_level
                            );
                            return selected;
                        }
                        debug!(
                            "[MNEMOSYNE] Aucune capacité correspondante retournée, fallback catalogue statique"
                        );
                    }
                    Err(e) => {
                        warn!(
                            "[MNEMOSYNE] ⚠️ Réponse JSON invalide lors de la consultation ({}): {}",
                            search_url, e
                        );
                    }
                }
            }
            Ok(resp) => {
                warn!(
                    "[MNEMOSYNE] ⚠️ Consultation HTTP {} sur {}, fallback catalogue statique",
                    resp.status(),
                    search_url
                );
            }
            Err(e) => {
                warn!(
                    "[MNEMOSYNE] ⚠️ Consultation indisponible/timeout ({}): {}, fallback catalogue statique",
                    search_url, e
                );
            }
        }

        Self::static_fallback(task, requested_agent)
    }

    fn static_fallback(task: &str, requested_agent: Option<&str>) -> AgentSelectionResult {
        let (fallback_agent, summary) = GatekeeperStore::analyze_intent(task);
        let agent_name = requested_agent
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or(fallback_agent);

        AgentSelectionResult {
            agent_name,
            action_summary: summary,
            source: "static_fallback".to_string(),
            sensitivity_level: "internal".to_string(),
            allowed: true,
            reason: None,
        }
    }

    fn evaluate_search_response(
        body: &serde_json::Value,
        task: &str,
        requested_agent: Option<&str>,
    ) -> Option<AgentSelectionResult> {
        let candidates = extract_candidates(body);
        if candidates.is_empty() {
            return None;
        }

        let (_, default_summary) = GatekeeperStore::analyze_intent(task);

        if let Some(req_agent) = requested_agent.map(str::trim).filter(|s| !s.is_empty()) {
            for item in &candidates {
                if let Some(name) = extract_agent_name(item) {
                    if name.eq_ignore_ascii_case(req_agent) {
                        let (allowed, sensitivity, reason) = evaluate_item_policy(item);
                        return Some(AgentSelectionResult {
                            agent_name: name,
                            action_summary: extract_summary(item).unwrap_or(default_summary),
                            source: "mnemosyne".to_string(),
                            sensitivity_level: sensitivity,
                            allowed,
                            reason,
                        });
                    }
                }
            }
            return None;
        }

        // First check if the top candidate is explicitly denied; if all candidates are denied, return the first denial.
        let mut first_denial: Option<AgentSelectionResult> = None;
        for item in &candidates {
            if let Some(name) = extract_agent_name(item) {
                let (allowed, sensitivity, reason) = evaluate_item_policy(item);
                let result = AgentSelectionResult {
                    agent_name: name,
                    action_summary: extract_summary(item)
                        .unwrap_or_else(|| default_summary.clone()),
                    source: "mnemosyne".to_string(),
                    sensitivity_level: sensitivity,
                    allowed,
                    reason,
                };
                if allowed {
                    return Some(result);
                } else if first_denial.is_none() {
                    first_denial = Some(result);
                }
            }
        }

        first_denial
    }

    /// Persists an agent selection decision asynchronously to Mnemosyne (`POST /api/v1/decisions`).
    pub fn record_selection_decision(
        &self,
        job_id: Option<&str>,
        task: &str,
        selection: &AgentSelectionResult,
    ) {
        let task_preview = if task.chars().count() > 120 {
            let truncated: String = task.chars().take(117).collect();
            format!("{}...", truncated)
        } else {
            task.to_string()
        };

        let payload = serde_json::json!({
            "decision_type": "routing_change",
            "description": format!(
                "Agent '{}' selected ({}, sensitivity={}) for: {}",
                selection.agent_name, selection.source, selection.sensitivity_level, task_preview
            ),
            "rationale": selection.reason.clone().or_else(|| job_id.map(|j| format!("job_id={}", j))),
            "wave": "Wave 2",
            "status": if selection.allowed { "executed" } else { "rejected" },
            "decided_by": "amaraki",
            "event_type": "agent_selection",
            "job_id": job_id,
            "agent_name": selection.agent_name,
        });

        self.record_decision(payload);
    }

    pub fn record_decision(&self, payload: serde_json::Value) {
        let client = self.decision_client.clone();
        let target_url = format!("{}/api/v1/decisions", self.base_url);
        let api_key = self.api_key.clone();

        tokio::spawn(async move {
            let mut req = client.post(&target_url).json(&payload);
            if let Some(key) = api_key {
                req = req.bearer_auth(key);
            }
            match req.send().await {
                Ok(resp) if resp.status().is_success() => {}
                Ok(resp) => {
                    warn!(
                        "[MNEMOSYNE] ⚠️ Échec enregistrement décision vers {}: HTTP {}",
                        target_url,
                        resp.status()
                    );
                }
                Err(e) => {
                    warn!(
                        "[MNEMOSYNE] ⚠️ Mnemosyne indisponible lors de l'enregistrement de décision ({}): {}",
                        target_url, e
                    );
                }
            }
        });
    }

    /// Persists an AI-DLC workflow transition decision to Mnemosyne (`/api/v1/decisions`).
    pub fn record_workflow_decision(&self, wf: &crate::workflow::Workflow, event_type: &str) {
        let payload = serde_json::json!({
            "decision_type": "aidlc_workflow",
            "description": format!(
                "Workflow '{}' ({}) phase={} status={} agent={}",
                wf.id, event_type, wf.phase.as_str(), wf.status.as_str(), wf.agent_name
            ),
            "rationale": wf.pending_gate.as_ref().map(|g| g.reason.clone()),
            "wave": "Section 9 AI-DLC",
            "status": wf.status.as_str(),
            "decided_by": "amaraki",
            "event_type": event_type,
            "workflow_id": wf.id,
            "agent_name": wf.agent_name,
        });
        self.record_decision(payload);
    }

    /// Persists a serialized workflow snapshot to Mnemosyne (`/api/v1/memories`) asynchronously.
    pub fn save_workflow_state(&self, wf: &crate::workflow::Workflow) {
        let client = self.decision_client.clone();
        let target_url = format!("{}/api/v1/memories", self.base_url);
        let api_key = self.api_key.clone();
        let content = match serde_json::to_string(wf) {
            Ok(c) => c,
            Err(_) => return,
        };
        let payload = serde_json::json!({
            "title": format!("aidlc-workflow:{}", wf.id),
            "content": content,
            "type": "aidlc_workflow_state",
            "tags": ["aidlc-workflow", wf.id, wf.session_key, wf.status.as_str()],
            "metadata": {
                "workflow_id": wf.id,
                "session_key": wf.session_key,
                "phase": wf.phase.as_str(),
                "status": wf.status.as_str(),
            }
        });

        tokio::spawn(async move {
            let mut req = client.post(&target_url).json(&payload);
            if let Some(key) = api_key {
                req = req.bearer_auth(key);
            }
            if let Err(e) = req.send().await {
                debug!(
                    "[MNEMOSYNE] Persistance workflow {} ignorée (Mnemosyne indisponible: {})",
                    target_url, e
                );
            }
        });
    }

    /// Loads persisted AI-DLC workflow snapshots from Mnemosyne (`/api/v1/search?q=aidlc-workflow&limit=50`).
    pub async fn load_workflow_states(&self) -> Vec<crate::workflow::Workflow> {
        let search_url = format!("{}/api/v1/search?q=aidlc-workflow&limit=50", self.base_url);
        let mut req = self.decision_client.get(&search_url);
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }

        let Ok(resp) = req.send().await else {
            return Vec::new();
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(body) = resp.json::<serde_json::Value>().await else {
            return Vec::new();
        };

        let mut latest_by_id: std::collections::HashMap<String, crate::workflow::Workflow> =
            std::collections::HashMap::new();
        for item in extract_candidates(&body) {
            if let Some(content) = item.get("content").and_then(|v| v.as_str()) {
                if let Ok(wf) = serde_json::from_str::<crate::workflow::Workflow>(content) {
                    let replace = latest_by_id
                        .get(&wf.id)
                        .map(|existing| wf.updated_at > existing.updated_at)
                        .unwrap_or(true);
                    if replace {
                        latest_by_id.insert(wf.id.clone(), wf);
                    }
                }
            }
        }
        latest_by_id.into_values().collect()
    }
}

fn extract_candidates(body: &serde_json::Value) -> Vec<&serde_json::Value> {
    if let Some(arr) = body.as_array() {
        return arr.iter().collect();
    }
    for key in ["results", "items", "capabilities", "actors", "data"] {
        if let Some(arr) = body.get(key).and_then(|v| v.as_array()) {
            return arr.iter().collect();
        }
    }
    Vec::new()
}

fn extract_agent_name(item: &serde_json::Value) -> Option<String> {
    for key in ["actor_name", "agent_name", "agent", "name"] {
        if let Some(s) = item.get(key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    if let Some(meta) = item.get("metadata") {
        for key in ["agent_name", "agent", "name"] {
            if let Some(s) = meta.get(key).and_then(|v| v.as_str()) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

fn extract_summary(item: &serde_json::Value) -> Option<String> {
    for key in ["description", "summary", "action_summary"] {
        if let Some(s) = item.get(key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn evaluate_item_policy(item: &serde_json::Value) -> (bool, String, Option<String>) {
    let sensitivity = item
        .get("sensitivity_level")
        .or_else(|| item.get("sensitivity"))
        .or_else(|| {
            item.get("metadata")
                .and_then(|m| m.get("sensitivity_level"))
        })
        .and_then(|v| v.as_str())
        .unwrap_or("internal")
        .trim()
        .to_lowercase();

    let explicit_allowed = item
        .get("allowed")
        .or_else(|| item.get("metadata").and_then(|m| m.get("allowed")))
        .and_then(|v| v.as_bool());

    let reason = item
        .get("reason")
        .or_else(|| item.get("denial_reason"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    if explicit_allowed == Some(false) {
        return (
            false,
            sensitivity,
            Some(reason.unwrap_or_else(|| "Accès refusé par les règles Mnemosyne".to_string())),
        );
    }

    if matches!(
        sensitivity.as_str(),
        "restricted" | "forbidden" | "denied" | "blocked"
    ) && explicit_allowed != Some(true)
    {
        return (
            false,
            sensitivity.clone(),
            Some(reason.unwrap_or_else(|| {
                format!(
                    "Niveau de sensibilité '{}' bloqué par la politique de sécurité",
                    sensitivity
                )
            })),
        );
    }

    (true, sensitivity, reason)
}

fn url_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            b' ' => out.push_str("%20"),
            b => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::State,
        routing::{get, post},
        Json, Router,
    };
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    async fn spawn_mock_mnemosyne(
        search_response: serde_json::Value,
        delay: Duration,
        decisions_log: Arc<Mutex<Vec<serde_json::Value>>>,
    ) -> String {
        let app = Router::new()
            .route(
                "/api/v1/search",
                get({
                    let resp = search_response.clone();
                    move || async move {
                        if !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                        Json(resp)
                    }
                }),
            )
            .route(
                "/api/v1/decisions",
                post({
                    let log = decisions_log.clone();
                    move |State(_): State<()>, Json(payload): Json<serde_json::Value>| async move {
                        log.lock().await.push(payload);
                        Json(serde_json::json!({"status": "ok"}))
                    }
                }),
            )
            .with_state(());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{}", addr)
    }

    #[tokio::test]
    async fn test_consult_mnemosyne_selects_capable_agent() {
        let decisions = Arc::new(Mutex::new(Vec::new()));
        let mock_resp = serde_json::json!({
            "results": [
                {
                    "agent_name": "opencode-cluster-remediator",
                    "description": "Diagnostiquer les pods K8s en crash",
                    "sensitivity_level": "internal",
                    "allowed": true
                }
            ]
        });
        let base_url = spawn_mock_mnemosyne(mock_resp, Duration::ZERO, decisions.clone()).await;
        let client = MnemosyneClient::with_url_and_timeout(base_url, Duration::from_millis(180));

        let res = client
            .consult_for_task("vérifier les pods en crash dans kube-system", None)
            .await;

        assert_eq!(res.agent_name, "opencode-cluster-remediator");
        assert_eq!(res.source, "mnemosyne");
        assert!(res.allowed);
        assert_eq!(res.sensitivity_level, "internal");
    }

    #[tokio::test]
    async fn test_consult_mnemosyne_denies_restricted_agent() {
        let decisions = Arc::new(Mutex::new(Vec::new()));
        let mock_resp = serde_json::json!({
            "results": [
                {
                    "agent_name": "opencode-secret-admin",
                    "sensitivity_level": "restricted",
                    "allowed": false,
                    "reason": "Droits insuffisants pour ce niveau de sensibilité"
                }
            ]
        });
        let base_url = spawn_mock_mnemosyne(mock_resp, Duration::ZERO, decisions).await;
        let client = MnemosyneClient::with_url_and_timeout(base_url, Duration::from_millis(180));

        let res = client
            .consult_for_task("lire les secrets cluster", Some("opencode-secret-admin"))
            .await;

        assert!(!res.allowed);
        assert_eq!(res.source, "mnemosyne");
        assert_eq!(res.sensitivity_level, "restricted");
    }

    #[tokio::test]
    async fn test_consult_mnemosyne_timeout_fallback() {
        let decisions = Arc::new(Mutex::new(Vec::new()));
        let mock_resp = serde_json::json!({
            "results": [
                { "agent_name": "slow-agent", "allowed": true }
            ]
        });
        // Sleep 300ms while timeout is 100ms
        let base_url = spawn_mock_mnemosyne(mock_resp, Duration::from_millis(300), decisions).await;
        let client = MnemosyneClient::with_url_and_timeout(base_url, Duration::from_millis(100));

        let res = client
            .consult_for_task("ajoute du lait sur ma liste alexa", None)
            .await;

        assert_eq!(res.source, "static_fallback");
        assert_eq!(res.agent_name, "opencode-alexa");
        assert!(res.allowed);
    }

    #[tokio::test]
    async fn test_consult_mnemosyne_unavailable_fallback_and_record_decision() {
        let decisions = Arc::new(Mutex::new(Vec::new()));
        let mock_resp = serde_json::json!({ "results": [] });
        let base_url = spawn_mock_mnemosyne(mock_resp, Duration::ZERO, decisions.clone()).await;

        // First test dead port fallback
        let dead_client =
            MnemosyneClient::with_url_and_timeout("http://127.0.0.1:1", Duration::from_millis(150));
        let fallback = dead_client
            .consult_for_task("vérifie mon panier leclerc", None)
            .await;
        assert_eq!(fallback.source, "static_fallback");
        assert_eq!(fallback.agent_name, "opencode-leclerc");
        assert!(fallback.allowed);

        // Now test decision recording on live mock
        let live_client =
            MnemosyneClient::with_url_and_timeout(base_url, Duration::from_millis(150));
        live_client.record_selection_decision(
            Some("job-123"),
            "vérifie mon panier leclerc",
            &fallback,
        );

        tokio::time::sleep(Duration::from_millis(100)).await;
        let recorded = decisions.lock().await;
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0]["event_type"], "agent_selection");
        assert_eq!(recorded[0]["job_id"], "job-123");
        assert_eq!(recorded[0]["agent_name"], "opencode-leclerc");
    }
}
