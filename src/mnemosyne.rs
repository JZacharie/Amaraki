use crate::gatekeeper::GatekeeperStore;
use opentelemetry::trace::TraceContextExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use tracing::{debug, info, warn};

const DEFAULT_MNEMOSYNE_URL: &str = "http://mnemosyne.mnemosyne.svc.cluster.local:8080";
const DEFAULT_CONSULT_TIMEOUT_MS: u64 = 180;

/// Computes a stable `sha256:<hex>` digest of a prompt for AI-DLC audit correlation.
pub fn compute_prompt_hash(prompt: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(prompt.as_bytes());
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

/// Returns the active W3C `traceparent` from OpenTelemetry context if valid,
/// or generates a fresh W3C `00-<trace_id>-<span_id>-01` traceparent.
pub fn current_or_new_traceparent() -> String {
    let ctx = opentelemetry::Context::current();
    let span = ctx.span();
    let sc = span.span_context();
    if sc.is_valid() {
        return format!("00-{}-{}-01", sc.trace_id(), sc.span_id());
    }
    let trace_bytes = *uuid::Uuid::new_v4().as_bytes();
    let span_uuid = *uuid::Uuid::new_v4().as_bytes();
    format!(
        "00-{}-{}-01",
        hex::encode(trace_bytes),
        hex::encode(&span_uuid[..8])
    )
}

/// Maps Amaraki lifecycle phases onto Mnemosyne's strict `aidlc_audit_trail.phase` enum
/// (`initialization | ideation | inception | construction | operations`).
pub fn normalize_aidlc_phase(phase: &str) -> &'static str {
    match phase.trim().to_ascii_lowercase().as_str() {
        "initialization" | "init" | "spawn" => "initialization",
        "ideation" => "ideation",
        "inception" => "inception",
        "construction" => "construction",
        "operations" | "verification" | "completed" | "completion" => "operations",
        _ => "construction",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub workflow_id: Option<String>,
    pub unit_id: Option<String>,
    pub phase: String,
    pub event_type: String,
    pub job_id: Option<String>,
    pub agent_name: String,
    pub traceparent: String,
    pub prompt_hash: Option<String>,
    pub decision: Option<String>,
    pub approved_by: Option<String>,
    pub metadata: serde_json::Value,
}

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
    workflow_id_cache: Arc<RwLock<HashMap<String, i64>>>,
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
            workflow_id_cache: Arc::new(RwLock::new(HashMap::new())),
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
            sensitivity_level: "medium".to_string(),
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

    /// Resolves a Mnemosyne `aidlc_workflows.id` (i64) for `POST /api/v1/audit`,
    /// creating and caching a workflow record in Mnemosyne if needed.
    async fn resolve_mnemosyne_workflow_id(&self, workflow_key: &str, phase: &str) -> Option<i64> {
        if let Ok(parsed) = workflow_key.trim().parse::<i64>() {
            if parsed > 0 {
                return Some(parsed);
            }
        }
        {
            let cache = self.workflow_id_cache.read().await;
            if let Some(&id) = cache.get(workflow_key) {
                return Some(id);
            }
        }

        let workflows_url = format!("{}/api/v1/workflows", self.base_url);
        let create_body = serde_json::json!({
            "name": workflow_key,
            "current_phase": normalize_aidlc_phase(phase),
            "status": "active",
            "created_by": "amaraki",
        });
        let mut req = self.decision_client.post(&workflows_url).json(&create_body);
        let env_key = std::env::var("AMARAKI_API_KEY")
            .ok()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        if let Some(key) = self.api_key.as_ref().or(env_key.as_ref()) {
            req = req.bearer_auth(key);
        }

        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(body) = resp.json::<serde_json::Value>().await {
                    if let Some(id) = body.get("id").and_then(|v| v.as_i64()) {
                        let mut cache = self.workflow_id_cache.write().await;
                        cache.insert(workflow_key.to_string(), id);
                        return Some(id);
                    }
                }
                None
            }
            Ok(resp) if resp.status() == reqwest::StatusCode::NOT_FOUND => {
                // Fallback for lightweight mocks that only expose /api/v1/audit
                Some(1)
            }
            Ok(resp) => {
                warn!(
                    "[MNEMOSYNE] ⚠️ Échec résolution workflow '{}' sur {}: HTTP {}",
                    workflow_key,
                    workflows_url,
                    resp.status()
                );
                None
            }
            Err(e) => {
                debug!(
                    "[MNEMOSYNE] Résolution workflow '{}' ignorée ({}): {}",
                    workflow_key, workflows_url, e
                );
                None
            }
        }
    }

    /// Emits a structured AI-DLC audit event to OpenObserve (via structured tracing)
    /// and to Mnemosyne (`POST /api/v1/audit`) with Bearer authentication.
    pub async fn emit_audit_event_now(&self, event: AuditEvent) {
        let phase = normalize_aidlc_phase(&event.phase);
        info!(
            target: "amaraki::audit",
            event = "aidlc_audit",
            event_type = %event.event_type,
            agent_name = %event.agent_name,
            phase = %phase,
            workflow_id = ?event.workflow_id,
            unit_id = ?event.unit_id,
            job_id = ?event.job_id,
            traceparent = %event.traceparent,
            prompt_hash = ?event.prompt_hash,
            decision = ?event.decision,
            approved_by = ?event.approved_by,
            "Structured AI-DLC audit event"
        );

        let wf_key = event
            .workflow_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("amaraki-k8s-executions");
        let Some(wf_id) = self.resolve_mnemosyne_workflow_id(wf_key, phase).await else {
            return;
        };
        let unit_id_i64 = event
            .unit_id
            .as_deref()
            .and_then(|u| u.trim().parse::<i64>().ok())
            .filter(|&id| id > 0);

        let mut meta = match event.metadata {
            serde_json::Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        if let Some(ref wf) = event.workflow_id {
            meta.insert("workflow_id".to_string(), serde_json::json!(wf));
        }
        if let Some(ref unit) = event.unit_id {
            meta.insert("unit_id".to_string(), serde_json::json!(unit));
        }
        if let Some(ref job) = event.job_id {
            meta.insert("job_id".to_string(), serde_json::json!(job));
        }
        meta.insert(
            "traceparent".to_string(),
            serde_json::json!(event.traceparent),
        );
        meta.insert(
            "agent_name".to_string(),
            serde_json::json!(event.agent_name),
        );

        let audit_url = format!("{}/api/v1/audit", self.base_url);
        let body = serde_json::json!({
            "workflow_id": wf_id,
            "unit_id": unit_id_i64,
            "actor_name": event.agent_name,
            "phase": phase,
            "event_type": event.event_type,
            "prompt_hash": event.prompt_hash,
            "decision": event.decision,
            "approved_by": event.approved_by,
            "trace_id": event.traceparent,
            "metadata": serde_json::Value::Object(meta),
        });

        let mut req = self.decision_client.post(&audit_url).json(&body);
        let env_key = std::env::var("AMARAKI_API_KEY")
            .ok()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        if let Some(key) = self.api_key.as_ref().or(env_key.as_ref()) {
            req = req.bearer_auth(key);
        }

        match req.send().await {
            Ok(resp) if resp.status().is_success() => {}
            Ok(resp) => {
                warn!(
                    "[MNEMOSYNE] ⚠️ Échec enregistrement audit '{}' vers {}: HTTP {}",
                    event.event_type,
                    audit_url,
                    resp.status()
                );
            }
            Err(e) => {
                debug!(
                    "[MNEMOSYNE] Audit '{}' ignoré (Mnemosyne indisponible: {}): {}",
                    event.event_type, audit_url, e
                );
            }
        }
    }

    pub fn emit_audit_event(&self, event: AuditEvent) {
        let client = self.clone();
        tokio::spawn(async move {
            client.emit_audit_event_now(event).await;
        });
    }

    /// Persists an AI-DLC workflow transition decision to Mnemosyne (`/api/v1/decisions`)
    /// and emits a structured audit entry (`/api/v1/audit` + OpenObserve).
    pub fn record_workflow_decision(&self, wf: &crate::workflow::Workflow, event_type: &str) {
        let mapped_status = match wf.status {
            crate::workflow::WorkflowStatus::Active
            | crate::workflow::WorkflowStatus::AwaitingHitl => "pending",
            crate::workflow::WorkflowStatus::Completed => "executed",
            crate::workflow::WorkflowStatus::Rejected
            | crate::workflow::WorkflowStatus::Aborted
            | crate::workflow::WorkflowStatus::Failed => "rejected",
        };
        let payload = serde_json::json!({
            "decision_type": "SIT",
            "description": format!(
                "Workflow '{}' ({}) phase={} status={} agent={}",
                wf.id, event_type, wf.phase.as_str(), wf.status.as_str(), wf.agent_name
            ),
            "rationale": wf.pending_gate.as_ref().map(|g| g.reason.clone()),
            "wave": "Section 9 AI-DLC",
            "status": mapped_status,
            "decided_by": wf.user.as_deref().unwrap_or("amaraki"),
        });
        self.record_decision(payload);

        let current_unit_id = wf.bolts.get(wf.current_bolt_index).map(|b| b.id.clone());
        let approved_by = wf
            .pending_gate
            .as_ref()
            .and_then(|g| g.decision.as_ref())
            .and_then(|_| wf.user.clone());
        self.emit_audit_event(AuditEvent {
            workflow_id: Some(wf.id.clone()),
            unit_id: current_unit_id,
            phase: wf.phase.as_str().to_string(),
            event_type: event_type.to_string(),
            job_id: wf
                .bolts
                .get(wf.current_bolt_index)
                .and_then(|b| b.job_id.clone()),
            agent_name: wf.agent_name.clone(),
            traceparent: current_or_new_traceparent(),
            prompt_hash: Some(compute_prompt_hash(&wf.instruction)),
            decision: Some(wf.status.as_str().to_string()),
            approved_by,
            metadata: serde_json::json!({
                "channel": wf.channel,
                "sensitivity_level": wf.sensitivity_level,
                "workflow_status": wf.status.as_str(),
            }),
        });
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

    /// Persists the shared `workflow_context` (resolved questions, decisions, architecture plans, artifacts)
    /// to Mnemosyne (`/api/v1/memories`) so downstream phase agents can retrieve it across K8s Jobs.
    pub fn save_workflow_context(
        &self,
        workflow_id: &str,
        phase: &str,
        agent_name: &str,
        ctx: &crate::workflow::WorkflowContext,
    ) {
        let client = self.decision_client.clone();
        let target_url = format!("{}/api/v1/memories", self.base_url);
        let api_key = self.api_key.clone();
        let content = match serde_json::to_string(ctx) {
            Ok(c) => c,
            Err(_) => return,
        };
        let wf_tag = format!("aidlc-workflow-context:{}", workflow_id);
        let payload = serde_json::json!({
            "title": wf_tag,
            "content": content,
            "type": "aidlc_workflow_context",
            "tags": ["aidlc-workflow-context", workflow_id, normalize_aidlc_phase(phase), agent_name],
            "metadata": {
                "workflow_id": workflow_id,
                "phase": normalize_aidlc_phase(phase),
                "agent_name": agent_name,
            }
        });

        tokio::spawn(async move {
            let mut req = client.post(&target_url).json(&payload);
            if let Some(key) = api_key {
                req = req.bearer_auth(key);
            }
            if let Err(e) = req.send().await {
                debug!(
                    "[MNEMOSYNE] Persistance workflow_context ignorée (Mnemosyne indisponible: {})",
                    e
                );
            }
        });
    }

    /// Loads the latest shared `WorkflowContext` for a given `workflow_id` from Mnemosyne.
    pub async fn load_workflow_context(
        &self,
        workflow_id: &str,
    ) -> Option<crate::workflow::WorkflowContext> {
        let query = url_encode_query(&format!("aidlc-workflow-context:{}", workflow_id));
        let search_url = format!("{}/api/v1/search?q={}&limit=10", self.base_url, query);
        let mut req = self.decision_client.get(&search_url);
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }

        let resp = req.send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let body = resp.json::<serde_json::Value>().await.ok()?;
        for item in extract_candidates(&body) {
            if let Some(content) = item.get("content").and_then(|v| v.as_str()) {
                if let Ok(ctx) = serde_json::from_str::<crate::workflow::WorkflowContext>(content) {
                    return Some(ctx);
                }
            }
        }
        None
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
        .unwrap_or("medium")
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

pub fn url_encode_query(input: &str) -> String {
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

    #[test]
    fn test_audit_helpers_prompt_hash_traceparent_and_phase() {
        let h1 = compute_prompt_hash("hello world");
        let h2 = compute_prompt_hash("hello world");
        let h3 = compute_prompt_hash("different prompt");
        assert!(h1.starts_with("sha256:"));
        assert_eq!(h1.len(), 7 + 64);
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);

        let tp = current_or_new_traceparent();
        let parts: Vec<&str> = tp.split('-').collect();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], "00");
        assert_eq!(parts[1].len(), 32);
        assert_eq!(parts[2].len(), 16);
        assert_eq!(parts[3], "01");

        assert_eq!(normalize_aidlc_phase("initialization"), "initialization");
        assert_eq!(normalize_aidlc_phase("verification"), "operations");
        assert_eq!(normalize_aidlc_phase("completed"), "operations");
        assert_eq!(normalize_aidlc_phase("unknown"), "construction");
    }

    #[tokio::test]
    async fn test_emit_audit_event_posts_structured_entry_to_mnemosyne() {
        let audit_entries = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let workflows_created = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let audit_clone = audit_entries.clone();
        let wf_clone = workflows_created.clone();

        let app = Router::new()
            .route(
                "/api/v1/workflows",
                post(move |Json(body): Json<serde_json::Value>| {
                    let wf = wf_clone.clone();
                    async move {
                        wf.lock().await.push(body);
                        (
                            axum::http::StatusCode::CREATED,
                            Json(serde_json::json!({ "id": 42 })),
                        )
                    }
                }),
            )
            .route(
                "/api/v1/audit",
                post(move |Json(body): Json<serde_json::Value>| {
                    let entries = audit_clone.clone();
                    async move {
                        entries.lock().await.push(body);
                        (
                            axum::http::StatusCode::CREATED,
                            Json(serde_json::json!({ "id": 100 })),
                        )
                    }
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = MnemosyneClient::with_url_and_timeout(
            format!("http://{}", addr),
            Duration::from_millis(200),
        );

        let tp = current_or_new_traceparent();
        let hash = compute_prompt_hash("deploy issue 22");
        client
            .emit_audit_event_now(AuditEvent {
                workflow_id: Some("wf-issue-22".to_string()),
                unit_id: Some("9".to_string()),
                phase: "verification".to_string(),
                event_type: "k8s_job_completed".to_string(),
                job_id: Some("job-22".to_string()),
                agent_name: "batou".to_string(),
                traceparent: tp.clone(),
                prompt_hash: Some(hash.clone()),
                decision: Some("succeeded".to_string()),
                approved_by: None,
                metadata: serde_json::json!({ "channel": "#ai" }),
            })
            .await;

        let wfs = workflows_created.lock().await;
        assert_eq!(wfs.len(), 1);
        assert_eq!(wfs[0]["name"], "wf-issue-22");

        let entries = audit_entries.lock().await;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["workflow_id"], 42);
        assert_eq!(entries[0]["unit_id"], 9);
        assert_eq!(entries[0]["actor_name"], "batou");
        assert_eq!(entries[0]["phase"], "operations");
        assert_eq!(entries[0]["event_type"], "k8s_job_completed");
        assert_eq!(entries[0]["prompt_hash"], hash);
        assert_eq!(entries[0]["trace_id"], tp);
        assert_eq!(entries[0]["metadata"]["job_id"], "job-22");
        assert_eq!(entries[0]["metadata"]["traceparent"], tp);
        assert_eq!(entries[0]["metadata"]["workflow_id"], "wf-issue-22");
    }
}
