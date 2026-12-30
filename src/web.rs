use crate::auth::{AuthConfig, LoginPayload, LoginResponse};
use crate::metrics::MetricsStore;
use crate::slack::SlackNotifier;
use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use std::sync::Arc;

const LOGO_PNG: &[u8] = include_bytes!("../assets/logo.png");

const AVATAR_AGENT_CODE_REVIEWER: &[u8] =
    include_bytes!("../assets/avatars/agent-code-reviewer.jpg");
const AVATAR_AGENT_DAILY_DIGEST: &[u8] = include_bytes!("../assets/avatars/agent-daily-digest.jpg");
const AVATAR_AGENT_DEV_BACKEND: &[u8] = include_bytes!("../assets/avatars/agent-dev-backend.jpg");
const AVATAR_AGENT_DEV_FRONTEND: &[u8] = include_bytes!("../assets/avatars/agent-dev-frontend.jpg");
const AVATAR_AGENT_ISHIKAWA: &[u8] = include_bytes!("../assets/avatars/agent-ishikawa.jpg");
const AVATAR_AGENT_K8S_DIAGNOSTICIAN: &[u8] =
    include_bytes!("../assets/avatars/agent-k8s-diagnostician.jpg");
const AVATAR_AGENT_KUSANAGI_TECH_SCOUT: &[u8] =
    include_bytes!("../assets/avatars/agent-kusanagi-tech-scout.jpg");
const AVATAR_AGENT_PRODUCT_OWNER: &[u8] =
    include_bytes!("../assets/avatars/agent-product-owner.jpg");
const AVATAR_ANTIGRAVITY_DEV: &[u8] = include_bytes!("../assets/avatars/antigravity-dev.jpg");
const AVATAR_ANTIGRAVITY_PR_UPDATER: &[u8] =
    include_bytes!("../assets/avatars/antigravity-pr-updater.jpg");
const AVATAR_OPENCODE_CLUSTER_REMEDIATOR: &[u8] =
    include_bytes!("../assets/avatars/opencode-cluster-remediator.jpg");
const AVATAR_OPENCODE_MNEMOSYNE: &[u8] = include_bytes!("../assets/avatars/opencode-mnemosyne.jpg");
const AVATAR_OPENCODE_OPENOBSERVE: &[u8] =
    include_bytes!("../assets/avatars/opencode-openobserve.jpg");

const AVATAR_AGENT_DELIVERY_ORCHESTRATOR: &[u8] =
    include_bytes!("../assets/avatars/agent-delivery-orchestrator.svg");
const AVATAR_AGENT_PROD_READINESS: &[u8] =
    include_bytes!("../assets/avatars/agent-prod-readiness.svg");
const AVATAR_AGENT_DAILY_REPORTER: &[u8] =
    include_bytes!("../assets/avatars/agent-daily-reporter.svg");
const AVATAR_ANTIGRAVITY_MAIL: &[u8] = include_bytes!("../assets/avatars/antigravity-mail.svg");
const AVATAR_OPENCODE_LECLERC: &[u8] = include_bytes!("../assets/avatars/opencode-leclerc.svg");
const AVATAR_OPENCODE_ALEXA: &[u8] = include_bytes!("../assets/avatars/opencode-alexa.svg");
const AVATAR_OPENCODE_DEEZER: &[u8] = include_bytes!("../assets/avatars/opencode-deezer.svg");
const AVATAR_ANTIGRAVITY_CLI: &[u8] = include_bytes!("../assets/avatars/antigravity-cli.svg");
const AVATAR_WORKER_GOOGLE: &[u8] = include_bytes!("../assets/avatars/worker-google.svg");
const AVATAR_AGENT_TEST_ANTIGRAVITY: &[u8] =
    include_bytes!("../assets/avatars/agent-test-antigravity.svg");

#[derive(Clone)]
pub struct WebState {
    pub metrics: Arc<MetricsStore>,
    pub auth: Arc<AuthConfig>,
    pub namespace: String,
    pub k8s_client: Option<kube::Client>,
    pub agent_runner_image: String,
    pub slack_notifier: Arc<SlackNotifier>,
    pub gradium_tts: Arc<crate::tts::GradiumTts>,
    pub quota_client: Arc<crate::quota::AntigravityQuotaClient>,
    pub memories_cache: Arc<crate::memories::MemoriesCache>,
}

#[derive(Deserialize)]
pub struct AgentCallbackPayload {
    pub job_id: String,
    pub success: bool,
    pub duration_secs: Option<f64>,
    pub tool_calls: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub struct TestTriggerPayload {
    pub agent_name: String,
    pub prompt: String,
    pub channel: Option<String>,
}

#[derive(Deserialize)]
pub struct SendSlackMessagePayload {
    pub channel: Option<String>,
    pub text: String,
}

// Handler for the logo PNG
pub async fn logo_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        LOGO_PNG,
    )
}

// Handler for per-agent Section 9 profile avatars
pub async fn agent_avatar_handler(Path(name): Path<String>) -> Response {
    let key = name
        .trim_end_matches(".png")
        .trim_end_matches(".jpg")
        .trim_end_matches(".jpeg")
        .trim_end_matches(".svg");

    let (content_type, bytes): (&'static str, &'static [u8]) = match key {
        "agent-code-reviewer" => ("image/jpeg", AVATAR_AGENT_CODE_REVIEWER),
        "agent-daily-digest" => ("image/jpeg", AVATAR_AGENT_DAILY_DIGEST),
        "agent-dev-backend" => ("image/jpeg", AVATAR_AGENT_DEV_BACKEND),
        "agent-dev-frontend" => ("image/jpeg", AVATAR_AGENT_DEV_FRONTEND),
        "agent-ishikawa" | "agent-issue-delivery" => ("image/jpeg", AVATAR_AGENT_ISHIKAWA),
        "agent-k8s-diagnostician" => ("image/jpeg", AVATAR_AGENT_K8S_DIAGNOSTICIAN),
        "agent-kusanagi-tech-scout" => ("image/jpeg", AVATAR_AGENT_KUSANAGI_TECH_SCOUT),
        "agent-product-owner" => ("image/jpeg", AVATAR_AGENT_PRODUCT_OWNER),
        "antigravity-dev" => ("image/jpeg", AVATAR_ANTIGRAVITY_DEV),
        "antigravity-pr-updater" => ("image/jpeg", AVATAR_ANTIGRAVITY_PR_UPDATER),
        "opencode-cluster-remediator" => ("image/jpeg", AVATAR_OPENCODE_CLUSTER_REMEDIATOR),
        "opencode-mnemosyne" => ("image/jpeg", AVATAR_OPENCODE_MNEMOSYNE),
        "opencode-openobserve" => ("image/jpeg", AVATAR_OPENCODE_OPENOBSERVE),
        "agent-delivery-orchestrator" => ("image/svg+xml", AVATAR_AGENT_DELIVERY_ORCHESTRATOR),
        "agent-prod-readiness" => ("image/svg+xml", AVATAR_AGENT_PROD_READINESS),
        "agent-daily-reporter" => ("image/svg+xml", AVATAR_AGENT_DAILY_REPORTER),
        "antigravity-mail" => ("image/svg+xml", AVATAR_ANTIGRAVITY_MAIL),
        "opencode-leclerc" => ("image/svg+xml", AVATAR_OPENCODE_LECLERC),
        "opencode-alexa" => ("image/svg+xml", AVATAR_OPENCODE_ALEXA),
        "opencode-deezer" => ("image/svg+xml", AVATAR_OPENCODE_DEEZER),
        "antigravity-cli" => ("image/svg+xml", AVATAR_ANTIGRAVITY_CLI),
        "worker-google" => ("image/svg+xml", AVATAR_WORKER_GOOGLE),
        "agent-test-antigravity" => ("image/svg+xml", AVATAR_AGENT_TEST_ANTIGRAVITY),
        _ => ("image/png", LOGO_PNG),
    };

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        bytes,
    )
        .into_response()
}

// Handler for the main Dashboard HTML page
pub async fn dashboard_html_handler() -> Html<&'static str> {
    Html(DASHBOARD_HTML)
}

// Handler for the Login HTML page
pub async fn login_html_handler() -> Html<&'static str> {
    Html(LOGIN_HTML)
}

// Dashboard statistics API
pub async fn dashboard_stats_handler(State(state): State<Arc<WebState>>) -> impl IntoResponse {
    let mut summary = state.metrics.get_dashboard_summary(&state.namespace).await;

    let running_indices: Vec<(usize, String, Option<String>, chrono::DateTime<chrono::Utc>)> =
        summary
            .recent_executions
            .iter()
            .enumerate()
            .filter(|(_, exec)| exec.status == crate::metrics::ExecutionStatus::Running)
            .map(|(idx, exec)| (idx, exec.id.clone(), exec.pod_name.clone(), exec.started_at))
            .collect();

    if !running_indices.is_empty() {
        let mut join_set = tokio::task::JoinSet::new();
        for (idx, job_id, pod_name, started_at) in running_indices {
            join_set.spawn(async move {
                let usage = tokio::time::timeout(
                    std::time::Duration::from_millis(800),
                    crate::openobserve::fetch_job_token_usage(
                        None,
                        None,
                        &job_id,
                        pod_name.as_deref(),
                        started_at,
                    ),
                )
                .await
                .unwrap_or_else(|_| crate::openobserve::TokenUsageSummary::unavailable());
                (idx, usage)
            });
        }
        while let Some(res) = join_set.join_next().await {
            if let Ok((idx, usage)) = res {
                if usage.available {
                    if let Some(exec) = summary.recent_executions.get_mut(idx) {
                        exec.token_usage = Some(usage);
                    }
                }
            }
        }
    }

    Json(summary)
}

async fn is_reports_authorized(auth: &AuthConfig, headers: &HeaderMap) -> bool {
    let client_ip = crate::auth::extract_client_ip(headers);
    if client_ip == "cluster-local" {
        return true;
    }

    if let Some(token) = crate::auth::extract_session_cookie(headers) {
        auth.validate_token(&token).await.is_some()
    } else if let Some(token) = crate::auth::extract_bearer_token(headers) {
        auth.validate_api_key(&token) || auth.validate_token(&token).await.is_some()
    } else if let Some((user, pass)) = crate::auth::extract_basic_auth(headers) {
        auth.validate_credentials(&user, &pass)
    } else {
        false
    }
}

fn unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({ "error": "Authentification requise" })),
    )
        .into_response()
}

// Agent mission & upgrade reports API (public for cluster-local Iris, auth required externally)
pub async fn agent_reports_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Response {
    if !crate::auth::is_cluster_local_or_authed(&state.auth, &headers).await {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Authentification requise" })),
        )
            .into_response();
    }

    let reports = state.metrics.get_recent_executions().await;
    Json(serde_json::json!({
        "status": "ok",
        "reports": reports
    }))
    .into_response()
}

#[derive(serde::Serialize)]
pub struct RunningJobView {
    pub job_id: String,
    pub pod_name: Option<String>,
    pub agent_name: String,
    pub model: String,
    pub channel: String,
    pub started_at: chrono::DateTime<chrono::Utc>,
    pub elapsed_secs: u64,
    pub issue: Option<crate::metrics::IssueContext>,
    pub pod_metrics: Option<crate::k8s::PodMemoryMetrics>,
    pub token_usage: crate::openobserve::TokenUsageSummary,
}

#[derive(Deserialize)]
pub struct JobLogsQuery {
    pub tail: Option<i64>,
}

fn is_valid_job_id(job_id: &str) -> bool {
    !job_id.is_empty()
        && job_id.len() <= 128
        && job_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// Retourne la liste des jobs agents actuellement en cours d'exécution, enrichie avec
/// l'issue liée, la durée écoulée, la mémoire du pod K8s et les tokens OpenObserve.
pub async fn running_jobs_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Response {
    if !is_reports_authorized(&state.auth, &headers).await {
        return unauthorized_response();
    }

    let now = chrono::Utc::now();
    let store_running = state.metrics.get_running_executions().await;

    struct PendingJob {
        job_id: String,
        pod_name: Option<String>,
        agent_name: String,
        model: String,
        channel: String,
        started_at: chrono::DateTime<chrono::Utc>,
        issue: Option<crate::metrics::IssueContext>,
        memory_limit_bytes: Option<u64>,
    }

    let mut by_id: std::collections::BTreeMap<String, PendingJob> =
        std::collections::BTreeMap::new();

    for exec in store_running {
        by_id.insert(
            exec.id.clone(),
            PendingJob {
                job_id: exec.id,
                pod_name: exec.pod_name,
                agent_name: exec.agent_name,
                model: exec.model,
                channel: exec.channel,
                started_at: exec.started_at,
                issue: exec.issue,
                memory_limit_bytes: None,
            },
        );
    }

    let mut pod_usage_map = std::collections::HashMap::new();
    if let Some(ref client) = state.k8s_client {
        if let Ok(k8s_jobs) = crate::k8s::list_active_amaraki_jobs(client, &state.namespace).await {
            for kj in k8s_jobs {
                by_id
                    .entry(kj.job_id.clone())
                    .and_modify(|existing| {
                        if existing.pod_name.is_none() {
                            existing.pod_name = kj.pod_name.clone();
                        }
                        if existing.issue.is_none() {
                            existing.issue = kj.issue.clone();
                        }
                        if existing.memory_limit_bytes.is_none() {
                            existing.memory_limit_bytes = kj.memory_limit_bytes;
                        }
                    })
                    .or_insert_with(|| PendingJob {
                        job_id: kj.job_id,
                        pod_name: kj.pod_name,
                        agent_name: kj.agent_name,
                        model: kj.model,
                        channel: kj.channel,
                        started_at: kj.started_at,
                        issue: kj.issue,
                        memory_limit_bytes: kj.memory_limit_bytes,
                    });
            }
        }
        if !by_id.is_empty() {
            pod_usage_map = crate::k8s::fetch_pod_memory_metrics(client, &state.namespace).await;
        }
    }

    let mut join_set = tokio::task::JoinSet::new();
    for (_, pj) in by_id {
        let elapsed_secs = now
            .signed_duration_since(pj.started_at)
            .num_seconds()
            .max(0) as u64;
        let usage_bytes = pj
            .pod_name
            .as_ref()
            .and_then(|pn| pod_usage_map.get(pn).copied());
        let pod_metrics = crate::k8s::build_pod_memory_metrics(usage_bytes, pj.memory_limit_bytes);

        join_set.spawn(async move {
            let token_usage = crate::openobserve::fetch_job_token_usage(
                None,
                None,
                &pj.job_id,
                pj.pod_name.as_deref(),
                pj.started_at,
            )
            .await;

            RunningJobView {
                job_id: pj.job_id,
                pod_name: pj.pod_name,
                agent_name: pj.agent_name,
                model: pj.model,
                channel: pj.channel,
                started_at: pj.started_at,
                elapsed_secs,
                issue: pj.issue,
                pod_metrics,
                token_usage,
            }
        });
    }

    let mut jobs = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(job_view) = res {
            jobs.push(job_view);
        }
    }

    jobs.sort_by_key(|j| std::cmp::Reverse(j.started_at));

    Json(serde_json::json!({
        "status": "ok",
        "count": jobs.len(),
        "jobs": jobs
    }))
    .into_response()
}

#[derive(Deserialize)]
pub struct RecentJobsQuery {
    pub limit: Option<usize>,
}

/// Retourne l'historique récent des exécutions d'agents (en cours, terminés, échoués)
/// pour permettre le suivi d'état et la lecture de logs depuis Togusa.
pub async fn recent_jobs_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    Query(query): Query<RecentJobsQuery>,
) -> Response {
    if !is_reports_authorized(&state.auth, &headers).await {
        return unauthorized_response();
    }

    let limit = query.limit.unwrap_or(20).clamp(1, 50);
    let now = chrono::Utc::now();
    let recents = state.metrics.get_recent_executions().await;

    let jobs: Vec<serde_json::Value> = recents
        .into_iter()
        .take(limit)
        .map(|exec| {
            let status_str = match exec.status {
                crate::metrics::ExecutionStatus::Running => "running",
                crate::metrics::ExecutionStatus::Succeeded => "completed",
                crate::metrics::ExecutionStatus::Failed => "failed",
            };
            let elapsed_secs = exec
                .duration_secs
                .map(|d| d.max(0.0).round() as u64)
                .unwrap_or_else(|| {
                    now.signed_duration_since(exec.started_at)
                        .num_seconds()
                        .max(0) as u64
                });
            serde_json::json!({
                "job_id": exec.id,
                "pod_name": exec.pod_name,
                "agent_name": exec.agent_name,
                "model": exec.model,
                "channel": exec.channel,
                "status": status_str,
                "started_at": exec.started_at,
                "completed_at": exec.completed_at,
                "elapsed_secs": elapsed_secs,
                "duration_secs": exec.duration_secs,
                "is_real_success": exec.is_real_success,
                "summary_note": exec.summary_note,
                "issue": exec.issue,
            })
        })
        .collect();

    Json(serde_json::json!({
        "status": "ok",
        "count": jobs.len(),
        "jobs": jobs
    }))
    .into_response()
}

/// Retourne une carte synthétique live de l'activité des agents inspirée de Patchbay :
/// nœuds par agent (`active`/`idle`/`degraded`), arêtes (`channel -> agent -> issue`),
/// et synthèse tokens / ratio cache pour le suivi d'efficacité.
pub async fn agents_live_map_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Response {
    if !is_reports_authorized(&state.auth, &headers).await {
        return unauthorized_response();
    }

    let now = chrono::Utc::now();
    let recents = state.metrics.get_recent_executions().await;

    struct AgentAgg {
        status: &'static str,
        active_job_id: Option<String>,
        model: String,
        channel: String,
        elapsed_secs: u64,
        last_seen: chrono::DateTime<chrono::Utc>,
        runs_count: u64,
        failed_count: u64,
        total_tokens: u64,
        cache_read_tokens: u64,
        issue: Option<crate::metrics::IssueContext>,
        has_running: bool,
        latest_failed: bool,
    }

    let mut agents: std::collections::BTreeMap<String, AgentAgg> =
        std::collections::BTreeMap::new();
    let mut edge_counts: std::collections::BTreeMap<(String, String, &'static str), u64> =
        std::collections::BTreeMap::new();

    let mut active_jobs: u64 = 0;
    let mut recent_completed: u64 = 0;
    let mut recent_failed: u64 = 0;
    let mut total_tokens_observed: u64 = 0;
    let mut total_cache_read_tokens: u64 = 0;
    let mut duration_sum: f64 = 0.0;
    let mut duration_count: u64 = 0;

    for exec in recents {
        let is_running = matches!(exec.status, crate::metrics::ExecutionStatus::Running);
        let is_failed = matches!(exec.status, crate::metrics::ExecutionStatus::Failed);
        match exec.status {
            crate::metrics::ExecutionStatus::Running => active_jobs += 1,
            crate::metrics::ExecutionStatus::Succeeded => recent_completed += 1,
            crate::metrics::ExecutionStatus::Failed => recent_failed += 1,
        }

        if let Some(d) = exec.duration_secs {
            if d >= 0.0 {
                duration_sum += d;
                duration_count += 1;
            }
        }

        let (tok_total, tok_cache) = exec
            .token_usage
            .as_ref()
            .filter(|t| t.available)
            .map(|t| (t.total_tokens, t.cache_read_tokens))
            .unwrap_or((0, 0));
        total_tokens_observed = total_tokens_observed.saturating_add(tok_total);
        total_cache_read_tokens = total_cache_read_tokens.saturating_add(tok_cache);

        let elapsed = exec
            .duration_secs
            .map(|d| d.max(0.0).round() as u64)
            .unwrap_or_else(|| {
                now.signed_duration_since(exec.started_at)
                    .num_seconds()
                    .max(0) as u64
            });

        let chan_label = if exec.channel.trim().is_empty() {
            "unknown".to_string()
        } else {
            exec.channel.clone()
        };
        *edge_counts
            .entry((chan_label.clone(), exec.agent_name.clone(), "dispatch"))
            .or_insert(0) += 1;

        if let Some(ref issue) = exec.issue {
            if let (Some(ref repo), Some(num)) = (&issue.repo, issue.number) {
                let target = format!("{}#{}", repo, num);
                *edge_counts
                    .entry((exec.agent_name.clone(), target, "works_on"))
                    .or_insert(0) += 1;
            }
        }

        let last_seen = exec.completed_at.unwrap_or(exec.started_at);
        let entry = agents
            .entry(exec.agent_name.clone())
            .or_insert_with(|| AgentAgg {
                status: "idle",
                active_job_id: None,
                model: exec.model.clone(),
                channel: chan_label.clone(),
                elapsed_secs: elapsed,
                last_seen,
                runs_count: 0,
                failed_count: 0,
                total_tokens: 0,
                cache_read_tokens: 0,
                issue: exec.issue.clone(),
                has_running: false,
                latest_failed: is_failed,
            });

        entry.runs_count += 1;
        if is_failed {
            entry.failed_count += 1;
        }
        entry.total_tokens = entry.total_tokens.saturating_add(tok_total);
        entry.cache_read_tokens = entry.cache_read_tokens.saturating_add(tok_cache);

        if is_running && !entry.has_running {
            entry.has_running = true;
            entry.active_job_id = Some(exec.id.clone());
            entry.elapsed_secs = elapsed;
            entry.model = exec.model.clone();
            entry.channel = chan_label.clone();
            if exec.issue.is_some() {
                entry.issue = exec.issue.clone();
            }
        }
        if last_seen > entry.last_seen {
            entry.last_seen = last_seen;
            entry.latest_failed = is_failed;
        }
        entry.status = if entry.has_running {
            "active"
        } else if entry.latest_failed {
            "degraded"
        } else {
            "idle"
        };
    }

    let nodes: Vec<serde_json::Value> = agents
        .into_iter()
        .map(|(name, agg)| {
            serde_json::json!({
                "agent_name": name,
                "status": agg.status,
                "active_job_id": agg.active_job_id,
                "model": agg.model,
                "channel": agg.channel,
                "elapsed_secs": agg.elapsed_secs,
                "last_seen": agg.last_seen,
                "runs_count": agg.runs_count,
                "failed_count": agg.failed_count,
                "total_tokens": agg.total_tokens,
                "cache_read_tokens": agg.cache_read_tokens,
                "issue": agg.issue,
            })
        })
        .collect();

    let edges: Vec<serde_json::Value> = edge_counts
        .into_iter()
        .map(|((from, to, kind), count)| {
            serde_json::json!({
                "from": from,
                "to": to,
                "kind": kind,
                "count": count,
            })
        })
        .collect();

    let cache_hit_ratio = if total_tokens_observed > 0 {
        ((total_cache_read_tokens as f64 / total_tokens_observed as f64) * 1000.0).round() / 1000.0
    } else {
        0.0
    };
    let avg_duration_secs = if duration_count > 0 {
        ((duration_sum / duration_count as f64) * 100.0).round() / 100.0
    } else {
        0.0
    };

    Json(serde_json::json!({
        "status": "ok",
        "generated_at": now,
        "summary": {
            "total_agents": nodes.len(),
            "active_jobs": active_jobs,
            "recent_completed": recent_completed,
            "recent_failed": recent_failed,
            "total_tokens_observed": total_tokens_observed,
            "total_cache_read_tokens": total_cache_read_tokens,
            "cache_hit_ratio": cache_hit_ratio,
            "avg_duration_secs": avg_duration_secs,
        },
        "nodes": nodes,
        "edges": edges,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub struct CodeGraphQuery {
    pub max_chars: Option<usize>,
}

/// Construit et retourne un résumé compact de graphe de code pour `CODE_GRAPH_ROOT`
/// (par défaut `.`), prêt à être injecté dans le contexte d'un agent de code.
pub async fn code_graph_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    Query(query): Query<CodeGraphQuery>,
) -> Response {
    if !is_reports_authorized(&state.auth, &headers).await {
        return unauthorized_response();
    }

    let max_chars = query.max_chars.unwrap_or(4_000).clamp(500, 16_000);
    let root = std::env::var("CODE_GRAPH_ROOT")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ".".to_string());
    let root_path = std::path::PathBuf::from(&root);
    let options = crate::code_graph::CodeGraphOptions {
        context_char_budget: max_chars,
        ..Default::default()
    };

    let build_res = tokio::task::spawn_blocking(move || {
        crate::code_graph::build_code_graph(&root_path, &options)
    })
    .await;

    match build_res {
        Ok(Ok(summary)) => {
            let rendered_context = summary.render_context(max_chars);
            Json(serde_json::json!({
                "status": "ok",
                "source": summary.source,
                "files_scanned": summary.files_scanned,
                "edges_count": summary.edges_count,
                "languages": summary.languages,
                "hot_files": summary.hot_files,
                "edges": summary.edges,
                "external_report_path": summary.external_report_path,
                "savings": summary.savings,
                "rendered_context": rendered_context,
            }))
            .into_response()
        }
        Ok(Err(err)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": "Impossible de construire le graphe de code",
                "detail": err.to_string(),
            })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": "Erreur interne de construction du graphe de code",
                "detail": err.to_string(),
            })),
        )
            .into_response(),
    }
}

/// Retourne les dernières lignes de logs du pod associé à un Job Amaraki,
/// avec détection automatique du conteneur actif et masquage des secrets.
pub async fn job_logs_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    Path(job_id): Path<String>,
    Query(query): Query<JobLogsQuery>,
) -> Response {
    if !is_reports_authorized(&state.auth, &headers).await {
        return unauthorized_response();
    }

    if !is_valid_job_id(&job_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "Identifiant de job invalide",
                "job_id": job_id
            })),
        )
            .into_response();
    }
    let tail = query.tail.unwrap_or(250).clamp(1, 5000);

    if let Some(ref client) = state.k8s_client {
        match crate::k8s::get_job_pod_logs_with_options(client, &state.namespace, &job_id, tail)
            .await
        {
            Ok(pod_logs) => {
                let exec = state.metrics.get_execution(&job_id).await;
                if pod_logs.pod_name.is_none() && exec.is_none() {
                    return (
                        StatusCode::NOT_FOUND,
                        Json(serde_json::json!({
                            "error": "Job introuvable",
                            "job_id": job_id
                        })),
                    )
                        .into_response();
                }
                if let Some(ref reason) = pod_logs.waiting_reason {
                    let waiting_text = crate::k8s::format_waiting_logs_message(
                        pod_logs.pod_name.as_deref(),
                        pod_logs.container.as_deref(),
                        reason,
                        pod_logs.waiting_message.as_deref(),
                    );
                    let redacted = crate::k8s::redact_secrets(&waiting_text);
                    let lines: Vec<&str> = redacted.lines().collect();
                    return Json(serde_json::json!({
                        "status": "ok",
                        "pod_status": "waiting",
                        "waiting_reason": reason,
                        "job_id": job_id,
                        "pod_name": pod_logs.pod_name,
                        "container": pod_logs.container,
                        "tail": tail,
                        "logs": redacted,
                        "lines": lines
                    }))
                    .into_response();
                }
                let effective_logs = if pod_logs.logs.is_empty() {
                    exec.and_then(|e| e.report_output).unwrap_or_default()
                } else {
                    pod_logs.logs
                };
                let redacted = crate::k8s::redact_secrets(&effective_logs);
                let lines: Vec<&str> = redacted.lines().collect();
                return Json(serde_json::json!({
                    "status": "ok",
                    "job_id": job_id,
                    "pod_name": pod_logs.pod_name,
                    "container": pod_logs.container,
                    "tail": tail,
                    "logs": redacted,
                    "lines": lines
                }))
                .into_response();
            }
            Err(e) => {
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(serde_json::json!({
                        "error": format!("Impossible de récupérer les logs Kubernetes: {}", e),
                        "job_id": job_id
                    })),
                )
                    .into_response();
            }
        }
    }

    if let Some(exec) = state.metrics.get_execution(&job_id).await {
        let raw_logs = exec.report_output.unwrap_or_default();
        let redacted = crate::k8s::redact_secrets(&raw_logs);
        let all_lines: Vec<&str> = redacted.lines().collect();
        let skip = all_lines.len().saturating_sub(tail as usize);
        let tailed_lines = all_lines[skip..].to_vec();
        let tailed_logs = tailed_lines.join("\n");
        return Json(serde_json::json!({
            "status": "ok",
            "job_id": job_id,
            "pod_name": exec.pod_name,
            "container": serde_json::Value::Null,
            "tail": tail,
            "logs": tailed_logs,
            "lines": tailed_lines
        }))
        .into_response();
    }

    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({
            "error": "Job introuvable",
            "job_id": job_id
        })),
    )
        .into_response()
}

#[derive(Deserialize, Default)]
pub struct StopJobPayload {
    pub reason: Option<String>,
}

/// Arrête manuellement un Job Amaraki en cours (ex: surconsommation de tokens ou agent bloqué).
pub async fn stop_job_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    Path(job_id): Path<String>,
    payload: Option<Json<StopJobPayload>>,
) -> Response {
    if !is_reports_authorized(&state.auth, &headers).await {
        return unauthorized_response();
    }

    if !is_valid_job_id(&job_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "Identifiant de job invalide",
                "job_id": job_id
            })),
        )
            .into_response();
    }

    let reason = payload
        .and_then(|Json(p)| p.reason)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            "Arrêt manuel demandé : consommation excessive ou agent bloqué".to_string()
        });

    let exec = state.metrics.get_execution(&job_id).await;

    if let Some(ref client) = state.k8s_client {
        match crate::k8s::stop_agent_job(client, &state.namespace, &job_id).await {
            Ok(deleted) => {
                state
                    .metrics
                    .record_agent_completion(&job_id, false, None)
                    .await;
                if let Some(ref ex) = exec {
                    if !ex.channel.is_empty() {
                        let msg = format!(
                            "🛑 *Agent arrêté manuellement* (`{}` / `{}`) : {}",
                            ex.agent_name, job_id, reason
                        );
                        state
                            .slack_notifier
                            .post_message(&ex.channel, &msg, None)
                            .await;
                    }
                }
                if !deleted && exec.is_none() {
                    return (
                        StatusCode::NOT_FOUND,
                        Json(serde_json::json!({
                            "error": "Job introuvable ou déjà terminé",
                            "job_id": job_id
                        })),
                    )
                        .into_response();
                }
                Json(serde_json::json!({
                    "status": "stopped",
                    "job_id": job_id,
                    "deleted": deleted,
                    "reason": reason
                }))
                .into_response()
            }
            Err(err) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "error": err,
                    "job_id": job_id
                })),
            )
                .into_response(),
        }
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({
                "error": "Client Kubernetes indisponible",
                "job_id": job_id
            })),
        )
            .into_response()
    }
}

// Antigravity accounts quota & token usage API (cluster-local or authenticated externally)
pub async fn antigravity_quota_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Response {
    if !crate::auth::is_cluster_local_or_authed(&state.auth, &headers).await {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Authentification requise" })),
        )
            .into_response();
    }

    let quota = state.quota_client.fetch_quota().await;
    (StatusCode::OK, Json(quota)).into_response()
}

#[derive(Deserialize)]
pub struct SkillsCatalogQuery {
    pub source: Option<String>,
    pub q: Option<String>,
    pub source_url: Option<String>,
}

#[derive(Deserialize)]
pub struct UpdateCapabilitiesPayload {
    pub skills: Option<Vec<String>>,
    pub git_repos: Option<Vec<crate::k8s::AgentGitRepo>>,
    pub commit_message: Option<String>,
}

// Agent configuration JSON export API (enriched with capabilities, skills, gitRepos & memory)
pub async fn agent_config_handler(
    State(state): State<Arc<WebState>>,
    Path(agent_name): Path<String>,
) -> impl IntoResponse {
    if let Some(agent) = state.metrics.get_agent(&agent_name).await {
        let cap_view = crate::capabilities::build_agent_capabilities_view(&agent, None).await;
        let known_repos = crate::capabilities::known_git_repos();
        let config = serde_json::json!({
            "name": cap_view.name,
            "description": cap_view.description,
            "engine": cap_view.engine,
            "model": cap_view.model,
            "thinking": cap_view.thinking,
            "system_prompt": cap_view.system_prompt,
            "mcp_servers": cap_view.mcp_servers,
            "max_iterations": cap_view.max_iterations,
            "active_deadline_seconds": cap_view.active_deadline_seconds,
            "service_account": cap_view.service_account,
            "env": cap_view.env,
            "tools_exposed": cap_view.tools_exposed,
            "skills": cap_view.skills,
            "raw_skills": cap_view.raw_skills,
            "git_repos": cap_view.git_repos,
            "memory": cap_view.memory,
            "known_git_repos": known_repos,
            "stats": cap_view.stats
        });
        (StatusCode::OK, Json(config)).into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "Agent non trouvé",
                "agent": agent_name
            })),
        )
            .into_response()
    }
}

// List all discovered agents with their full capabilities inventory
pub async fn agents_capabilities_handler(State(state): State<Arc<WebState>>) -> impl IntoResponse {
    let summary = state.metrics.get_dashboard_summary(&state.namespace).await;
    let (mnemosyne_url, mnemosyne_reachable, actors) =
        crate::capabilities::fetch_mnemosyne_actors(None).await;
    let views: Vec<crate::capabilities::AgentCapabilitiesView> = summary
        .agents
        .iter()
        .map(|agent| {
            crate::capabilities::build_agent_capabilities_view_with_actors(
                agent,
                &mnemosyne_url,
                mnemosyne_reachable,
                &actors,
            )
        })
        .collect();
    Json(serde_json::json!({
        "status": "ok",
        "count": views.len(),
        "agents": views,
        "known_git_repos": crate::capabilities::known_git_repos()
    }))
}

// Search configurable Skills knowledge base (Skills Builder, GitHub, NPM, Builtin)
pub async fn skills_catalog_handler(Query(params): Query<SkillsCatalogQuery>) -> impl IntoResponse {
    let source = params.source.unwrap_or_else(|| "all".to_string());
    let query = params.q.unwrap_or_default();
    let res = crate::capabilities::fetch_skills_catalog(
        &source,
        &query,
        params.source_url.as_deref(),
        None,
        None,
    )
    .await;
    Json(res)
}

fn is_valid_agent_name(name: &str) -> bool {
    crate::memories::is_valid_agent_name(name)
}

#[derive(Deserialize)]
pub struct MemoriesQuery {
    pub refresh: Option<bool>,
}

// List all Section 9 agents with Wiki (amaraki-agent-memory) & Mnemosyne memory summaries
pub async fn agents_memories_handler(
    State(state): State<Arc<WebState>>,
    Query(params): Query<MemoriesQuery>,
) -> impl IntoResponse {
    let summary = state.metrics.get_dashboard_summary(&state.namespace).await;
    let known_agents: Vec<String> = summary.agents.into_iter().map(|a| a.name).collect();
    let cfg = crate::memories::MemoriesSourceConfig::from_env();
    let res = crate::memories::list_agents_memories(
        &known_agents,
        &state.memories_cache,
        &cfg,
        params.refresh.unwrap_or(false),
    )
    .await;
    Json(res)
}

// Detailed Wiki + Mnemosyne + optimization diagnostic for a single agent
pub async fn agent_memory_detail_handler(
    State(state): State<Arc<WebState>>,
    Path(agent_name): Path<String>,
    Query(params): Query<MemoriesQuery>,
) -> Response {
    if !is_valid_agent_name(&agent_name) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Nom d'agent invalide" })),
        )
            .into_response();
    }
    let cfg = crate::memories::MemoriesSourceConfig::from_env();
    match crate::memories::get_agent_memory_detail(
        &agent_name,
        &state.memories_cache,
        &cfg,
        params.refresh.unwrap_or(false),
    )
    .await
    {
        Ok(detail) => (StatusCode::OK, Json(detail)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

// Preview GitOps diff on JZacharie/jo3 (values/ai/amaraki/values.yaml)
pub async fn preview_agent_capabilities_handler(
    Path(agent_name): Path<String>,
    Json(payload): Json<UpdateCapabilitiesPayload>,
) -> Response {
    if !is_valid_agent_name(&agent_name) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Nom d'agent invalide" })),
        )
            .into_response();
    }
    match crate::capabilities::preview_gitops_diff(
        &agent_name,
        payload.skills.as_deref(),
        payload.git_repos.as_deref(),
        None,
    )
    .await
    {
        Ok(preview) => (StatusCode::OK, Json(preview)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

// Create GitOps PR on JZacharie/jo3 (values/ai/amaraki/values.yaml)
pub async fn create_agent_capabilities_pr_handler(
    Path(agent_name): Path<String>,
    Json(payload): Json<UpdateCapabilitiesPayload>,
) -> Response {
    if !is_valid_agent_name(&agent_name) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Nom d'agent invalide" })),
        )
            .into_response();
    }
    match crate::capabilities::create_gitops_pr(
        &agent_name,
        payload.skills.as_deref(),
        payload.git_repos.as_deref(),
        payload.commit_message.as_deref(),
        None,
        None,
    )
    .await
    {
        Ok(result) => (StatusCode::OK, Json(result)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

// Prometheus metrics endpoint
pub async fn prometheus_metrics_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Response {
    // If anonymous scraping is disallowed, enforce auth
    if !state.auth.allow_anonymous_metrics {
        let is_authed = if let Some(token) = crate::auth::extract_session_cookie(&headers) {
            state.auth.validate_token(&token).await.is_some()
        } else if let Some(token) = crate::auth::extract_bearer_token(&headers) {
            state.auth.validate_api_key(&token) || state.auth.validate_token(&token).await.is_some()
        } else if let Some((user, pass)) = crate::auth::extract_basic_auth(&headers) {
            state.auth.validate_credentials(&user, &pass)
        } else {
            false
        };

        if !is_authed {
            let mut resp = (
                StatusCode::UNAUTHORIZED,
                "Authentification requise pour le scraping des métriques Prometheus\n",
            )
                .into_response();
            resp.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                header::HeaderValue::from_static("Basic realm=\"Amaraki Metrics\""),
            );
            return resp;
        }
    }

    let text = state.metrics.to_prometheus_text(&state.namespace).await;
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        text,
    )
        .into_response()
}

// OpenTelemetry JSON metrics endpoint
pub async fn opentelemetry_metrics_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Response {
    if !state.auth.allow_anonymous_metrics {
        let is_authed = if let Some(token) = crate::auth::extract_session_cookie(&headers) {
            state.auth.validate_token(&token).await.is_some()
        } else if let Some(token) = crate::auth::extract_bearer_token(&headers) {
            state.auth.validate_api_key(&token) || state.auth.validate_token(&token).await.is_some()
        } else if let Some((user, pass)) = crate::auth::extract_basic_auth(&headers) {
            state.auth.validate_credentials(&user, &pass)
        } else {
            false
        };

        if !is_authed {
            return (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({ "error": "Authentification requise" })),
            )
                .into_response();
        }
    }

    let otel_json = state.metrics.to_opentelemetry_json(&state.namespace).await;
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        Json(otel_json),
    )
        .into_response()
}

// Auth Login handler
pub async fn login_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    Json(payload): Json<LoginPayload>,
) -> impl IntoResponse {
    let client_ip = crate::auth::extract_client_ip(&headers);
    if state
        .auth
        .validate_credentials(&payload.username, &payload.password)
    {
        tracing::info!(
            "[AUTH] ✅ Connexion réussie pour l'utilisateur '{}' | ip: {}",
            payload.username,
            client_ip
        );
        let session_token = state.auth.create_session(&payload.username).await;
        let cookie_val = format!(
            "amaraki_session={}; HttpOnly; SameSite=Lax; Path=/; Max-Age=86400",
            session_token
        );

        let mut response = (
            StatusCode::OK,
            Json(LoginResponse {
                status: "success".to_string(),
                username: payload.username,
                message: "Authentification réussie".to_string(),
            }),
        )
            .into_response();

        if let Ok(cookie_header) = header::HeaderValue::from_str(&cookie_val) {
            response
                .headers_mut()
                .insert(header::SET_COOKIE, cookie_header);
        }

        response
    } else {
        tracing::warn!(
            "[AUTH] ❌ Échec d'authentification pour l'utilisateur '{}' | ip: {}",
            payload.username,
            client_ip
        );
        (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "status": "error",
                "message": "Identifiants invalides"
            })),
        )
            .into_response()
    }
}

// Auth Logout handler
pub async fn logout_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let client_ip = crate::auth::extract_client_ip(&headers);
    if let Some(token) = crate::auth::extract_session_cookie(&headers) {
        state.auth.invalidate_session(&token).await;
    }
    tracing::info!("[AUTH] 🚪 Déconnexion utilisateur | ip: {}", client_ip);

    let cookie_clear = "amaraki_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0";
    let mut response = (
        StatusCode::OK,
        Json(serde_json::json!({ "status": "logged_out" })),
    )
        .into_response();
    if let Ok(cookie_header) = header::HeaderValue::from_str(cookie_clear) {
        response
            .headers_mut()
            .insert(header::SET_COOKIE, cookie_header.clone());
    }
    // Also clear legacy cookie if present
    if let Ok(legacy_clear) =
        header::HeaderValue::from_str("aramaki_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0")
    {
        response
            .headers_mut()
            .append(header::SET_COOKIE, legacy_clear);
    }
    response
}

// Auth Status check
pub async fn auth_me_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Some(token) = crate::auth::extract_session_cookie(&headers) {
        if let Some(user) = state.auth.validate_token(&token).await {
            return Json(serde_json::json!({
                "authenticated": true,
                "username": user
            }));
        }
    }
    if let Some((user, pass)) = crate::auth::extract_basic_auth(&headers) {
        if state.auth.validate_credentials(&user, &pass) {
            return Json(serde_json::json!({
                "authenticated": true,
                "username": user
            }));
        }
    }

    Json(serde_json::json!({
        "authenticated": false
    }))
}

// Agent reporting callback
pub async fn agent_callback_handler(
    State(state): State<Arc<WebState>>,
    Json(payload): Json<AgentCallbackPayload>,
) -> impl IntoResponse {
    tracing::info!(
        "[ACTION] 📡 Callback reçu pour le job '{}': succès={}, durée={:?}s, outils={:?}",
        payload.job_id,
        payload.success,
        payload.duration_secs,
        payload.tool_calls
    );

    state
        .metrics
        .record_agent_completion(&payload.job_id, payload.success, payload.duration_secs)
        .await;

    let agent_name = state
        .metrics
        .get_execution(&payload.job_id)
        .await
        .map(|e| e.agent_name)
        .unwrap_or_else(|| "unknown".to_string());
    state
        .metrics
        .dispatch_job_callback(
            &payload.job_id,
            &agent_name,
            payload.success,
            if payload.success {
                "Mission terminée via callback agent"
            } else {
                "Mission échouée via callback agent"
            },
            payload.duration_secs,
        )
        .await;

    if let Some(tools) = payload.tool_calls {
        for tool in tools {
            state.metrics.record_tool_invocation(&tool).await;
        }
    }

    // Notification Slack du rapport de mission
    let emoji = if payload.success { "✅" } else { "❌" };
    let status_str = if payload.success { "SUCCÈS" } else { "ÉCHEC" };
    let duration_str = payload
        .duration_secs
        .map(|d| format!("{:.1}s", d))
        .unwrap_or_else(|| "N/A".to_string());
    let slack_msg = format!(
        "{} *Chef Amaraki (Section 9)* : Rapport d'intervention pour `{}`\n• *Statut* : {}\n• *Durée* : {}",
        emoji, payload.job_id, status_str, duration_str
    );
    state
        .slack_notifier
        .post_message("#ai", &slack_msg, None)
        .await;

    Json(serde_json::json!({ "status": "recorded" }))
}

// Test trigger handler to spawn an agent on demand
pub async fn test_trigger_handler(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    Json(payload): Json<TestTriggerPayload>,
) -> impl IntoResponse {
    let client_ip = crate::auth::extract_client_ip(&headers);
    state.metrics.record_request(true);

    let channel = payload.channel.unwrap_or_else(|| "#ai".to_string());
    let prompt = payload.prompt;
    let agent_name = payload.agent_name;

    tracing::info!(
        "[ACTION] 🧪 Déclencheur manuel: Lancement de l'agent '{}' depuis le Dashboard (canal: '{}', prompt: \"{}\") | ip: {}",
        agent_name,
        channel,
        prompt,
        client_ip
    );

    if let Some(ref client) = state.k8s_client {
        match crate::k8s::check_agent_configmap_exists(client, &state.namespace, &agent_name).await
        {
            Ok(false) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({
                        "status": "error",
                        "error": format!("ConfigMap de l'agent '{}' introuvable dans '{}'", agent_name, state.namespace)
                    })),
                );
            }
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "status": "error",
                        "error": e.to_string()
                    })),
                );
            }
            Ok(true) => {}
        }

        let mcp_warnings =
            crate::k8s::check_agent_mcp_readiness(client, &state.namespace, &agent_name).await;
        if !mcp_warnings.is_empty() {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({
                    "status": "mcp_unavailable",
                    "error": "Serveurs MCP requis indisponibles",
                    "warnings": mcp_warnings
                })),
            );
        }

        match crate::k8s::spawn_agent_job(
            client,
            &state.namespace,
            &state.agent_runner_image,
            &agent_name,
            &prompt,
            &channel,
            "dashboard-trigger",
            &state.metrics,
        )
        .await
        {
            Ok(job_id) => {
                let slack_msg = format!(
                    "🫡 *Chef Amaraki (Section 9)* : Lancement de l'agent *{}* sur `{}`.\n• *Job K8s* : `{}`\n• *Mission* : \"{}\"",
                    agent_name, channel, job_id, prompt
                );
                let thread_ts = state
                    .slack_notifier
                    .post_message_with_ts(&channel, &slack_msg, None)
                    .await;

                crate::k8s::spawn_job_report_watcher(
                    client.clone(),
                    state.namespace.clone(),
                    job_id.clone(),
                    agent_name.clone(),
                    channel.clone(),
                    thread_ts,
                    state.slack_notifier.clone(),
                    state.gradium_tts.clone(),
                    state.metrics.clone(),
                );

                (
                    StatusCode::OK,
                    Json(serde_json::json!({
                        "status": "spawned",
                        "job_id": job_id,
                        "agent": agent_name
                    })),
                )
            }
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "status": "error",
                    "error": e.to_string()
                })),
            ),
        }
    } else {
        // Standalone simulated mode
        let sim_id = format!(
            "{}-sim-{}",
            agent_name,
            &uuid::Uuid::new_v4().to_string()[..8]
        );
        let slack_msg = format!(
            "🫡 *Chef Amaraki (Section 9)* : [Simulation] Agent *{}* prêt sur `{}`\n• *Mission* : \"{}\"",
            agent_name, channel, prompt
        );
        state
            .slack_notifier
            .post_message(&channel, &slack_msg, None)
            .await;
        state
            .metrics
            .record_agent_spawn(
                &sim_id,
                &agent_name,
                "opencode/free-default-model",
                &channel,
                &prompt,
            )
            .await;

        // Simulate asynchronous completion after 3 seconds
        let metrics_clone = state.metrics.clone();
        let sim_id_clone = sim_id.clone();
        let agent_clone = agent_name.clone();
        tokio::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_secs(3)).await;
            metrics_clone
                .record_agent_completion(&sim_id_clone, true, Some(3.2))
                .await;
            metrics_clone
                .record_agent_report(
                    &sim_id_clone,
                    true,
                    "Mission simulée accomplie avec succès".to_string(),
                    format!(
                        "Rapport simulé pour l'agent {} (job {}).",
                        agent_clone, sim_id_clone
                    ),
                )
                .await;
            metrics_clone.record_tool_invocation("filesystem").await;
        });

        (
            StatusCode::OK,
            Json(serde_json::json!({
                "status": "simulated_spawn",
                "job_id": sim_id,
                "message": "Job simulé avec succès en mode autonome"
            })),
        )
    }
}

// Endpoint to post a custom message directly to Slack channel as Chef Amaraki
pub async fn slack_send_handler(
    State(state): State<Arc<WebState>>,
    Json(payload): Json<SendSlackMessagePayload>,
) -> impl IntoResponse {
    let channel = payload.channel.unwrap_or_else(|| "#ai".to_string());
    let sent = state
        .slack_notifier
        .post_message(&channel, &payload.text, None)
        .await;

    Json(serde_json::json!({
        "status": if sent { "sent" } else { "failed" },
        "channel": channel,
        "configured": state.slack_notifier.is_configured()
    }))
}

// Embedded Login HTML
const LOGIN_HTML: &str = r#"<!DOCTYPE html>
<html lang="fr">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>Amaraki // Section 9 - Authentification</title>
  <link rel="icon" type="image/png" href="/logo.png">
  <style>
    :root {
      --bg: #090d16;
      --card-bg: rgba(18, 24, 38, 0.85);
      --border: rgba(0, 242, 254, 0.2);
      --accent-cyan: #00f2fe;
      --accent-blue: #4facfe;
      --text: #e2e8f0;
      --text-muted: #94a3b8;
      --danger: #f43f5e;
    }
    * { box-sizing: border-box; margin: 0; padding: 0; font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif; }
    body {
      background: radial-gradient(circle at 50% 20%, #152238 0%, var(--bg) 80%);
      color: var(--text);
      min-height: 100vh;
      display: flex;
      align-items: center;
      justify-content: center;
      padding: 1.5rem;
    }
    .login-card {
      background: var(--card-bg);
      backdrop-filter: blur(16px);
      -webkit-backdrop-filter: blur(16px);
      border: 1px solid var(--border);
      border-radius: 16px;
      padding: 2.5rem;
      width: 100%;
      max-width: 420px;
      box-shadow: 0 20px 50px rgba(0,0,0,0.6), 0 0 30px rgba(0, 242, 254, 0.1);
      position: relative;
      overflow: hidden;
    }
    .login-card::before {
      content: '';
      position: absolute;
      top: 0; left: 0; right: 0; height: 3px;
      background: linear-gradient(90deg, var(--accent-cyan), var(--accent-blue));
    }
    .badge {
      display: inline-block;
      font-size: 0.72rem;
      letter-spacing: 0.1em;
      text-transform: uppercase;
      padding: 0.25rem 0.6rem;
      border-radius: 9999px;
      background: rgba(0, 242, 254, 0.1);
      color: var(--accent-cyan);
      border: 1px solid rgba(0, 242, 254, 0.3);
      margin-bottom: 1rem;
    }
    h1 {
      font-size: 1.6rem;
      font-weight: 700;
      letter-spacing: -0.02em;
      margin-bottom: 0.5rem;
      color: #fff;
    }
    p.subtitle {
      font-size: 0.88rem;
      color: var(--text-muted);
      margin-bottom: 2rem;
    }
    .form-group {
      margin-bottom: 1.25rem;
    }
    label {
      display: block;
      font-size: 0.8rem;
      text-transform: uppercase;
      letter-spacing: 0.05em;
      color: var(--text-muted);
      margin-bottom: 0.4rem;
    }
    input[type="text"], input[type="password"] {
      width: 100%;
      padding: 0.8rem 1rem;
      background: rgba(10, 15, 25, 0.7);
      border: 1px solid rgba(255, 255, 255, 0.1);
      border-radius: 8px;
      color: #fff;
      font-size: 0.95rem;
      transition: all 0.2s;
    }
    input[type="text"]:focus, input[type="password"]:focus {
      outline: none;
      border-color: var(--accent-cyan);
      box-shadow: 0 0 12px rgba(0, 242, 254, 0.25);
    }
    button {
      width: 100%;
      padding: 0.85rem;
      background: linear-gradient(135deg, var(--accent-cyan), var(--accent-blue));
      color: #090d16;
      font-size: 0.95rem;
      font-weight: 600;
      border: none;
      border-radius: 8px;
      cursor: pointer;
      margin-top: 1rem;
      transition: transform 0.15s, box-shadow 0.15s;
    }
    button:hover {
      box-shadow: 0 0 20px rgba(0, 242, 254, 0.4);
      transform: translateY(-1px);
    }
    .error-msg {
      margin-top: 1rem;
      padding: 0.75rem;
      background: rgba(244, 63, 94, 0.15);
      border: 1px solid var(--danger);
      border-radius: 8px;
      color: var(--danger);
      font-size: 0.85rem;
      display: none;
    }
    .security-note {
      margin-top: 1.75rem;
      text-align: center;
      font-size: 0.75rem;
      color: var(--text-muted);
      border-top: 1px solid rgba(255, 255, 255, 0.06);
      padding-top: 1rem;
    }
  </style>
</head>
<body>
  <div class="login-card">
    <div style="display:flex; justify-content:center; margin-bottom:1.5rem;">
      <img src="/logo.png" alt="Chef Amaraki" style="width:105px; height:105px; border-radius:50%; border:2px solid var(--accent-cyan); box-shadow:0 0 25px rgba(0,242,254,0.4); object-fit:cover;">
    </div>
    <span class="badge">Section 9 // Security Gateway</span>
    <h1>Amaraki Orchestrator</h1>
    <p class="subtitle">Connexion au centre de contrôle des agents</p>

    <form id="loginForm">
      <div class="form-group">
        <label for="username">Identifiant Agent / Admin</label>
        <input type="text" id="username" name="username" required autocomplete="username" placeholder="admin">
      </div>
      <div class="form-group">
        <label for="password">Clé de sécurité / Mot de passe</label>
        <input type="password" id="password" name="password" required autocomplete="current-password" placeholder="••••••••••••">
      </div>
      <button type="submit" id="submitBtn">Accéder au Dashboard</button>
      <div id="errorMsg" class="error-msg"></div>
    </form>

    <div class="security-note">
      Accès sécurisé réservé aux superviseurs Section 9.
    </div>
  </div>

  <script>
    const form = document.getElementById('loginForm');
    const errorDiv = document.getElementById('errorMsg');
    const submitBtn = document.getElementById('submitBtn');

    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      errorDiv.style.display = 'none';
      submitBtn.disabled = true;
      submitBtn.textContent = 'Authentification...';

      const username = document.getElementById('username').value;
      const password = document.getElementById('password').value;

      try {
        const resp = await fetch('/api/auth/login', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ username, password })
        });
        const data = await resp.json();
        if (resp.ok && data.status === 'success') {
          window.location.href = '/';
        } else {
          errorDiv.textContent = data.message || 'Échec de la connexion';
          errorDiv.style.display = 'block';
        }
      } catch (err) {
        errorDiv.textContent = 'Erreur de communication avec le serveur';
        errorDiv.style.display = 'block';
      } finally {
        submitBtn.disabled = false;
        submitBtn.textContent = 'Accéder au Dashboard';
      }
    });
  </script>
</body>
</html>
"#;

// Embedded Main Dashboard HTML
const DASHBOARD_HTML: &str = r#"<!DOCTYPE html>
<html lang="fr">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>Amaraki // Section 9 Agent Orchestrator & Observability</title>
  <link rel="icon" type="image/png" href="/logo.png">
  <style>
    :root {
      --bg: #070a11;
      --card-bg: rgba(15, 23, 42, 0.75);
      --card-border: rgba(30, 41, 59, 0.8);
      --accent-cyan: #00f2fe;
      --accent-blue: #4facfe;
      --accent-purple: #8b5cf6;
      --emerald: #10b981;
      --amber: #f59e0b;
      --ruby: #f43f5e;
      --text: #f8fafc;
      --text-muted: #94a3b8;
      --font-mono: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
    }
    * { box-sizing: border-box; margin: 0; padding: 0; font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Oxygen, Ubuntu, Cantarell, sans-serif; }
    body {
      background-color: var(--bg);
      background-image: 
        radial-gradient(circle at 10% 20%, rgba(0, 242, 254, 0.05) 0%, transparent 40%),
        radial-gradient(circle at 90% 80%, rgba(139, 92, 246, 0.05) 0%, transparent 40%);
      color: var(--text);
      min-height: 100vh;
      display: flex;
      flex-direction: column;
    }

    /* Header */
    header {
      background: rgba(10, 15, 26, 0.85);
      backdrop-filter: blur(12px);
      -webkit-backdrop-filter: blur(12px);
      border-bottom: 1px solid rgba(255, 255, 255, 0.08);
      padding: 1rem 2rem;
      display: flex;
      align-items: center;
      justify-content: space-between;
      position: sticky;
      top: 0;
      z-index: 100;
    }
    .brand {
      display: flex;
      align-items: center;
      gap: 1rem;
    }
    .logo-badge {
      width: 40px;
      height: 40px;
      border-radius: 10px;
      background: linear-gradient(135deg, var(--accent-cyan), var(--accent-blue));
      display: flex;
      align-items: center;
      justify-content: center;
      color: #070a11;
      font-weight: 900;
      font-size: 1.2rem;
      box-shadow: 0 0 15px rgba(0, 242, 254, 0.3);
    }
    .brand h1 {
      font-size: 1.25rem;
      font-weight: 700;
      letter-spacing: -0.02em;
    }
    .brand span.sub {
      font-size: 0.75rem;
      text-transform: uppercase;
      letter-spacing: 0.1em;
      color: var(--accent-cyan);
      display: block;
    }
    .header-actions {
      display: flex;
      align-items: center;
      gap: 1rem;
    }
    .badge-status {
      display: flex;
      align-items: center;
      gap: 0.5rem;
      padding: 0.35rem 0.85rem;
      border-radius: 9999px;
      font-size: 0.78rem;
      font-weight: 600;
      background: rgba(16, 185, 129, 0.1);
      color: var(--emerald);
      border: 1px solid rgba(16, 185, 129, 0.3);
    }
    .pulse-dot {
      width: 8px;
      height: 8px;
      border-radius: 50%;
      background: var(--emerald);
      box-shadow: 0 0 8px var(--emerald);
      animation: pulse 2s infinite;
    }
    @keyframes pulse {
      0% { transform: scale(0.95); opacity: 0.8; }
      50% { transform: scale(1.2); opacity: 1; }
      100% { transform: scale(0.95); opacity: 0.8; }
    }
    .btn-action {
      background: rgba(255, 255, 255, 0.05);
      border: 1px solid rgba(255, 255, 255, 0.1);
      color: var(--text);
      padding: 0.45rem 0.9rem;
      border-radius: 6px;
      font-size: 0.8rem;
      cursor: pointer;
      display: inline-flex;
      align-items: center;
      gap: 0.4rem;
      text-decoration: none;
      transition: all 0.2s;
    }
    .btn-action:hover {
      background: rgba(255, 255, 255, 0.12);
      border-color: rgba(255, 255, 255, 0.2);
    }
    .btn-logout {
      border-color: rgba(244, 63, 94, 0.3);
      color: var(--ruby);
    }
    .btn-logout:hover {
      background: rgba(244, 63, 94, 0.15);
    }

    /* Main Container */
    main {
      flex: 1;
      padding: 2rem;
      max-width: 1440px;
      margin: 0 auto;
      width: 100%;
    }

    /* KPI Grid */
    .kpi-grid {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
      gap: 1.25rem;
      margin-bottom: 2rem;
    }
    .kpi-card {
      background: var(--card-bg);
      border: 1px solid var(--card-border);
      border-radius: 12px;
      padding: 1.25rem;
      backdrop-filter: blur(8px);
      position: relative;
      overflow: hidden;
      display: flex;
      flex-direction: column;
      justify-content: space-between;
      transition: transform 0.2s, border-color 0.2s;
    }
    .kpi-card:hover {
      transform: translateY(-2px);
      border-color: rgba(0, 242, 254, 0.3);
    }
    .kpi-title {
      font-size: 0.78rem;
      text-transform: uppercase;
      letter-spacing: 0.05em;
      color: var(--text-muted);
      margin-bottom: 0.5rem;
      display: flex;
      align-items: center;
      justify-content: space-between;
    }
    .kpi-value {
      font-size: 2rem;
      font-weight: 700;
      letter-spacing: -0.03em;
      color: #fff;
    }
    .kpi-sub {
      font-size: 0.78rem;
      color: var(--text-muted);
      margin-top: 0.4rem;
    }
    .gauge-container {
      display: flex;
      align-items: center;
      gap: 1rem;
    }
    .radial-gauge {
      width: 64px;
      height: 64px;
      transform: rotate(-90deg);
    }
    .radial-gauge circle {
      fill: none;
      stroke-width: 6;
      stroke-linecap: round;
    }
    .gauge-bg {
      stroke: rgba(255, 255, 255, 0.1);
    }
    .gauge-fill {
      stroke: var(--emerald);
      transition: stroke-dashoffset 0.8s ease;
    }

    /* Content Layout */
    .dashboard-layout {
      display: grid;
      grid-template-columns: 2fr 1fr;
      gap: 1.5rem;
      margin-bottom: 2rem;
    }
    @media (max-width: 1024px) {
      .dashboard-layout {
        grid-template-columns: 1fr;
      }
    }

    .panel {
      background: var(--card-bg);
      border: 1px solid var(--card-border);
      border-radius: 12px;
      padding: 1.5rem;
      backdrop-filter: blur(8px);
      margin-bottom: 1.5rem;
    }
    .panel-header {
      display: flex;
      align-items: center;
      justify-content: space-between;
      margin-bottom: 1.25rem;
      padding-bottom: 0.75rem;
      border-bottom: 1px solid rgba(255, 255, 255, 0.06);
    }
    .panel-title {
      font-size: 1.05rem;
      font-weight: 600;
      color: #fff;
      display: flex;
      align-items: center;
      gap: 0.5rem;
    }

    /* Tables */
    .table-container {
      overflow-x: auto;
    }
    table {
      width: 100%;
      border-collapse: collapse;
      text-align: left;
      font-size: 0.85rem;
    }
    th {
      padding: 0.75rem 1rem;
      font-weight: 600;
      color: var(--text-muted);
      border-bottom: 1px solid rgba(255, 255, 255, 0.08);
      text-transform: uppercase;
      font-size: 0.72rem;
      letter-spacing: 0.05em;
    }
    td {
      padding: 0.85rem 1rem;
      border-bottom: 1px solid rgba(255, 255, 255, 0.04);
      color: var(--text);
    }
    tr:hover td {
      background: rgba(255, 255, 255, 0.02);
    }
    .mono {
      font-family: var(--font-mono);
      font-size: 0.82rem;
    }
    .badge-pill {
      display: inline-block;
      padding: 0.2rem 0.5rem;
      border-radius: 4px;
      font-size: 0.72rem;
      font-weight: 600;
    }
    .badge-running { background: rgba(0, 242, 254, 0.15); color: var(--accent-cyan); border: 1px solid rgba(0, 242, 254, 0.3); }
    .badge-succeeded { background: rgba(16, 185, 129, 0.15); color: var(--emerald); border: 1px solid rgba(16, 185, 129, 0.3); }
    .badge-failed { background: rgba(244, 63, 94, 0.15); color: var(--ruby); border: 1px solid rgba(244, 63, 94, 0.3); }

    .tool-tag {
      display: inline-block;
      background: rgba(139, 92, 246, 0.15);
      color: #c4b5fd;
      border: 1px solid rgba(139, 92, 246, 0.3);
      padding: 0.15rem 0.45rem;
      border-radius: 4px;
      font-size: 0.7rem;
      margin-right: 0.3rem;
      margin-bottom: 0.2rem;
    }

    /* Progress bars */
    .bar-item {
      margin-bottom: 1rem;
    }
    .bar-info {
      display: flex;
      justify-content: space-between;
      font-size: 0.82rem;
      margin-bottom: 0.35rem;
    }
    .bar-track {
      height: 8px;
      background: rgba(255, 255, 255, 0.06);
      border-radius: 4px;
      overflow: hidden;
    }
    .bar-progress {
      height: 100%;
      background: linear-gradient(90deg, var(--accent-cyan), var(--accent-blue));
      border-radius: 4px;
      transition: width 0.6s ease;
    }

    /* Code Snippet Box */
    .code-box {
      background: #030712;
      border: 1px solid rgba(255, 255, 255, 0.1);
      border-radius: 8px;
      padding: 0.85rem;
      font-family: var(--font-mono);
      font-size: 0.8rem;
      color: #38bdf8;
      display: flex;
      align-items: center;
      justify-content: space-between;
      overflow-x: auto;
      margin-top: 0.75rem;
    }
    .code-box button {
      background: rgba(255, 255, 255, 0.1);
      border: none;
      color: #fff;
      padding: 0.3rem 0.6rem;
      border-radius: 4px;
      cursor: pointer;
      font-size: 0.75rem;
    }
    .code-box button:hover {
      background: rgba(255, 255, 255, 0.2);
    }

    /* Footer */
    footer {
      background: rgba(10, 15, 26, 0.95);
      border-top: 1px solid rgba(255, 255, 255, 0.06);
      padding: 1rem 2rem;
      text-align: center;
      font-size: 0.75rem;
      color: var(--text-muted);
    }

    /* Agent Row Interactivity */
    .agent-row {
      cursor: pointer;
      transition: background-color 0.15s ease, transform 0.1s ease;
    }
    .agent-row:hover td {
      background: rgba(0, 242, 254, 0.07) !important;
    }

    /* Modal Agent Details & Export JSON */
    .modal-overlay {
      position: fixed;
      top: 0; left: 0; right: 0; bottom: 0;
      background: rgba(3, 7, 18, 0.85);
      backdrop-filter: blur(8px);
      -webkit-backdrop-filter: blur(8px);
      z-index: 1000;
      display: none;
      align-items: center;
      justify-content: center;
      padding: 1rem;
    }
    .modal-overlay.active {
      display: flex;
    }
    .modal-content {
      background: #0f172a;
      border: 1px solid rgba(0, 242, 254, 0.3);
      border-radius: 14px;
      width: 100%;
      max-width: 860px;
      max-height: 90vh;
      display: flex;
      flex-direction: column;
      box-shadow: 0 25px 50px -12px rgba(0, 0, 0, 0.8), 0 0 35px rgba(0, 242, 254, 0.15);
      overflow: hidden;
      animation: modalFadeIn 0.2s ease-out;
    }
    @keyframes modalFadeIn {
      from { opacity: 0; transform: scale(0.97); }
      to { opacity: 1; transform: scale(1); }
    }
    .modal-header {
      padding: 1.25rem 1.5rem;
      border-bottom: 1px solid rgba(255, 255, 255, 0.08);
      display: flex;
      align-items: center;
      justify-content: space-between;
      background: rgba(15, 23, 42, 0.95);
    }
    .modal-title-group {
      display: flex;
      align-items: center;
      gap: 0.75rem;
    }
    .modal-title {
      font-size: 1.2rem;
      font-weight: 700;
      color: #fff;
    }
    .modal-close {
      background: transparent;
      border: none;
      color: var(--text-muted);
      font-size: 1.4rem;
      cursor: pointer;
      padding: 0.25rem 0.5rem;
      border-radius: 6px;
      line-height: 1;
      transition: color 0.15s, background 0.15s;
    }
    .modal-close:hover {
      color: #fff;
      background: rgba(255, 255, 255, 0.1);
    }
    .modal-tabs {
      display: flex;
      gap: 0.5rem;
      padding: 0.75rem 1.5rem 0 1.5rem;
      border-bottom: 1px solid rgba(255, 255, 255, 0.08);
      background: rgba(10, 15, 26, 0.6);
    }
    .modal-tab {
      padding: 0.5rem 1rem;
      font-size: 0.85rem;
      font-weight: 600;
      color: var(--text-muted);
      background: transparent;
      border: none;
      border-bottom: 2px solid transparent;
      cursor: pointer;
      transition: all 0.15s ease;
    }
    .modal-tab:hover {
      color: #fff;
    }
    .modal-tab.active {
      color: var(--accent-cyan);
      border-bottom: 2px solid var(--accent-cyan);
    }
    .modal-body {
      padding: 1.5rem;
      overflow-y: auto;
      flex: 1;
    }
    .modal-section {
      display: none;
    }
    .modal-section.active {
      display: block;
    }
    .prompt-box {
      background: #030712;
      border: 1px solid rgba(255, 255, 255, 0.1);
      border-radius: 8px;
      padding: 1rem 1.25rem;
      font-family: var(--font-mono);
      font-size: 0.82rem;
      color: #e2e8f0;
      line-height: 1.6;
      white-space: pre-wrap;
      word-break: break-word;
      max-height: 420px;
      overflow-y: auto;
    }
    .json-code-box {
      background: #030712;
      border: 1px solid rgba(0, 242, 254, 0.2);
      border-radius: 8px;
      padding: 1rem 1.25rem;
      font-family: var(--font-mono);
      font-size: 0.8rem;
      color: #38bdf8;
      line-height: 1.5;
      white-space: pre-wrap;
      word-break: break-word;
      max-height: 420px;
      overflow-y: auto;
    }
    .modal-footer {
      padding: 1rem 1.5rem;
      border-top: 1px solid rgba(255, 255, 255, 0.08);
      background: rgba(15, 23, 42, 0.95);
      display: flex;
      align-items: center;
      justify-content: space-between;
      flex-wrap: wrap;
      gap: 0.75rem;
    }
    .modal-actions-left {
      display: flex;
      gap: 0.5rem;
      flex-wrap: wrap;
    }
    .btn-copy {
      background: rgba(0, 242, 254, 0.1);
      color: var(--accent-cyan);
      border: 1px solid rgba(0, 242, 254, 0.3);
      padding: 0.45rem 0.85rem;
      border-radius: 6px;
      font-size: 0.8rem;
      font-weight: 600;
      cursor: pointer;
      display: inline-flex;
      align-items: center;
      gap: 0.4rem;
      transition: all 0.15s;
    }
    .btn-copy:hover {
      background: rgba(0, 242, 254, 0.25);
      box-shadow: 0 0 10px rgba(0, 242, 254, 0.3);
    }
    .btn-export {
      background: linear-gradient(135deg, var(--accent-cyan), var(--accent-blue));
      color: #090d16;
      border: none;
      padding: 0.45rem 0.95rem;
      border-radius: 6px;
      font-size: 0.8rem;
      font-weight: 700;
      cursor: pointer;
      display: inline-flex;
      align-items: center;
      gap: 0.4rem;
      transition: all 0.15s;
    }
    .btn-export:hover {
      box-shadow: 0 0 15px rgba(0, 242, 254, 0.5);
      transform: translateY(-1px);
    }
    .btn-close-modal {
      background: rgba(255, 255, 255, 0.06);
      color: var(--text-muted);
      border: 1px solid rgba(255, 255, 255, 0.1);
      padding: 0.45rem 0.85rem;
      border-radius: 6px;
      font-size: 0.8rem;
      cursor: pointer;
    }
    .btn-close-modal:hover {
      color: #fff;
      background: rgba(255, 255, 255, 0.12);
    }
    .meta-grid {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
      gap: 0.75rem;
      margin-bottom: 1.25rem;
    }
    .meta-card {
      background: rgba(255, 255, 255, 0.02);
      border: 1px solid rgba(255, 255, 255, 0.06);
      border-radius: 6px;
      padding: 0.75rem;
    }
    .meta-card .label {
      font-size: 0.7rem;
      text-transform: uppercase;
      letter-spacing: 0.05em;
      color: var(--text-muted);
      margin-bottom: 0.25rem;
    }
    .meta-card .value {
      font-size: 0.85rem;
      font-weight: 600;
      color: #fff;
    }

    /* Main Navigation Tabs */
    .main-nav-tabs {
      display: flex;
      gap: 0.75rem;
      margin-bottom: 1.5rem;
      border-bottom: 1px solid rgba(255, 255, 255, 0.08);
      padding-bottom: 0.75rem;
      flex-wrap: wrap;
    }
    .main-nav-tab {
      background: rgba(15, 23, 42, 0.7);
      border: 1px solid rgba(255, 255, 255, 0.1);
      color: var(--text-muted);
      padding: 0.55rem 1.1rem;
      border-radius: 8px;
      font-size: 0.88rem;
      font-weight: 600;
      cursor: pointer;
      transition: all 0.2s;
    }
    .main-nav-tab:hover {
      color: #fff;
      border-color: rgba(0, 242, 254, 0.35);
    }
    .main-nav-tab.active {
      background: linear-gradient(135deg, rgba(0, 242, 254, 0.18), rgba(79, 172, 254, 0.15));
      border-color: var(--accent-cyan);
      color: var(--accent-cyan);
      box-shadow: 0 0 12px rgba(0, 242, 254, 0.18);
    }
    .view-section { display: none; }
    .view-section.active { display: block; }

    /* Capabilities Portal */
    .cap-layout {
      display: grid;
      grid-template-columns: 300px 1fr;
      gap: 1.25rem;
      align-items: start;
    }
    @media (max-width: 960px) {
      .cap-layout { grid-template-columns: 1fr; }
    }
    .cap-agent-item {
      padding: 0.75rem 0.9rem;
      border-radius: 8px;
      border: 1px solid rgba(255, 255, 255, 0.06);
      background: rgba(255, 255, 255, 0.02);
      margin-bottom: 0.55rem;
      cursor: pointer;
      transition: all 0.15s;
    }
    .cap-agent-item:hover {
      border-color: rgba(0, 242, 254, 0.35);
      background: rgba(0, 242, 254, 0.05);
    }
    .cap-agent-item.active {
      border-color: var(--accent-cyan);
      background: rgba(0, 242, 254, 0.1);
    }
    .cap-section-title {
      font-size: 0.78rem;
      text-transform: uppercase;
      letter-spacing: 0.06em;
      color: var(--accent-cyan);
      margin-bottom: 0.65rem;
      font-weight: 700;
    }
    .git-repo-row {
      display: grid;
      grid-template-columns: auto 1fr auto auto;
      gap: 0.75rem;
      align-items: center;
      padding: 0.55rem 0.75rem;
      border-bottom: 1px solid rgba(255, 255, 255, 0.05);
      font-size: 0.82rem;
    }
    .git-repo-row:last-child { border-bottom: none; }
    .cap-input {
      background: #030712;
      border: 1px solid rgba(255, 255, 255, 0.14);
      color: #f8fafc;
      padding: 0.42rem 0.65rem;
      border-radius: 6px;
      font-size: 0.8rem;
    }
    .cap-input:focus {
      outline: none;
      border-color: var(--accent-cyan);
    }
    .skill-chip {
      display: inline-flex;
      align-items: center;
      gap: 0.45rem;
      background: rgba(15, 23, 42, 0.9);
      border: 1px solid rgba(0, 242, 254, 0.25);
      border-radius: 6px;
      padding: 0.35rem 0.6rem;
      font-size: 0.78rem;
      margin: 0.2rem;
    }
    .skill-chip button {
      background: none;
      border: none;
      color: var(--ruby);
      cursor: pointer;
      font-weight: 700;
      font-size: 0.9rem;
    }
    .catalog-row {
      display: flex;
      justify-content: space-between;
      align-items: center;
      gap: 0.75rem;
      padding: 0.55rem 0.75rem;
      border-bottom: 1px solid rgba(255, 255, 255, 0.05);
      font-size: 0.8rem;
    }
    .diff-box {
      background: #030712;
      border: 1px solid rgba(255, 255, 255, 0.12);
      border-radius: 8px;
      padding: 0.85rem;
      font-family: var(--font-mono);
      font-size: 0.75rem;
      line-height: 1.45;
      max-height: 320px;
      overflow: auto;
      white-space: pre;
      margin-top: 0.75rem;
    }
    .diff-add { color: #34d399; display: block; }
    .diff-del { color: #fb7185; display: block; }
    .diff-hdr { color: #38bdf8; display: block; font-weight: 700; }
    .diff-ctx { color: #94a3b8; display: block; }

    /* Agent Memories Portal (Issue #55) */
    .mem-health-pill {
      display: inline-flex;
      align-items: center;
      gap: 0.25rem;
      padding: 0.15rem 0.5rem;
      border-radius: 999px;
      font-size: 0.68rem;
      font-weight: 700;
      font-family: var(--font-mono);
      letter-spacing: 0.03em;
    }
    .mem-health-OK { background: rgba(16, 185, 129, 0.14); color: #34d399; border: 1px solid rgba(16, 185, 129, 0.35); }
    .mem-health-BLOATED { background: rgba(244, 63, 94, 0.16); color: #fb7185; border: 1px solid rgba(244, 63, 94, 0.4); }
    .mem-health-MINIMAL { background: rgba(245, 158, 11, 0.16); color: #fbbf24; border: 1px solid rgba(245, 158, 11, 0.4); }
    .mem-health-EMPTY { background: rgba(148, 163, 184, 0.14); color: #94a3b8; border: 1px solid rgba(148, 163, 184, 0.3); }
    .mem-subtabs {
      display: flex;
      gap: 0.5rem;
      margin-bottom: 1rem;
      border-bottom: 1px solid rgba(255, 255, 255, 0.08);
      padding-bottom: 0.6rem;
      flex-wrap: wrap;
    }
    .mem-subtab {
      background: rgba(15, 23, 42, 0.6);
      border: 1px solid rgba(255, 255, 255, 0.1);
      color: var(--text-muted);
      padding: 0.4rem 0.85rem;
      border-radius: 6px;
      font-size: 0.8rem;
      font-weight: 600;
      cursor: pointer;
    }
    .mem-subtab.active {
      background: rgba(0, 242, 254, 0.15);
      border-color: var(--accent-cyan);
      color: var(--accent-cyan);
    }
    .mem-subview { display: none; }
    .mem-subview.active { display: block; }
    .mem-md-view {
      background: #030712;
      border: 1px solid rgba(255, 255, 255, 0.08);
      border-radius: 8px;
      padding: 1rem 1.15rem;
      font-size: 0.84rem;
      line-height: 1.6;
      color: #e2e8f0;
      max-height: 62vh;
      overflow-y: auto;
    }
    .mem-md-view h1 { font-size: 1.15rem; color: var(--accent-cyan); margin: 0.4rem 0 0.7rem; border-bottom: 1px solid rgba(255,255,255,0.08); padding-bottom: 0.35rem; }
    .mem-md-view h2 { font-size: 0.98rem; color: #38bdf8; margin: 1.1rem 0 0.45rem; }
    .mem-md-view h3 { font-size: 0.88rem; color: #c4b5fd; margin: 0.8rem 0 0.35rem; }
    .mem-md-view ul { margin: 0.35rem 0 0.65rem 1.25rem; }
    .mem-md-view li { margin-bottom: 0.25rem; }
    .mem-md-view pre {
      background: #0b1120;
      border: 1px solid rgba(255,255,255,0.08);
      border-radius: 6px;
      padding: 0.7rem;
      overflow-x: auto;
      font-family: var(--font-mono);
      font-size: 0.76rem;
      margin: 0.5rem 0;
    }
    .mem-md-view code {
      font-family: var(--font-mono);
      background: rgba(56, 189, 248, 0.1);
      color: #7dd3fc;
      padding: 0.1rem 0.32rem;
      border-radius: 4px;
      font-size: 0.78rem;
    }
    .mem-md-view pre code { background: transparent; padding: 0; color: #cbd5e1; }
    .mem-gauge-track {
      width: 100%;
      height: 10px;
      background: rgba(255,255,255,0.08);
      border-radius: 999px;
      overflow: hidden;
      margin: 0.45rem 0;
    }
    .mem-gauge-bar {
      height: 100%;
      border-radius: 999px;
      transition: width 0.3s ease;
    }
  </style>
</head>
<body>
  <header>
    <div class="brand">
      <img src="/logo.png" alt="Chef Amaraki" style="width:48px; height:48px; border-radius:50%; border:2px solid var(--accent-cyan); box-shadow:0 0 16px rgba(0,242,254,0.35); object-fit:cover; margin-right:0.85rem; flex-shrink:0;">
      <div>
        <span class="sub">Chief Section 9 // K8s AI Orchestrator</span>
        <h1>Amaraki Monitor & Metrics</h1>
      </div>
    </div>
    <div class="header-actions">
      <div id="statusBadge" class="badge-status">
        <span class="pulse-dot"></span>
        <span id="statusText">Connexion...</span>
      </div>
      <select id="refreshInterval" class="btn-action" style="background:#090d16; color:#fff;">
        <option value="5000">Rafraîchir: 5s</option>
        <option value="10000" selected>Rafraîchir: 10s</option>
        <option value="30000">Rafraîchir: 30s</option>
        <option value="0">Manuel</option>
      </select>
      <button id="refreshBtn" class="btn-action">Actualiser</button>
      <a href="/metrics" target="_blank" class="btn-action">📊 Prometheus</a>
      <a href="/api/otel/v1/metrics" target="_blank" class="btn-action">🌐 OpenTelemetry</a>
      <button id="logoutBtn" class="btn-action btn-logout">Déconnexion</button>
    </div>
  </header>

  <main>
    <div class="main-nav-tabs" role="tablist">
      <button class="main-nav-tab active" data-view="view-overview">📊 Vue d'ensemble & Observabilité</button>
      <button class="main-nav-tab" data-view="view-executions">📜 Historique des Exécutions <span class="mono" style="font-size:0.75rem; color:var(--text-muted); margin-left:0.35rem;" id="jobsCount">0 jobs</span></button>
      <button class="main-nav-tab" data-view="view-capabilities">🧬 Capacités & Config Agents (Gits, Skills, Mémoires)</button>
      <button class="main-nav-tab" data-view="view-memories">🧠 Mémoires Agents</button>
    </div>

    <div id="view-overview" class="view-section active">
    <!-- KPI Row -->
    <div class="kpi-grid">
      <div class="kpi-card">
        <div class="kpi-title">
          <span>Requêtes Globales</span>
          <span>⚡</span>
        </div>
        <div class="kpi-value" id="kpiRequestsTotal">0</div>
        <div class="kpi-sub">
          <span style="color:var(--emerald);" id="kpiRequestsSuccess">0 succès</span> · 
          <span style="color:var(--ruby);" id="kpiRequestsFailed">0 échecs</span>
        </div>
      </div>

      <div class="kpi-card">
        <div class="kpi-title">
          <span>Agents Lancés</span>
          <span>🤖</span>
        </div>
        <div class="kpi-value" id="kpiAgentsSpawned">0</div>
        <div class="kpi-sub">
          <span style="color:var(--accent-cyan);" id="kpiAgentsRunning">0 actifs</span> · 
          <span style="color:var(--emerald);" id="kpiAgentsCompleted">0 terminés</span>
        </div>
      </div>

      <div class="kpi-card">
        <div class="kpi-title">
          <span>Taux de Réussite</span>
          <span>🎯</span>
        </div>
        <div class="gauge-container">
          <svg class="radial-gauge" viewBox="0 0 36 36">
            <circle class="gauge-bg" cx="18" cy="18" r="15.9155"></circle>
            <circle id="gaugeFill" class="gauge-fill" cx="18" cy="18" r="15.9155" stroke-dasharray="100 100" stroke-dashoffset="0"></circle>
          </svg>
          <div>
            <div class="kpi-value" id="kpiSuccessRate">100%</div>
            <div class="kpi-sub">Exécutions d'agents</div>
          </div>
        </div>
      </div>

      <div class="kpi-card">
        <div class="kpi-title">
          <span>Uptime & Namespace</span>
          <span>⏱️</span>
        </div>
        <div class="kpi-value" style="font-size:1.45rem;" id="kpiUptime">--</div>
        <div class="kpi-sub" id="kpiNamespace">Namespace: amaraki</div>
      </div>
    </div>

    <!-- Main Layout -->
    <div class="dashboard-layout">
      <!-- Left Column: Agents Table and Jobs -->
      <div>
        <!-- Agents Panel -->
        <div class="panel">
          <div class="panel-header">
            <div class="panel-title">
              <span>👥 Agents Déployés & Statistiques</span>
            </div>
            <span class="mono" style="font-size:0.75rem; color:var(--text-muted);" id="agentsCount">0 agents configurés</span>
          </div>
          <div class="table-container">
            <table>
              <thead>
                <tr>
                  <th>Agent <span style="font-weight:normal; font-size:0.68rem; color:var(--accent-cyan); text-transform:none;">(cliquer pour inspecter & exporter)</span></th>
                  <th>Modèle Configuré</th>
                  <th>Outils Exposés (MCP)</th>
                  <th>Runs</th>
                  <th>Succès</th>
                  <th>Taux</th>
                  <th>Durée Moy.</th>
                </tr>
              </thead>
              <tbody id="agentsTableBody">
                <tr><td colspan="7" style="text-align:center; color:var(--text-muted);">Chargement des agents...</td></tr>
              </tbody>
            </table>
          </div>
        </div>
      </div>

      <!-- Right Column: Models & Tools & Prometheus Links -->
      <div>
        <!-- Models Panel -->
        <div class="panel">
          <div class="panel-header">
            <div class="panel-title">
              <span>🧠 Modèles d'IA Consommés</span>
            </div>
          </div>
          <div id="modelsContainer">
            <p style="color:var(--text-muted); font-size:0.85rem;">En attente de données...</p>
          </div>
        </div>

        <!-- Exposed Tools Panel -->
        <div class="panel">
          <div class="panel-header">
            <div class="panel-title">
              <span>🛠️ Outils (MCP) Détectés</span>
            </div>
          </div>
          <div id="toolsContainer">
            <p style="color:var(--text-muted); font-size:0.85rem;">Aucun outil détecté.</p>
          </div>
        </div>

        <!-- Observability Endpoints Panel -->
        <div class="panel">
          <div class="panel-header">
            <div class="panel-title">
              <span>📡 Endpoints Métriques</span>
            </div>
          </div>
          <p style="font-size:0.82rem; color:var(--text-muted); margin-bottom:0.75rem;">
            Exposition conforme aux standards Prometheus et OpenTelemetry (OTel) pour Grafana et OpenObserve.
          </p>

          <div style="font-size:0.78rem; color:#fff; margin-top:0.5rem;">Prometheus Scrape (/metrics):</div>
          <div class="code-box">
            <span>curl -s http://localhost:3000/metrics</span>
            <button onclick="copySnippet('curl -s http://localhost:3000/metrics')">Copier</button>
          </div>

          <div style="font-size:0.78rem; color:#fff; margin-top:0.75rem;">OpenTelemetry JSON (/api/otel/v1/metrics):</div>
          <div class="code-box">
            <span>curl -s http://localhost:3000/api/otel/v1/metrics</span>
            <button onclick="copySnippet('curl -s http://localhost:3000/api/otel/v1/metrics')">Copier</button>
          </div>
        </div>
      </div>
    </div>
    </div><!-- /view-overview -->

    <!-- View 2: Executions History -->
    <div id="view-executions" class="view-section">
      <div class="panel">
        <div class="panel-header">
          <div class="panel-title">
            <span>📜 Historique des Exécutions Récentes</span>
          </div>
        </div>
        <div class="table-container">
          <table>
            <thead>
              <tr>
                <th>ID Job</th>
                <th>Agent</th>
                <th>Canal</th>
                <th>Statut</th>
                <th>Durée</th>
                <th>Tokens Entrée</th>
                <th>Tokens Sortie</th>
                <th>Heure</th>
              </tr>
            </thead>
            <tbody id="executionsTableBody">
              <tr><td colspan="8" style="text-align:center; color:var(--text-muted);">Aucune exécution récente.</td></tr>
            </tbody>
          </table>
        </div>
      </div>
    </div><!-- /view-executions -->

    <!-- View 3: Agent Capabilities & GitOps Config Portal -->
    <div id="view-capabilities" class="view-section">
      <div class="cap-layout">
        <!-- Left Sidebar: Discovered Agents -->
        <div class="panel">
          <div class="panel-header">
            <div class="panel-title"><span>🤖 Agents Section 9</span></div>
            <button id="btnReloadCapabilities" class="btn-action" style="padding:0.25rem 0.55rem; font-size:0.75rem;">↻</button>
          </div>
          <input id="capAgentFilter" class="cap-input" type="text" placeholder="Filtrer un agent..." style="width:100%; margin-bottom:0.75rem;">
          <div id="capAgentList" style="max-height:70vh; overflow-y:auto;">
            <p style="color:var(--text-muted); font-size:0.82rem;">Chargement des agents...</p>
          </div>
        </div>

        <!-- Right Detail Card -->
        <div id="capDetailPanel" class="panel">
          <div id="capEmptyState" style="text-align:center; padding:3rem 1rem; color:var(--text-muted);">
            Sélectionnez un agent à gauche pour inspecter et éditer ses dépôts Git, Skills, Mémoires et configuration complète.
          </div>
          <div id="capDetailContent" style="display:none;">
            <div class="panel-header" style="margin-bottom:1rem; gap:1rem; align-items:center;">
              <div style="display:flex; gap:1rem; align-items:center;">
                <img id="capAgentAvatar" src="/logo.png" alt="Avatar agent" style="width:72px; height:72px; border-radius:50%; border:2px solid var(--accent-cyan); box-shadow:0 0 18px rgba(0,242,254,0.35); object-fit:cover; flex-shrink:0; background:#090d16;">
                <div>
                  <h2 id="capAgentName" style="font-size:1.25rem; color:#fff;">agent-name</h2>
                  <div id="capAgentDesc" style="font-size:0.82rem; color:var(--text-muted); margin-top:0.2rem;"></div>
                </div>
              </div>
              <div style="display:flex; gap:0.5rem; align-items:center;">
                <span id="capEngineBadge" class="badge-pill mono" style="background:rgba(139,92,246,0.18); color:#c4b5fd; border:1px solid rgba(139,92,246,0.35);">engine</span>
                <span id="capModelBadge" class="badge-pill mono" style="background:rgba(56,189,248,0.15); color:#38bdf8; border:1px solid rgba(56,189,248,0.3);">model</span>
              </div>
            </div>

            <!-- Mission Summary -->
            <div style="margin-bottom:1.25rem; background:linear-gradient(135deg, rgba(0,242,254,0.06), rgba(139,92,246,0.06)); border:1px solid rgba(0,242,254,0.22); border-radius:8px; padding:0.95rem 1.05rem;">
              <div class="cap-section-title" style="color:var(--accent-cyan); margin-bottom:0.45rem;">📋 Résumé de mission de l'agent</div>
              <div id="capMissionSummary" style="font-size:0.86rem; line-height:1.55; color:#e2e8f0;"></div>
            </div>

            <!-- Full Config Summary -->
            <div class="meta-grid">
              <div class="meta-card"><div class="label">Engine</div><div class="value mono" id="capCfgEngine">--</div></div>
              <div class="meta-card"><div class="label">Modèle</div><div class="value mono" id="capCfgModel">--</div></div>
              <div class="meta-card"><div class="label">Thinking</div><div class="value mono" id="capCfgThinking">--</div></div>
              <div class="meta-card"><div class="label">Max Iterations</div><div class="value mono" id="capCfgMaxIter">--</div></div>
              <div class="meta-card"><div class="label">Deadline (s)</div><div class="value mono" id="capCfgDeadline">--</div></div>
              <div class="meta-card"><div class="label">Serveurs MCP</div><div class="value mono" id="capCfgMcpCount">0</div></div>
            </div>

            <!-- Memories (Wiki + Mnemosyne) -->
            <div style="margin-bottom:1.25rem; background:rgba(255,255,255,0.02); border:1px solid rgba(255,255,255,0.07); border-radius:8px; padding:0.9rem;">
              <div class="cap-section-title">🧠 Mémoires (Wiki amaraki-agent-memory & Mnemosyne)</div>
              <div id="capMemoryBox" style="font-size:0.82rem; display:grid; grid-template-columns:repeat(auto-fit, minmax(260px, 1fr)); gap:0.75rem;"></div>
            </div>

            <!-- Git Repositories Checkboxes -->
            <div style="margin-bottom:1.25rem; background:rgba(255,255,255,0.02); border:1px solid rgba(255,255,255,0.07); border-radius:8px; padding:0.9rem;">
              <div class="cap-section-title">📚 Dépôts Git (Cases à cocher & mode Writable)</div>
              <div id="capGitReposList" style="background:#030712; border:1px solid rgba(255,255,255,0.08); border-radius:6px; max-height:300px; overflow-y:auto;"></div>
            </div>

            <!-- Skills + Import Catalog -->
            <div style="margin-bottom:1.25rem; background:rgba(255,255,255,0.02); border:1px solid rgba(255,255,255,0.07); border-radius:8px; padding:0.9rem;">
              <div class="cap-section-title">🧩 Skills Actifs & Import (Skills Builder / GitHub / NPM)</div>
              <div id="capActiveSkills" style="margin-bottom:0.85rem;"></div>

              <div style="display:flex; gap:0.5rem; flex-wrap:wrap; margin-bottom:0.65rem; align-items:center;">
                <select id="capSkillSource" class="cap-input">
                  <option value="all">Toutes sources</option>
                  <option value="skills.sh">Skills Builder (skills.sh)</option>
                  <option value="github">GitHub (addyosmani/agent-skills)</option>
                  <option value="npm">NPM Public Registry</option>
                  <option value="builtin">Section 9 (Builtin)</option>
                </select>
                <input id="capSkillSourceUrl" class="cap-input" type="text" placeholder="URL / repo base de connaissances (ex: https://skills.sh ou owner/repo)" style="flex:1; min-width:220px;">
                <input id="capSkillQuery" class="cap-input" type="text" placeholder="Rechercher un skill ou paquet npm..." style="flex:1; min-width:180px;">
                <button id="btnSearchSkills" class="btn-copy">🔍 Rechercher</button>
              </div>
              <div id="capSkillsCatalog" style="background:#030712; border:1px solid rgba(255,255,255,0.08); border-radius:6px; max-height:220px; overflow-y:auto;">
                <div style="padding:0.65rem; color:var(--text-muted); font-size:0.8rem;">Cliquez sur « Rechercher » pour explorer Skills Builder, GitHub ou NPM.</div>
              </div>
            </div>

            <!-- System Prompt & MCP Details -->
            <details style="margin-bottom:1.25rem; background:rgba(255,255,255,0.02); border:1px solid rgba(255,255,255,0.07); border-radius:8px; padding:0.75rem 0.9rem;">
              <summary style="cursor:pointer; font-size:0.82rem; font-weight:600; color:var(--text-muted);">📝 Voir Prompt Système & Serveurs MCP</summary>
              <div id="capMcpDetails" style="margin-top:0.75rem; font-size:0.8rem;"></div>
              <pre id="capPromptPreview" class="prompt-box" style="margin-top:0.75rem; max-height:220px; overflow:auto;"></pre>
            </details>

            <!-- GitOps Diff Preview & PR Submit -->
            <div style="background:rgba(0,242,254,0.04); border:1px solid rgba(0,242,254,0.2); border-radius:8px; padding:0.9rem;">
              <div style="display:flex; justify-content:space-between; align-items:center; flex-wrap:wrap; gap:0.75rem;">
                <div>
                  <div style="font-weight:700; font-size:0.9rem; color:#fff;">🚀 Persistance GitOps (<span class="mono">JZacharie/jo3</span>)</div>
                  <div style="font-size:0.76rem; color:var(--text-muted);">Met à jour <span class="mono">values/ai/amaraki/values.yaml</span> via Pull Request dédiée.</div>
                </div>
                <div style="display:flex; gap:0.55rem; flex-wrap:wrap;">
                  <button id="btnPreviewGitOps" class="btn-action">🔍 Aperçu Diff</button>
                  <button id="btnSubmitGitOpsPr" class="btn-export">🚀 Créer PR GitOps</button>
                </div>
              </div>
              <div id="capGitOpsStatus" style="margin-top:0.65rem; font-size:0.82rem;"></div>
              <div id="capDiffPreview" class="diff-box" style="display:none;"></div>
            </div>
          </div>
        </div>
      </div>
    </div><!-- /view-capabilities -->

    <!-- View 4: Agent Memories (Wiki amaraki-agent-memory & Mnemosyne) + Optimization Diagnostic -->
    <div id="view-memories" class="view-section">
      <!-- Global Synthesis Bar -->
      <div class="kpi-grid" style="margin-bottom:1.25rem;">
        <div class="kpi-card">
          <div class="kpi-title"><span>Mémoires Wiki</span><span>📖</span></div>
          <div class="kpi-value" id="memKpiWikiCount">0 / 0</div>
          <div class="kpi-sub" id="memKpiGithubStatus">GitHub : --</div>
        </div>
        <div class="kpi-card">
          <div class="kpi-title"><span>Volume Total</span><span>📦</span></div>
          <div class="kpi-value" id="memKpiTotalSize">0 Ko</div>
          <div class="kpi-sub" id="memKpiTotalTokens">~0 tokens estimés</div>
        </div>
        <div class="kpi-card">
          <div class="kpi-title"><span>À Optimiser</span><span>⚡</span></div>
          <div class="kpi-value" id="memKpiOptimizeCount">0</div>
          <div class="kpi-sub" id="memKpiHealthBreakdown">0 OK · 0 lourdes · 0 vides</div>
        </div>
        <div class="kpi-card">
          <div class="kpi-title"><span>Mnemosyne RAG</span><span>🗄️</span></div>
          <div class="kpi-value" id="memKpiMnemosyneStatus">--</div>
          <div class="kpi-sub" id="memKpiMnemosyneSub">Acteurs, décisions & chunks</div>
        </div>
      </div>

      <div class="cap-layout">
        <!-- Left Sidebar: Agents & Health Filter -->
        <div class="panel">
          <div class="panel-header">
            <div class="panel-title"><span>🧠 Agents Section 9</span></div>
            <button id="btnReloadMemories" class="btn-action" style="padding:0.25rem 0.55rem; font-size:0.75rem;" title="Forcer le rechargement (contourne le cache 60s)">↻</button>
          </div>
          <input id="memAgentFilter" class="cap-input" type="text" placeholder="Filtrer un agent..." style="width:100%; margin-bottom:0.55rem;">
          <select id="memHealthFilter" class="cap-input" style="width:100%; margin-bottom:0.75rem;">
            <option value="ALL">Tous les statuts santé</option>
            <option value="OPTIMIZE">À optimiser (BLOATED / MINIMAL / EMPTY)</option>
            <option value="BLOATED">BLOATED (&gt; 20 Ko / &gt; 250 lignes)</option>
            <option value="MINIMAL_EMPTY">MINIMAL / EMPTY (&lt; 200 o)</option>
            <option value="OK">OK</option>
          </select>
          <div id="memAgentList" style="max-height:66vh; overflow-y:auto;">
            <p style="color:var(--text-muted); font-size:0.82rem;">Chargement des mémoires...</p>
          </div>
        </div>

        <!-- Right Detail Panel -->
        <div id="memDetailPanel" class="panel">
          <div id="memEmptyState" style="text-align:center; padding:3rem 1rem; color:var(--text-muted);">
            Sélectionnez un agent à gauche pour consulter sa mémoire Wiki, ses entrées Mnemosyne et son diagnostic d'optimisation.
          </div>
          <div id="memDetailContent" style="display:none;">
            <div class="panel-header" style="margin-bottom:0.9rem; gap:1rem; align-items:center; flex-wrap:wrap;">
              <div style="display:flex; gap:0.9rem; align-items:center;">
                <img id="memAgentAvatar" src="/logo.png" alt="Avatar agent" style="width:60px; height:60px; border-radius:50%; border:2px solid var(--accent-cyan); object-fit:cover; flex-shrink:0; background:#090d16;">
                <div>
                  <div style="display:flex; align-items:center; gap:0.55rem; flex-wrap:wrap;">
                    <h2 id="memAgentName" style="font-size:1.2rem; color:#fff;">agent-name</h2>
                    <span id="memHealthBadge" class="mem-health-pill mem-health-OK">OK</span>
                  </div>
                  <div id="memHeaderMeta" class="mono" style="font-size:0.76rem; color:var(--text-muted); margin-top:0.25rem;">--</div>
                </div>
              </div>
              <div style="display:flex; gap:0.5rem; align-items:center; flex-wrap:wrap;">
                <a id="memGithubLink" href="" target="_blank" rel="noopener noreferrer" class="btn-action" style="font-size:0.78rem;">🔗 Ouvrir sur GitHub</a>
              </div>
            </div>

            <div class="mem-subtabs" role="tablist">
              <button class="mem-subtab active" data-memsub="mem-sub-wiki">📖 Wiki (amaraki-agent-memory)</button>
              <button class="mem-subtab" data-memsub="mem-sub-mnemosyne">🗄️ Mnemosyne (RAG &amp; Gouvernance)</button>
              <button class="mem-subtab" data-memsub="mem-sub-diagnostic">⚡ Diagnostic &amp; Optimisation</button>
            </div>

            <!-- Sub-view 1: Wiki -->
            <div id="mem-sub-wiki" class="mem-subview active">
              <div id="memWikiStatusBanner" style="margin-bottom:0.75rem; font-size:0.8rem;"></div>
              <div id="memWikiFiles" style="display:flex; gap:0.45rem; flex-wrap:wrap; margin-bottom:0.75rem;"></div>
              <div id="memWikiMarkdown" class="mem-md-view"></div>
            </div>

            <!-- Sub-view 2: Mnemosyne -->
            <div id="mem-sub-mnemosyne" class="mem-subview">
              <div id="memMnemosyneBanner" style="margin-bottom:0.75rem; font-size:0.8rem;"></div>
              <div id="memMnemosyneActor" style="margin-bottom:1rem;"></div>
              <div id="memMnemosyneDecisions" style="margin-bottom:1rem;"></div>
              <div id="memMnemosyneSearch" style="margin-bottom:1rem;"></div>
              <div id="memMnemosyneAudit"></div>
            </div>

            <!-- Sub-view 3: Diagnostic & Optimization -->
            <div id="mem-sub-diagnostic" class="mem-subview">
              <div style="background:rgba(255,255,255,0.02); border:1px solid rgba(255,255,255,0.08); border-radius:8px; padding:0.9rem; margin-bottom:1rem;">
                <div style="display:flex; justify-content:space-between; align-items:center; font-size:0.82rem;">
                  <span style="font-weight:700; color:#fff;">📏 Jauge de Contexte (Budget cible : 20 Ko / ~5 000 tokens)</span>
                  <span id="memGaugeLabel" class="mono" style="color:var(--accent-cyan);">0 / 20 Ko</span>
                </div>
                <div class="mem-gauge-track">
                  <div id="memGaugeBar" class="mem-gauge-bar" style="width:0%; background:var(--emerald);"></div>
                </div>
              </div>

              <div style="display:grid; grid-template-columns:repeat(auto-fit, minmax(280px, 1fr)); gap:1rem; margin-bottom:1rem;">
                <div style="background:rgba(255,255,255,0.02); border:1px solid rgba(255,255,255,0.08); border-radius:8px; padding:0.9rem;">
                  <div class="cap-section-title">⚠️ Anomalies Détectées</div>
                  <div id="memAnomaliesList" style="font-size:0.8rem;"></div>
                </div>
                <div style="background:rgba(255,255,255,0.02); border:1px solid rgba(255,255,255,0.08); border-radius:8px; padding:0.9rem;">
                  <div class="cap-section-title">💡 Recommandations Actionnables</div>
                  <div id="memRecommendationsList" style="font-size:0.8rem;"></div>
                </div>
              </div>

              <div style="background:rgba(255,255,255,0.02); border:1px solid rgba(255,255,255,0.08); border-radius:8px; padding:0.9rem; margin-bottom:1rem;">
                <div class="cap-section-title">📊 Répartition par Section (##)</div>
                <div id="memSectionsBreakdown" style="font-size:0.8rem;"></div>
              </div>

              <div style="background:rgba(0,242,254,0.04); border:1px solid rgba(0,242,254,0.22); border-radius:8px; padding:0.9rem;">
                <div style="display:flex; justify-content:space-between; align-items:center; margin-bottom:0.5rem; gap:0.5rem; flex-wrap:wrap;">
                  <div style="font-weight:700; font-size:0.86rem; color:var(--accent-cyan);">🤖 Prompt d'optimisation prêt à exécuter</div>
                  <button id="btnCopyOptPrompt" class="btn-copy">📋 Copier le prompt</button>
                </div>
                <pre id="memOptPrompt" class="prompt-box" style="max-height:220px; overflow:auto; white-space:pre-wrap;"></pre>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div><!-- /view-memories -->
  </main>

  <footer>
    Amaraki v0.1.0 // Section 9 Autonomous Orchestration & Dynamic Provisioning Cluster
  </footer>

  <!-- Modal Agent Details & Export JSON -->
  <div id="agentModal" class="modal-overlay" role="dialog" aria-modal="true" aria-labelledby="modalAgentName">
    <div class="modal-content">
      <div class="modal-header">
        <div class="modal-title-group">
          <img id="modalAgentAvatar" src="/logo.png" alt="Avatar agent" style="width:48px; height:48px; border-radius:50%; border:2px solid var(--accent-cyan); box-shadow:0 0 14px rgba(0,242,254,0.35); object-fit:cover; flex-shrink:0; background:#090d16;">
          <div>
            <h2 id="modalAgentName" class="modal-title">agent-name</h2>
            <div style="font-size:0.75rem; color:var(--text-muted);" id="modalAgentDesc">Description de l'agent</div>
          </div>
          <span id="modalModelBadge" class="badge-pill mono" style="background:rgba(56,189,248,0.15); color:#38bdf8; border:1px solid rgba(56,189,248,0.3); margin-left:0.5rem;">modèle</span>
        </div>
        <button id="modalCloseBtn" class="modal-close" aria-label="Fermer la modal">&times;</button>
      </div>

      <div class="modal-tabs">
        <button class="modal-tab active" data-tab="tab-prompt">📝 Instructions (Prompt Système)</button>
        <button class="modal-tab" data-tab="tab-json">📦 Configuration JSON (Export IDE)</button>
        <button class="modal-tab" data-tab="tab-params">⚙️ Paramètres & MCP</button>
      </div>

      <div class="modal-body">
        <!-- Tab 1: System Prompt / Instructions -->
        <div id="tab-prompt" class="modal-section active">
          <div id="modalMissionSummary" style="margin-bottom:0.85rem; background:linear-gradient(135deg, rgba(0,242,254,0.06), rgba(139,92,246,0.06)); border:1px solid rgba(0,242,254,0.22); border-radius:8px; padding:0.75rem 0.9rem; font-size:0.84rem; line-height:1.5; color:#e2e8f0;"></div>
          <div style="display:flex; justify-content:space-between; align-items:center; margin-bottom:0.6rem;">
            <span style="font-size:0.8rem; color:var(--text-muted); font-weight:600;">Directives & Règles de comportement de l'agent :</span>
            <button id="btnCopyPrompt" class="btn-copy" style="padding:0.25rem 0.6rem; font-size:0.75rem;">📋 Copier les Instructions</button>
          </div>
          <div id="modalPromptContent" class="prompt-box">Chargement des instructions...</div>
        </div>

        <!-- Tab 2: Export JSON -->
        <div id="tab-json" class="modal-section">
          <div style="display:flex; justify-content:space-between; align-items:center; margin-bottom:0.6rem;">
            <span style="font-size:0.8rem; color:var(--text-muted); font-weight:600;">Spécification JSON complète (export / modification dans votre IDE) :</span>
            <div style="display:flex; gap:0.5rem;">
              <button id="btnCopyJsonTab" class="btn-copy" style="padding:0.25rem 0.6rem; font-size:0.75rem;">📋 Copier JSON</button>
              <button id="btnDownloadJsonTab" class="btn-export" style="padding:0.25rem 0.6rem; font-size:0.75rem;">📥 Télécharger .json</button>
            </div>
          </div>
          <pre id="modalJsonContent" class="json-code-box">{}</pre>
        </div>

        <!-- Tab 3: Parameters & Tools -->
        <div id="tab-params" class="modal-section">
          <div class="meta-grid">
            <div class="meta-card">
              <div class="label">Modèle LLM</div>
              <div class="value mono" id="metaModel">--</div>
            </div>
            <div class="meta-card">
              <div class="label">Itérations Max (Loop Guard)</div>
              <div class="value mono" id="metaMaxIterations">--</div>
            </div>
            <div class="meta-card">
              <div class="label">Runs / Exécutions</div>
              <div class="value mono" id="metaRuns">--</div>
            </div>
            <div class="meta-card">
              <div class="label">Taux de Réussite</div>
              <div class="value mono" id="metaSuccessRate">--</div>
            </div>
          </div>

          <div style="margin-bottom:1rem;">
            <div style="font-size:0.75rem; text-transform:uppercase; letter-spacing:0.05em; color:var(--text-muted); margin-bottom:0.4rem;">Serveurs & Outils MCP</div>
            <div id="metaMcpServers" style="background:#030712; border:1px solid rgba(255,255,255,0.08); border-radius:6px; padding:0.75rem; font-size:0.8rem;"></div>
          </div>

          <div style="margin-bottom:1rem;">
            <div style="font-size:0.75rem; text-transform:uppercase; letter-spacing:0.05em; color:var(--text-muted); margin-bottom:0.4rem;">📚 Dépôts Git (Mémoire, Compétences & Pouvoirs)</div>
            <div id="metaGitRepos" style="background:#030712; border:1px solid rgba(255,255,255,0.08); border-radius:6px; padding:0.75rem; font-size:0.8rem;"></div>
          </div>

          <div>
            <div style="font-size:0.75rem; text-transform:uppercase; letter-spacing:0.05em; color:var(--text-muted); margin-bottom:0.4rem;">Variables d'environnement</div>
            <div id="metaEnvVars" class="mono" style="background:#030712; border:1px solid rgba(255,255,255,0.08); border-radius:6px; padding:0.75rem; font-size:0.75rem; color:#94a3b8; white-space:pre-wrap;"></div>
          </div>
        </div>
      </div>

      <div class="modal-footer">
        <div class="modal-actions-left">
          <button id="btnCopyInstructionsFooter" class="btn-copy">📋 Copier les Instructions</button>
          <button id="btnCopyJsonFooter" class="btn-copy">📋 Copier la Config JSON</button>
          <button id="btnDownloadJsonFooter" class="btn-export">📥 Télécharger JSON</button>
        </div>
        <button id="btnCloseModalFooter" class="btn-close-modal">Fermer</button>
      </div>
    </div>
  </div>

  <script>
    let refreshTimer = null;

    async function fetchStats() {
      try {
        const resp = await fetch('/api/dashboard/stats');
        if (resp.status === 401) {
          window.location.href = '/login';
          return;
        }
        if (!resp.ok) throw new Error('HTTP ' + resp.status);
        const data = await resp.json();
        renderDashboard(data);
      } catch (err) {
        console.error('Erreur récupération stats:', err);
        const statusText = document.getElementById('statusText');
        const statusBadge = document.getElementById('statusBadge');
        if (statusText && statusBadge) {
          statusText.textContent = 'Erreur synchronisation';
          statusBadge.style.color = 'var(--ruby)';
          statusBadge.style.borderColor = 'rgba(244, 63, 94, 0.3)';
          statusBadge.style.background = 'rgba(244, 63, 94, 0.1)';
        }
      }
    }

    function renderDashboard(data) {
      // 1. Status & Header
      const statusText = document.getElementById('statusText');
      const statusBadge = document.getElementById('statusBadge');
      if (data.status && data.status.k8s_connected) {
        statusText.textContent = 'K8s Connecté (' + data.status.namespace + ')';
        statusBadge.style.color = 'var(--emerald)';
        statusBadge.style.borderColor = 'rgba(16, 185, 129, 0.3)';
        statusBadge.style.background = 'rgba(16, 185, 129, 0.1)';
      } else {
        statusText.textContent = data.status.mode || 'Mode Autonome';
        statusBadge.style.color = 'var(--amber)';
        statusBadge.style.borderColor = 'rgba(245, 158, 11, 0.3)';
        statusBadge.style.background = 'rgba(245, 158, 11, 0.1)';
      }

      // 2. KPIs
      document.getElementById('kpiRequestsTotal').textContent = data.requests_total || 0;
      document.getElementById('kpiRequestsSuccess').textContent = (data.requests_success || 0) + ' succès';
      document.getElementById('kpiRequestsFailed').textContent = (data.requests_failed || 0) + ' échecs';

      document.getElementById('kpiAgentsSpawned').textContent = data.agents_spawned_total || 0;
      document.getElementById('kpiAgentsRunning').textContent = (data.agents_running || 0) + ' actifs';
      document.getElementById('kpiAgentsCompleted').textContent = (data.agents_succeeded || 0) + ' terminés';

      const successRate = Math.round(data.global_success_rate || 100);
      document.getElementById('kpiSuccessRate').textContent = successRate + '%';
      
      const gaugeFill = document.getElementById('gaugeFill');
      const offset = 100 - successRate;
      gaugeFill.setAttribute('stroke-dashoffset', offset);
      if (successRate >= 90) {
        gaugeFill.style.stroke = 'var(--emerald)';
      } else if (successRate >= 70) {
        gaugeFill.style.stroke = 'var(--amber)';
      } else {
        gaugeFill.style.stroke = 'var(--ruby)';
      }

      document.getElementById('kpiUptime').textContent = data.uptime_formatted || '--';
      document.getElementById('kpiNamespace').textContent = 'Namespace: ' + (data.status.namespace || 'amaraki');

      // 3. Agents Table
      renderAgentsTable(data.agents || []);

      // 4. Executions Table
      renderExecutionsTable(data.recent_executions || []);

      // 5. Models Breakdown
      renderModels(data.models || []);

      // 6. Tools Breakdown
      renderTools(data.tools || []);
    }

    function getAgentAvatarUrl(name) {
      return '/agents/avatars/' + encodeURIComponent(name || 'default');
    }

    function buildAgentMissionSummary(agent) {
      const parts = [];
      if (agent.description && agent.description.trim()) {
        parts.push(agent.description.trim().replace(/\.$/, '') + '.');
      } else if (agent.system_prompt && agent.system_prompt.trim()) {
        const firstLine = agent.system_prompt.trim().split('\n').find(l => l.trim() && !l.trim().startsWith('#')) || '';
        if (firstLine) parts.push(firstLine.trim().slice(0, 220) + '.');
      } else {
        parts.push('Agent autonome Section 9 opérant sur le cluster jo3.');
      }

      const engine = agent.engine || 'opencode';
      const model = agent.model || 'par défaut';
      parts.push('Exécution via ' + engine + ' (' + model + ').');

      const tools = agent.tools_exposed || (agent.mcp_servers || []).map(s => s.name);
      if (tools && tools.length > 0) {
        parts.push('Outils & MCP : ' + tools.join(', ') + '.');
      }

      const skills = agent.raw_skills || agent.skills || [];
      if (skills.length > 0) {
        parts.push('Skills actifs : ' + skills.join(', ') + '.');
      }

      const repos = agent.git_repos || [];
      if (repos.length > 0) {
        const rw = repos.filter(r => r.writable).map(r => r.name);
        const ro = repos.filter(r => !r.writable).map(r => r.name);
        const repoBits = [];
        if (rw.length > 0) repoBits.push('écriture sur ' + rw.join(', '));
        if (ro.length > 0) repoBits.push('lecture sur ' + ro.join(', '));
        parts.push('Accès Git : ' + repoBits.join(' · ') + '.');
      }

      return parts.join(' ');
    }

    function renderAgentsTable(agents) {
      const tbody = document.getElementById('agentsTableBody');
      tbody.replaceChildren();

      document.getElementById('agentsCount').textContent = agents.length + ' agents configurés';

      if (agents.length === 0) {
        const tr = document.createElement('tr');
        const td = document.createElement('td');
        td.colSpan = 7;
        td.style.textAlign = 'center';
        td.style.color = 'var(--text-muted)';
        td.textContent = 'Aucun agent configuré pour le moment.';
        tr.appendChild(td);
        tbody.appendChild(tr);
        return;
      }

      agents.forEach(agent => {
        const tr = document.createElement('tr');
        tr.className = 'agent-row';
        tr.title = 'Cliquez pour afficher les instructions et exporter la configuration JSON de ' + agent.name;
        tr.addEventListener('click', () => openAgentModal(agent));

        // Name
        const tdName = document.createElement('td');
        tdName.style.fontWeight = '600';
        
        const nameWrapper = document.createElement('div');
        nameWrapper.style.display = 'flex';
        nameWrapper.style.alignItems = 'center';
        nameWrapper.style.gap = '0.55rem';

        const avatarImg = document.createElement('img');
        avatarImg.src = getAgentAvatarUrl(agent.name);
        avatarImg.alt = agent.name;
        avatarImg.style.cssText = 'width:28px; height:28px; border-radius:50%; border:1.5px solid rgba(0,242,254,0.55); object-fit:cover; flex-shrink:0; background:#090d16;';
        nameWrapper.appendChild(avatarImg);

        const nameSpan = document.createElement('span');
        nameSpan.textContent = agent.name;
        nameWrapper.appendChild(nameSpan);

        const inspectPill = document.createElement('span');
        inspectPill.className = 'badge-pill';
        inspectPill.style.background = 'rgba(0, 242, 254, 0.1)';
        inspectPill.style.color = 'var(--accent-cyan)';
        inspectPill.style.border = '1px solid rgba(0, 242, 254, 0.25)';
        inspectPill.style.fontSize = '0.68rem';
        inspectPill.style.cursor = 'pointer';
        inspectPill.textContent = 'Détails & JSON ↗';
        nameWrapper.appendChild(inspectPill);

        tdName.appendChild(nameWrapper);
        tr.appendChild(tdName);

        // Model
        const tdModel = document.createElement('td');
        tdModel.className = 'mono';
        tdModel.style.color = '#38bdf8';
        tdModel.textContent = agent.model;
        tr.appendChild(tdModel);

        // Tools
        const tdTools = document.createElement('td');
        if (agent.tools_exposed && agent.tools_exposed.length > 0) {
          agent.tools_exposed.forEach(tool => {
            const span = document.createElement('span');
            span.className = 'tool-tag';
            span.textContent = tool;
            tdTools.appendChild(span);
          });
        } else {
          tdTools.textContent = 'Aucun';
          tdTools.style.color = 'var(--text-muted)';
        }
        tr.appendChild(tdTools);

        // Runs
        const tdRuns = document.createElement('td');
        tdRuns.textContent = agent.total_runs;
        tr.appendChild(tdRuns);

        // Success / Failures
        const tdSuccess = document.createElement('td');
        tdSuccess.textContent = agent.success_count + ' / ' + agent.failure_count;
        tr.appendChild(tdSuccess);

        // Rate
        const tdRate = document.createElement('td');
        const completed = agent.success_count + agent.failure_count;
        const rate = completed === 0 ? 100 : Math.round((agent.success_count / completed) * 100);
        const rateBadge = document.createElement('span');
        rateBadge.className = 'badge-pill ' + (rate >= 80 ? 'badge-succeeded' : rate >= 50 ? 'badge-running' : 'badge-failed');
        rateBadge.textContent = rate + '%';
        tdRate.appendChild(rateBadge);
        tr.appendChild(tdRate);

        // Avg Duration
        const tdDur = document.createElement('td');
        const avg = completed === 0 ? 0 : (agent.total_duration_secs / completed).toFixed(1);
        tdDur.className = 'mono';
        tdDur.textContent = avg + 's';
        tr.appendChild(tdDur);

        tbody.appendChild(tr);
      });
    }

    function formatDurationSecs(secs) {
      if (secs == null || Number.isNaN(secs) || secs < 0) return '--';
      if (secs < 60) return secs.toFixed(1) + 's';
      const total = Math.floor(secs);
      const h = Math.floor(total / 3600);
      const m = Math.floor((total % 3600) / 60);
      const s = total % 60;
      if (h > 0) return h + 'h ' + String(m).padStart(2, '0') + 'm ' + String(s).padStart(2, '0') + 's';
      return m + 'm ' + String(s).padStart(2, '0') + 's';
    }

    function formatExecutionDuration(exec) {
      if (exec.duration_secs != null) {
        return formatDurationSecs(exec.duration_secs);
      }
      if (exec.status === 'running' && exec.started_at) {
        const startedMs = new Date(exec.started_at).getTime();
        if (!Number.isNaN(startedMs)) {
          const elapsed = Math.max(0, (Date.now() - startedMs) / 1000);
          return formatDurationSecs(elapsed) + ' (en cours)';
        }
      }
      return exec.status === 'running' ? 'en cours' : '--';
    }

    function createTokenCell(tokenUsage, field) {
      const td = document.createElement('td');
      td.className = 'mono';
      if (tokenUsage && tokenUsage.available && typeof tokenUsage[field] === 'number') {
        td.textContent = tokenUsage[field].toLocaleString('fr-FR');
      } else {
        td.style.color = 'var(--text-muted)';
        td.textContent = '--';
        td.title = 'Télémétrie OpenObserve indisponible';
      }
      return td;
    }

    function renderExecutionsTable(executions) {
      const tbody = document.getElementById('executionsTableBody');
      tbody.replaceChildren();

      document.getElementById('jobsCount').textContent = executions.length + ' jobs';

      if (executions.length === 0) {
        const tr = document.createElement('tr');
        const td = document.createElement('td');
        td.colSpan = 8;
        td.style.textAlign = 'center';
        td.style.color = 'var(--text-muted)';
        td.textContent = 'Aucun job enregistré.';
        tr.appendChild(td);
        tbody.appendChild(tr);
        return;
      }

      executions.forEach(exec => {
        const tr = document.createElement('tr');

        // ID
        const tdId = document.createElement('td');
        tdId.className = 'mono';
        tdId.style.color = '#94a3b8';
        tdId.textContent = exec.id;
        tr.appendChild(tdId);

        // Agent
        const tdAgent = document.createElement('td');
        tdAgent.style.fontWeight = '600';
        tdAgent.textContent = exec.agent_name;
        tr.appendChild(tdAgent);

        // Channel
        const tdChan = document.createElement('td');
        tdChan.className = 'mono';
        tdChan.textContent = exec.channel;
        tr.appendChild(tdChan);

        // Status
        const tdStatus = document.createElement('td');
        const statusSpan = document.createElement('span');
        statusSpan.className = 'badge-pill badge-' + exec.status;
        statusSpan.textContent = exec.status.toUpperCase();
        tdStatus.appendChild(statusSpan);
        tr.appendChild(tdStatus);

        // Duration
        const tdDur = document.createElement('td');
        tdDur.className = 'mono';
        tdDur.textContent = formatExecutionDuration(exec);
        tr.appendChild(tdDur);

        // Input / Output Tokens
        tr.appendChild(createTokenCell(exec.token_usage, 'input_tokens'));
        tr.appendChild(createTokenCell(exec.token_usage, 'output_tokens'));

        // Time
        const tdTime = document.createElement('td');
        tdTime.className = 'mono';
        tdTime.style.color = 'var(--text-muted)';
        const date = new Date(exec.started_at);
        tdTime.textContent = date.toLocaleTimeString();
        tr.appendChild(tdTime);

        tbody.appendChild(tr);
      });
    }

    function renderModels(models) {
      const container = document.getElementById('modelsContainer');
      container.replaceChildren();

      if (models.length === 0) {
        const p = document.createElement('p');
        p.style.color = 'var(--text-muted)';
        p.style.fontSize = '0.85rem';
        p.textContent = 'Aucun modèle consommé pour le moment.';
        container.appendChild(p);
        return;
      }

      const totalInvocations = models.reduce((acc, m) => acc + m.invocations, 0) || 1;

      models.forEach(model => {
        const div = document.createElement('div');
        div.className = 'bar-item';

        const info = document.createElement('div');
        info.className = 'bar-info';
        
        const titleSpan = document.createElement('span');
        titleSpan.className = 'mono';
        titleSpan.style.color = '#fff';
        titleSpan.textContent = model.model;

        const countSpan = document.createElement('span');
        countSpan.className = 'mono';
        countSpan.style.color = 'var(--accent-cyan)';
        countSpan.textContent = model.invocations + ' appel(s)';

        info.appendChild(titleSpan);
        info.appendChild(countSpan);

        const track = document.createElement('div');
        track.className = 'bar-track';
        const prog = document.createElement('div');
        prog.className = 'bar-progress';
        const pct = Math.round((model.invocations / totalInvocations) * 100);
        prog.style.width = pct + '%';
        track.appendChild(prog);

        div.appendChild(info);
        div.appendChild(track);
        container.appendChild(div);
      });
    }

    function renderTools(tools) {
      const container = document.getElementById('toolsContainer');
      container.replaceChildren();

      if (tools.length === 0) {
        const p = document.createElement('p');
        p.style.color = 'var(--text-muted)';
        p.style.fontSize = '0.85rem';
        p.textContent = 'Aucun outil MCP détecté.';
        container.appendChild(p);
        return;
      }

      tools.forEach(tool => {
        const div = document.createElement('div');
        div.style.padding = '0.65rem';
        div.style.marginBottom = '0.5rem';
        div.style.background = 'rgba(255,255,255,0.02)';
        div.style.border = '1px solid rgba(255,255,255,0.05)';
        div.style.borderRadius = '6px';
        div.style.display = 'flex';
        div.style.alignItems = 'center';
        div.style.justifyContent = 'space-between';

        const left = document.createElement('div');
        const name = document.createElement('div');
        name.style.fontWeight = '600';
        name.style.fontSize = '0.85rem';
        name.textContent = '🔧 ' + tool.tool_name;

        const sub = document.createElement('div');
        sub.style.fontSize = '0.72rem';
        sub.style.color = 'var(--text-muted)';
        sub.textContent = 'Agents: ' + (tool.agents.join(', ') || 'Tous');

        left.appendChild(name);
        left.appendChild(sub);

        const badge = document.createElement('span');
        badge.className = 'mono';
        badge.style.fontSize = '0.78rem';
        badge.style.color = 'var(--accent-purple)';
        badge.textContent = tool.invocations + ' appel(s)';

        div.appendChild(left);
        div.appendChild(badge);
        container.appendChild(div);
      });
    }

    function copySnippet(text) {
      navigator.clipboard.writeText(text).then(() => {
        alert('Copié dans le presse-papier !');
      });
    }

    // Refresh control
    const refreshSelect = document.getElementById('refreshInterval');
    const refreshBtn = document.getElementById('refreshBtn');

    function setupRefresh() {
      if (refreshTimer) clearInterval(refreshTimer);
      const val = parseInt(refreshSelect.value, 10);
      if (val > 0) {
        refreshTimer = setInterval(fetchStats, val);
      }
    }

    refreshSelect.addEventListener('change', setupRefresh);
    refreshBtn.addEventListener('click', fetchStats);

    // Logout
    document.getElementById('logoutBtn').addEventListener('click', async () => {
      await fetch('/api/auth/logout', { method: 'POST' });
      window.location.href = '/login';
    });

    // Modal & JSON Export Logic
    let currentSelectedAgent = null;

    function openAgentModal(agent) {
      currentSelectedAgent = agent;
      document.getElementById('modalAgentAvatar').src = getAgentAvatarUrl(agent.name);
      document.getElementById('modalAgentAvatar').alt = agent.name;
      document.getElementById('modalAgentName').textContent = agent.name;
      document.getElementById('modalAgentDesc').textContent = agent.description || 'Agent spécialisé Section 9';
      document.getElementById('modalMissionSummary').textContent = '📋 Résumé : ' + buildAgentMissionSummary(agent);
      document.getElementById('modalModelBadge').textContent = agent.model;

      // Instructions / System prompt
      const promptEl = document.getElementById('modalPromptContent');
      if (agent.system_prompt && agent.system_prompt.trim().length > 0) {
        promptEl.textContent = agent.system_prompt;
        promptEl.style.color = '#e2e8f0';
        promptEl.style.fontStyle = 'normal';
      } else {
        promptEl.textContent = "Aucune instruction personnalisée spécifiée (l'agent s'exécute avec les directives système par défaut).";
        promptEl.style.color = 'var(--text-muted)';
        promptEl.style.fontStyle = 'italic';
      }

      // JSON Configuration export for IDE
      const exportData = {
        name: agent.name,
        description: agent.description,
        model: agent.model,
        system_prompt: agent.system_prompt || null,
        mcp_servers: agent.mcp_servers || [],
        max_iterations: agent.max_iterations || 10,
        env: agent.env || {},
        tools_exposed: agent.tools_exposed || [],
        skills: agent.skills || [],
        git_repos: agent.git_repos || []
      };

      const jsonString = JSON.stringify(exportData, null, 2);
      document.getElementById('modalJsonContent').textContent = jsonString;

      // Parameters
      document.getElementById('metaModel').textContent = agent.model;
      document.getElementById('metaMaxIterations').textContent = (agent.max_iterations || 10) + ' étapes max';
      document.getElementById('metaRuns').textContent = agent.total_runs + ' (Succès: ' + agent.success_count + ', Échecs: ' + agent.failure_count + ')';
      
      const completed = agent.success_count + agent.failure_count;
      const rate = completed === 0 ? 100 : Math.round((agent.success_count / completed) * 100);
      document.getElementById('metaSuccessRate').textContent = rate + '%';

      // MCP Servers
      const mcpEl = document.getElementById('metaMcpServers');
      mcpEl.replaceChildren();
      if (agent.mcp_servers && agent.mcp_servers.length > 0) {
        agent.mcp_servers.forEach(srv => {
          const srvDiv = document.createElement('div');
          srvDiv.style.marginBottom = '0.5rem';
          const cmdArgs = srv.args && srv.args.length > 0 ? ' ' + srv.args.join(' ') : '';
          srvDiv.innerHTML = '<strong style="color:var(--accent-cyan);">' + srv.name + '</strong>: <span class="mono">' + srv.command + cmdArgs + '</span>';
          mcpEl.appendChild(srvDiv);
        });
      } else if (agent.tools_exposed && agent.tools_exposed.length > 0) {
        mcpEl.textContent = 'Outils déclarés: ' + agent.tools_exposed.join(', ');
      } else {
        mcpEl.textContent = 'Aucun serveur MCP configuré.';
      }

      // Git Repos (Memory & Powers)
      const gitEl = document.getElementById('metaGitRepos');
      gitEl.replaceChildren();
      if (agent.git_repos && agent.git_repos.length > 0) {
        agent.git_repos.forEach(repo => {
          const repoDiv = document.createElement('div');
          repoDiv.style.marginBottom = '0.5rem';
          const modeBadge = repo.writable ? '<span class="badge-pill badge-running" style="font-size:0.65rem; margin-left:0.4rem;">LECTURE / ÉCRITURE (PUSH)</span>' : '<span class="badge-pill" style="font-size:0.65rem; margin-left:0.4rem; background:rgba(255,255,255,0.08); color:var(--text-muted);">LECTURE SEULE</span>';
          const branch = repo.branch || 'main';
          const relPath = repo.path || repo.name || 'root';
          repoDiv.innerHTML = '<div><strong style="color:var(--accent-cyan);">' + (repo.name || 'repo') + '</strong>' + modeBadge + '</div><div class="mono" style="font-size:0.75rem; color:#94a3b8; word-break:break-all;">' + repo.url + ' @ ' + branch + ' &rarr; /workspace/' + relPath + '</div>';
          gitEl.appendChild(repoDiv);
        });
      } else {
        gitEl.textContent = 'Aucun dépôt Git externe attaché (mémoire volatile).';
      }

      // Env vars
      const envEl = document.getElementById('metaEnvVars');
      const envKeys = agent.env ? Object.keys(agent.env) : [];
      if (envKeys.length > 0) {
        envEl.textContent = envKeys.map(k => k + ' = ' + agent.env[k]).join('\n');
      } else {
        envEl.textContent = 'Aucune variable d\'environnement spécifique.';
      }

      // Switch to first tab
      switchModalTab('tab-prompt');

      // Open overlay
      document.getElementById('agentModal').classList.add('active');
    }

    function closeAgentModal() {
      document.getElementById('agentModal').classList.remove('active');
    }

    function switchModalTab(tabId) {
      document.querySelectorAll('.modal-tab').forEach(b => {
        b.classList.toggle('active', b.getAttribute('data-tab') === tabId);
      });
      document.querySelectorAll('.modal-section').forEach(sec => {
        sec.classList.toggle('active', sec.id === tabId);
      });
    }

    function copyTextWithFeedback(button, text, successLabel) {
      if (!text) return;
      navigator.clipboard.writeText(text).then(() => {
        const orig = button.textContent;
        button.textContent = '✓ ' + (successLabel || 'Copié !');
        button.style.borderColor = 'var(--emerald)';
        button.style.color = 'var(--emerald)';
        setTimeout(() => {
          button.textContent = orig;
          button.style.borderColor = '';
          button.style.color = '';
        }, 2000);
      }).catch(err => {
        console.error('Erreur copie:', err);
        alert('Impossible de copier dans le presse-papier.');
      });
    }

    function downloadAgentJson(agent) {
      if (!agent) return;
      const exportData = {
        name: agent.name,
        description: agent.description,
        model: agent.model,
        system_prompt: agent.system_prompt || null,
        mcp_servers: agent.mcp_servers || [],
        max_iterations: agent.max_iterations || 10,
        env: agent.env || {},
        tools_exposed: agent.tools_exposed || []
      };
      const jsonStr = JSON.stringify(exportData, null, 2);
      const blob = new Blob([jsonStr], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = agent.name + '-config.json';
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      URL.revokeObjectURL(url);
    }

    // Modal Events Setup
    document.getElementById('modalCloseBtn').addEventListener('click', closeAgentModal);
    document.getElementById('btnCloseModalFooter').addEventListener('click', closeAgentModal);
    document.getElementById('agentModal').addEventListener('click', (e) => {
      if (e.target.id === 'agentModal') closeAgentModal();
    });
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') closeAgentModal();
    });

    document.querySelectorAll('.modal-tab').forEach(btn => {
      btn.addEventListener('click', () => switchModalTab(btn.getAttribute('data-tab')));
    });

    document.getElementById('btnCopyPrompt').addEventListener('click', function() {
      if (currentSelectedAgent) {
        copyTextWithFeedback(this, currentSelectedAgent.system_prompt || '', 'Instructions Copiées');
      }
    });
    document.getElementById('btnCopyInstructionsFooter').addEventListener('click', function() {
      if (currentSelectedAgent) {
        copyTextWithFeedback(this, currentSelectedAgent.system_prompt || '', 'Instructions Copiées');
      }
    });

    document.getElementById('btnCopyJsonTab').addEventListener('click', function() {
      const code = document.getElementById('modalJsonContent').textContent;
      copyTextWithFeedback(this, code, 'JSON Copié');
    });
    document.getElementById('btnCopyJsonFooter').addEventListener('click', function() {
      const code = document.getElementById('modalJsonContent').textContent;
      copyTextWithFeedback(this, code, 'JSON Copié');
    });

    document.getElementById('btnDownloadJsonTab').addEventListener('click', function() {
      if (currentSelectedAgent) downloadAgentJson(currentSelectedAgent);
    });
    document.getElementById('btnDownloadJsonFooter').addEventListener('click', function() {
      if (currentSelectedAgent) downloadAgentJson(currentSelectedAgent);
    });

    // Initial load
    fetchStats();
    setupRefresh();

    // =========================================================================
    // Capabilities & GitOps Config Portal (Issue #28)
    // =========================================================================
    let capAgentsData = [];
    let capKnownRepos = [];
    let capSelectedAgent = null;
    let capDraftSkills = [];
    let capDraftRepos = [];

    document.querySelectorAll('.main-nav-tab').forEach(btn => {
      btn.addEventListener('click', () => {
        const viewId = btn.getAttribute('data-view');
        document.querySelectorAll('.main-nav-tab').forEach(b => b.classList.toggle('active', b === btn));
        document.querySelectorAll('.view-section').forEach(sec => sec.classList.toggle('active', sec.id === viewId));
        if (viewId === 'view-capabilities' && capAgentsData.length === 0) {
          loadCapabilitiesData();
        }
        if (viewId === 'view-memories' && memAgentsData.length === 0) {
          loadMemoriesList(false);
        }
      });
    });

    async function loadCapabilitiesData() {
      const listEl = document.getElementById('capAgentList');
      try {
        const resp = await fetch('/api/agents/capabilities');
        if (!resp.ok) throw new Error('HTTP ' + resp.status);
        const data = await resp.json();
        capAgentsData = data.agents || [];
        capKnownRepos = data.known_git_repos || [];
        renderCapAgentList();
        if (capSelectedAgent) {
          const updated = capAgentsData.find(a => a.name === capSelectedAgent.name);
          if (updated) selectCapAgent(updated);
        } else if (capAgentsData.length > 0) {
          selectCapAgent(capAgentsData[0]);
        }
      } catch (e) {
        listEl.textContent = 'Erreur chargement capacités: ' + e.message;
      }
    }

    function renderCapAgentList() {
      const listEl = document.getElementById('capAgentList');
      const filter = (document.getElementById('capAgentFilter').value || '').toLowerCase();
      listEl.replaceChildren();
      const filtered = capAgentsData.filter(a => a.name.toLowerCase().includes(filter));
      if (filtered.length === 0) {
        const p = document.createElement('p');
        p.style.cssText = 'color:var(--text-muted); font-size:0.82rem;';
        p.textContent = 'Aucun agent trouvé.';
        listEl.appendChild(p);
        return;
      }
      filtered.forEach(agent => {
        const div = document.createElement('div');
        div.className = 'cap-agent-item' + (capSelectedAgent && capSelectedAgent.name === agent.name ? ' active' : '');
        div.style.cssText = 'display:flex; align-items:center; gap:0.65rem;';
        const av = document.createElement('img');
        av.src = getAgentAvatarUrl(agent.name);
        av.alt = agent.name;
        av.style.cssText = 'width:34px; height:34px; border-radius:50%; border:1.5px solid rgba(0,242,254,0.55); object-fit:cover; flex-shrink:0; background:#090d16;';
        const info = document.createElement('div');
        info.style.cssText = 'min-width:0; flex:1;';
        const title = document.createElement('div');
        title.style.cssText = 'font-weight:700; font-size:0.86rem; color:#fff; white-space:nowrap; overflow:hidden; text-overflow:ellipsis;';
        title.textContent = agent.name;
        const meta = document.createElement('div');
        meta.style.cssText = 'font-size:0.72rem; color:var(--text-muted); margin-top:0.15rem;';
        meta.textContent = (agent.engine || 'opencode') + ' · ' + (agent.git_repos || []).length + ' gits · ' + (agent.raw_skills || []).length + ' skills';
        info.appendChild(title);
        info.appendChild(meta);
        div.appendChild(av);
        div.appendChild(info);
        div.addEventListener('click', () => selectCapAgent(agent));
        listEl.appendChild(div);
      });
    }

    function selectCapAgent(agent) {
      capSelectedAgent = agent;
      capDraftSkills = [...(agent.raw_skills || [])];
      capDraftRepos = JSON.parse(JSON.stringify(agent.git_repos || []));
      renderCapAgentList();

      document.getElementById('capEmptyState').style.display = 'none';
      document.getElementById('capDetailContent').style.display = 'block';
      document.getElementById('capDiffPreview').style.display = 'none';
      document.getElementById('capGitOpsStatus').textContent = '';

      document.getElementById('capAgentAvatar').src = getAgentAvatarUrl(agent.name);
      document.getElementById('capAgentAvatar').alt = agent.name;
      document.getElementById('capAgentName').textContent = agent.name;
      document.getElementById('capAgentDesc').textContent = agent.description || '';
      document.getElementById('capMissionSummary').textContent = buildAgentMissionSummary(agent);
      document.getElementById('capEngineBadge').textContent = agent.engine || 'opencode';
      document.getElementById('capModelBadge').textContent = agent.model || '';
      document.getElementById('capCfgEngine').textContent = agent.engine || 'opencode';
      document.getElementById('capCfgModel').textContent = agent.model || '--';
      document.getElementById('capCfgThinking').textContent = agent.thinking || 'Medium';
      document.getElementById('capCfgMaxIter').textContent = agent.max_iterations || 10;
      document.getElementById('capCfgDeadline').textContent = agent.active_deadline_seconds || 3600;
      document.getElementById('capCfgMcpCount').textContent = (agent.mcp_servers || []).length;

      // Memory box
      const memBox = document.getElementById('capMemoryBox');
      memBox.replaceChildren();
      const mem = agent.memory || {};
      const wikiCard = document.createElement('div');
      wikiCard.style.cssText = 'background:#030712; padding:0.65rem; border-radius:6px; border:1px solid rgba(255,255,255,0.06);';
      const wikiTitle = document.createElement('div');
      wikiTitle.style.cssText = 'font-weight:700; color:var(--accent-cyan); margin-bottom:0.25rem;';
      wikiTitle.textContent = '📖 Wiki (amaraki-agent-memory): ' + (mem.wiki_repo_attached ? (mem.wiki_writable ? 'LECTURE/ÉCRITURE' : 'LECTURE SEULE') : 'NON ATTACHÉ');
      const wikiPath = document.createElement('div');
      wikiPath.className = 'mono';
      wikiPath.style.cssText = 'font-size:0.74rem; color:#94a3b8; word-break:break-all;';
      wikiPath.textContent = mem.wiki_path || ('~/workspace/wiki/agents/' + agent.name + '/memory.md');
      wikiCard.appendChild(wikiTitle);
      wikiCard.appendChild(wikiPath);

      const mnemCard = document.createElement('div');
      mnemCard.style.cssText = 'background:#030712; padding:0.65rem; border-radius:6px; border:1px solid rgba(255,255,255,0.06);';
      const mnemTitle = document.createElement('div');
      mnemTitle.style.cssText = 'font-weight:700; color:#c4b5fd; margin-bottom:0.25rem;';
      mnemTitle.textContent = '🧬 Mnemosyne: ' + (mem.mnemosyne_reachable ? (mem.mnemosyne_registered ? 'ENREGISTRÉ' : 'DISPONIBLE (non enregistré)') : 'HORS LIGNE / LOCAL');
      const mnemSub = document.createElement('div');
      mnemSub.className = 'mono';
      mnemSub.style.cssText = 'font-size:0.74rem; color:#94a3b8;';
      mnemSub.textContent = 'Sensibilité: ' + (mem.mnemosyne_sensitivity || 'internal') + (mem.mnemosyne_capabilities && mem.mnemosyne_capabilities.length ? ' · Caps: ' + mem.mnemosyne_capabilities.join(', ') : '');
      mnemCard.appendChild(mnemTitle);
      mnemCard.appendChild(mnemSub);
      memBox.appendChild(wikiCard);
      memBox.appendChild(mnemCard);

      // MCP & Prompt details
      const mcpDetails = document.getElementById('capMcpDetails');
      mcpDetails.replaceChildren();
      if (agent.mcp_servers && agent.mcp_servers.length > 0) {
        agent.mcp_servers.forEach(s => {
          const d = document.createElement('div');
          d.className = 'mono';
          d.textContent = '• ' + s.name + ' (' + (s.server_type || 'local') + ') ' + (s.url || s.command || '');
          mcpDetails.appendChild(d);
        });
      } else {
        mcpDetails.textContent = 'Aucun serveur MCP configuré.';
      }
      document.getElementById('capPromptPreview').textContent = agent.system_prompt || 'Aucun systemPrompt personnalisé.';

      renderCapGitRepos();
      renderCapActiveSkills();
    }

    function renderCapGitRepos() {
      const container = document.getElementById('capGitReposList');
      container.replaceChildren();

      // Merge known repos + any custom repos currently on the agent
      const allRepos = [...capKnownRepos];
      capDraftRepos.forEach(dr => {
        if (!allRepos.some(kr => kr.url === dr.url)) {
          allRepos.push({
            name: dr.name || dr.url.split('/').pop().replace('.git', ''),
            url: dr.url,
            default_branch: dr.branch || 'main',
            default_path: dr.path || dr.name || 'repo',
            description: 'Dépôt personnalisé'
          });
        }
      });

      allRepos.forEach(kr => {
        const existingIdx = capDraftRepos.findIndex(r => r.url === kr.url);
        const isAttached = existingIdx >= 0;
        const attachedObj = isAttached ? capDraftRepos[existingIdx] : null;

        const row = document.createElement('div');
        row.className = 'git-repo-row';

        const chkActive = document.createElement('input');
        chkActive.type = 'checkbox';
        chkActive.checked = isAttached;
        chkActive.title = 'Activer ce dépôt pour l\'agent';
        chkActive.addEventListener('change', () => {
          if (chkActive.checked) {
            capDraftRepos.push({
              url: kr.url,
              name: kr.name,
              branch: kr.default_branch || 'main',
              path: kr.default_path || kr.name,
              writable: false,
              secret_ref: 'amaraki-github-credentials',
              token_key: 'GITHUB_TOKEN'
            });
          } else {
            capDraftRepos = capDraftRepos.filter(r => r.url !== kr.url);
          }
          renderCapGitRepos();
        });

        const infoDiv = document.createElement('div');
        const nameStrong = document.createElement('strong');
        nameStrong.style.color = isAttached ? 'var(--accent-cyan)' : '#e2e8f0';
        nameStrong.textContent = kr.name;
        const descSpan = document.createElement('div');
        descSpan.className = 'mono';
        descSpan.style.cssText = 'font-size:0.72rem; color:var(--text-muted);';
        descSpan.textContent = kr.url + ' — ' + (kr.description || '');
        infoDiv.appendChild(nameStrong);
        infoDiv.appendChild(descSpan);

        const branchInput = document.createElement('input');
        branchInput.type = 'text';
        branchInput.className = 'cap-input mono';
        branchInput.style.width = '90px';
        branchInput.value = attachedObj ? (attachedObj.branch || 'main') : (kr.default_branch || 'main');
        branchInput.disabled = !isAttached;
        branchInput.addEventListener('change', () => {
          if (attachedObj) attachedObj.branch = branchInput.value.trim() || 'main';
        });

        const writableLabel = document.createElement('label');
        writableLabel.style.cssText = 'display:flex; align-items:center; gap:0.35rem; font-size:0.76rem; color:' + (isAttached ? '#fff' : 'var(--text-muted)');
        const chkWritable = document.createElement('input');
        chkWritable.type = 'checkbox';
        chkWritable.checked = !!(attachedObj && attachedObj.writable);
        chkWritable.disabled = !isAttached;
        chkWritable.addEventListener('change', () => {
          if (attachedObj) attachedObj.writable = chkWritable.checked;
        });
        const wText = document.createElement('span');
        wText.textContent = 'Writable';
        writableLabel.appendChild(chkWritable);
        writableLabel.appendChild(wText);

        row.appendChild(chkActive);
        row.appendChild(infoDiv);
        row.appendChild(branchInput);
        row.appendChild(writableLabel);
        container.appendChild(row);
      });
    }

    function renderCapActiveSkills() {
      const container = document.getElementById('capActiveSkills');
      container.replaceChildren();
      if (capDraftSkills.length === 0) {
        const span = document.createElement('span');
        span.style.cssText = 'color:var(--text-muted); font-size:0.8rem;';
        span.textContent = 'Aucun skill attaché à cet agent.';
        container.appendChild(span);
        return;
      }
      capDraftSkills.forEach((skillId, idx) => {
        const chip = document.createElement('span');
        chip.className = 'skill-chip mono';
        const label = document.createElement('span');
        label.textContent = skillId;
        const rm = document.createElement('button');
        rm.type = 'button';
        rm.textContent = '×';
        rm.title = 'Retirer ce skill';
        rm.addEventListener('click', () => {
          capDraftSkills.splice(idx, 1);
          renderCapActiveSkills();
        });
        chip.appendChild(label);
        chip.appendChild(rm);
        container.appendChild(chip);
      });
    }

    async function searchSkillsCatalog() {
      const source = document.getElementById('capSkillSource').value;
      const sourceUrl = document.getElementById('capSkillSourceUrl').value.trim();
      const query = document.getElementById('capSkillQuery').value.trim();
      const box = document.getElementById('capSkillsCatalog');
      box.textContent = 'Recherche en cours...';
      try {
        const params = new URLSearchParams({ source, q: query });
        if (sourceUrl) params.set('source_url', sourceUrl);
        const resp = await fetch('/api/skills/catalog?' + params.toString());
        if (!resp.ok) throw new Error('HTTP ' + resp.status);
        const data = await resp.json();
        box.replaceChildren();
        if (data.warning) {
          const w = document.createElement('div');
          w.style.cssText = 'padding:0.45rem 0.75rem; color:var(--amber); font-size:0.75rem;';
          w.textContent = '⚠️ ' + data.warning;
          box.appendChild(w);
        }
        const entries = data.entries || [];
        if (entries.length === 0) {
          const empty = document.createElement('div');
          empty.style.cssText = 'padding:0.65rem; color:var(--text-muted); font-size:0.8rem;';
          empty.textContent = 'Aucun skill trouvé pour cette requête.';
          box.appendChild(empty);
          return;
        }
        entries.forEach(entry => {
          const row = document.createElement('div');
          row.className = 'catalog-row';
          const left = document.createElement('div');
          const title = document.createElement('div');
          title.innerHTML = '';
          const strong = document.createElement('strong');
          strong.className = 'mono';
          strong.style.color = 'var(--accent-cyan)';
          strong.textContent = entry.id;
          const badge = document.createElement('span');
          badge.className = 'badge-pill';
          badge.style.cssText = 'margin-left:0.45rem; font-size:0.65rem; background:rgba(255,255,255,0.08); color:#cbd5e1;';
          badge.textContent = entry.source + (entry.version ? ' v' + entry.version : '');
          title.appendChild(strong);
          title.appendChild(badge);
          const desc = document.createElement('div');
          desc.style.cssText = 'font-size:0.74rem; color:var(--text-muted);';
          desc.textContent = entry.description || '';
          left.appendChild(title);
          left.appendChild(desc);

          const btnAdd = document.createElement('button');
          btnAdd.className = 'btn-copy';
          btnAdd.style.cssText = 'padding:0.25rem 0.6rem; font-size:0.75rem; white-space:nowrap;';
          const already = capDraftSkills.includes(entry.id);
          btnAdd.textContent = already ? '✓ Ajouté' : '+ Ajouter';
          btnAdd.disabled = already;
          btnAdd.addEventListener('click', () => {
            if (!capDraftSkills.includes(entry.id)) {
              capDraftSkills.push(entry.id);
              renderCapActiveSkills();
              btnAdd.textContent = '✓ Ajouté';
              btnAdd.disabled = true;
            }
          });
          row.appendChild(left);
          row.appendChild(btnAdd);
          box.appendChild(row);
        });
      } catch (e) {
        box.textContent = 'Erreur recherche catalogue: ' + e.message;
      }
    }

    function renderDiffLines(diffText) {
      const box = document.getElementById('capDiffPreview');
      box.replaceChildren();
      box.style.display = 'block';
      if (!diffText || !diffText.trim()) {
        box.textContent = 'Aucune différence détectée.';
        return;
      }
      diffText.split('\n').forEach(line => {
        const span = document.createElement('span');
        if (line.startsWith('+++') || line.startsWith('---') || line.startsWith('@@')) {
          span.className = 'diff-hdr';
        } else if (line.startsWith('+')) {
          span.className = 'diff-add';
        } else if (line.startsWith('-')) {
          span.className = 'diff-del';
        } else {
          span.className = 'diff-ctx';
        }
        span.textContent = line;
        box.appendChild(span);
      });
    }

    async function previewGitOpsChanges() {
      if (!capSelectedAgent) return;
      const statusEl = document.getElementById('capGitOpsStatus');
      statusEl.style.color = 'var(--text-muted)';
      statusEl.textContent = 'Calcul du diff GitOps en cours...';
      try {
        const resp = await fetch('/api/agents/' + encodeURIComponent(capSelectedAgent.name) + '/capabilities/preview', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ skills: capDraftSkills, git_repos: capDraftRepos })
        });
        const data = await resp.json();
        if (!resp.ok) throw new Error(data.error || ('HTTP ' + resp.status));
        statusEl.style.color = data.has_changes ? 'var(--accent-cyan)' : 'var(--text-muted)';
        statusEl.textContent = data.has_changes
          ? 'Diff prêt pour ' + data.target_repo + ' (' + data.target_path + ')'
          : 'Aucune modification par rapport à main.';
        renderDiffLines(data.diff);
      } catch (e) {
        statusEl.style.color = 'var(--ruby)';
        statusEl.textContent = 'Erreur aperçu diff: ' + e.message;
      }
    }

    async function submitGitOpsPr() {
      if (!capSelectedAgent) return;
      const statusEl = document.getElementById('capGitOpsStatus');
      statusEl.style.color = 'var(--text-muted)';
      statusEl.textContent = 'Création de la PR GitOps sur JZacharie/jo3...';
      try {
        const resp = await fetch('/api/agents/' + encodeURIComponent(capSelectedAgent.name) + '/capabilities/pr', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ skills: capDraftSkills, git_repos: capDraftRepos })
        });
        const data = await resp.json();
        if (!resp.ok) throw new Error(data.error || ('HTTP ' + resp.status));
        statusEl.replaceChildren();
        statusEl.style.color = 'var(--emerald)';
        const msg = document.createElement('span');
        msg.textContent = '✅ PR #' + data.pr_number + ' créée : ';
        const link = document.createElement('a');
        link.href = data.pr_url;
        link.target = '_blank';
        link.rel = 'noopener noreferrer';
        link.style.cssText = 'color:var(--accent-cyan); text-decoration:underline;';
        link.textContent = data.pr_url;
        statusEl.appendChild(msg);
        statusEl.appendChild(link);
        if (data.diff) renderDiffLines(data.diff);
      } catch (e) {
        statusEl.style.color = 'var(--ruby)';
        statusEl.textContent = 'Erreur création PR: ' + e.message;
      }
    }

    document.getElementById('btnReloadCapabilities').addEventListener('click', loadCapabilitiesData);
    document.getElementById('capAgentFilter').addEventListener('input', renderCapAgentList);
    document.getElementById('btnSearchSkills').addEventListener('click', searchSkillsCatalog);
    document.getElementById('btnPreviewGitOps').addEventListener('click', previewGitOpsChanges);
    document.getElementById('btnSubmitGitOpsPr').addEventListener('click', submitGitOpsPr);

    // =========================================================================
    // Agent Memories & Optimization Diagnostic Portal (Issue #55)
    // =========================================================================
    let memAgentsData = [];
    let memSelectedAgentName = null;

    document.querySelectorAll('.mem-subtab').forEach(btn => {
      btn.addEventListener('click', () => {
        const subId = btn.getAttribute('data-memsub');
        document.querySelectorAll('.mem-subtab').forEach(b => b.classList.toggle('active', b === btn));
        document.querySelectorAll('.mem-subview').forEach(v => v.classList.toggle('active', v.id === subId));
      });
    });

    async function loadMemoriesList(forceRefresh) {
      const listEl = document.getElementById('memAgentList');
      if (forceRefresh) {
        listEl.textContent = 'Rechargement en cours...';
      }
      try {
        const qs = forceRefresh ? '?refresh=true' : '';
        const resp = await fetch('/api/agents/memories' + qs);
        if (!resp.ok) throw new Error('HTTP ' + resp.status);
        const data = await resp.json();
        memAgentsData = data.agents || [];
        renderMemoriesGlobalSummary(data.summary || {});
        renderMemAgentList();
        if (memSelectedAgentName) {
          loadAgentMemoryDetail(memSelectedAgentName, forceRefresh);
        } else if (memAgentsData.length > 0) {
          loadAgentMemoryDetail(memAgentsData[0].agent_name, false);
        }
      } catch (e) {
        listEl.textContent = 'Erreur chargement mémoires: ' + e.message;
      }
    }

    function renderMemoriesGlobalSummary(summary) {
      const total = summary.total_agents || 0;
      const withWiki = summary.agents_with_wiki || 0;
      const totalBytes = summary.total_bytes || 0;
      const totalTokens = summary.total_estimated_tokens || 0;
      const bloated = summary.bloated_count || 0;
      const minEmpty = summary.minimal_or_empty_count || 0;
      const ok = summary.ok_count || 0;

      document.getElementById('memKpiWikiCount').textContent = withWiki + ' / ' + total;
      document.getElementById('memKpiGithubStatus').textContent = summary.github_reachable
        ? 'GitHub Wiki : Connecté'
        : ('GitHub Wiki : Indisponible' + (summary.github_error ? ' (' + summary.github_error + ')' : ''));
      document.getElementById('memKpiTotalSize').textContent = (totalBytes / 1024).toFixed(1) + ' Ko';
      document.getElementById('memKpiTotalTokens').textContent = '~' + totalTokens.toLocaleString() + ' tokens estimés';
      document.getElementById('memKpiOptimizeCount').textContent = String(bloated + minEmpty);
      document.getElementById('memKpiHealthBreakdown').textContent = ok + ' OK · ' + bloated + ' lourdes · ' + minEmpty + ' vides/min';
      document.getElementById('memKpiMnemosyneStatus').textContent = summary.mnemosyne_reachable ? 'CONNECTÉ' : 'DÉGRADÉ';
      document.getElementById('memKpiMnemosyneStatus').style.color = summary.mnemosyne_reachable ? 'var(--emerald)' : 'var(--amber)';
    }

    function renderMemAgentList() {
      const listEl = document.getElementById('memAgentList');
      const filter = (document.getElementById('memAgentFilter').value || '').toLowerCase();
      const healthFilter = document.getElementById('memHealthFilter').value || 'ALL';
      listEl.replaceChildren();

      const filtered = memAgentsData.filter(a => {
        if (!a.agent_name.toLowerCase().includes(filter)) return false;
        const st = (a.wiki && a.wiki.health_status) || 'EMPTY';
        if (healthFilter === 'OPTIMIZE') return st !== 'OK';
        if (healthFilter === 'BLOATED') return st === 'BLOATED';
        if (healthFilter === 'MINIMAL_EMPTY') return st === 'MINIMAL' || st === 'EMPTY';
        if (healthFilter === 'OK') return st === 'OK';
        return true;
      });

      if (filtered.length === 0) {
        const p = document.createElement('p');
        p.style.cssText = 'color:var(--text-muted); font-size:0.82rem;';
        p.textContent = 'Aucun agent correspondant.';
        listEl.appendChild(p);
        return;
      }

      filtered.forEach(item => {
        const div = document.createElement('div');
        div.className = 'cap-agent-item' + (memSelectedAgentName === item.agent_name ? ' active' : '');
        div.style.cssText = 'display:flex; align-items:center; gap:0.65rem;';

        const av = document.createElement('img');
        av.src = item.avatar_url || getAgentAvatarUrl(item.agent_name);
        av.alt = item.agent_name;
        av.style.cssText = 'width:34px; height:34px; border-radius:50%; border:1.5px solid rgba(0,242,254,0.55); object-fit:cover; flex-shrink:0; background:#090d16;';

        const info = document.createElement('div');
        info.style.cssText = 'min-width:0; flex:1;';

        const topRow = document.createElement('div');
        topRow.style.cssText = 'display:flex; justify-content:space-between; align-items:center; gap:0.35rem;';

        const title = document.createElement('span');
        title.style.cssText = 'font-weight:700; font-size:0.84rem; color:#fff; white-space:nowrap; overflow:hidden; text-overflow:ellipsis;';
        title.textContent = item.agent_name;

        const st = (item.wiki && item.wiki.health_status) || 'EMPTY';
        const pill = document.createElement('span');
        pill.className = 'mem-health-pill mem-health-' + st;
        pill.textContent = st;

        topRow.appendChild(title);
        topRow.appendChild(pill);

        const meta = document.createElement('div');
        meta.style.cssText = 'font-size:0.71rem; color:var(--text-muted); margin-top:0.2rem;';
        const kb = (((item.wiki && item.wiki.bytes) || 0) / 1024).toFixed(1);
        const tok = (item.wiki && item.wiki.estimated_tokens) || 0;
        const mnCnt = (item.mnemosyne && item.mnemosyne.memories_count) || 0;
        meta.textContent = kb + ' Ko (~' + tok + ' tok) · Mnemosyne: ' + mnCnt;

        info.appendChild(topRow);
        info.appendChild(meta);
        div.appendChild(av);
        div.appendChild(info);
        div.addEventListener('click', () => loadAgentMemoryDetail(item.agent_name, false));
        listEl.appendChild(div);
      });
    }

    async function loadAgentMemoryDetail(agentName, forceRefresh) {
      memSelectedAgentName = agentName;
      renderMemAgentList();
      document.getElementById('memEmptyState').style.display = 'none';
      document.getElementById('memDetailContent').style.display = 'block';
      document.getElementById('memAgentName').textContent = agentName;
      document.getElementById('memAgentAvatar').src = getAgentAvatarUrl(agentName);
      document.getElementById('memHeaderMeta').textContent = 'Chargement du détail...';

      try {
        const qs = forceRefresh ? '?refresh=true' : '';
        const resp = await fetch('/api/agents/' + encodeURIComponent(agentName) + '/memories' + qs);
        if (!resp.ok) throw new Error('HTTP ' + resp.status);
        const detail = await resp.json();
        renderAgentMemoryDetail(detail);
      } catch (e) {
        document.getElementById('memHeaderMeta').textContent = 'Erreur: ' + e.message;
      }
    }

    function appendInlineMarkdown(parent, text) {
      const tokenRe = /(\*\*[^*]+\*\*|`[^`]+`|\[[^\]]+\]\(https?:\/\/[^)\s]+\))/g;
      let lastIdx = 0;
      let match;
      while ((match = tokenRe.exec(text)) !== null) {
        if (match.index > lastIdx) {
          parent.appendChild(document.createTextNode(text.slice(lastIdx, match.index)));
        }
        const tok = match[0];
        if (tok.startsWith('**') && tok.endsWith('**')) {
          const strong = document.createElement('strong');
          strong.textContent = tok.slice(2, -2);
          parent.appendChild(strong);
        } else if (tok.startsWith('`') && tok.endsWith('`')) {
          const code = document.createElement('code');
          code.textContent = tok.slice(1, -1);
          parent.appendChild(code);
        } else if (tok.startsWith('[')) {
          const closeBracket = tok.indexOf('](');
          if (closeBracket > 1) {
            const label = tok.slice(1, closeBracket);
            const url = tok.slice(closeBracket + 2, -1);
            if (/^https?:\/\//i.test(url)) {
              const a = document.createElement('a');
              a.href = url;
              a.target = '_blank';
              a.rel = 'noopener noreferrer';
              a.style.cssText = 'color:var(--accent-cyan); text-decoration:underline;';
              a.textContent = label;
              parent.appendChild(a);
            } else {
              parent.appendChild(document.createTextNode(tok));
            }
          }
        }
        lastIdx = tokenRe.lastIndex;
      }
      if (lastIdx < text.length) {
        parent.appendChild(document.createTextNode(text.slice(lastIdx)));
      }
    }

    function renderSafeMarkdown(container, markdown) {
      container.replaceChildren();
      if (!markdown) {
        const empty = document.createElement('p');
        empty.style.color = 'var(--text-muted)';
        empty.textContent = 'Aucun contenu memory.md disponible pour cet agent.';
        container.appendChild(empty);
        return;
      }

      const lines = markdown.split(/\r?\n/);
      let inCodeBlock = false;
      let codeLines = [];
      let currentList = null;

      function flushList() {
        if (currentList) {
          container.appendChild(currentList);
          currentList = null;
        }
      }

      for (const line of lines) {
        if (line.trim().startsWith('```')) {
          flushList();
          if (inCodeBlock) {
            const pre = document.createElement('pre');
            const code = document.createElement('code');
            code.textContent = codeLines.join('\n');
            pre.appendChild(code);
            container.appendChild(pre);
            codeLines = [];
            inCodeBlock = false;
          } else {
            inCodeBlock = true;
          }
          continue;
        }
        if (inCodeBlock) {
          codeLines.push(line);
          continue;
        }

        const trimmed = line.trim();
        if (trimmed === '') {
          flushList();
          continue;
        }
        if (trimmed.startsWith('### ')) {
          flushList();
          const h3 = document.createElement('h3');
          appendInlineMarkdown(h3, trimmed.slice(4));
          container.appendChild(h3);
        } else if (trimmed.startsWith('## ')) {
          flushList();
          const h2 = document.createElement('h2');
          appendInlineMarkdown(h2, trimmed.slice(3));
          container.appendChild(h2);
        } else if (trimmed.startsWith('# ')) {
          flushList();
          const h1 = document.createElement('h1');
          appendInlineMarkdown(h1, trimmed.slice(2));
          container.appendChild(h1);
        } else if (trimmed.startsWith('- ') || trimmed.startsWith('* ')) {
          if (!currentList) {
            currentList = document.createElement('ul');
          }
          const li = document.createElement('li');
          appendInlineMarkdown(li, trimmed.slice(2));
          currentList.appendChild(li);
        } else {
          flushList();
          const p = document.createElement('p');
          p.style.marginBottom = '0.45rem';
          appendInlineMarkdown(p, trimmed);
          container.appendChild(p);
        }
      }
      flushList();
      if (inCodeBlock && codeLines.length > 0) {
        const pre = document.createElement('pre');
        const code = document.createElement('code');
        code.textContent = codeLines.join('\n');
        pre.appendChild(code);
        container.appendChild(pre);
      }
    }

    function renderAgentMemoryDetail(detail) {
      const diag = detail.diagnostic || {};
      const wiki = detail.wiki || {};
      const mn = detail.mnemosyne || {};
      const st = diag.health_status || 'EMPTY';

      const badge = document.getElementById('memHealthBadge');
      badge.className = 'mem-health-pill mem-health-' + st;
      badge.textContent = st;

      const kb = ((diag.bytes || 0) / 1024).toFixed(1);
      const commitInfo = wiki.last_commit_date ? (' · Dernier commit : ' + wiki.last_commit_date.slice(0, 10)) : '';
      document.getElementById('memHeaderMeta').textContent =
        kb + ' Ko · ' + (diag.lines || 0) + ' lignes · ~' + (diag.estimated_tokens || 0) + ' tokens · ' + (diag.sections_count || 0) + ' sections' + commitInfo;

      const ghLink = document.getElementById('memGithubLink');
      ghLink.href = wiki.github_memory_url || '#';

      // Wiki subview
      const wikiBanner = document.getElementById('memWikiStatusBanner');
      wikiBanner.replaceChildren();
      if (!wiki.reachable && wiki.error) {
        wikiBanner.style.color = 'var(--amber)';
        wikiBanner.textContent = '⚠️ Dégradation gracieuse GitHub : ' + wiki.error;
      } else if (wiki.last_commit_message) {
        wikiBanner.style.color = 'var(--text-muted)';
        wikiBanner.textContent = 'Dernier commit (' + (wiki.last_commit_sha || '') + ') : ' + wiki.last_commit_message;
      }

      const filesEl = document.getElementById('memWikiFiles');
      filesEl.replaceChildren();
      (wiki.files || []).forEach(f => {
        const chip = document.createElement('a');
        chip.className = 'badge-pill mono';
        chip.style.cssText = 'background:rgba(56,189,248,0.12); color:#7dd3fc; border:1px solid rgba(56,189,248,0.3); text-decoration:none; font-size:0.74rem;';
        chip.textContent = '📄 ' + f.name + ' (' + f.size + ' o)';
        if (f.html_url && /^https?:\/\//i.test(f.html_url)) {
          chip.href = f.html_url;
          chip.target = '_blank';
          chip.rel = 'noopener noreferrer';
        }
        filesEl.appendChild(chip);
      });

      renderSafeMarkdown(document.getElementById('memWikiMarkdown'), wiki.memory_md_content);

      // Mnemosyne subview
      const mnBanner = document.getElementById('memMnemosyneBanner');
      mnBanner.style.color = mn.reachable ? 'var(--emerald)' : 'var(--amber)';
      mnBanner.textContent = mn.reachable
        ? '✅ Mnemosyne connecté'
        : ('⚠️ Mnemosyne indisponible (dégradation gracieuse) : ' + (mn.error || 'injoignable'));

      const actorEl = document.getElementById('memMnemosyneActor');
      actorEl.replaceChildren();
      const actorTitle = document.createElement('div');
      actorTitle.className = 'cap-section-title';
      actorTitle.textContent = '👤 Profil Acteur Mnemosyne';
      actorEl.appendChild(actorTitle);
      if (mn.actor) {
        const pre = document.createElement('pre');
        pre.className = 'prompt-box';
        pre.style.maxHeight = '160px';
        pre.textContent = JSON.stringify(mn.actor, null, 2);
        actorEl.appendChild(pre);
      } else {
        const p = document.createElement('p');
        p.style.cssText = 'color:var(--text-muted); font-size:0.8rem;';
        p.textContent = 'Aucun acteur enregistré pour cet agent dans Mnemosyne.';
        actorEl.appendChild(p);
      }

      renderMnemosyneListSection('memMnemosyneDecisions', '⚖️ Décisions Récentes (' + (mn.decisions || []).length + ')', mn.decisions || [], 'Aucune décision enregistrée.');
      renderMnemosyneListSection('memMnemosyneSearch', '🔍 Extraits RAG & Souvenirs (' + (mn.search_results || []).length + ')', mn.search_results || [], 'Aucun chunk RAG trouvé.');
      renderMnemosyneListSection('memMnemosyneAudit', '📜 Traces Audit AI-DLC (' + (mn.audit_entries || []).length + ')', mn.audit_entries || [], 'Aucune trace d\'audit récente.');

      // Diagnostic subview
      const pct = Math.min(100, Math.round(((diag.bytes || 0) / 20480) * 100));
      const bar = document.getElementById('memGaugeBar');
      bar.style.width = pct + '%';
      bar.style.background = st === 'BLOATED' ? 'var(--ruby)' : (st === 'OK' ? 'var(--emerald)' : 'var(--amber)');
      document.getElementById('memGaugeLabel').textContent =
        kb + ' Ko / 20.0 Ko (' + pct + '% · ~' + (diag.estimated_tokens || 0) + ' tokens)';

      const anomEl = document.getElementById('memAnomaliesList');
      anomEl.replaceChildren();
      if ((diag.anomalies || []).length === 0) {
        const p = document.createElement('p');
        p.style.color = 'var(--emerald)';
        p.textContent = '✅ Aucune anomalie détectée.';
        anomEl.appendChild(p);
      } else {
        diag.anomalies.forEach(a => {
          const row = document.createElement('div');
          row.style.cssText = 'padding:0.45rem 0; border-bottom:1px solid rgba(255,255,255,0.06);';
          const sev = document.createElement('span');
          sev.className = 'badge-pill mono';
          sev.style.cssText = 'margin-right:0.4rem; font-size:0.68rem; ' +
            (a.severity === 'high' ? 'background:rgba(244,63,94,0.18); color:#fb7185;' : 'background:rgba(245,158,11,0.18); color:#fbbf24;');
          sev.textContent = a.severity.toUpperCase();
          const msg = document.createElement('span');
          msg.textContent = a.message;
          row.appendChild(sev);
          row.appendChild(msg);
          anomEl.appendChild(row);
        });
      }

      const recEl = document.getElementById('memRecommendationsList');
      recEl.replaceChildren();
      if ((diag.recommendations || []).length === 0) {
        const p = document.createElement('p');
        p.style.color = 'var(--text-muted)';
        p.textContent = 'Aucune action requise pour le moment.';
        recEl.appendChild(p);
      } else {
        diag.recommendations.forEach(r => {
          const row = document.createElement('div');
          row.style.cssText = 'padding:0.45rem 0; border-bottom:1px solid rgba(255,255,255,0.06);';
          const title = document.createElement('div');
          title.style.cssText = 'font-weight:700; color:#fff;';
          title.textContent = '[' + r.priority + '] ' + r.title;
          const act = document.createElement('div');
          act.style.cssText = 'color:var(--text-muted); margin-top:0.15rem;';
          act.textContent = r.action;
          row.appendChild(title);
          row.appendChild(act);
          recEl.appendChild(row);
        });
      }

      const secEl = document.getElementById('memSectionsBreakdown');
      secEl.replaceChildren();
      if ((diag.sections || []).length === 0) {
        const p = document.createElement('p');
        p.style.color = 'var(--text-muted)';
        p.textContent = 'Aucune section Markdown analysée.';
        secEl.appendChild(p);
      } else {
        diag.sections.forEach(s => {
          const row = document.createElement('div');
          row.style.cssText = 'display:flex; justify-content:space-between; gap:0.75rem; padding:0.35rem 0; border-bottom:1px solid rgba(255,255,255,0.05);';
          const left = document.createElement('span');
          left.style.color = '#e2e8f0';
          left.textContent = s.title;
          const right = document.createElement('span');
          right.className = 'mono';
          right.style.color = 'var(--accent-cyan)';
          right.textContent = (s.bytes / 1024).toFixed(1) + ' Ko · ' + s.lines + ' L · ~' + s.estimated_tokens + ' tok (' + s.percentage + '%)';
          row.appendChild(left);
          row.appendChild(right);
          secEl.appendChild(row);
        });
      }

      document.getElementById('memOptPrompt').textContent = diag.optimization_prompt || '';
    }

    function renderMnemosyneListSection(containerId, titleText, items, emptyText) {
      const el = document.getElementById(containerId);
      el.replaceChildren();
      const title = document.createElement('div');
      title.className = 'cap-section-title';
      title.textContent = titleText;
      el.appendChild(title);
      if (!items || items.length === 0) {
        const p = document.createElement('p');
        p.style.cssText = 'color:var(--text-muted); font-size:0.8rem;';
        p.textContent = emptyText;
        el.appendChild(p);
        return;
      }
      items.slice(0, 10).forEach(item => {
        const card = document.createElement('pre');
        card.className = 'prompt-box';
        card.style.cssText = 'margin-bottom:0.5rem; max-height:140px; overflow:auto; font-size:0.74rem;';
        card.textContent = typeof item === 'string' ? item : JSON.stringify(item, null, 2);
        el.appendChild(card);
      });
    }

    document.getElementById('btnReloadMemories').addEventListener('click', () => loadMemoriesList(true));
    document.getElementById('memAgentFilter').addEventListener('input', renderMemAgentList);
    document.getElementById('memHealthFilter').addEventListener('change', renderMemAgentList);
    document.getElementById('btnCopyOptPrompt').addEventListener('click', async () => {
      const txt = document.getElementById('memOptPrompt').textContent || '';
      const btn = document.getElementById('btnCopyOptPrompt');
      try {
        await navigator.clipboard.writeText(txt);
        btn.textContent = '✅ Copié !';
        setTimeout(() => { btn.textContent = '📋 Copier le prompt'; }, 1800);
      } catch (_) {
        btn.textContent = '⚠️ Copier manuellement';
      }
    });
  </script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        routing::{get, post},
        Router,
    };
    use std::collections::HashMap;

    async fn build_test_web_state() -> Arc<WebState> {
        let metrics = Arc::new(MetricsStore::new());
        metrics
            .register_agent_full(
                "agent-code-reviewer",
                "Gemini 4 Hydrogen (Medium)",
                "Code Reviewer Section 9",
                vec!["codebase-memory-mcp".to_string()],
                Some("Prompt test".to_string()),
                None,
                Some(8),
                HashMap::new(),
                Some(vec![
                    "find-skills".to_string(),
                    "addyosmani/agent-skills@security-and-hardening".to_string(),
                ]),
                Some(vec![crate::k8s::AgentGitRepo {
                    url: "https://github.com/JZacharie/amaraki-agent-memory.git".to_string(),
                    name: Some("wiki".to_string()),
                    branch: Some("main".to_string()),
                    path: Some("wiki".to_string()),
                    writable: Some(true),
                    secret_ref: None,
                    token_key: None,
                }]),
            )
            .await;
        metrics
            .set_agent_runtime_metadata(
                "agent-code-reviewer",
                Some("antigravity".to_string()),
                Some("Medium".to_string()),
                None,
                Some(1800),
            )
            .await;

        Arc::new(WebState {
            metrics,
            auth: Arc::new(AuthConfig::from_env()),
            namespace: "amaraki-qa".to_string(),
            k8s_client: None,
            agent_runner_image: "ghcr.io/jzacharie/opencode:latest".to_string(),
            slack_notifier: Arc::new(SlackNotifier::new()),
            gradium_tts: Arc::new(crate::tts::GradiumTts::new()),
            quota_client: Arc::new(crate::quota::AntigravityQuotaClient::with_config(
                crate::quota::QuotaConfig {
                    openobserve_url: "http://127.0.0.1:1".to_string(),
                    openobserve_auth: None,
                    accounts: vec![
                        "joseph.zacharie.ai3@gmail.com".to_string(),
                        "joseph.zacharie@gmail.com".to_string(),
                    ],
                    quota_5h_tokens: 5_000_000,
                    quota_24h_tokens: 20_000_000,
                    timeout: std::time::Duration::from_millis(200),
                    quota_cache_path: None,
                    user_map: std::collections::HashMap::new(),
                },
            )),
            memories_cache: Arc::new(crate::memories::MemoriesCache::new()),
        })
    }

    #[tokio::test]
    async fn test_antigravity_quota_endpoint_auth_and_degraded_response() {
        let mut state_inner = (*build_test_web_state().await).clone();
        state_inner.auth = Arc::new(AuthConfig {
            username: "admin".to_string(),
            password_hash: "secret123".to_string(),
            api_key: Some("test-api-key".to_string()),
            allow_anonymous_metrics: true,
            sessions: Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
        });
        let state = Arc::new(state_inner);

        let app = Router::new()
            .route("/api/quota/antigravity", get(antigravity_quota_handler))
            .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base = format!("http://{}", addr);
        let client = reqwest::Client::new();

        // 1. External unauthenticated request (x-forwarded-for set) -> 401
        let unauth_resp = client
            .get(format!("{}/api/quota/antigravity", base))
            .header("x-forwarded-for", "203.0.113.10")
            .send()
            .await
            .unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        // 2. External request with valid Bearer API key -> 200 with graceful degradation
        let authed_resp = client
            .get(format!("{}/api/quota/antigravity", base))
            .header("x-forwarded-for", "203.0.113.10")
            .header("Authorization", "Bearer test-api-key")
            .send()
            .await
            .unwrap();
        assert_eq!(authed_resp.status(), StatusCode::OK);
        let body: serde_json::Value = authed_resp.json().await.unwrap();
        assert_eq!(body["telemetry_available"], false);
        assert_eq!(body["status"], "UNKNOWN");
        assert_eq!(body["accounts"].as_array().unwrap().len(), 2);

        // 3. Cluster-local request (no x-forwarded-for) -> 200
        let local_resp = client
            .get(format!("{}/api/quota/antigravity", base))
            .send()
            .await
            .unwrap();
        assert_eq!(local_resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_web_capabilities_endpoints() {
        let state = build_test_web_state().await;
        let app = Router::new()
            .route("/api/agents/:name/config", get(agent_config_handler))
            .route("/api/agents/capabilities", get(agents_capabilities_handler))
            .route("/api/skills/catalog", get(skills_catalog_handler))
            .route(
                "/api/agents/:name/capabilities/preview",
                post(preview_agent_capabilities_handler),
            )
            .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base = format!("http://{}", addr);
        let client = reqwest::Client::new();

        // 1. GET /api/agents/:name/config
        let cfg_resp = client
            .get(format!("{}/api/agents/agent-code-reviewer/config", base))
            .send()
            .await
            .unwrap();
        assert_eq!(cfg_resp.status(), StatusCode::OK);
        let cfg_json: serde_json::Value = cfg_resp.json().await.unwrap();
        assert_eq!(cfg_json["engine"], "antigravity");
        assert_eq!(cfg_json["thinking"], "Medium");
        assert_eq!(cfg_json["active_deadline_seconds"], 1800);
        assert_eq!(cfg_json["memory"]["wiki_repo_attached"], true);
        assert_eq!(cfg_json["memory"]["wiki_writable"], true);
        assert!(cfg_json["known_git_repos"].as_array().unwrap().len() >= 11);

        // 2. GET /api/agents/capabilities
        let caps_resp = client
            .get(format!("{}/api/agents/capabilities", base))
            .send()
            .await
            .unwrap();
        assert_eq!(caps_resp.status(), StatusCode::OK);
        let caps_json: serde_json::Value = caps_resp.json().await.unwrap();
        assert_eq!(caps_json["count"], 1);
        assert_eq!(caps_json["agents"][0]["name"], "agent-code-reviewer");

        // 3. GET /api/skills/catalog?source=builtin&q=find
        let cat_resp = client
            .get(format!("{}/api/skills/catalog?source=builtin&q=find", base))
            .send()
            .await
            .unwrap();
        assert_eq!(cat_resp.status(), StatusCode::OK);
        let cat_json: serde_json::Value = cat_resp.json().await.unwrap();
        assert_eq!(cat_json["entries"][0]["id"], "find-skills");

        // 4. POST /api/agents/:name/capabilities/preview rejects invalid name
        let bad_resp = client
            .post(format!("{}/api/agents/bad$name/capabilities/preview", base))
            .json(&serde_json::json!({ "skills": ["find-skills"] }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn test_dashboard_html_contains_capabilities_portal() {
        assert!(DASHBOARD_HTML.contains("view-capabilities"));
        assert!(DASHBOARD_HTML.contains("capGitReposList"));
        assert!(DASHBOARD_HTML.contains("capSkillsCatalog"));
        assert!(DASHBOARD_HTML.contains("btnPreviewGitOps"));
        assert!(DASHBOARD_HTML.contains("btnSubmitGitOpsPr"));
    }

    #[test]
    fn test_dashboard_html_contains_memories_portal() {
        assert!(DASHBOARD_HTML.contains(r#"data-view="view-memories""#));
        assert!(DASHBOARD_HTML.contains(r#"id="view-memories""#));
        assert!(DASHBOARD_HTML.contains("memAgentList"));
        assert!(DASHBOARD_HTML.contains("memDetailPanel"));
        assert!(DASHBOARD_HTML.contains("memWikiMarkdown"));
        assert!(DASHBOARD_HTML.contains("memOptPrompt"));
        assert!(DASHBOARD_HTML.contains("/api/agents/memories"));
    }

    #[tokio::test]
    async fn test_web_memories_endpoints_validation_and_response() {
        let state = build_test_web_state().await;
        let app = Router::new()
            .route("/api/agents/memories", get(agents_memories_handler))
            .route(
                "/api/agents/:name/memories",
                get(agent_memory_detail_handler),
            )
            .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base = format!("http://{}", addr);
        let client = reqwest::Client::new();

        // Invalid agent name must be rejected with 400
        let bad_resp = client
            .get(format!("{}/api/agents/bad$agent/memories", base))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        // List endpoint returns 200 with graceful degradation even if external sources are unreachable
        let list_resp = client
            .get(format!("{}/api/agents/memories", base))
            .send()
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_json: serde_json::Value = list_resp.json().await.unwrap();
        assert_eq!(list_json["status"], "ok");
        assert!(list_json["count"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn test_dashboard_html_moves_executions_to_dedicated_tab() {
        assert!(DASHBOARD_HTML.contains(r#"data-view="view-executions""#));
        assert!(DASHBOARD_HTML.contains(r#"id="jobsCount""#));
        assert!(DASHBOARD_HTML.contains("<th>Tokens Entrée</th>"));
        assert!(DASHBOARD_HTML.contains("<th>Tokens Sortie</th>"));
        assert!(DASHBOARD_HTML.contains("input_tokens"));
        assert!(DASHBOARD_HTML.contains("output_tokens"));

        let overview_start = DASHBOARD_HTML.find(r#"id="view-overview""#).unwrap();
        let overview_end = DASHBOARD_HTML.find("<!-- /view-overview -->").unwrap();
        let overview_section = &DASHBOARD_HTML[overview_start..overview_end];
        assert!(!overview_section.contains("executionsTableBody"));
        assert!(!overview_section.contains("Historique des Exécutions Récentes"));

        let exec_start = DASHBOARD_HTML.find(r#"id="view-executions""#).unwrap();
        let exec_end = DASHBOARD_HTML.find("<!-- /view-executions -->").unwrap();
        let exec_section = &DASHBOARD_HTML[exec_start..exec_end];
        assert!(exec_section.contains("executionsTableBody"));
        assert!(exec_section.contains("Historique des Exécutions Récentes"));
    }

    #[tokio::test]
    async fn test_running_jobs_and_logs_endpoints() {
        let state = build_test_web_state().await;
        state
            .metrics
            .record_agent_spawn(
                "agent-ishikawa-abc123",
                "agent-ishikawa",
                "Gemini 4 Hydrogen (Medium)",
                "api-v1-trigger",
                "Traite JZacharie/Amaraki#30",
            )
            .await;
        state
            .metrics
            .set_execution_context(
                "agent-ishikawa-abc123",
                Some(crate::metrics::IssueContext {
                    repo: Some("JZacharie/Amaraki".to_string()),
                    number: Some(30),
                    url: Some("https://github.com/JZacharie/Amaraki/issues/30".to_string()),
                    title: None,
                    source: Some("jira-pr-validator".to_string()),
                }),
                Some("agent-ishikawa-abc123-xyz".to_string()),
            )
            .await;

        state
            .metrics
            .record_agent_spawn(
                "job-finished-1",
                "batou",
                "gemini-3-flash",
                "#ai",
                "Done task",
            )
            .await;
        state
            .metrics
            .record_agent_completion("job-finished-1", true, Some(4.0))
            .await;
        state
            .metrics
            .record_agent_report(
                "job-finished-1",
                true,
                "OK".to_string(),
                "line1\nGITHUB_TOKEN=ghp_superSecret123456789\nline3".to_string(),
            )
            .await;

        let app = Router::new()
            .route("/api/jobs/running", get(running_jobs_handler))
            .route("/api/jobs/:job_id/logs", get(job_logs_handler))
            .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base = format!("http://{}", addr);
        let client = reqwest::Client::new();

        // 1. Unauthorized when external IP (X-Forwarded-For public) and no creds
        let unauth_resp = client
            .get(format!("{}/api/jobs/running", base))
            .header("X-Forwarded-For", "8.8.8.8")
            .send()
            .await
            .unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        // 2. Authorized via cluster-local (default 127.0.0.1 without X-Forwarded-For)
        let running_resp = client
            .get(format!("{}/api/jobs/running", base))
            .send()
            .await
            .unwrap();
        assert_eq!(running_resp.status(), StatusCode::OK);
        let running_json: serde_json::Value = running_resp.json().await.unwrap();
        assert_eq!(running_json["status"], "ok");
        assert_eq!(running_json["count"], 1);
        let job = &running_json["jobs"][0];
        assert_eq!(job["job_id"], "agent-ishikawa-abc123");
        assert_eq!(job["pod_name"], "agent-ishikawa-abc123-xyz");
        assert_eq!(job["issue"]["repo"], "JZacharie/Amaraki");
        assert_eq!(job["issue"]["number"], 30);
        assert!(job["elapsed_secs"].is_u64());
        assert!(job["pod_metrics"].is_null());
        assert!(job["token_usage"]["available"].is_boolean());
        assert_eq!(job["token_usage"]["source"], "openobserve");

        // 3. GET /api/jobs/:id/logs redacts secrets
        let logs_resp = client
            .get(format!("{}/api/jobs/job-finished-1/logs?tail=250", base))
            .send()
            .await
            .unwrap();
        assert_eq!(logs_resp.status(), StatusCode::OK);
        let logs_json: serde_json::Value = logs_resp.json().await.unwrap();
        assert_eq!(logs_json["status"], "ok");
        assert_eq!(logs_json["tail"], 250);
        let logs_str = logs_json["logs"].as_str().unwrap();
        assert!(!logs_str.contains("ghp_superSecret123456789"));
        assert!(logs_str.contains("[REDACTED]"));

        // 4. Invalid job_id -> 400
        let bad_logs_resp = client
            .get(format!("{}/api/jobs/bad$id/logs", base))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_logs_resp.status(), StatusCode::BAD_REQUEST);

        // 5. Unknown job_id -> 404
        let missing_logs_resp = client
            .get(format!("{}/api/jobs/nonexistent-job/logs", base))
            .send()
            .await
            .unwrap();
        assert_eq!(missing_logs_resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn test_agent_avatar_handler_serves_jpg_svg_and_fallback() {
        let jpg_resp = agent_avatar_handler(Path("agent-ishikawa".to_string())).await;
        assert_eq!(jpg_resp.status(), StatusCode::OK);
        assert_eq!(
            jpg_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/jpeg"
        );

        let svg_resp =
            agent_avatar_handler(Path("agent-delivery-orchestrator.png".to_string())).await;
        assert_eq!(svg_resp.status(), StatusCode::OK);
        assert_eq!(
            svg_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/svg+xml"
        );

        let fallback_resp = agent_avatar_handler(Path("unknown-agent".to_string())).await;
        assert_eq!(fallback_resp.status(), StatusCode::OK);
        assert_eq!(
            fallback_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/png"
        );
    }

    #[tokio::test]
    async fn test_agents_live_map_handler_aggregates_nodes_edges_and_tokens() {
        let state = build_test_web_state().await;

        state
            .metrics
            .record_agent_spawn(
                "job-live-1",
                "agent-ishikawa",
                "gemini-helium",
                "api-v1-trigger",
                "Implement JZacharie/Amaraki#87",
            )
            .await;
        state
            .metrics
            .record_agent_spawn(
                "job-done-1",
                "agent-kusanagi",
                "gemini-helium",
                "slack",
                "Veille securite",
            )
            .await;
        state
            .metrics
            .record_agent_completion("job-done-1", true, Some(42.0))
            .await;
        state
            .metrics
            .set_execution_token_usage(
                "job-done-1",
                crate::openobserve::TokenUsageSummary {
                    available: true,
                    input_tokens: 600,
                    output_tokens: 200,
                    cache_read_tokens: 200,
                    total_tokens: 1000,
                    source: "test".to_string(),
                },
            )
            .await;

        let app = Router::new()
            .route("/api/agents/live-map", get(agents_live_map_handler))
            .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base = format!("http://{}", addr);
        let client = reqwest::Client::new();

        // External unauthenticated request rejected
        let unauth = client
            .get(format!("{}/api/agents/live-map", base))
            .header("X-Forwarded-For", "8.8.8.8")
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Cluster-local request returns full Patchbay-style snapshot
        let resp = client
            .get(format!("{}/api/agents/live-map", base))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["status"], "ok");
        assert_eq!(body["summary"]["total_agents"], 2);
        assert_eq!(body["summary"]["active_jobs"], 1);
        assert_eq!(body["summary"]["recent_completed"], 1);
        assert_eq!(body["summary"]["total_tokens_observed"], 1000);
        assert_eq!(body["summary"]["total_cache_read_tokens"], 200);
        assert_eq!(body["summary"]["cache_hit_ratio"], 0.2);

        let nodes = body["nodes"].as_array().unwrap();
        let ishikawa = nodes
            .iter()
            .find(|n| n["agent_name"] == "agent-ishikawa")
            .unwrap();
        assert_eq!(ishikawa["status"], "active");
        assert_eq!(ishikawa["active_job_id"], "job-live-1");

        let kusanagi = nodes
            .iter()
            .find(|n| n["agent_name"] == "agent-kusanagi")
            .unwrap();
        assert_eq!(kusanagi["status"], "idle");
        assert_eq!(kusanagi["total_tokens"], 1000);

        let edges = body["edges"].as_array().unwrap();
        assert!(edges
            .iter()
            .any(|e| e["from"] == "api-v1-trigger" && e["to"] == "agent-ishikawa"));
        assert!(edges
            .iter()
            .any(|e| e["from"] == "slack" && e["to"] == "agent-kusanagi"));
    }

    #[tokio::test]
    async fn test_code_graph_handler_returns_bounded_summary() {
        let state = build_test_web_state().await;
        let app = Router::new()
            .route("/api/code-graph", get(code_graph_handler))
            .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base = format!("http://{}", addr);
        let client = reqwest::Client::new();

        // External unauthenticated request rejected
        let unauth = client
            .get(format!("{}/api/code-graph", base))
            .header("X-Forwarded-For", "8.8.8.8")
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Cluster-local request returns compact code graph summary
        let resp = client
            .get(format!("{}/api/code-graph?max_chars=1200", base))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["status"], "ok");
        assert!(body["files_scanned"].as_u64().unwrap_or(0) >= 1);
        let ctx = body["rendered_context"].as_str().unwrap_or("");
        assert!(!ctx.is_empty());
        assert!(ctx.len() <= 1200);
    }
}
