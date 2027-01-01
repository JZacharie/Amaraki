use crate::k8s;
use crate::metrics::{ExecutionStatus, IssueContext, MetricsStore};
use crate::quota::{AntigravityQuotaClient, AntigravityQuotaResponse};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};
use tracing::{debug, warn};

pub const DEFAULT_GITHUB_API_URL: &str = "https://api.github.com";
pub const DEFAULT_GITHUB_OWNER: &str = "JZacharie";
pub const DEFAULT_QUOTA_SAFETY_FACTOR: f64 = 1.25;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AmarakiPlan {
    pub time: Option<String>,
    pub estimated_tokens: Option<u64>,
    pub available_tokens: Option<u64>,
    pub capacity_tokens: Option<u64>,
    pub raw: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuotaGateResult {
    pub allowed: bool,
    pub status: String,
    pub active_account: Option<String>,
    pub active_role: Option<String>,
    pub remaining_tokens: u64,
    pub estimated_tokens: Option<u64>,
    pub safety_factor: f64,
    pub required_tokens: u64,
    pub recent_429_errors: u64,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoLockInfo {
    pub repo: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue_number: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_number: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestratorIteration {
    pub timestamp: DateTime<Utc>,
    pub repo: String,
    pub issue_number: u64,
    pub job_id: String,
    pub agent_name: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestratorCandidate {
    pub repo: String,
    pub issue_number: u64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub estimated_tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OrchestratorRuntimeState {
    pub paused: bool,
    pub paused_at: Option<DateTime<Utc>>,
    pub paused_by: Option<String>,
    pub pause_reason: Option<String>,
    pub last_iteration: Option<OrchestratorIteration>,
    pub next_candidates: Vec<OrchestratorCandidate>,
}

#[derive(Debug, Clone)]
pub struct GitHubIssueCheck {
    pub state: String,
    pub title: Option<String>,
    pub plan: Option<AmarakiPlan>,
}

#[derive(Debug, Clone)]
pub enum GitHubCheckError {
    NotFound(String),
    Upstream(String),
}

impl std::fmt::Display for GitHubCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GitHubCheckError::NotFound(msg) => write!(f, "{}", msg),
            GitHubCheckError::Upstream(msg) => write!(f, "{}", msg),
        }
    }
}

/// Normalise un nom de dépôt Git en `owner/repo` en minuscules (par défaut owner = `jzacharie`).
pub fn normalize_repo_name(repo: &str) -> String {
    let trimmed = repo
        .trim()
        .trim_start_matches("https://github.com/")
        .trim_start_matches("http://github.com/")
        .trim_end_matches(".git")
        .trim_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains('/') {
        trimmed.to_lowercase()
    } else {
        format!(
            "{}/{}",
            DEFAULT_GITHUB_OWNER.to_lowercase(),
            trimmed.to_lowercase()
        )
    }
}

/// Formate un nom de dépôt pour l'affichage (`JZacharie/<repo>` si le owner est omis).
pub fn display_repo_name(repo: &str) -> String {
    let trimmed = repo
        .trim()
        .trim_start_matches("https://github.com/")
        .trim_start_matches("http://github.com/")
        .trim_end_matches(".git")
        .trim_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains('/') {
        trimmed.to_string()
    } else {
        format!("{}/{}", DEFAULT_GITHUB_OWNER, trimmed)
    }
}

/// Convertit une quantité textuelle de tokens (`~200k`, `~1.2M`, `500000`, `1,200k`) en entier `u64`.
pub fn parse_token_count(raw: &str) -> Option<u64> {
    let cleaned = raw
        .trim()
        .trim_start_matches('~')
        .trim_start_matches('≈')
        .trim()
        .replace([',', '_'], "");
    if cleaned.is_empty() {
        return None;
    }

    let lower = cleaned.to_lowercase();
    let (num_part, multiplier) = if let Some(stripped) = lower.strip_suffix('k') {
        (stripped.trim(), 1_000.0_f64)
    } else if let Some(stripped) = lower.strip_suffix('m') {
        (stripped.trim(), 1_000_000.0_f64)
    } else if let Some(stripped) = lower.strip_suffix('b').or_else(|| lower.strip_suffix('g')) {
        (stripped.trim(), 1_000_000_000.0_f64)
    } else {
        (lower.as_str(), 1.0_f64)
    };

    if num_part.is_empty() {
        return None;
    }

    let val: f64 = num_part.parse().ok()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }

    let scaled = val * multiplier;
    if !scaled.is_finite() || scaled > (u64::MAX as f64) {
        return None;
    }

    Some(scaled.round() as u64)
}

/// Extrait la dernière balise `<!-- AMARAKI_PLAN: time=... | tokens=... | available=... | capacity=... -->`
/// présente dans un texte (description ou commentaire d'issue GitHub).
pub fn parse_amaraki_plan(text: &str) -> Option<AmarakiPlan> {
    let lower = text.to_lowercase();
    let mut search_from = 0usize;
    let mut latest: Option<AmarakiPlan> = None;

    while let Some(rel_start) = lower[search_from..].find("<!--") {
        let comment_start = search_from + rel_start;
        let after_open = comment_start + 4;
        let Some(rel_end) = lower[after_open..].find("-->") else {
            break;
        };
        let comment_end = after_open + rel_end;
        let raw_inner = text[after_open..comment_end].trim();
        let inner_lower = raw_inner.to_lowercase();

        if let Some(marker_idx) = inner_lower.find("amaraki_plan:") {
            let payload = raw_inner[marker_idx + "amaraki_plan:".len()..].trim();
            let mut plan = AmarakiPlan {
                time: None,
                estimated_tokens: None,
                available_tokens: None,
                capacity_tokens: None,
                raw: text[comment_start..comment_end + 3].to_string(),
            };
            let mut has_any_field = false;

            for segment in payload.split('|') {
                let seg = segment.trim();
                if let Some((key_raw, val_raw)) = seg.split_once('=') {
                    let key = key_raw.trim().to_lowercase();
                    let val = val_raw.trim();
                    match key.as_str() {
                        "time" | "duration" => {
                            if !val.is_empty() {
                                plan.time = Some(val.to_string());
                                has_any_field = true;
                            }
                        }
                        "tokens" | "estimated_tokens" | "estimate" => {
                            if let Some(parsed) = parse_token_count(val) {
                                plan.estimated_tokens = Some(parsed);
                                has_any_field = true;
                            }
                        }
                        "available" | "available_tokens" => {
                            if let Some(parsed) = parse_token_count(val) {
                                plan.available_tokens = Some(parsed);
                                has_any_field = true;
                            }
                        }
                        "capacity" | "capacity_tokens" => {
                            if let Some(parsed) = parse_token_count(val) {
                                plan.capacity_tokens = Some(parsed);
                                has_any_field = true;
                            }
                        }
                        _ => {}
                    }
                }
            }

            if has_any_field {
                latest = Some(plan);
            }
        }

        search_from = comment_end + 3;
    }

    latest
}

/// Parcourt une liste de commentaires (du plus ancien au plus récent) et retourne le dernier `AMARAKI_PLAN` valide.
pub fn parse_amaraki_plan_from_comments(comments: &[String]) -> Option<AmarakiPlan> {
    let mut latest = None;
    for comment in comments {
        if let Some(plan) = parse_amaraki_plan(comment) {
            latest = Some(plan);
        }
    }
    latest
}

/// Évalue si le quota Antigravity permet de lancer une tâche consommant `estimated_tokens * safety_factor`.
pub fn evaluate_quota_gate(
    quota: &AntigravityQuotaResponse,
    estimated_tokens: Option<u64>,
    safety_factor: f64,
) -> QuotaGateResult {
    let effective_factor = if safety_factor.is_finite() && safety_factor >= 1.0 {
        safety_factor
    } else {
        DEFAULT_QUOTA_SAFETY_FACTOR
    };

    let required_tokens = estimated_tokens
        .map(|est| ((est as f64) * effective_factor).ceil() as u64)
        .unwrap_or(0);

    let active_account = quota
        .recommended_account
        .as_ref()
        .and_then(|email| quota.accounts.iter().find(|a| a.email == *email))
        .or_else(|| quota.accounts.iter().find(|a| a.status != "SATURATED"))
        .or_else(|| quota.accounts.first());

    let (active_email, active_role, remaining_tokens, recent_429_errors, account_saturated) =
        match active_account {
            Some(acc) => (
                Some(acc.email.clone()),
                Some(acc.role.clone()),
                acc.remaining_tokens_5h.min(acc.remaining_tokens_24h),
                acc.recent_429_errors,
                acc.status.eq_ignore_ascii_case("SATURATED"),
            ),
            None => (None, None, 0, 0, true),
        };

    if !quota.can_launch
        || quota.status.eq_ignore_ascii_case("SATURATED")
        || account_saturated
        || recent_429_errors > 0
    {
        return QuotaGateResult {
            allowed: false,
            status: quota.status.clone(),
            active_account: active_email,
            active_role,
            remaining_tokens,
            estimated_tokens,
            safety_factor: effective_factor,
            required_tokens,
            recent_429_errors,
            reason: Some(format!(
                "Quota Antigravity saturé ou alerte 429 active (status={}, 429_errors={})",
                quota.status, recent_429_errors
            )),
        };
    }

    if required_tokens > 0 && remaining_tokens < required_tokens {
        return QuotaGateResult {
            allowed: false,
            status: quota.status.clone(),
            active_account: active_email.clone(),
            active_role,
            remaining_tokens,
            estimated_tokens,
            safety_factor: effective_factor,
            required_tokens,
            recent_429_errors,
            reason: Some(format!(
                "Quota insuffisant sur {}: {} tokens requis ({} * {:.2}x), {} tokens restants",
                active_email.as_deref().unwrap_or("unknown"),
                required_tokens,
                estimated_tokens.unwrap_or(0),
                effective_factor,
                remaining_tokens
            )),
        };
    }

    QuotaGateResult {
        allowed: true,
        status: quota.status.clone(),
        active_account: active_email,
        active_role,
        remaining_tokens,
        estimated_tokens,
        safety_factor: effective_factor,
        required_tokens,
        recent_429_errors,
        reason: None,
    }
}

/// Gestionnaire de verrous en mémoire pour éviter les courses critiques (TOCTOU) lors de soumissions simultanées.
#[derive(Clone, Default)]
pub struct RepoLockManager {
    in_flight: Arc<Mutex<HashMap<String, RepoLockInfo>>>,
}

pub struct RepoLockReservation {
    normalized_repo: String,
    in_flight: Arc<Mutex<HashMap<String, RepoLockInfo>>>,
    released: bool,
}

impl RepoLockReservation {
    pub async fn release(mut self) {
        if !self.released {
            let mut guard = self.in_flight.lock().await;
            guard.remove(&self.normalized_repo);
            self.released = true;
        }
    }
}

impl Drop for RepoLockReservation {
    fn drop(&mut self) {
        if !self.released {
            if let Ok(mut guard) = self.in_flight.try_lock() {
                guard.remove(&self.normalized_repo);
                self.released = true;
            }
        }
    }
}

impl RepoLockManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn try_acquire_in_flight(
        &self,
        repo: &str,
        issue_number: Option<u64>,
        agent_name: Option<&str>,
    ) -> Result<RepoLockReservation, Box<RepoLockInfo>> {
        let normalized = normalize_repo_name(repo);
        let mut guard = self.in_flight.lock().await;
        if let Some(existing) = guard.get(&normalized) {
            return Err(Box::new(existing.clone()));
        }
        let info = RepoLockInfo {
            repo: display_repo_name(repo),
            source: "in_flight".to_string(),
            job_id: None,
            agent_name: agent_name.map(ToString::to_string),
            issue_number,
            pr_number: None,
            pr_url: None,
            started_at: Some(Utc::now()),
        };
        guard.insert(normalized.clone(), info);
        Ok(RepoLockReservation {
            normalized_repo: normalized,
            in_flight: self.in_flight.clone(),
            released: false,
        })
    }

    pub async fn list_in_flight(&self) -> Vec<RepoLockInfo> {
        let guard = self.in_flight.lock().await;
        guard.values().cloned().collect()
    }
}

#[derive(Debug, Deserialize)]
struct GitHubPullRequest {
    number: u64,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    head: GitHubPullHead,
    #[serde(default)]
    labels: Vec<GitHubLabel>,
}

#[derive(Debug, Deserialize)]
struct GitHubPullHead {
    #[serde(rename = "ref")]
    head_ref: String,
}

#[derive(Debug, Deserialize)]
struct GitHubLabel {
    name: String,
}

#[derive(Debug, Deserialize)]
struct GitHubIssueResp {
    state: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    body: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubCommentResp {
    #[serde(default)]
    body: Option<String>,
}

fn is_agent_delivery_pr(pr: &GitHubPullRequest) -> bool {
    let head = pr.head.head_ref.to_lowercase();
    let agent_branch = head.starts_with("fix/issue-")
        || head.starts_with("feat/issue-")
        || head.starts_with("chore/issue-")
        || head.starts_with("refactor/issue-")
        || head.starts_with("docs/issue-")
        || head.starts_with("agent/")
        || head.starts_with("amaraki/")
        || head.starts_with("opencode/");

    let has_review_label = pr.labels.iter().any(|l| {
        let n = l.name.to_lowercase();
        n == "status/in-review" || n == "agent" || n == "amaraki"
    });

    let body_closes_issue = pr
        .body
        .as_deref()
        .map(|b| {
            let bl = b.to_lowercase();
            bl.contains("closes #") || bl.contains("fixes #") || bl.contains("resolves #")
        })
        .unwrap_or(false);

    agent_branch || has_review_label || body_closes_issue
}

#[derive(Clone)]
pub struct OrchestratorService {
    pub repo_locks: RepoLockManager,
    pub runtime_state: Arc<RwLock<OrchestratorRuntimeState>>,
    pub quota_client: Arc<AntigravityQuotaClient>,
    pub github_api_url: String,
    pub github_token: Option<String>,
    pub safety_factor: f64,
    pub http: reqwest::Client,
}

impl OrchestratorService {
    pub fn from_env(quota_client: Arc<AntigravityQuotaClient>) -> Self {
        let github_api_url = std::env::var("GITHUB_API_URL")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_GITHUB_API_URL.to_string());

        let github_token = std::env::var("GITHUB_TOKEN")
            .ok()
            .or_else(|| std::env::var("GH_TOKEN").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let safety_factor = std::env::var("AMARAKI_QUOTA_SAFETY_FACTOR")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|&v| v.is_finite() && v >= 1.0)
            .unwrap_or(DEFAULT_QUOTA_SAFETY_FACTOR);

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent("Amaraki-Section9/0.1")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            repo_locks: RepoLockManager::new(),
            runtime_state: Arc::new(RwLock::new(OrchestratorRuntimeState::default())),
            quota_client,
            github_api_url,
            github_token,
            safety_factor,
            http,
        }
    }

    pub async fn pause(
        &self,
        by: Option<String>,
        reason: Option<String>,
    ) -> OrchestratorRuntimeState {
        let mut guard = self.runtime_state.write().await;
        guard.paused = true;
        guard.paused_at = Some(Utc::now());
        guard.paused_by = by;
        guard.pause_reason = reason;
        guard.clone()
    }

    pub async fn resume(&self) -> OrchestratorRuntimeState {
        let mut guard = self.runtime_state.write().await;
        guard.paused = false;
        guard.paused_at = None;
        guard.paused_by = None;
        guard.pause_reason = None;
        guard.clone()
    }

    pub async fn is_paused(&self) -> bool {
        self.runtime_state.read().await.paused
    }

    pub async fn record_iteration(&self, iteration: OrchestratorIteration) {
        let mut guard = self.runtime_state.write().await;
        guard.last_iteration = Some(iteration);
    }

    /// Collecte tous les verrous actifs par dépôt (in-flight + ExecutionRecord + K8s Jobs).
    pub async fn list_active_repo_locks(
        &self,
        metrics: &MetricsStore,
        k8s_client: Option<&kube::Client>,
        namespace: &str,
    ) -> Vec<RepoLockInfo> {
        let mut by_repo: HashMap<String, RepoLockInfo> = HashMap::new();

        for lock in self.repo_locks.list_in_flight().await {
            by_repo.insert(normalize_repo_name(&lock.repo), lock);
        }

        for exec in metrics.get_running_executions().await {
            if exec.status != ExecutionStatus::Running {
                continue;
            }
            if let Some(ref issue) = exec.issue {
                if let Some(ref repo) = issue.repo {
                    let norm = normalize_repo_name(repo);
                    by_repo.entry(norm).or_insert_with(|| RepoLockInfo {
                        repo: display_repo_name(repo),
                        source: "execution_record".to_string(),
                        job_id: Some(exec.id.clone()),
                        agent_name: Some(exec.agent_name.clone()),
                        issue_number: issue.number,
                        pr_number: None,
                        pr_url: None,
                        started_at: Some(exec.started_at),
                    });
                }
            }
        }

        if let Some(client) = k8s_client {
            if let Ok(jobs) = k8s::list_active_amaraki_jobs(client, namespace).await {
                for job in jobs {
                    if let Some(ref issue) = job.issue {
                        if let Some(ref repo) = issue.repo {
                            let norm = normalize_repo_name(repo);
                            by_repo.entry(norm).or_insert_with(|| RepoLockInfo {
                                repo: display_repo_name(repo),
                                source: "k8s_job".to_string(),
                                job_id: Some(job.job_id),
                                agent_name: Some(job.agent_name),
                                issue_number: issue.number,
                                pr_number: None,
                                pr_url: None,
                                started_at: Some(job.started_at),
                            });
                        }
                    }
                }
            }
        }

        let mut locks: Vec<RepoLockInfo> = by_repo.into_values().collect();
        locks.sort_by(|a, b| a.repo.cmp(&b.repo));
        locks
    }

    /// Vérifie si un dépôt est verrouillé (en mémoire, ExecutionRecord, K8s Job ou PR agent ouverte).
    pub async fn find_repo_lock(
        &self,
        repo: &str,
        metrics: &MetricsStore,
        k8s_client: Option<&kube::Client>,
        namespace: &str,
        check_github_prs: bool,
    ) -> Option<RepoLockInfo> {
        let target_norm = normalize_repo_name(repo);
        if target_norm.is_empty() {
            return None;
        }

        for exec in metrics.get_running_executions().await {
            if exec.status == ExecutionStatus::Running {
                if let Some(ref issue) = exec.issue {
                    if let Some(ref r) = issue.repo {
                        if normalize_repo_name(r) == target_norm {
                            return Some(RepoLockInfo {
                                repo: display_repo_name(r),
                                source: "execution_record".to_string(),
                                job_id: Some(exec.id),
                                agent_name: Some(exec.agent_name),
                                issue_number: issue.number,
                                pr_number: None,
                                pr_url: None,
                                started_at: Some(exec.started_at),
                            });
                        }
                    }
                }
            }
        }

        if let Some(client) = k8s_client {
            if let Ok(jobs) = k8s::list_active_amaraki_jobs(client, namespace).await {
                for job in jobs {
                    if let Some(ref issue) = job.issue {
                        if let Some(ref r) = issue.repo {
                            if normalize_repo_name(r) == target_norm {
                                return Some(RepoLockInfo {
                                    repo: display_repo_name(r),
                                    source: "k8s_job".to_string(),
                                    job_id: Some(job.job_id),
                                    agent_name: Some(job.agent_name),
                                    issue_number: issue.number,
                                    pr_number: None,
                                    pr_url: None,
                                    started_at: Some(job.started_at),
                                });
                            }
                        }
                    }
                }
            }
        }

        if check_github_prs {
            if let Some(pr_lock) = self.find_blocking_open_pr(repo).await {
                return Some(pr_lock);
            }
        }

        None
    }

    pub async fn find_blocking_open_pr(&self, repo: &str) -> Option<RepoLockInfo> {
        // Si on pointe sur github.com sans token et sans override, on tente quand même mais on ignore les erreurs réseau/rate-limit
        let full_repo = display_repo_name(repo);
        let url = format!(
            "{}/repos/{}/pulls?state=open&per_page=30",
            self.github_api_url, full_repo
        );

        let mut req = self
            .http
            .get(&url)
            .header("Accept", "application/vnd.github+json");
        if let Some(ref tok) = self.github_token {
            req = req.bearer_auth(tok);
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                debug!(
                    "[ORCHESTRATOR] Vérification PR GitHub ignorée ({}): {}",
                    full_repo, e
                );
                return None;
            }
        };

        if !resp.status().is_success() {
            debug!(
                "[ORCHESTRATOR] GitHub PR check HTTP {} pour {}",
                resp.status(),
                full_repo
            );
            return None;
        }

        let prs: Vec<GitHubPullRequest> = match resp.json().await {
            Ok(list) => list,
            Err(e) => {
                warn!(
                    "[ORCHESTRATOR] Erreur parsing PRs GitHub ({}): {}",
                    full_repo, e
                );
                return None;
            }
        };

        prs.into_iter()
            .find(is_agent_delivery_pr)
            .map(|pr| RepoLockInfo {
                repo: full_repo.clone(),
                source: "open_pr".to_string(),
                job_id: None,
                agent_name: None,
                issue_number: None,
                pr_number: Some(pr.number),
                pr_url: Some(pr.html_url),
                started_at: None,
            })
    }

    pub async fn fetch_issue_state_and_plan(
        &self,
        repo: &str,
        issue_number: u64,
    ) -> Result<GitHubIssueCheck, GitHubCheckError> {
        let full_repo = display_repo_name(repo);
        let issue_url = format!(
            "{}/repos/{}/issues/{}",
            self.github_api_url, full_repo, issue_number
        );

        let mut issue_req = self
            .http
            .get(&issue_url)
            .header("Accept", "application/vnd.github+json");
        if let Some(ref tok) = self.github_token {
            issue_req = issue_req.bearer_auth(tok);
        }

        let issue_resp = issue_req.send().await.map_err(|e| {
            GitHubCheckError::Upstream(format!("Erreur réseau GitHub issue: {}", e))
        })?;

        if issue_resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(GitHubCheckError::NotFound(format!(
                "Issue {}#{} introuvable",
                full_repo, issue_number
            )));
        }
        if !issue_resp.status().is_success() {
            return Err(GitHubCheckError::Upstream(format!(
                "GitHub API issue a retourné HTTP {}",
                issue_resp.status()
            )));
        }

        let issue_data: GitHubIssueResp = issue_resp.json().await.map_err(|e| {
            GitHubCheckError::Upstream(format!("Erreur parsing issue GitHub: {}", e))
        })?;

        let mut plan = issue_data.body.as_deref().and_then(parse_amaraki_plan);

        let comments_url = format!(
            "{}/repos/{}/issues/{}/comments?per_page=100",
            self.github_api_url, full_repo, issue_number
        );
        let mut comments_req = self
            .http
            .get(&comments_url)
            .header("Accept", "application/vnd.github+json");
        if let Some(ref tok) = self.github_token {
            comments_req = comments_req.bearer_auth(tok);
        }

        if let Ok(comments_resp) = comments_req.send().await {
            if comments_resp.status().is_success() {
                if let Ok(comments) = comments_resp.json::<Vec<GitHubCommentResp>>().await {
                    let bodies: Vec<String> = comments.into_iter().filter_map(|c| c.body).collect();
                    if let Some(comment_plan) = parse_amaraki_plan_from_comments(&bodies) {
                        plan = Some(comment_plan);
                    }
                }
            }
        }

        Ok(GitHubIssueCheck {
            state: issue_data.state,
            title: issue_data.title,
            plan,
        })
    }
}

pub fn build_repo_issue_context(
    repo: &str,
    issue_number: Option<u64>,
    title: Option<String>,
) -> IssueContext {
    let full_repo = display_repo_name(repo);
    let url = issue_number.map(|num| format!("https://github.com/{}/issues/{}", full_repo, num));
    IssueContext {
        repo: Some(full_repo),
        number: issue_number,
        url,
        title,
        source: Some("orchestrator".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::{AccountQuota, QuotaLimits, WindowUsage};

    fn sample_window(remaining: u64, quota: u64) -> WindowUsage {
        WindowUsage {
            input_tokens: quota.saturating_sub(remaining),
            output_tokens: 0,
            cache_read_tokens: 0,
            used_tokens: quota.saturating_sub(remaining),
            quota_tokens: quota,
            remaining_tokens: remaining,
            usage_percent: 0.0,
            calls: 1,
        }
    }

    fn sample_quota(
        global_status: &str,
        can_launch: bool,
        primary_remaining: u64,
        primary_429: u64,
        fallback_remaining: Option<u64>,
    ) -> AntigravityQuotaResponse {
        let mut accounts = vec![AccountQuota {
            email: "primary@example.com".to_string(),
            role: "primary".to_string(),
            status: if primary_429 > 0 { "SATURATED" } else { "OK" }.to_string(),
            usage_percent: 10.0,
            used_tokens_5h: 5_000_000 - primary_remaining,
            remaining_tokens_5h: primary_remaining,
            usage_percent_5h: 10.0,
            used_tokens_24h: 20_000_000 - primary_remaining,
            remaining_tokens_24h: primary_remaining
                .max(20_000_000 - (5_000_000 - primary_remaining)),
            usage_percent_24h: 10.0,
            window_5h: sample_window(primary_remaining, 5_000_000),
            window_24h: sample_window(20_000_000, 20_000_000),
            recent_429_errors: primary_429,
            google_quota: None,
            needs_reauth: false,
            reauth_reason: None,
            reauth_detected_at: None,
        }];

        let mut recommended = Some("primary@example.com".to_string());
        let mut recommended_role = Some("primary".to_string());

        if let Some(fb_rem) = fallback_remaining {
            accounts.push(AccountQuota {
                email: "fallback@example.com".to_string(),
                role: "fallback".to_string(),
                status: "OK".to_string(),
                usage_percent: 5.0,
                used_tokens_5h: 5_000_000 - fb_rem,
                remaining_tokens_5h: fb_rem,
                usage_percent_5h: 5.0,
                used_tokens_24h: 20_000_000 - fb_rem,
                remaining_tokens_24h: 20_000_000,
                usage_percent_24h: 5.0,
                window_5h: sample_window(fb_rem, 5_000_000),
                window_24h: sample_window(20_000_000, 20_000_000),
                recent_429_errors: 0,
                google_quota: None,
                needs_reauth: false,
                reauth_reason: None,
                reauth_detected_at: None,
            });
            if primary_429 > 0 {
                recommended = Some("fallback@example.com".to_string());
                recommended_role = Some("fallback".to_string());
            }
        }

        AntigravityQuotaResponse {
            telemetry_available: true,
            status: global_status.to_string(),
            can_launch,
            recommended_account: recommended,
            recommended_role,
            accounts,
            reauth_required_accounts: vec![],
            limits: QuotaLimits {
                quota_5h_tokens: 5_000_000,
                quota_24h_tokens: 20_000_000,
            },
            checked_at: "2026-12-05T09:00:00Z".to_string(),
            error: None,
        }
    }

    #[test]
    fn test_normalize_and_display_repo_name() {
        assert_eq!(normalize_repo_name("Amaraki"), "jzacharie/amaraki");
        assert_eq!(
            normalize_repo_name("JZacharie/Amaraki"),
            "jzacharie/amaraki"
        );
        assert_eq!(
            normalize_repo_name("https://github.com/JZacharie/Amaraki.git"),
            "jzacharie/amaraki"
        );
        assert_eq!(display_repo_name("Amaraki"), "JZacharie/Amaraki");
        assert_eq!(display_repo_name("JZacharie/jo3"), "JZacharie/jo3");
    }

    #[test]
    fn test_parse_token_count_variants() {
        assert_eq!(parse_token_count("~200k"), Some(200_000));
        assert_eq!(parse_token_count("~1.2M"), Some(1_200_000));
        assert_eq!(parse_token_count("500000"), Some(500_000));
        assert_eq!(parse_token_count("≈350K"), Some(350_000));
        assert_eq!(parse_token_count("1,250k"), Some(1_250_000));
        assert_eq!(parse_token_count("2.5m"), Some(2_500_000));
        assert_eq!(parse_token_count(""), None);
        assert_eq!(parse_token_count("invalid"), None);
    }

    #[test]
    fn test_parse_amaraki_plan_picks_latest_tag() {
        let comments = vec![
            "Analyse initiale\n<!-- AMARAKI_PLAN: time=~30m | tokens=~200k | available=4M | capacity=5M -->".to_string(),
            "Ré-estimation après revue\n<!-- AMARAKI_PLAN: time=~1h15m | tokens=~1.2M | available=3.2M | capacity=5M -->".to_string(),
        ];
        let plan = parse_amaraki_plan_from_comments(&comments).unwrap();
        assert_eq!(plan.time.as_deref(), Some("~1h15m"));
        assert_eq!(plan.estimated_tokens, Some(1_200_000));
        assert_eq!(plan.available_tokens, Some(3_200_000));
        assert_eq!(plan.capacity_tokens, Some(5_000_000));
    }

    #[test]
    fn test_evaluate_quota_gate_allows_when_margin_sufficient() {
        let quota = sample_quota("OK", true, 2_000_000, 0, None);
        // 1_000_000 * 1.25 = 1_250_000 <= 2_000_000
        let res = evaluate_quota_gate(&quota, Some(1_000_000), 1.25);
        assert!(res.allowed);
        assert_eq!(res.required_tokens, 1_250_000);
        assert_eq!(res.active_account.as_deref(), Some("primary@example.com"));
    }

    #[test]
    fn test_evaluate_quota_gate_blocks_when_safety_margin_exceeded() {
        let quota = sample_quota("LOW", true, 1_000_000, 0, None);
        // 900_000 * 1.25 = 1_125_000 > 1_000_000
        let res = evaluate_quota_gate(&quota, Some(900_000), 1.25);
        assert!(!res.allowed);
        assert_eq!(res.required_tokens, 1_125_000);
        assert!(res.reason.unwrap().contains("Quota insuffisant"));
    }

    #[test]
    fn test_evaluate_quota_gate_blocks_when_saturated() {
        let quota = sample_quota("SATURATED", false, 50_000, 3, None);
        let res = evaluate_quota_gate(&quota, Some(10_000), 1.25);
        assert!(!res.allowed);
        assert!(res.reason.unwrap().contains("saturé"));
    }

    #[test]
    fn test_evaluate_quota_gate_uses_fallback_when_primary_saturated() {
        let quota = sample_quota("LOW", true, 100_000, 2, Some(3_000_000));
        let res = evaluate_quota_gate(&quota, Some(1_000_000), 1.25);
        assert!(res.allowed);
        assert_eq!(res.active_account.as_deref(), Some("fallback@example.com"));
    }

    #[tokio::test]
    async fn test_repo_lock_manager_prevents_concurrent_toctou() {
        let mgr = RepoLockManager::new();
        let guard1 = mgr
            .try_acquire_in_flight("JZacharie/Amaraki", Some(35), Some("opencode-rust"))
            .await
            .expect("first lock should succeed");

        // Same repo (case-insensitive / short name) must fail
        let err = mgr
            .try_acquire_in_flight("amaraki", Some(36), Some("opencode-rust"))
            .await
            .err()
            .expect("concurrent lock on same repo must fail");
        assert_eq!(err.source, "in_flight");
        assert_eq!(err.issue_number, Some(35));

        // Different repo must succeed
        let guard2 = mgr
            .try_acquire_in_flight("JZacharie/jo3", Some(10), Some("opencode-k8s"))
            .await
            .expect("different repo should succeed");

        guard1.release().await;
        guard2.release().await;

        // After release, Amaraki can be acquired again
        let guard3 = mgr
            .try_acquire_in_flight("JZacharie/Amaraki", Some(37), None)
            .await
            .expect("lock after release should succeed");
        guard3.release().await;
    }
}
