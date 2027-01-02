use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use tracing::warn;

const DEFAULT_MNEMOSYNE_URL: &str = "http://mnemosyne.mnemosyne.svc.cluster.local:8080";
const MAX_PENDING_DECISIONS: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ExecutionStatus {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct IssueContext {
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub number: Option<u64>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
}

impl IssueContext {
    pub fn is_empty(&self) -> bool {
        self.repo.is_none()
            && self.number.is_none()
            && self.url.is_none()
            && self.title.is_none()
            && self.source.is_none()
    }
}

/// Extrait les métadonnées d'issue GitHub depuis le contexte structuré du trigger
/// et/ou par parsing de repli du prompt (`[Contexte: {...}]`, URL GitHub, `Owner/Repo#123`).
pub fn extract_issue_context(
    context: Option<&serde_json::Value>,
    prompt: &str,
) -> Option<IssueContext> {
    let mut ctx = IssueContext::default();

    if let Some(serde_json::Value::Object(map)) = context {
        apply_context_map(&mut ctx, map);
    }

    // Fallback: parse `[Contexte: {...}]` embedded in the prompt
    if ctx.repo.is_none() || ctx.number.is_none() || ctx.url.is_none() || ctx.source.is_none() {
        if let Some(embedded_map) = extract_embedded_context_json(prompt) {
            apply_context_map(&mut ctx, &embedded_map);
        }
    }

    // Fallback: parse `https://github.com/<owner>/<repo>/issues/<num>`
    if ctx.url.is_none() || ctx.repo.is_none() || ctx.number.is_none() {
        if let Some((repo, num, url)) = parse_github_issue_url(prompt) {
            if ctx.repo.is_none() {
                ctx.repo = Some(repo);
            }
            if ctx.number.is_none() {
                ctx.number = Some(num);
            }
            if ctx.url.is_none() {
                ctx.url = Some(url);
            }
        }
    }

    // Fallback: parse `<owner>/<repo>#<num>` (ex: `JZacharie/Amaraki#30`)
    if ctx.repo.is_none() || ctx.number.is_none() {
        if let Some((repo, num)) = parse_repo_hash_issue(prompt) {
            if ctx.repo.is_none() {
                ctx.repo = Some(repo);
            }
            if ctx.number.is_none() {
                ctx.number = Some(num);
            }
        }
    }

    // Fill missing URL from repo + number, or repo + number from URL
    if ctx.url.is_none() {
        if let (Some(repo), Some(num)) = (&ctx.repo, ctx.number) {
            ctx.url = Some(format!("https://github.com/{}/issues/{}", repo, num));
        }
    } else if ctx.repo.is_none() || ctx.number.is_none() {
        if let Some(url) = &ctx.url {
            if let Some((repo, num, _)) = parse_github_issue_url(url) {
                if ctx.repo.is_none() {
                    ctx.repo = Some(repo);
                }
                if ctx.number.is_none() {
                    ctx.number = Some(num);
                }
            }
        }
    }

    if ctx.is_empty() {
        None
    } else {
        Some(ctx)
    }
}

fn apply_context_map(ctx: &mut IssueContext, map: &serde_json::Map<String, serde_json::Value>) {
    if ctx.repo.is_none() {
        ctx.repo = map
            .get("repo")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
    }
    if ctx.number.is_none() {
        ctx.number = map
            .get("issue_number")
            .or_else(|| map.get("number"))
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
            });
    }
    if ctx.url.is_none() {
        ctx.url = map
            .get("issue_url")
            .or_else(|| map.get("url"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
    }
    if ctx.title.is_none() {
        ctx.title = map
            .get("issue_title")
            .or_else(|| map.get("title"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
    }
    if ctx.source.is_none() {
        ctx.source = map
            .get("source")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
    }
}

fn extract_embedded_context_json(
    prompt: &str,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let marker = "[Contexte:";
    let idx = prompt.find(marker)?;
    let rest = prompt[idx + marker.len()..].trim_start();
    let brace_start = rest.find('{')?;
    let json_slice = &rest[brace_start..];
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut end_idx = None;
    for (i, ch) in json_slice.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    end_idx = Some(i + ch.len_utf8());
                    break;
                }
            }
            _ => {}
        }
    }
    let candidate = &json_slice[..end_idx?];
    match serde_json::from_str::<serde_json::Value>(candidate).ok()? {
        serde_json::Value::Object(map) => Some(map),
        _ => None,
    }
}

fn parse_github_issue_url(text: &str) -> Option<(String, u64, String)> {
    let prefix = "https://github.com/";
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find(prefix) {
        let start = search_from + rel;
        let after = &text[start + prefix.len()..];
        let mut parts = after.split('/');
        let owner = parts.next().unwrap_or("");
        let repo = parts.next().unwrap_or("");
        let kind = parts.next().unwrap_or("");
        let num_raw = parts.next().unwrap_or("");
        let num_digits: String = num_raw.chars().take_while(|c| c.is_ascii_digit()).collect();
        if is_valid_gh_ident(owner)
            && is_valid_gh_ident(repo)
            && kind == "issues"
            && !num_digits.is_empty()
        {
            if let Ok(num) = num_digits.parse::<u64>() {
                let repo_full = format!("{}/{}", owner, repo);
                let clean_url = format!("https://github.com/{}/issues/{}", repo_full, num);
                return Some((repo_full, num, clean_url));
            }
        }
        search_from = start + prefix.len();
    }
    None
}

fn parse_repo_hash_issue(text: &str) -> Option<(String, u64)> {
    let bytes = text.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b != b'#' {
            continue;
        }
        let after = &text[idx + 1..];
        let num_digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if num_digits.is_empty() {
            continue;
        }
        let num = match num_digits.parse::<u64>() {
            Ok(n) if n > 0 => n,
            _ => continue,
        };
        let before = &text[..idx];
        let token_start = before
            .rfind(|c: char| {
                !(c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' || c == '/')
            })
            .map(|i| i + 1)
            .unwrap_or(0);
        let repo_candidate = &before[token_start..];
        if let Some((owner, repo)) = repo_candidate.split_once('/') {
            if !repo.contains('/') && is_valid_gh_ident(owner) && is_valid_gh_ident(repo) {
                return Some((format!("{}/{}", owner, repo), num));
            }
        }
    }
    None
}

fn is_valid_gh_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionRecord {
    pub id: String,
    pub agent_name: String,
    pub model: String,
    pub channel: String,
    pub prompt_preview: String,
    #[serde(default)]
    pub prompt: String,
    pub status: ExecutionStatus,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub duration_secs: Option<f64>,
    #[serde(default)]
    pub is_real_success: Option<bool>,
    #[serde(default)]
    pub summary_note: Option<String>,
    #[serde(default)]
    pub report_output: Option<String>,
    #[serde(default)]
    pub issue: Option<IssueContext>,
    #[serde(default)]
    pub pod_name: Option<String>,
    #[serde(default)]
    pub traceparent: Option<String>,
    #[serde(default)]
    pub workflow_id: Option<String>,
    #[serde(default)]
    pub unit_id: Option<String>,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub prompt_hash: Option<String>,
    #[serde(default)]
    pub token_usage: Option<crate::openobserve::TokenUsageSummary>,
}

fn build_prompt_preview(prompt: &str) -> String {
    if prompt.chars().count() > 100 {
        let truncated: String = prompt.chars().take(97).collect();
        format!("{}...", truncated)
    } else {
        prompt.to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentStats {
    pub name: String,
    pub model: String,
    pub description: String,
    pub tools_exposed: Vec<String>,
    pub total_runs: u64,
    pub success_count: u64,
    pub failure_count: u64,
    pub running_count: u64,
    pub total_duration_secs: f64,
    pub last_run: Option<DateTime<Utc>>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub mcp_servers: Option<Vec<crate::k8s::McpServerConfig>>,
    #[serde(default)]
    pub max_iterations: Option<u32>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    #[serde(default)]
    pub git_repos: Option<Vec<crate::k8s::AgentGitRepo>>,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub service_account: Option<String>,
    #[serde(default)]
    pub active_deadline_seconds: Option<i64>,
}

impl AgentStats {
    pub fn new(
        name: String,
        model: String,
        description: String,
        tools_exposed: Vec<String>,
    ) -> Self {
        Self {
            name,
            model,
            description,
            tools_exposed,
            total_runs: 0,
            success_count: 0,
            failure_count: 0,
            running_count: 0,
            total_duration_secs: 0.0,
            last_run: None,
            system_prompt: None,
            mcp_servers: None,
            max_iterations: None,
            env: HashMap::new(),
            skills: None,
            git_repos: None,
            engine: None,
            thinking: None,
            service_account: None,
            active_deadline_seconds: None,
        }
    }

    pub fn average_duration_secs(&self) -> f64 {
        let completed = self.success_count + self.failure_count;
        if completed == 0 {
            0.0
        } else {
            self.total_duration_secs / completed as f64
        }
    }

    pub fn success_rate(&self) -> f64 {
        let completed = self.success_count + self.failure_count;
        if completed == 0 {
            100.0
        } else {
            (self.success_count as f64 / completed as f64) * 100.0
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelStats {
    pub model: String,
    pub invocations: u64,
    pub success_count: u64,
    pub failure_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolStats {
    pub tool_name: String,
    pub agents: Vec<String>,
    pub invocations: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardSummary {
    pub status: ConnectionStatus,
    pub uptime_seconds: u64,
    pub uptime_formatted: String,
    pub requests_total: u64,
    pub requests_success: u64,
    pub requests_failed: u64,
    pub agents_spawned_total: u64,
    pub agents_running: u64,
    pub agents_succeeded: u64,
    pub agents_failed: u64,
    pub global_success_rate: f64,
    pub agents: Vec<AgentStats>,
    pub models: Vec<ModelStats>,
    pub tools: Vec<ToolStats>,
    pub recent_executions: Vec<ExecutionRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionStatus {
    pub k8s_connected: bool,
    pub namespace: String,
    pub slack_active: bool,
    pub mode: String,
}

pub struct MetricsStore {
    start_time: DateTime<Utc>,
    k8s_connected: AtomicBool,
    requests_total: AtomicU64,
    requests_success: AtomicU64,
    requests_failed: AtomicU64,
    agents_spawned_total: AtomicU64,
    proxmox_update_success_total: AtomicU64,
    proxmox_update_failure_total: AtomicU64,
    guardian_runs_total: AtomicU64,
    guardian_pvc_checked_total: AtomicU64,
    guardian_pvc_disabled_total: AtomicU64,
    guardian_db_alerts_total: AtomicU64,
    guardian_backup_missing_total: AtomicU64,
    guardian_node_disk_alerts_total: AtomicU64,
    guardian_issues_created_total: AtomicU64,
    guardian_alerts_sent_total: AtomicU64,
    guardian_forecasts_generated_total: AtomicU64,
    guardian_last_run_timestamp_seconds: AtomicU64,
    precalc_executions_total: AtomicU64,
    precalc_duration_micros: AtomicU64,
    agent_launch_success_total: Arc<RwLock<HashMap<String, u64>>>,
    agent_launch_failure_total: Arc<RwLock<HashMap<String, u64>>>,
    agent_stats: Arc<RwLock<HashMap<String, AgentStats>>>,
    model_stats: Arc<RwLock<HashMap<String, ModelStats>>>,
    tool_stats: Arc<RwLock<HashMap<String, ToolStats>>>,
    recent_executions: Arc<RwLock<VecDeque<ExecutionRecord>>>,
    mnemosyne_url: String,
    http_client: reqwest::Client,
    mnemosyne: crate::mnemosyne::MnemosyneClient,
    api_key: Option<String>,
    pending_decisions: Arc<RwLock<VecDeque<serde_json::Value>>>,
    callback_urls: Arc<RwLock<HashMap<String, String>>>,
}

impl Default for MetricsStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MetricsStore {
    pub fn new() -> Self {
        let mnemosyne_url = std::env::var("MNEMOSYNE_URL")
            .ok()
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| DEFAULT_MNEMOSYNE_URL.to_string());

        Self::with_mnemosyne_url(mnemosyne_url)
    }

    pub fn with_mnemosyne_url(mnemosyne_url: impl Into<String>) -> Self {
        let api_key = std::env::var("AMARAKI_API_KEY")
            .ok()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        Self::with_mnemosyne_url_and_key(mnemosyne_url, api_key)
    }

    pub fn with_mnemosyne_url_and_key(
        mnemosyne_url: impl Into<String>,
        api_key: Option<String>,
    ) -> Self {
        let url = mnemosyne_url.into().trim_end_matches('/').to_string();
        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let mnemosyne =
            crate::mnemosyne::MnemosyneClient::with_url_and_timeout(&url, Duration::from_secs(2));

        Self {
            start_time: Utc::now(),
            k8s_connected: AtomicBool::new(false),
            requests_total: AtomicU64::new(0),
            requests_success: AtomicU64::new(0),
            requests_failed: AtomicU64::new(0),
            agents_spawned_total: AtomicU64::new(0),
            proxmox_update_success_total: AtomicU64::new(0),
            proxmox_update_failure_total: AtomicU64::new(0),
            guardian_runs_total: AtomicU64::new(0),
            guardian_pvc_checked_total: AtomicU64::new(0),
            guardian_pvc_disabled_total: AtomicU64::new(0),
            guardian_db_alerts_total: AtomicU64::new(0),
            guardian_backup_missing_total: AtomicU64::new(0),
            guardian_node_disk_alerts_total: AtomicU64::new(0),
            guardian_issues_created_total: AtomicU64::new(0),
            guardian_alerts_sent_total: AtomicU64::new(0),
            guardian_forecasts_generated_total: AtomicU64::new(0),
            guardian_last_run_timestamp_seconds: AtomicU64::new(0),
            precalc_executions_total: AtomicU64::new(0),
            precalc_duration_micros: AtomicU64::new(0),
            agent_launch_success_total: Arc::new(RwLock::new(HashMap::new())),
            agent_launch_failure_total: Arc::new(RwLock::new(HashMap::new())),
            agent_stats: Arc::new(RwLock::new(HashMap::new())),
            model_stats: Arc::new(RwLock::new(HashMap::new())),
            tool_stats: Arc::new(RwLock::new(HashMap::new())),
            recent_executions: Arc::new(RwLock::new(VecDeque::with_capacity(50))),
            mnemosyne_url: url,
            http_client,
            mnemosyne,
            api_key: api_key
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty()),
            pending_decisions: Arc::new(RwLock::new(VecDeque::new())),
            callback_urls: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn record_proxmox_update_success(&self) {
        self.proxmox_update_success_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_proxmox_update_failure(&self) {
        self.proxmox_update_failure_total
            .fetch_add(1, Ordering::Relaxed);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_guardian_run(
        &self,
        pvcs_checked: u64,
        pvcs_disabled: u64,
        db_alerts: u64,
        backup_missing: u64,
        node_disk_alerts: u64,
        issues_created: u64,
        alerts_sent: u64,
        forecasts_generated: u64,
    ) {
        self.guardian_runs_total.fetch_add(1, Ordering::Relaxed);
        self.guardian_pvc_checked_total
            .fetch_add(pvcs_checked, Ordering::Relaxed);
        self.guardian_pvc_disabled_total
            .fetch_add(pvcs_disabled, Ordering::Relaxed);
        self.guardian_db_alerts_total
            .fetch_add(db_alerts, Ordering::Relaxed);
        self.guardian_backup_missing_total
            .fetch_add(backup_missing, Ordering::Relaxed);
        self.guardian_node_disk_alerts_total
            .fetch_add(node_disk_alerts, Ordering::Relaxed);
        self.guardian_issues_created_total
            .fetch_add(issues_created, Ordering::Relaxed);
        self.guardian_alerts_sent_total
            .fetch_add(alerts_sent, Ordering::Relaxed);
        self.guardian_forecasts_generated_total
            .fetch_add(forecasts_generated, Ordering::Relaxed);
        let now = Utc::now().timestamp().max(0) as u64;
        self.guardian_last_run_timestamp_seconds
            .store(now, Ordering::Relaxed);
    }

    pub fn record_precalc_duration(&self, duration_secs: f64) {
        self.precalc_executions_total
            .fetch_add(1, Ordering::Relaxed);
        let micros = (duration_secs.max(0.0) * 1_000_000.0).round() as u64;
        self.precalc_duration_micros
            .store(micros, Ordering::Relaxed);
    }

    pub async fn record_agent_launch(&self, model: &str, success: bool) {
        let key = if model.trim().is_empty() {
            "unknown".to_string()
        } else {
            model.trim().to_string()
        };
        if success {
            let mut map = self.agent_launch_success_total.write().await;
            *map.entry(key).or_insert(0) += 1;
        } else {
            let mut map = self.agent_launch_failure_total.write().await;
            *map.entry(key).or_insert(0) += 1;
        }
    }

    fn resolve_api_key(&self) -> Option<String> {
        self.api_key.clone().or_else(|| {
            std::env::var("AMARAKI_API_KEY")
                .ok()
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
        })
    }

    pub async fn register_job_callback(&self, job_id: &str, callback_url: String) {
        let trimmed = callback_url.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let mut callbacks = self.callback_urls.write().await;
        callbacks.insert(job_id.to_string(), trimmed);
    }

    pub async fn take_job_callback(&self, job_id: &str) -> Option<String> {
        let mut callbacks = self.callback_urls.write().await;
        callbacks.remove(job_id)
    }

    /// Dispatches the completion webhook to Moshi (if a callback_url was registered for `job_id`)
    /// with exponential backoff (3 attempts: 1s, 2s, 4s) and records the outcome in Mnemosyne.
    pub async fn dispatch_job_callback(
        &self,
        job_id: &str,
        agent: &str,
        succeeded: bool,
        result_summary: &str,
        duration_secs: Option<f64>,
    ) {
        let Some(callback_url) = self.take_job_callback(job_id).await else {
            return;
        };

        let duration_ms = duration_secs
            .map(|d| (d * 1000.0).round().max(0.0) as u64)
            .unwrap_or(0);
        let status = if succeeded {
            "succeeded".to_string()
        } else {
            "failed".to_string()
        };
        let timestamp = Utc::now().to_rfc3339();
        let summary = if result_summary.trim().is_empty() {
            if succeeded {
                "Mission terminée avec succès".to_string()
            } else {
                "Mission terminée en échec".to_string()
            }
        } else {
            result_summary.to_string()
        };

        let payload = crate::webhook::MissionCallbackPayload {
            job_id: job_id.to_string(),
            status: status.clone(),
            result_summary: summary.clone(),
            duration_ms,
            agent: agent.to_string(),
            timestamp: timestamp.clone(),
        };

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| self.http_client.clone());
        let mnemosyne_client = self.http_client.clone();
        let mnemosyne_decision_url = format!("{}/api/v1/decisions", self.mnemosyne_url);
        let api_key = self.resolve_api_key();
        let job_id_owned = job_id.to_string();
        let agent_owned = agent.to_string();

        tokio::spawn(async move {
            let delivery_res = crate::webhook::send_webhook_with_retry(
                &client,
                &callback_url,
                &payload,
                3,
                Duration::from_secs(1),
            )
            .await;

            let decision_payload = serde_json::json!({
                "decision_type": "routing_change",
                "description": format!(
                    "Mission callback for '{}' (job={}): status={}, delivered={}",
                    agent_owned, job_id_owned, status, delivery_res.is_ok()
                ),
                "rationale": summary,
                "wave": "Wave 2",
                "status": if delivery_res.is_ok() { "executed" } else { "rejected" },
                "decided_by": "amaraki",
                "event_type": "mission_callback",
                "job_id": job_id_owned,
                "agent_name": agent_owned,
            });
            let mut req = mnemosyne_client
                .post(&mnemosyne_decision_url)
                .json(&decision_payload);
            if let Some(ref key) = api_key {
                req = req.bearer_auth(key);
            }
            let _ = req.send().await;
        });
    }

    fn persist_decision_async(&self, event_type: &str, record: &ExecutionRecord) {
        let traceparent = record
            .traceparent
            .clone()
            .unwrap_or_else(crate::mnemosyne::current_or_new_traceparent);
        let prompt_hash = record
            .prompt_hash
            .clone()
            .unwrap_or_else(|| crate::mnemosyne::compute_prompt_hash(&record.prompt));
        let phase = record.phase.clone().unwrap_or_else(|| match event_type {
            "agent_spawn" => "initialization".to_string(),
            "agent_completion" | "k8s_upsert" | "agent_report" => "operations".to_string(),
            _ => "construction".to_string(),
        });

        let audit_event = crate::mnemosyne::AuditEvent {
            workflow_id: record.workflow_id.clone(),
            unit_id: record.unit_id.clone(),
            phase: phase.clone(),
            event_type: event_type.to_string(),
            job_id: Some(record.id.clone()),
            agent_name: record.agent_name.clone(),
            traceparent: traceparent.clone(),
            prompt_hash: Some(prompt_hash.clone()),
            decision: Some(format!("{:?}", record.status).to_lowercase()),
            approved_by: None,
            metadata: serde_json::json!({
                "model": record.model,
                "channel": record.channel,
                "duration_secs": record.duration_secs,
                "is_real_success": record.is_real_success,
                "traceparent": traceparent,
                "prompt_hash": prompt_hash,
                "phase": phase,
            }),
        };
        self.mnemosyne.emit_audit_event(audit_event);

        let payload = serde_json::json!({
            "decision_type": "routing_change",
            "description": format!(
                "Execution {} for '{}' (job={}, model={}, channel={}): {:?}",
                event_type, record.agent_name, record.id, record.model, record.channel, record.status
            ),
            "rationale": record.summary_note.clone().or_else(|| Some(record.prompt_preview.clone())),
            "wave": "Wave 2",
            "status": "executed",
            "decided_by": "amaraki",
            "event_type": event_type,
            "job_id": record.id,
            "agent_name": record.agent_name,
        });

        let client = self.http_client.clone();
        let target_url = format!("{}/api/v1/decisions", self.mnemosyne_url);
        let api_key = self.resolve_api_key();
        let pending = self.pending_decisions.clone();

        tokio::spawn(async move {
            // Replay any previously buffered decisions first
            let buffered: Vec<serde_json::Value> = {
                let mut q = pending.write().await;
                q.drain(..).collect()
            };

            for (idx, item) in buffered.iter().enumerate() {
                let mut replay_req = client.post(&target_url).json(item);
                if let Some(ref key) = api_key {
                    replay_req = replay_req.bearer_auth(key);
                }
                match replay_req.send().await {
                    Ok(resp) if resp.status().is_success() => {}
                    Ok(resp) => {
                        warn!(
                            "[MNEMOSYNE] ⚠️ Échec replay décision ({}) vers {}: HTTP {}",
                            item["job_id"],
                            target_url,
                            resp.status()
                        );
                        let mut q = pending.write().await;
                        for rem in buffered[idx..].iter().cloned() {
                            if q.len() >= MAX_PENDING_DECISIONS {
                                q.pop_front();
                            }
                            q.push_back(rem);
                        }
                        if q.len() >= MAX_PENDING_DECISIONS {
                            q.pop_front();
                        }
                        q.push_back(payload);
                        return;
                    }
                    Err(e) => {
                        warn!(
                            "[MNEMOSYNE] ⚠️ Mnemosyne indisponible lors du replay vers {}: {}",
                            target_url, e
                        );
                        let mut q = pending.write().await;
                        for rem in buffered[idx..].iter().cloned() {
                            if q.len() >= MAX_PENDING_DECISIONS {
                                q.pop_front();
                            }
                            q.push_back(rem);
                        }
                        if q.len() >= MAX_PENDING_DECISIONS {
                            q.pop_front();
                        }
                        q.push_back(payload);
                        return;
                    }
                }
            }

            let mut req = client.post(&target_url).json(&payload);
            if let Some(ref key) = api_key {
                req = req.bearer_auth(key);
            }
            match req.send().await {
                Ok(resp) if resp.status().is_success() => {}
                Ok(resp) => {
                    warn!(
                        "[MNEMOSYNE] ⚠️ Erreur persistance décision '{}' vers {}: HTTP {}",
                        payload["job_id"],
                        target_url,
                        resp.status()
                    );
                    let mut q = pending.write().await;
                    if q.len() >= MAX_PENDING_DECISIONS {
                        q.pop_front();
                    }
                    q.push_back(payload);
                }
                Err(e) => {
                    warn!(
                        "[MNEMOSYNE] ⚠️ Mnemosyne indisponible pour décision '{}' ({}): {}",
                        payload["job_id"], target_url, e
                    );
                    let mut q = pending.write().await;
                    if q.len() >= MAX_PENDING_DECISIONS {
                        q.pop_front();
                    }
                    q.push_back(payload);
                }
            }
        });
    }

    pub fn set_k8s_connected(&self, connected: bool) {
        self.k8s_connected.store(connected, Ordering::SeqCst);
    }

    pub fn is_k8s_connected(&self) -> bool {
        self.k8s_connected.load(Ordering::SeqCst)
    }

    pub fn record_request(&self, success: bool) {
        self.requests_total.fetch_add(1, Ordering::SeqCst);
        if success {
            self.requests_success.fetch_add(1, Ordering::SeqCst);
        } else {
            self.requests_failed.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub async fn register_agent(
        &self,
        name: &str,
        model: &str,
        description: &str,
        tools: Vec<String>,
    ) {
        self.register_agent_full(
            name,
            model,
            description,
            tools,
            None,
            None,
            None,
            HashMap::new(),
            None,
            None,
        )
        .await;
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn register_agent_full(
        &self,
        name: &str,
        model: &str,
        description: &str,
        tools: Vec<String>,
        system_prompt: Option<String>,
        mcp_servers: Option<Vec<crate::k8s::McpServerConfig>>,
        max_iterations: Option<u32>,
        env: HashMap<String, String>,
        skills: Option<Vec<String>>,
        git_repos: Option<Vec<crate::k8s::AgentGitRepo>>,
    ) {
        let mut agents = self.agent_stats.write().await;
        let entry = agents.entry(name.to_string()).or_insert_with(|| {
            AgentStats::new(
                name.to_string(),
                model.to_string(),
                description.to_string(),
                tools.clone(),
            )
        });

        entry.model = model.to_string();
        if !description.is_empty() {
            entry.description = description.to_string();
        }
        entry.system_prompt = system_prompt;
        entry.mcp_servers = mcp_servers;
        entry.max_iterations = max_iterations;
        entry.env = env;
        entry.skills = skills;
        entry.git_repos = git_repos;

        for tool in &tools {
            if !entry.tools_exposed.contains(tool) {
                entry.tools_exposed.push(tool.clone());
            }
        }

        // Register tools
        let mut tools_map = self.tool_stats.write().await;
        for tool in tools {
            let t_entry = tools_map.entry(tool.clone()).or_insert_with(|| ToolStats {
                tool_name: tool,
                agents: Vec::new(),
                invocations: 0,
            });
            if !t_entry.agents.contains(&name.to_string()) {
                t_entry.agents.push(name.to_string());
            }
        }
    }

    pub async fn set_agent_runtime_metadata(
        &self,
        name: &str,
        engine: Option<String>,
        thinking: Option<String>,
        service_account: Option<String>,
        active_deadline_seconds: Option<i64>,
    ) {
        let mut agents = self.agent_stats.write().await;
        if let Some(entry) = agents.get_mut(name) {
            entry.engine = engine;
            entry.thinking = thinking;
            entry.service_account = service_account;
            entry.active_deadline_seconds = active_deadline_seconds;
        }
    }

    pub async fn get_agent(&self, name: &str) -> Option<AgentStats> {
        let stats = self.agent_stats.read().await;
        stats.get(name).cloned()
    }

    pub async fn record_agent_spawn(
        &self,
        job_id: &str,
        agent_name: &str,
        model: &str,
        channel: &str,
        prompt: &str,
    ) {
        self.agents_spawned_total.fetch_add(1, Ordering::SeqCst);
        let now = Utc::now();

        // Update agent stats
        {
            let mut agents = self.agent_stats.write().await;
            let entry = agents.entry(agent_name.to_string()).or_insert_with(|| {
                AgentStats::new(
                    agent_name.to_string(),
                    model.to_string(),
                    "Dynamic Section 9 Agent".to_string(),
                    Vec::new(),
                )
            });
            entry.total_runs += 1;
            entry.running_count += 1;
            entry.last_run = Some(now);
            if entry.model.is_empty() || entry.model == "unknown" {
                entry.model = model.to_string();
            }
        }

        // Update model stats
        {
            let mut models = self.model_stats.write().await;
            let entry = models
                .entry(model.to_string())
                .or_insert_with(|| ModelStats {
                    model: model.to_string(),
                    invocations: 0,
                    success_count: 0,
                    failure_count: 0,
                });
            entry.invocations += 1;
        }

        // Add to recent executions
        let traceparent = crate::mnemosyne::current_or_new_traceparent();
        let prompt_hash = crate::mnemosyne::compute_prompt_hash(prompt);
        let exec_record = ExecutionRecord {
            id: job_id.to_string(),
            agent_name: agent_name.to_string(),
            model: model.to_string(),
            channel: channel.to_string(),
            prompt_preview: build_prompt_preview(prompt),
            prompt: prompt.to_string(),
            status: ExecutionStatus::Running,
            started_at: now,
            completed_at: None,
            duration_secs: None,
            is_real_success: None,
            summary_note: None,
            report_output: None,
            issue: extract_issue_context(None, prompt),
            pod_name: None,
            traceparent: Some(traceparent),
            workflow_id: None,
            unit_id: None,
            phase: Some("initialization".to_string()),
            prompt_hash: Some(prompt_hash),
            token_usage: None,
        };
        {
            let mut recents = self.recent_executions.write().await;
            if recents.len() >= 50 {
                recents.pop_back();
            }
            recents.push_front(exec_record.clone());
        }

        self.persist_decision_async("agent_spawn", &exec_record);
    }

    pub async fn record_agent_completion(
        &self,
        job_id: &str,
        success: bool,
        duration_secs: Option<f64>,
    ) {
        let now = Utc::now();
        let mut target_agent = String::new();
        let mut target_model = String::new();
        let mut computed_duration = duration_secs;

        let mut completed_record: Option<ExecutionRecord> = None;

        // Update in recent executions
        {
            let mut recents = self.recent_executions.write().await;
            for exec in recents.iter_mut() {
                if exec.id == job_id {
                    if exec.status != ExecutionStatus::Running {
                        // Already completed, don't double count
                        return;
                    }
                    exec.status = if success {
                        ExecutionStatus::Succeeded
                    } else {
                        ExecutionStatus::Failed
                    };
                    exec.completed_at = Some(now);
                    let dur = computed_duration.unwrap_or_else(|| {
                        let diff = now.signed_duration_since(exec.started_at);
                        diff.num_milliseconds() as f64 / 1000.0
                    });
                    exec.duration_secs = Some(dur);
                    computed_duration = Some(dur);
                    target_agent = exec.agent_name.clone();
                    target_model = exec.model.clone();
                    completed_record = Some(exec.clone());
                    break;
                }
            }
        }

        if let Some(ref rec) = completed_record {
            self.persist_decision_async("agent_completion", rec);
            self.spawn_token_usage_enrichment(rec.id.clone(), rec.pod_name.clone(), rec.started_at);
        }

        if target_agent.is_empty() {
            return;
        }

        let dur = computed_duration.unwrap_or(0.0);

        // Update Agent stats
        {
            let mut agents = self.agent_stats.write().await;
            if let Some(entry) = agents.get_mut(&target_agent) {
                if entry.running_count > 0 {
                    entry.running_count -= 1;
                }
                if success {
                    entry.success_count += 1;
                } else {
                    entry.failure_count += 1;
                }
                entry.total_duration_secs += dur;
            }
        }

        // Update Model stats
        {
            let mut models = self.model_stats.write().await;
            if let Some(entry) = models.get_mut(&target_model) {
                if success {
                    entry.success_count += 1;
                } else {
                    entry.failure_count += 1;
                }
            }
        }
    }

    /// Reconcile in-memory `Running` executions against the set of Jobs still
    /// active in Kubernetes. Any execution still marked `Running` whose Job was
    /// deleted or garbage-collected externally (after a 30s creation grace period)
    /// is marked `Failed`, and every agent's `running_count` is recomputed.
    pub async fn reconcile_running_jobs(
        &self,
        active_k8s_jobs: &std::collections::HashSet<String>,
    ) {
        let now = chrono::Utc::now();
        let grace = chrono::Duration::seconds(30);
        let mut live_counts: HashMap<String, u64> = HashMap::new();

        {
            let mut recents = self.recent_executions.write().await;
            for exec in recents.iter_mut() {
                if exec.status == ExecutionStatus::Running {
                    if !active_k8s_jobs.contains(&exec.id)
                        && now.signed_duration_since(exec.started_at) > grace
                    {
                        exec.status = ExecutionStatus::Failed;
                        exec.completed_at = Some(now);
                        let dur = (now
                            .signed_duration_since(exec.started_at)
                            .num_milliseconds()
                            .max(0) as f64)
                            / 1000.0;
                        exec.duration_secs = Some(dur);
                        exec.is_real_success = Some(false);
                        exec.summary_note =
                            Some("Job Kubernetes supprimé ou expiré avant complétion".to_string());
                    } else {
                        *live_counts.entry(exec.agent_name.clone()).or_insert(0) += 1;
                    }
                }
            }
        }

        let mut agents = self.agent_stats.write().await;
        for (name, entry) in agents.iter_mut() {
            entry.running_count = *live_counts.get(name).unwrap_or(&0);
        }
    }

    pub async fn record_agent_report(
        &self,
        job_id: &str,
        is_real_success: bool,
        summary_note: String,
        report_output: String,
    ) {
        let now = Utc::now();
        let mut updated_record: Option<ExecutionRecord> = None;
        {
            let mut recents = self.recent_executions.write().await;
            for exec in recents.iter_mut() {
                if exec.id == job_id {
                    exec.status = if is_real_success {
                        ExecutionStatus::Succeeded
                    } else {
                        ExecutionStatus::Failed
                    };
                    if exec.completed_at.is_none() {
                        exec.completed_at = Some(now);
                    }
                    if exec.duration_secs.is_none() {
                        let diff = now.signed_duration_since(exec.started_at);
                        exec.duration_secs = Some((diff.num_milliseconds().max(0) as f64) / 1000.0);
                    }
                    exec.is_real_success = Some(is_real_success);
                    exec.summary_note = Some(summary_note);
                    exec.report_output = Some(report_output);
                    updated_record = Some(exec.clone());
                    break;
                }
            }
        }
        if let Some(ref rec) = updated_record {
            self.persist_decision_async("agent_report", rec);
            if rec
                .token_usage
                .as_ref()
                .map(|t| !t.available)
                .unwrap_or(true)
            {
                self.spawn_token_usage_enrichment(
                    rec.id.clone(),
                    rec.pod_name.clone(),
                    rec.started_at,
                );
            }
        }
    }

    pub async fn has_execution_report(&self, job_id: &str) -> bool {
        let recents = self.recent_executions.read().await;
        recents.iter().any(|exec| {
            exec.id == job_id
                && exec
                    .report_output
                    .as_deref()
                    .map(|s| !s.is_empty())
                    .unwrap_or(false)
        })
    }

    pub async fn upsert_k8s_execution(&self, record: ExecutionRecord) {
        {
            let mut recents = self.recent_executions.write().await;
            if let Some(existing) = recents.iter_mut().find(|e| e.id == record.id) {
                if existing.prompt.is_empty() && !record.prompt.is_empty() {
                    existing.prompt_preview = build_prompt_preview(&record.prompt);
                    existing.prompt = record.prompt;
                }
                if existing.completed_at.is_none() {
                    existing.completed_at = record.completed_at;
                }
                if existing.duration_secs.is_none() {
                    existing.duration_secs = record.duration_secs;
                }
                if existing.report_output.as_deref().unwrap_or("").is_empty() {
                    existing.is_real_success = record.is_real_success;
                    existing.summary_note = record.summary_note;
                    existing.report_output = record.report_output;
                    existing.status = record.status;
                }
                if existing.issue.is_none() {
                    existing.issue = record.issue;
                }
                if existing.pod_name.is_none() {
                    existing.pod_name = record.pod_name;
                }
                if existing
                    .token_usage
                    .as_ref()
                    .map(|t| !t.available)
                    .unwrap_or(true)
                    && record
                        .token_usage
                        .as_ref()
                        .map(|t| t.available)
                        .unwrap_or(false)
                {
                    existing.token_usage = record.token_usage;
                }
                return;
            }

            let should_enrich_tokens = record.status != ExecutionStatus::Running
                && record
                    .token_usage
                    .as_ref()
                    .map(|t| !t.available)
                    .unwrap_or(true);
            let job_id_for_tokens = record.id.clone();
            let pod_for_tokens = record.pod_name.clone();
            let started_for_tokens = record.started_at;

            recents.push_front(record.clone());
            let mut sorted: Vec<ExecutionRecord> = recents.drain(..).collect();
            sorted.sort_by_key(|a| std::cmp::Reverse(a.started_at));
            sorted.truncate(50);
            for item in sorted {
                recents.push_back(item);
            }
            drop(recents);

            if should_enrich_tokens {
                self.spawn_token_usage_enrichment(
                    job_id_for_tokens,
                    pod_for_tokens,
                    started_for_tokens,
                );
            }
        }

        self.persist_decision_async("k8s_upsert", &record);
    }

    pub async fn set_execution_token_usage(
        &self,
        job_id: &str,
        token_usage: crate::openobserve::TokenUsageSummary,
    ) {
        let mut recents = self.recent_executions.write().await;
        if let Some(exec) = recents.iter_mut().find(|e| e.id == job_id) {
            exec.token_usage = Some(token_usage);
        }
    }

    fn spawn_token_usage_enrichment(
        &self,
        job_id: String,
        pod_name: Option<String>,
        started_at: DateTime<Utc>,
    ) {
        let recents = Arc::clone(&self.recent_executions);
        tokio::spawn(async move {
            let summary = crate::openobserve::fetch_job_token_usage(
                None,
                None,
                &job_id,
                pod_name.as_deref(),
                started_at,
            )
            .await;
            if summary.available {
                let mut guard = recents.write().await;
                if let Some(exec) = guard.iter_mut().find(|e| e.id == job_id) {
                    exec.token_usage = Some(summary);
                }
            }
        });
    }

    pub async fn get_recent_executions(&self) -> Vec<ExecutionRecord> {
        let recents = self.recent_executions.read().await;
        recents.iter().cloned().collect()
    }

    pub async fn get_running_executions(&self) -> Vec<ExecutionRecord> {
        let recents = self.recent_executions.read().await;
        recents
            .iter()
            .filter(|e| e.status == ExecutionStatus::Running)
            .cloned()
            .collect()
    }

    pub async fn set_execution_context(
        &self,
        job_id: &str,
        issue: Option<IssueContext>,
        pod_name: Option<String>,
    ) {
        let mut recents = self.recent_executions.write().await;
        if let Some(exec) = recents.iter_mut().find(|e| e.id == job_id) {
            if issue.is_some() {
                exec.issue = issue;
            }
            if pod_name.is_some() {
                exec.pod_name = pod_name;
            }
        }
    }

    pub async fn get_execution(&self, job_id: &str) -> Option<ExecutionRecord> {
        let recents = self.recent_executions.read().await;
        recents.iter().find(|e| e.id == job_id).cloned()
    }

    pub async fn record_tool_invocation(&self, tool_name: &str) {
        let mut tools = self.tool_stats.write().await;
        if let Some(tool) = tools.get_mut(tool_name) {
            tool.invocations += 1;
        }
    }

    pub async fn get_dashboard_summary(&self, namespace: &str) -> DashboardSummary {
        let uptime = Utc::now().signed_duration_since(self.start_time);
        let uptime_secs = uptime.num_seconds().max(0) as u64;
        let days = uptime_secs / 86400;
        let hours = (uptime_secs % 86400) / 3600;
        let mins = (uptime_secs % 3600) / 60;
        let secs = uptime_secs % 60;
        let uptime_formatted = if days > 0 {
            format!("{}d {}h {}m", days, hours, mins)
        } else if hours > 0 {
            format!("{}h {}m {}s", hours, mins, secs)
        } else {
            format!("{}m {}s", mins, secs)
        };

        let agents = self.agent_stats.read().await;
        let mut agents_list: Vec<AgentStats> = agents.values().cloned().collect();
        agents_list.sort_by_key(|b| std::cmp::Reverse(b.total_runs));

        let models = self.model_stats.read().await;
        let mut models_list: Vec<ModelStats> = models.values().cloned().collect();
        models_list.sort_by_key(|b| std::cmp::Reverse(b.invocations));

        let tools = self.tool_stats.read().await;
        let mut tools_list: Vec<ToolStats> = tools.values().cloned().collect();
        tools_list.sort_by_key(|b| std::cmp::Reverse(b.invocations));

        let recents = self.recent_executions.read().await;
        let recent_executions: Vec<ExecutionRecord> = recents.iter().cloned().collect();

        let mut total_succeeded = 0u64;
        let mut total_failed = 0u64;
        let mut total_running = 0u64;
        for agent in &agents_list {
            total_succeeded += agent.success_count;
            total_failed += agent.failure_count;
            total_running += agent.running_count;
        }

        let completed = total_succeeded + total_failed;
        let global_success_rate = if completed == 0 {
            100.0
        } else {
            (total_succeeded as f64 / completed as f64) * 100.0
        };

        let is_connected = self.is_k8s_connected();
        DashboardSummary {
            status: ConnectionStatus {
                k8s_connected: is_connected,
                namespace: namespace.to_string(),
                slack_active: true,
                mode: if is_connected {
                    "Kubernetes Cluster Active".to_string()
                } else {
                    "Standalone / Simulated".to_string()
                },
            },
            uptime_seconds: uptime_secs,
            uptime_formatted,
            requests_total: self.requests_total.load(Ordering::SeqCst),
            requests_success: self.requests_success.load(Ordering::SeqCst),
            requests_failed: self.requests_failed.load(Ordering::SeqCst),
            agents_spawned_total: self.agents_spawned_total.load(Ordering::SeqCst),
            agents_running: total_running,
            agents_succeeded: total_succeeded,
            agents_failed: total_failed,
            global_success_rate,
            agents: agents_list,
            models: models_list,
            tools: tools_list,
            recent_executions,
        }
    }

    pub async fn to_prometheus_text(&self, namespace: &str) -> String {
        let mut out = String::with_capacity(4096);
        let summary = self.get_dashboard_summary(namespace).await;

        out.push_str("# HELP amaraki_connected Indicates if Amaraki is connected to Kubernetes and operational (1 = connected, 0 = disconnected)\n");
        out.push_str("# TYPE amaraki_connected gauge\n");
        out.push_str(&format!(
            "amaraki_connected{{service=\"amaraki\",namespace=\"{}\"}} {}\n\n",
            namespace,
            if summary.status.k8s_connected { 1 } else { 0 }
        ));

        out.push_str("# HELP amaraki_uptime_seconds Process uptime in seconds\n");
        out.push_str("# TYPE amaraki_uptime_seconds gauge\n");
        out.push_str(&format!(
            "amaraki_uptime_seconds {}\n\n",
            summary.uptime_seconds
        ));

        out.push_str("# HELP amaraki_requests_total Total number of incoming requests received\n");
        out.push_str("# TYPE amaraki_requests_total counter\n");
        out.push_str(&format!(
            "amaraki_requests_total{{status=\"success\"}} {}\n",
            summary.requests_success
        ));
        out.push_str(&format!(
            "amaraki_requests_total{{status=\"failed\"}} {}\n\n",
            summary.requests_failed
        ));

        out.push_str("# HELP amr_proxmox_update_success_total Total successful Proxmox hypervisor/VM updates\n");
        out.push_str("# TYPE amr_proxmox_update_success_total counter\n");
        out.push_str(&format!(
            "amr_proxmox_update_success_total {}\n",
            self.proxmox_update_success_total.load(Ordering::Relaxed)
        ));
        out.push_str("# HELP amr_proxmox_update_failure_total Total failed or unreachable Proxmox hypervisor/VM updates\n");
        out.push_str("# TYPE amr_proxmox_update_failure_total counter\n");
        out.push_str(&format!(
            "amr_proxmox_update_failure_total {}\n\n",
            self.proxmox_update_failure_total.load(Ordering::Relaxed)
        ));

        out.push_str("# HELP guardian_runs_total Total Disk-Space Guardian scans executed\n");
        out.push_str("# TYPE guardian_runs_total counter\n");
        out.push_str(&format!(
            "guardian_runs_total {}\n",
            self.guardian_runs_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP guardian_pvc_checked_total Total PVCs inspected by Disk-Space Guardian\n",
        );
        out.push_str("# TYPE guardian_pvc_checked_total counter\n");
        out.push_str(&format!(
            "guardian_pvc_checked_total {}\n",
            self.guardian_pvc_checked_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP guardian_pvc_disabled_total Total archive PVCs annotated as disabled\n",
        );
        out.push_str("# TYPE guardian_pvc_disabled_total counter\n");
        out.push_str(&format!(
            "guardian_pvc_disabled_total {}\n",
            self.guardian_pvc_disabled_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP guardian_db_alerts_total Total DB role storage saturation alerts raised\n",
        );
        out.push_str("# TYPE guardian_db_alerts_total counter\n");
        out.push_str(&format!(
            "guardian_db_alerts_total {}\n",
            self.guardian_db_alerts_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP guardian_backup_missing_total Total missing or failed PVC backups detected\n",
        );
        out.push_str("# TYPE guardian_backup_missing_total counter\n");
        out.push_str(&format!(
            "guardian_backup_missing_total {}\n",
            self.guardian_backup_missing_total.load(Ordering::Relaxed)
        ));
        out.push_str("# HELP guardian_node_disk_alerts_total Total node/ProxBox low disk space alerts raised\n");
        out.push_str("# TYPE guardian_node_disk_alerts_total counter\n");
        out.push_str(&format!(
            "guardian_node_disk_alerts_total {}\n",
            self.guardian_node_disk_alerts_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP guardian_issues_created_total Total GitHub human-review issues created\n",
        );
        out.push_str("# TYPE guardian_issues_created_total counter\n");
        out.push_str(&format!(
            "guardian_issues_created_total {}\n",
            self.guardian_issues_created_total.load(Ordering::Relaxed)
        ));
        out.push_str("# HELP guardian_alerts_sent_total Total Slack alerts dispatched by Disk-Space Guardian\n");
        out.push_str("# TYPE guardian_alerts_sent_total counter\n");
        out.push_str(&format!(
            "guardian_alerts_sent_total {}\n",
            self.guardian_alerts_sent_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP guardian_forecasts_generated_total Total disk saturation forecasts generated\n",
        );
        out.push_str("# TYPE guardian_forecasts_generated_total counter\n");
        out.push_str(&format!(
            "guardian_forecasts_generated_total {}\n",
            self.guardian_forecasts_generated_total
                .load(Ordering::Relaxed)
        ));
        out.push_str("# HELP guardian_last_run_timestamp_seconds Unix timestamp of last Disk-Space Guardian run\n");
        out.push_str("# TYPE guardian_last_run_timestamp_seconds gauge\n");
        out.push_str(&format!(
            "guardian_last_run_timestamp_seconds {}\n\n",
            self.guardian_last_run_timestamp_seconds
                .load(Ordering::Relaxed)
        ));

        out.push_str("# HELP amaraki_agents_spawned_total Total number of agent jobs spawned\n");
        out.push_str("# TYPE amaraki_agents_spawned_total counter\n");
        for agent in &summary.agents {
            out.push_str(&format!(
                "amaraki_agents_spawned_total{{agent=\"{}\",model=\"{}\"}} {}\n",
                agent.name, agent.model, agent.total_runs
            ));
        }
        out.push('\n');

        out.push_str("# HELP amaraki_agent_executions_total Agent job executions by status\n");
        out.push_str("# TYPE amaraki_agent_executions_total counter\n");
        for agent in &summary.agents {
            out.push_str(&format!(
                "amaraki_agent_executions_total{{agent=\"{}\",model=\"{}\",status=\"succeeded\"}} {}\n",
                agent.name, agent.model, agent.success_count
            ));
            out.push_str(&format!(
                "amaraki_agent_executions_total{{agent=\"{}\",model=\"{}\",status=\"failed\"}} {}\n",
                agent.name, agent.model, agent.failure_count
            ));
            out.push_str(&format!(
                "amaraki_agent_executions_total{{agent=\"{}\",model=\"{}\",status=\"running\"}} {}\n",
                agent.name, agent.model, agent.running_count
            ));
        }
        out.push('\n');

        out.push_str("# HELP amaraki_agent_duration_seconds Average duration of agent executions in seconds\n");
        out.push_str("# TYPE amaraki_agent_duration_seconds gauge\n");
        for agent in &summary.agents {
            out.push_str(&format!(
                "amaraki_agent_duration_seconds{{agent=\"{}\"}} {:.3}\n",
                agent.name,
                agent.average_duration_secs()
            ));
        }
        out.push('\n');

        out.push_str("# HELP amaraki_models_consumed_total Total times a model has been invoked\n");
        out.push_str("# TYPE amaraki_models_consumed_total counter\n");
        for model in &summary.models {
            out.push_str(&format!(
                "amaraki_models_consumed_total{{model=\"{}\"}} {}\n",
                model.model, model.invocations
            ));
            out.push_str(&format!(
                "amaraki_model_success_total{{model=\"{}\"}} {}\n",
                model.model, model.success_count
            ));
            out.push_str(&format!(
                "amaraki_model_failure_total{{model=\"{}\"}} {}\n",
                model.model, model.failure_count
            ));
        }
        out.push('\n');

        out.push_str("# HELP amaraki_tools_exposed Number of MCP tools exposed to an agent\n");
        out.push_str("# TYPE amaraki_tools_exposed gauge\n");
        for agent in &summary.agents {
            for tool in &agent.tools_exposed {
                out.push_str(&format!(
                    "amaraki_tools_exposed{{agent=\"{}\",tool=\"{}\"}} 1\n",
                    agent.name, tool
                ));
            }
        }
        out.push('\n');

        out.push_str("# HELP amaraki_tool_calls_total Total tool calls/invocations recorded\n");
        out.push_str("# TYPE amaraki_tool_calls_total counter\n");
        for tool in &summary.tools {
            out.push_str(&format!(
                "amaraki_tool_calls_total{{tool=\"{}\"}} {}\n",
                tool.tool_name, tool.invocations
            ));
        }
        out.push('\n');

        let precalc_secs =
            self.precalc_duration_micros.load(Ordering::Relaxed) as f64 / 1_000_000.0;
        out.push_str("# HELP precalc_duration_seconds Last issue model cost pre-calculation duration in seconds\n");
        out.push_str("# TYPE precalc_duration_seconds gauge\n");
        out.push_str(&format!("precalc_duration_seconds {:.6}\n", precalc_secs));
        out.push_str(
            "# HELP precalc_executions_total Total issue model cost pre-calculations executed\n",
        );
        out.push_str("# TYPE precalc_executions_total counter\n");
        out.push_str(&format!(
            "precalc_executions_total {}\n\n",
            self.precalc_executions_total.load(Ordering::Relaxed)
        ));

        out.push_str("# HELP agent_launch_success_total Total successful agent launches triggered via model selector\n");
        out.push_str("# TYPE agent_launch_success_total counter\n");
        {
            let launches = self.agent_launch_success_total.read().await;
            for (model, count) in launches.iter() {
                out.push_str(&format!(
                    "agent_launch_success_total{{model=\"{}\"}} {}\n",
                    model.replace('"', "\\\""),
                    count
                ));
            }
        }
        out.push_str("# HELP agent_launch_failure_total Total failed agent launches triggered via model selector\n");
        out.push_str("# TYPE agent_launch_failure_total counter\n");
        {
            let failures = self.agent_launch_failure_total.read().await;
            for (model, count) in failures.iter() {
                out.push_str(&format!(
                    "agent_launch_failure_total{{model=\"{}\"}} {}\n",
                    model.replace('"', "\\\""),
                    count
                ));
            }
        }
        out.push('\n');

        out
    }

    pub async fn to_opentelemetry_json(&self, namespace: &str) -> serde_json::Value {
        let summary = self.get_dashboard_summary(namespace).await;
        let now_unix_nano = Utc::now().timestamp_nanos_opt().unwrap_or(0);

        let mut metrics_list = Vec::new();

        // 1. Connection gauge
        metrics_list.push(serde_json::json!({
            "name": "amaraki.connected",
            "description": "Indicates if Amaraki is connected to Kubernetes and operational",
            "unit": "1",
            "gauge": {
                "dataPoints": [{
                    "timeUnixNano": now_unix_nano.to_string(),
                    "asInt": if summary.status.k8s_connected { 1 } else { 0 },
                    "attributes": [
                        { "key": "service", "value": { "stringValue": "amaraki" } },
                        { "key": "namespace", "value": { "stringValue": namespace } }
                    ]
                }]
            }
        }));

        // 2. Requests counter
        metrics_list.push(serde_json::json!({
            "name": "amaraki.requests.total",
            "description": "Total number of incoming requests received",
            "unit": "1",
            "sum": {
                "aggregationTemporality": 2, // Cumulative
                "isMonotonic": true,
                "dataPoints": [
                    {
                        "timeUnixNano": now_unix_nano.to_string(),
                        "asInt": summary.requests_success,
                        "attributes": [{ "key": "status", "value": { "stringValue": "success" } }]
                    },
                    {
                        "timeUnixNano": now_unix_nano.to_string(),
                        "asInt": summary.requests_failed,
                        "attributes": [{ "key": "status", "value": { "stringValue": "failed" } }]
                    }
                ]
            }
        }));

        // 3. Agent executions
        let mut agent_points = Vec::new();
        for agent in &summary.agents {
            agent_points.push(serde_json::json!({
                "timeUnixNano": now_unix_nano.to_string(),
                "asInt": agent.success_count,
                "attributes": [
                    { "key": "agent", "value": { "stringValue": agent.name } },
                    { "key": "model", "value": { "stringValue": agent.model } },
                    { "key": "status", "value": { "stringValue": "succeeded" } }
                ]
            }));
            agent_points.push(serde_json::json!({
                "timeUnixNano": now_unix_nano.to_string(),
                "asInt": agent.failure_count,
                "attributes": [
                    { "key": "agent", "value": { "stringValue": agent.name } },
                    { "key": "model", "value": { "stringValue": agent.model } },
                    { "key": "status", "value": { "stringValue": "failed" } }
                ]
            }));
        }

        metrics_list.push(serde_json::json!({
            "name": "amaraki.agent.executions",
            "description": "Agent job executions outcome",
            "unit": "1",
            "sum": {
                "aggregationTemporality": 2,
                "isMonotonic": true,
                "dataPoints": agent_points
            }
        }));

        // 4. Models consumed
        let mut model_points = Vec::new();
        for model in &summary.models {
            model_points.push(serde_json::json!({
                "timeUnixNano": now_unix_nano.to_string(),
                "asInt": model.invocations,
                "attributes": [
                    { "key": "model", "value": { "stringValue": model.model } }
                ]
            }));
        }

        metrics_list.push(serde_json::json!({
            "name": "amaraki.models.consumed",
            "description": "Total times an AI model has been consumed",
            "unit": "1",
            "sum": {
                "aggregationTemporality": 2,
                "isMonotonic": true,
                "dataPoints": model_points
            }
        }));

        serde_json::json!({
            "resourceMetrics": [{
                "resource": {
                    "attributes": [
                        { "key": "service.name", "value": { "stringValue": "amaraki" } },
                        { "key": "service.version", "value": { "stringValue": "0.1.0" } },
                        { "key": "k8s.namespace.name", "value": { "stringValue": namespace } }
                    ]
                },
                "scopeMetrics": [{
                    "scope": {
                        "name": "amaraki.orchestrator",
                        "version": "0.1.0"
                    },
                    "metrics": metrics_list
                }]
            }]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_metrics_store_flow() {
        let store = MetricsStore::new();
        store.set_k8s_connected(true);
        assert!(store.is_k8s_connected());

        store.record_request(true);
        store.record_request(false);

        store
            .register_agent(
                "agent-code-reviewer",
                "opencode/free-default-model",
                "Test description",
                vec!["filesystem".to_string(), "git".to_string()],
            )
            .await;

        store
            .record_agent_spawn(
                "job-1",
                "agent-code-reviewer",
                "opencode/free-default-model",
                "#dev",
                "Review PR #42",
            )
            .await;

        store
            .record_agent_completion("job-1", true, Some(4.5))
            .await;
        store.record_tool_invocation("git").await;

        let summary = store.get_dashboard_summary("amaraki").await;
        assert_eq!(summary.requests_total, 2);
        assert_eq!(summary.requests_success, 1);
        assert_eq!(summary.requests_failed, 1);
        assert_eq!(summary.agents_spawned_total, 1);
        assert_eq!(summary.agents_succeeded, 1);
        assert_eq!(summary.global_success_rate, 100.0);
        assert_eq!(summary.agents.len(), 1);
        assert_eq!(summary.agents[0].name, "agent-code-reviewer");
        assert_eq!(summary.agents[0].tools_exposed, vec!["filesystem", "git"]);

        // Verify Prometheus output
        let prom = store.to_prometheus_text("amaraki").await;
        assert!(prom.contains("amaraki_connected{service=\"amaraki\",namespace=\"amaraki\"} 1"));
        assert!(prom.contains("amaraki_requests_total{status=\"success\"} 1"));
        assert!(prom.contains("amaraki_agents_spawned_total{agent=\"agent-code-reviewer\",model=\"opencode/free-default-model\"} 1"));
        assert!(prom.contains(
            "amaraki_tools_exposed{agent=\"agent-code-reviewer\",tool=\"filesystem\"} 1"
        ));
        assert!(prom.contains("amaraki_tool_calls_total{tool=\"git\"} 1"));

        // Verify OpenTelemetry JSON output
        let otel = store.to_opentelemetry_json("amaraki").await;
        assert!(otel.to_string().contains("amaraki.orchestrator"));
        assert!(otel.to_string().contains("amaraki.agent.executions"));
    }

    #[tokio::test]
    async fn test_metrics_store_reports_and_k8s_upsert() {
        let store = MetricsStore::new();
        let long_prompt = "é".repeat(120);
        store
            .record_agent_spawn(
                "job-pr-1",
                "antigravity-pr-updater",
                "gemini-3.1-pro",
                "#ai",
                &long_prompt,
            )
            .await;

        assert!(!store.has_execution_report("job-pr-1").await);
        store
            .record_agent_report(
                "job-pr-1",
                true,
                "Mission accomplie avec succès".to_string(),
                "PR #12 mise à jour et pushée".to_string(),
            )
            .await;

        assert!(store.has_execution_report("job-pr-1").await);
        let exec = store.get_execution("job-pr-1").await.unwrap();
        assert_eq!(exec.status, ExecutionStatus::Succeeded);
        assert_eq!(exec.is_real_success, Some(true));
        assert_eq!(
            exec.summary_note.as_deref(),
            Some("Mission accomplie avec succès")
        );
        assert_eq!(
            exec.report_output.as_deref(),
            Some("PR #12 mise à jour et pushée")
        );

        store
            .upsert_k8s_execution(ExecutionRecord {
                id: "job-pr-2".to_string(),
                agent_name: "antigravity-dev".to_string(),
                model: "gemini-3.1-pro".to_string(),
                channel: "#ai".to_string(),
                prompt_preview: "Déployer Iris".to_string(),
                prompt: "Déployer Iris".to_string(),
                status: ExecutionStatus::Failed,
                started_at: Utc::now(),
                completed_at: Some(Utc::now()),
                duration_secs: Some(18.0),
                is_real_success: Some(false),
                summary_note: Some("Échec d'exécution".to_string()),
                report_output: Some("Erreur test".to_string()),
                issue: None,
                pod_name: None,
                traceparent: None,
                workflow_id: None,
                unit_id: None,
                phase: None,
                prompt_hash: None,
                token_usage: None,
            })
            .await;

        let recents = store.get_recent_executions().await;
        assert_eq!(recents.len(), 2);
        assert_eq!(recents[0].id, "job-pr-2");
    }

    #[tokio::test]
    async fn test_reconcile_running_jobs_clears_orphaned_running_count() {
        let store = MetricsStore::new();
        store
            .register_agent(
                "opencode-leclerc",
                "Gemini 4 Hydrogen (Medium)",
                "Leclerc",
                vec![],
            )
            .await;

        // Simulate an orphaned Running job older than the 30s grace period
        store
            .upsert_k8s_execution(ExecutionRecord {
                id: "job-orphan".to_string(),
                agent_name: "opencode-leclerc".to_string(),
                model: "Gemini 4 Hydrogen (Medium)".to_string(),
                channel: "#ai".to_string(),
                prompt_preview: "test".to_string(),
                prompt: "test".to_string(),
                status: ExecutionStatus::Running,
                started_at: Utc::now() - chrono::Duration::seconds(60),
                completed_at: None,
                duration_secs: None,
                is_real_success: None,
                summary_note: None,
                report_output: None,
                issue: None,
                pod_name: None,
                traceparent: None,
                workflow_id: None,
                unit_id: None,
                phase: None,
                prompt_hash: None,
                token_usage: None,
            })
            .await;

        let empty_k8s = std::collections::HashSet::new();
        store.reconcile_running_jobs(&empty_k8s).await;

        let exec = store.get_execution("job-orphan").await.unwrap();
        assert_eq!(exec.status, ExecutionStatus::Failed);
        assert_eq!(exec.is_real_success, Some(false));

        let snap = store.get_dashboard_summary("amaraki").await;
        assert_eq!(snap.agents_running, 0);
    }

    #[tokio::test]
    async fn test_metrics_store_persists_decisions_to_mnemosyne() {
        use axum::{routing::post, Json, Router};
        use tokio::net::TcpListener;
        use tokio::sync::Mutex;

        let received = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let received_clone = received.clone();

        let mock_mnemosyne = Router::new().route(
            "/api/v1/decisions",
            post(move |Json(body): Json<serde_json::Value>| {
                let store = received_clone.clone();
                async move {
                    store.lock().await.push(body);
                    axum::http::StatusCode::OK
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, mock_mnemosyne).await.unwrap();
        });

        let store = MetricsStore::with_mnemosyne_url(format!("http://{}", addr));
        store
            .record_agent_spawn(
                "job-mnemo-1",
                "batou",
                "gemini-3.1-pro",
                "#ops",
                "Check cluster health",
            )
            .await;

        store
            .record_agent_completion("job-mnemo-1", true, Some(2.5))
            .await;

        for _ in 0..40 {
            if received.lock().await.len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let captured = received.lock().await;
        assert!(captured.len() >= 2);
        assert!(captured
            .iter()
            .any(|d| d["job_id"] == "job-mnemo-1" && d["event_type"] == "agent_spawn"));
        assert!(captured
            .iter()
            .any(|d| d["job_id"] == "job-mnemo-1" && d["event_type"] == "agent_completion"));
    }

    #[tokio::test]
    async fn test_metrics_store_buffers_decisions_when_mnemosyne_unavailable() {
        use axum::{routing::post, Router};
        use tokio::net::TcpListener;

        // Mock Mnemosyne returning 503 Service Unavailable immediately
        let mock_mnemosyne = Router::new().route(
            "/api/v1/decisions",
            post(|| async { axum::http::StatusCode::SERVICE_UNAVAILABLE }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, mock_mnemosyne).await.unwrap();
        });

        let store = MetricsStore::with_mnemosyne_url(format!("http://{}", addr));
        store
            .record_agent_spawn(
                "job-offline-1",
                "tachikoma",
                "opencode/free-default-model",
                "#ai",
                "Offline test",
            )
            .await;

        for _ in 0..40 {
            if !store.pending_decisions.read().await.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let pending = store.pending_decisions.read().await;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0]["job_id"], "job-offline-1");
    }

    #[test]
    fn test_extract_issue_context_structured_and_fallbacks() {
        let structured = serde_json::json!({
            "repo": "JZacharie/Amaraki",
            "issue_number": 30,
            "issue_url": "https://github.com/JZacharie/Amaraki/issues/30",
            "issue_title": "Exposer /api/jobs/running",
            "source": "jira-pr-validator"
        });
        let ctx = extract_issue_context(Some(&structured), "Développe l'issue").unwrap();
        assert_eq!(ctx.repo.as_deref(), Some("JZacharie/Amaraki"));
        assert_eq!(ctx.number, Some(30));
        assert_eq!(
            ctx.url.as_deref(),
            Some("https://github.com/JZacharie/Amaraki/issues/30")
        );
        assert_eq!(ctx.title.as_deref(), Some("Exposer /api/jobs/running"));
        assert_eq!(ctx.source.as_deref(), Some("jira-pr-validator"));

        // Fallback 1: embedded [Contexte: {...}]
        let prompt_ctx = "Traite l'issue\n\n[Contexte: {\"issue_number\":42,\"repo\":\"JZacharie/jo3\",\"source\":\"jira-pr-validator\"}]";
        let ctx2 = extract_issue_context(None, prompt_ctx).unwrap();
        assert_eq!(ctx2.repo.as_deref(), Some("JZacharie/jo3"));
        assert_eq!(ctx2.number, Some(42));
        assert_eq!(
            ctx2.url.as_deref(),
            Some("https://github.com/JZacharie/jo3/issues/42")
        );
        assert_eq!(ctx2.source.as_deref(), Some("jira-pr-validator"));

        // Fallback 2: Owner/Repo#123 in prompt
        let ctx3 =
            extract_issue_context(None, "Traite exclusivement JZacharie/Amaraki#30 svp").unwrap();
        assert_eq!(ctx3.repo.as_deref(), Some("JZacharie/Amaraki"));
        assert_eq!(ctx3.number, Some(30));
        assert_eq!(
            ctx3.url.as_deref(),
            Some("https://github.com/JZacharie/Amaraki/issues/30")
        );

        // Fallback 3: GitHub issue URL in prompt
        let ctx4 = extract_issue_context(
            None,
            "Voir https://github.com/JZacharie/helmscharts/issues/251 pour le RBAC.",
        )
        .unwrap();
        assert_eq!(ctx4.repo.as_deref(), Some("JZacharie/helmscharts"));
        assert_eq!(ctx4.number, Some(251));

        // No issue info
        assert!(extract_issue_context(None, "Bonjour, quel est le statut du cluster ?").is_none());
    }

    #[tokio::test]
    async fn test_get_running_executions_filters_active_only() {
        let store = MetricsStore::new();
        store
            .record_agent_spawn(
                "job-run-1",
                "agent-ishikawa",
                "gemini-3-flash",
                "#ai",
                "Traite JZacharie/Amaraki#30",
            )
            .await;
        store
            .record_agent_spawn(
                "job-done-1",
                "batou",
                "gemini-3-flash",
                "#ops",
                "Check pods",
            )
            .await;
        store
            .record_agent_completion("job-done-1", true, Some(3.0))
            .await;

        let running = store.get_running_executions().await;
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].id, "job-run-1");
        assert_eq!(running[0].issue.as_ref().and_then(|i| i.number), Some(30));
    }

    #[tokio::test]
    async fn test_metrics_store_sends_bearer_auth_to_decisions_and_audit() {
        use axum::{http::HeaderMap, routing::post, Router};
        use tokio::net::TcpListener;

        let auth_headers = Arc::new(tokio::sync::Mutex::new(Vec::<(String, String)>::new()));
        let dec_headers = auth_headers.clone();
        let audit_headers = auth_headers.clone();

        let mock_mnemosyne = Router::new()
            .route(
                "/api/v1/decisions",
                post(move |headers: HeaderMap| {
                    let h = dec_headers.clone();
                    async move {
                        let auth = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        h.lock().await.push(("decisions".to_string(), auth));
                        axum::http::StatusCode::CREATED
                    }
                }),
            )
            .route(
                "/api/v1/workflows",
                post(|| async {
                    (
                        axum::http::StatusCode::CREATED,
                        axum::Json(serde_json::json!({ "id": 77 })),
                    )
                }),
            )
            .route(
                "/api/v1/audit",
                post(move |headers: HeaderMap| {
                    let h = audit_headers.clone();
                    async move {
                        let auth = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        h.lock().await.push(("audit".to_string(), auth));
                        axum::http::StatusCode::CREATED
                    }
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, mock_mnemosyne).await.unwrap();
        });

        let store = MetricsStore::with_mnemosyne_url_and_key(
            format!("http://{}", addr),
            Some("secret-amaraki-key".to_string()),
        );
        store
            .record_agent_spawn("job-auth-1", "batou", "gemini", "#ai", "Auth test")
            .await;

        for _ in 0..40 {
            if auth_headers.lock().await.len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let captured = auth_headers.lock().await;
        assert!(
            captured
                .iter()
                .any(|(ep, auth)| ep == "decisions" && auth == "Bearer secret-amaraki-key"),
            "Expected Bearer auth on /api/v1/decisions, got {:?}",
            *captured
        );
    }

    #[tokio::test]
    async fn test_execution_record_token_usage_serialization_and_enrichment() {
        let store = MetricsStore::new();
        store
            .record_agent_spawn(
                "job-tokens-1",
                "agent-ishikawa",
                "Gemini 4 Hydrogen (Medium)",
                "#ai",
                "Implement feature #52",
            )
            .await;
        store
            .record_agent_completion("job-tokens-1", true, Some(42.5))
            .await;

        let usage = crate::openobserve::TokenUsageSummary {
            available: true,
            input_tokens: 12_345,
            output_tokens: 678,
            cache_read_tokens: 2_000,
            total_tokens: 15_023,
            source: "openobserve".to_string(),
        };
        store
            .set_execution_token_usage("job-tokens-1", usage.clone())
            .await;

        let summary = store.get_dashboard_summary("amaraki").await;
        let exec = summary
            .recent_executions
            .iter()
            .find(|e| e.id == "job-tokens-1")
            .expect("execution record present");
        assert_eq!(exec.duration_secs, Some(42.5));
        assert_eq!(exec.token_usage, Some(usage));

        let serialized = serde_json::to_value(exec).unwrap();
        assert_eq!(serialized["duration_secs"], 42.5);
        assert_eq!(serialized["token_usage"]["available"], true);
        assert_eq!(serialized["token_usage"]["input_tokens"], 12_345);
        assert_eq!(serialized["token_usage"]["output_tokens"], 678);

        // Backward compatibility: legacy JSON without token_usage deserializes with None
        let mut legacy = serialized;
        legacy.as_object_mut().unwrap().remove("token_usage");
        let parsed: ExecutionRecord = serde_json::from_value(legacy).unwrap();
        assert!(parsed.token_usage.is_none());
    }
}
