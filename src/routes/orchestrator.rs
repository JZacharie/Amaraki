use crate::k8s;
use crate::metrics::MetricsStore;
use crate::mnemosyne::MnemosyneClient;
use crate::orchestrator::{
    build_repo_issue_context, display_repo_name, evaluate_quota_gate, AmarakiPlan,
    GitHubCheckError, OrchestratorIteration, OrchestratorService, QuotaGateResult,
};
use crate::slack::SlackNotifier;
use crate::tts::GradiumTts;
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tracing::{error, info, warn, Instrument};

#[derive(Clone)]
pub struct OrchestratorApiState {
    pub orchestrator: Arc<OrchestratorService>,
    pub k8s_client: Option<kube::Client>,
    pub namespace: String,
    pub agent_runner_image: String,
    pub metrics: Arc<MetricsStore>,
    pub slack_notifier: Arc<SlackNotifier>,
    pub gradium_tts: Arc<GradiumTts>,
    pub mnemosyne: Arc<MnemosyneClient>,
    pub sim_completion_delay: Duration,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct PauseRequest {
    #[serde(default)]
    pub by: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DispatchRequest {
    pub repo: String,
    pub issue_number: u64,
    #[serde(default)]
    pub instruction: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub callback_url: Option<String>,
    #[serde(default)]
    pub estimated_tokens: Option<u64>,
    #[serde(default)]
    pub skip_github_check: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchResponse {
    pub job_id: String,
    pub repo: String,
    pub issue_number: u64,
    pub agent_selected: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<AmarakiPlan>,
    pub quota_gate: QuotaGateResult,
}

pub async fn state_handler(State(state): State<Arc<OrchestratorApiState>>) -> impl IntoResponse {
    let runtime = state.orchestrator.runtime_state.read().await.clone();
    let active_locks = state
        .orchestrator
        .list_active_repo_locks(&state.metrics, state.k8s_client.as_ref(), &state.namespace)
        .await;
    let quota = state.orchestrator.quota_client.fetch_quota().await;

    Json(serde_json::json!({
        "paused": runtime.paused,
        "paused_at": runtime.paused_at,
        "paused_by": runtime.paused_by,
        "pause_reason": runtime.pause_reason,
        "active_locks": active_locks,
        "last_iteration": runtime.last_iteration,
        "next_candidates": runtime.next_candidates,
        "quota": quota,
        "safety_factor": state.orchestrator.safety_factor,
    }))
}

pub async fn pause_handler(
    State(state): State<Arc<OrchestratorApiState>>,
    payload: Option<Json<PauseRequest>>,
) -> impl IntoResponse {
    let req = payload.map(|p| p.0).unwrap_or_default();
    let runtime = state.orchestrator.pause(req.by, req.reason).await;
    info!(
        "[ORCHESTRATOR] ⏸️ Boucle continue mise en pause (by={:?}, reason={:?})",
        runtime.paused_by, runtime.pause_reason
    );
    Json(serde_json::json!({
        "status": "paused",
        "paused": runtime.paused,
        "paused_at": runtime.paused_at,
        "paused_by": runtime.paused_by,
        "pause_reason": runtime.pause_reason,
    }))
}

pub async fn resume_handler(State(state): State<Arc<OrchestratorApiState>>) -> impl IntoResponse {
    let runtime = state.orchestrator.resume().await;
    info!("[ORCHESTRATOR] ▶️ Boucle continue reprise");
    Json(serde_json::json!({
        "status": "running",
        "paused": runtime.paused,
    }))
}

pub async fn dispatch_handler(
    State(state): State<Arc<OrchestratorApiState>>,
    headers: HeaderMap,
    Json(payload): Json<DispatchRequest>,
) -> Response {
    if state.orchestrator.is_paused().await {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "orchestrator_paused",
                "message": "L'orchestrateur continu est actuellement en pause."
            })),
        )
            .into_response();
    }

    let full_repo = display_repo_name(&payload.repo);
    if full_repo.is_empty() || payload.issue_number == 0 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid_request",
                "message": "Les champs 'repo' et 'issue_number' (> 0) sont requis."
            })),
        )
            .into_response();
    }

    let callback_url = match payload.callback_url.as_deref().map(str::trim) {
        Some("") | None => None,
        Some(url) if url.starts_with("http://") || url.starts_with("https://") => {
            Some(url.to_string())
        }
        Some(invalid) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "invalid_callback_url",
                    "message": format!("'callback_url' invalide: {}", invalid)
                })),
            )
                .into_response();
        }
    };

    // 1. Verrou en mémoire anti-TOCTOU
    let reservation = match state
        .orchestrator
        .repo_locks
        .try_acquire_in_flight(
            &full_repo,
            Some(payload.issue_number),
            payload.agent.as_deref(),
        )
        .await
    {
        Ok(res) => res,
        Err(blocking) => {
            warn!(
                "[ORCHESTRATOR] 🔒 Refus TOCTOU sur {} (issue #{})",
                full_repo, payload.issue_number
            );
            return (
                StatusCode::CONFLICT,
                Json(serde_json::json!({
                    "error": "repo_locked",
                    "message": format!("Un lancement est déjà en cours sur {}", full_repo),
                    "repo": full_repo,
                    "blocking_lock": blocking,
                })),
            )
                .into_response();
        }
    };

    // 2. Vérification ExecutionRecord en cours, Jobs K8s actifs et PRs ouvertes
    if let Some(blocking) = state
        .orchestrator
        .find_repo_lock(
            &full_repo,
            &state.metrics,
            state.k8s_client.as_ref(),
            &state.namespace,
            !payload.skip_github_check,
        )
        .await
    {
        reservation.release().await;
        warn!(
            "[ORCHESTRATOR] 🔒 Dépôt verrouillé {} (source={})",
            full_repo, blocking.source
        );
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "repo_locked",
                "message": format!("Un agent ou une PR est déjà actif sur {}", full_repo),
                "repo": full_repo,
                "blocking_lock": blocking,
            })),
        )
            .into_response();
    }

    // 3. Vérification état OPEN de l'issue & extraction AMARAKI_PLAN
    let mut issue_title: Option<String> = None;
    let mut plan: Option<AmarakiPlan> = None;

    if !payload.skip_github_check {
        match state
            .orchestrator
            .fetch_issue_state_and_plan(&full_repo, payload.issue_number)
            .await
        {
            Ok(check) => {
                if !check.state.eq_ignore_ascii_case("open") {
                    reservation.release().await;
                    return (
                        StatusCode::CONFLICT,
                        Json(serde_json::json!({
                            "error": "issue_not_open",
                            "message": format!("L'issue {}#{} n'est pas OPEN (state={})", full_repo, payload.issue_number, check.state),
                            "repo": full_repo,
                            "issue_number": payload.issue_number,
                            "state": check.state,
                        })),
                    )
                        .into_response();
                }
                issue_title = check.title;
                plan = check.plan;
            }
            Err(GitHubCheckError::NotFound(msg)) => {
                reservation.release().await;
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({
                        "error": "issue_not_found",
                        "message": msg,
                    })),
                )
                    .into_response();
            }
            Err(GitHubCheckError::Upstream(msg)) => {
                warn!(
                    "[ORCHESTRATOR] ⚠️ Vérification GitHub issue {}#{} échouée: {}",
                    full_repo, payload.issue_number, msg
                );
            }
        }
    }

    // 4. Gate Quota Tokens (AMARAKI_PLAN * safety_factor vs /api/quota/antigravity)
    let estimated_tokens = payload
        .estimated_tokens
        .or_else(|| plan.as_ref().and_then(|p| p.estimated_tokens));
    let quota = state.orchestrator.quota_client.fetch_quota().await;
    let quota_gate =
        evaluate_quota_gate(&quota, estimated_tokens, state.orchestrator.safety_factor);

    if !quota_gate.allowed {
        reservation.release().await;
        warn!(
            "[ORCHESTRATOR] ⛔ Quota insuffisant pour {}#{}: {:?}",
            full_repo, payload.issue_number, quota_gate.reason
        );
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({
                "error": "quota_insufficient",
                "message": quota_gate.reason.clone().unwrap_or_else(|| "Quota Antigravity insuffisant ou saturé".to_string()),
                "repo": full_repo,
                "issue_number": payload.issue_number,
                "plan": plan,
                "quota_gate": quota_gate,
            })),
        )
            .into_response();
    }

    // 5. Sélection agent via Mnemosyne
    let effective_prompt = payload
        .instruction
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            format!(
                "Traite exclusivement l'issue {}#{} (1 seule issue, aucune autre). \
                 1) Explore le codebase, les critères d'acceptation et les impacts cross-repos avant de coder. \
                 2) Planifie et implémente la feature E2E complète (Backend/API, Frontend/UI, Infra/Helm, Observabilité, Sécurité) sans simplification ni TODO/stub. \
                 3) Écris et exécute tous les tests unitaires, d'intégration, E2E et linters du dépôt. \
                 4) Déploie et valide en QA dans amaraki-qa (logs propres, zéro erreur), puis nettoie amaraki-qa. \
                 5) Relis git diff, rebase sur origin/main si besoin et ouvre une PR vers main avec \"Closes #{}\" sans la merger.",
                full_repo, payload.issue_number, payload.issue_number
            )
        });

    let selection = state
        .mnemosyne
        .consult_for_task(&effective_prompt, payload.agent.as_deref())
        .await;

    if !selection.allowed {
        reservation.release().await;
        state
            .mnemosyne
            .record_selection_decision(None, &effective_prompt, &selection);
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "mnemosyne_denied",
                "agent": selection.agent_name,
                "reason": selection.reason,
            })),
        )
            .into_response();
    }

    let agent_name = selection.agent_name.clone();
    let issue_ctx = build_repo_issue_context(&full_repo, Some(payload.issue_number), issue_title);
    let channel = format!("orchestrator-{}", payload.issue_number);
    let thread_id = format!("{}#{}", full_repo, payload.issue_number);

    state.metrics.record_request(true);

    let spawn_result: Result<String, (StatusCode, String)> = if let Some(ref client) =
        state.k8s_client
    {
        match k8s::check_agent_configmap_exists(client, &state.namespace, &agent_name).await {
            Ok(false) => Err((
                StatusCode::NOT_FOUND,
                format!(
                    "ConfigMap de l'agent '{}' introuvable dans '{}'",
                    agent_name, state.namespace
                ),
            )),
            Err(e) => Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
            Ok(true) => {
                let incoming_traceparent = crate::otel::extract_traceparent_from_headers(&headers);
                let sanitized_agent = crate::otel::sanitize_otel_attribute(
                    &agent_name,
                    crate::otel::MAX_OTEL_ATTR_LEN,
                );
                let sanitized_repo = crate::otel::sanitize_otel_attribute(
                    &full_repo,
                    crate::otel::MAX_OTEL_ATTR_LEN,
                );
                let sanitized_title = crate::otel::sanitize_otel_attribute(
                    issue_ctx.title.as_deref().unwrap_or(""),
                    crate::otel::MAX_OTEL_ATTR_LEN,
                );
                let dispatch_span = tracing::info_span!(
                    "amaraki.orchestrator.dispatch",
                    stage = "dispatch",
                    attempt = 1_u32,
                    agent_name = %sanitized_agent,
                    repo = %sanitized_repo,
                    issue_number = payload.issue_number,
                    issue_title = %sanitized_title
                );
                crate::otel::attach_parent_traceparent(
                    &dispatch_span,
                    incoming_traceparent.as_deref(),
                );
                match k8s::spawn_agent_job_with_issue(
                    client,
                    &state.namespace,
                    &state.agent_runner_image,
                    &agent_name,
                    &effective_prompt,
                    &channel,
                    &thread_id,
                    &state.metrics,
                    Some(&issue_ctx),
                )
                .instrument(dispatch_span)
                .await
                {
                    Ok(job_id) => {
                        if let Some(cb_url) = callback_url {
                            state.metrics.register_job_callback(&job_id, cb_url).await;
                        }
                        k8s::spawn_job_report_watcher(
                            client.clone(),
                            state.namespace.clone(),
                            job_id.clone(),
                            agent_name.clone(),
                            channel,
                            Some(thread_id),
                            state.slack_notifier.clone(),
                            state.gradium_tts.clone(),
                            state.metrics.clone(),
                        );
                        Ok(job_id)
                    }
                    Err(e) => {
                        error!("[ORCHESTRATOR] 💥 Erreur spawn K8s job: {}", e);
                        Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
                    }
                }
            }
        }
    } else {
        let sim_id = format!(
            "{}-sim-{}",
            agent_name,
            &uuid::Uuid::new_v4().to_string()[..8]
        );
        if let Some(cb_url) = callback_url {
            state.metrics.register_job_callback(&sim_id, cb_url).await;
        }
        state
            .metrics
            .record_agent_spawn(
                &sim_id,
                &agent_name,
                "opencode/free-default-model",
                &channel,
                &effective_prompt,
            )
            .await;
        state
            .metrics
            .set_execution_context(&sim_id, Some(issue_ctx), None)
            .await;

        let metrics_clone = state.metrics.clone();
        let sim_id_clone = sim_id.clone();
        let agent_clone = agent_name.clone();
        let delay = state.sim_completion_delay;
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let dur = delay.as_secs_f64();
            let summary = format!("Mission orchestrée accomplie par {}", agent_clone);
            metrics_clone
                .record_agent_completion(&sim_id_clone, true, Some(dur))
                .await;
            metrics_clone
                .record_agent_report(
                    &sim_id_clone,
                    true,
                    summary.clone(),
                    format!(
                        "Rapport simulé pour {} (job {}).",
                        agent_clone, sim_id_clone
                    ),
                )
                .await;
            metrics_clone
                .dispatch_job_callback(&sim_id_clone, &agent_clone, true, &summary, Some(dur))
                .await;
        });
        Ok(sim_id)
    };

    match spawn_result {
        Ok(job_id) => {
            state
                .mnemosyne
                .record_selection_decision(Some(&job_id), &effective_prompt, &selection);
            state
                .orchestrator
                .record_iteration(OrchestratorIteration {
                    timestamp: Utc::now(),
                    repo: full_repo.clone(),
                    issue_number: payload.issue_number,
                    job_id: job_id.clone(),
                    agent_name: agent_name.clone(),
                    outcome: "dispatched".to_string(),
                })
                .await;
            reservation.release().await;

            (
                StatusCode::ACCEPTED,
                Json(DispatchResponse {
                    job_id,
                    repo: full_repo,
                    issue_number: payload.issue_number,
                    agent_selected: agent_name,
                    plan,
                    quota_gate,
                }),
            )
                .into_response()
        }
        Err((status, msg)) => {
            state.metrics.record_request(false);
            reservation.release().await;
            (status, Json(serde_json::json!({ "error": msg }))).into_response()
        }
    }
}

pub fn router(state: Arc<OrchestratorApiState>) -> Router {
    Router::new()
        .route("/api/orchestrator/state", get(state_handler))
        .route("/api/orchestrator/pause", post(pause_handler))
        .route("/api/orchestrator/resume", post(resume_handler))
        .route("/api/orchestrator/dispatch", post(dispatch_handler))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{require_auth_middleware, AuthConfig};
    use crate::quota::{AntigravityQuotaClient, QuotaConfig};
    use axum::middleware;
    use std::collections::HashMap;
    use tokio::net::TcpListener;
    use tokio::sync::RwLock;

    fn test_auth(api_key: &str) -> Arc<AuthConfig> {
        Arc::new(AuthConfig {
            username: "admin".to_string(),
            password_hash: "secret".to_string(),
            api_key: Some(api_key.to_string()),
            allow_anonymous_metrics: true,
            sessions: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    async fn spawn_test_orchestrator_app(
        auth: Arc<AuthConfig>,
        github_url: String,
        openobserve_url: String,
        sim_delay: Duration,
    ) -> String {
        let quota_config = QuotaConfig {
            openobserve_url,
            openobserve_auth: None,
            accounts: vec!["primary@example.com".to_string()],
            quota_5h_tokens: 5_000_000,
            quota_24h_tokens: 20_000_000,
            timeout: Duration::from_secs(2),
            quota_cache_path: None,
            user_map: std::collections::HashMap::new(),
        };
        let quota_client = Arc::new(AntigravityQuotaClient::with_config(quota_config));
        let mut orchestrator = OrchestratorService::from_env(quota_client);
        orchestrator.github_api_url = github_url;
        orchestrator.github_token = Some("gh-test-token".to_string());
        orchestrator.safety_factor = 1.25;

        let state = Arc::new(OrchestratorApiState {
            orchestrator: Arc::new(orchestrator),
            k8s_client: None,
            namespace: "amaraki".to_string(),
            agent_runner_image: "ghcr.io/jzacharie/opencode:latest".to_string(),
            metrics: Arc::new(MetricsStore::with_mnemosyne_url("http://127.0.0.1:1")),
            slack_notifier: Arc::new(SlackNotifier::new()),
            gradium_tts: Arc::new(GradiumTts::new()),
            mnemosyne: Arc::new(MnemosyneClient::with_url_and_timeout(
                "http://127.0.0.1:1",
                Duration::from_millis(80),
            )),
            sim_completion_delay: sim_delay,
        });

        let auth_clone = auth.clone();
        let app = router(state).route_layer(middleware::from_fn(move |req, next| {
            let auth = auth_clone.clone();
            require_auth_middleware(auth, req, next)
        }));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{}", addr)
    }

    async fn spawn_mock_github_and_o2(
        issue_state: &'static str,
        comment_body: &'static str,
        open_prs: serde_json::Value,
        used_tokens_5h: u64,
    ) -> (String, String) {
        let gh_app = Router::new()
            .route(
                "/repos/:owner/:repo/issues/:num",
                get(move || async move {
                    Json(serde_json::json!({
                        "state": issue_state,
                        "title": "Test issue",
                        "body": "Issue body"
                    }))
                }),
            )
            .route(
                "/repos/:owner/:repo/issues/:num/comments",
                get(move || async move {
                    Json(serde_json::json!([
                        { "body": comment_body }
                    ]))
                }),
            )
            .route(
                "/repos/:owner/:repo/pulls",
                get(move || {
                    let prs = open_prs.clone();
                    async move { Json(prs) }
                }),
            );
        let gh_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gh_addr = gh_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(gh_listener, gh_app).await.unwrap();
        });

        let o2_app = Router::new().route(
            "/_search",
            post(move |Json(payload): Json<serde_json::Value>| async move {
                let sql = payload["query"]["sql"].as_str().unwrap_or("");
                if sql.contains("antigravity_llm_usage") {
                    Json(serde_json::json!({
                        "hits": [{
                            "user": "primary@example.com",
                            "calls": 10,
                            "input_tokens": used_tokens_5h,
                            "output_tokens": 0,
                            "cache_read_tokens": 0
                        }]
                    }))
                } else {
                    Json(serde_json::json!({ "hits": [] }))
                }
            }),
        );
        let o2_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let o2_addr = o2_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(o2_listener, o2_app).await.unwrap();
        });

        (format!("http://{}", gh_addr), format!("http://{}", o2_addr))
    }

    #[tokio::test]
    async fn test_orchestrator_state_pause_resume_requires_auth() {
        let (gh_url, o2_url) =
            spawn_mock_github_and_o2("open", "", serde_json::json!([]), 100_000).await;
        let base_url = spawn_test_orchestrator_app(
            test_auth("orch-key"),
            gh_url,
            o2_url,
            Duration::from_millis(200),
        )
        .await;
        let client = reqwest::Client::new();

        // Unauthenticated -> 401
        let unauth = client
            .get(format!("{}/api/orchestrator/state", base_url))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Authenticated state -> 200, paused = false
        let state_resp = client
            .get(format!("{}/api/orchestrator/state", base_url))
            .bearer_auth("orch-key")
            .send()
            .await
            .unwrap();
        assert_eq!(state_resp.status(), StatusCode::OK);
        let body: serde_json::Value = state_resp.json().await.unwrap();
        assert_eq!(body["paused"], false);

        // Pause -> paused = true
        let pause_resp = client
            .post(format!("{}/api/orchestrator/pause", base_url))
            .bearer_auth("orch-key")
            .json(&serde_json::json!({ "by": "slack", "reason": "maintenance" }))
            .send()
            .await
            .unwrap();
        assert_eq!(pause_resp.status(), StatusCode::OK);
        let pause_body: serde_json::Value = pause_resp.json().await.unwrap();
        assert_eq!(pause_body["paused"], true);
        assert_eq!(pause_body["paused_by"], "slack");

        // Dispatch while paused -> 409 orchestrator_paused
        let blocked = client
            .post(format!("{}/api/orchestrator/dispatch", base_url))
            .bearer_auth("orch-key")
            .json(&serde_json::json!({ "repo": "Amaraki", "issue_number": 35 }))
            .send()
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::CONFLICT);
        let blocked_body: serde_json::Value = blocked.json().await.unwrap();
        assert_eq!(blocked_body["error"], "orchestrator_paused");

        // Resume -> paused = false
        let resume_resp = client
            .post(format!("{}/api/orchestrator/resume", base_url))
            .bearer_auth("orch-key")
            .send()
            .await
            .unwrap();
        assert_eq!(resume_resp.status(), StatusCode::OK);
        let resume_body: serde_json::Value = resume_resp.json().await.unwrap();
        assert_eq!(resume_body["paused"], false);
    }

    #[tokio::test]
    async fn test_orchestrator_dispatch_blocks_concurrent_repo_with_409() {
        let (gh_url, o2_url) = spawn_mock_github_and_o2(
            "open",
            "<!-- AMARAKI_PLAN: time=~30m | tokens=~200k | available=4.9M | capacity=5M -->",
            serde_json::json!([]),
            100_000,
        )
        .await;
        let base_url = spawn_test_orchestrator_app(
            test_auth("orch-key"),
            gh_url,
            o2_url,
            Duration::from_millis(500),
        )
        .await;
        let client = reqwest::Client::new();

        // First dispatch on Amaraki -> 202
        let r1 = client
            .post(format!("{}/api/orchestrator/dispatch", base_url))
            .bearer_auth("orch-key")
            .json(&serde_json::json!({ "repo": "JZacharie/Amaraki", "issue_number": 35 }))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::ACCEPTED);

        // Second dispatch on same repo while first is running -> 409 repo_locked
        let r2 = client
            .post(format!("{}/api/orchestrator/dispatch", base_url))
            .bearer_auth("orch-key")
            .json(&serde_json::json!({ "repo": "Amaraki", "issue_number": 36 }))
            .send()
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::CONFLICT);
        let r2_body: serde_json::Value = r2.json().await.unwrap();
        assert_eq!(r2_body["error"], "repo_locked");

        // Dispatch on different repo -> 202
        let r3 = client
            .post(format!("{}/api/orchestrator/dispatch", base_url))
            .bearer_auth("orch-key")
            .json(&serde_json::json!({ "repo": "JZacharie/jo3", "issue_number": 12 }))
            .send()
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn test_orchestrator_dispatch_blocks_open_agent_pr_with_409() {
        let open_prs = serde_json::json!([{
            "number": 44,
            "html_url": "https://github.com/JZacharie/Amaraki/pull/44",
            "body": "Closes #30",
            "head": { "ref": "feat/issue-30-running-jobs" },
            "labels": []
        }]);
        let (gh_url, o2_url) = spawn_mock_github_and_o2("open", "", open_prs, 100_000).await;
        let base_url = spawn_test_orchestrator_app(
            test_auth("orch-key"),
            gh_url,
            o2_url,
            Duration::from_millis(100),
        )
        .await;
        let client = reqwest::Client::new();

        let resp = client
            .post(format!("{}/api/orchestrator/dispatch", base_url))
            .bearer_auth("orch-key")
            .json(&serde_json::json!({ "repo": "JZacharie/Amaraki", "issue_number": 35 }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["error"], "repo_locked");
        assert_eq!(body["blocking_lock"]["source"], "open_pr");
        assert_eq!(body["blocking_lock"]["pr_number"], 44);
    }

    #[tokio::test]
    async fn test_orchestrator_dispatch_blocks_insufficient_quota_with_429() {
        // 4_000_000 used out of 5_000_000 -> 1_000_000 remaining.
        // Plan requests ~1.2M -> 1.2M * 1.25 = 1.5M > 1M -> 429 quota_insufficient
        let (gh_url, o2_url) = spawn_mock_github_and_o2(
            "open",
            "<!-- AMARAKI_PLAN: time=~1h | tokens=~1.2M | available=1M | capacity=5M -->",
            serde_json::json!([]),
            4_000_000,
        )
        .await;
        let base_url = spawn_test_orchestrator_app(
            test_auth("orch-key"),
            gh_url,
            o2_url,
            Duration::from_millis(100),
        )
        .await;
        let client = reqwest::Client::new();

        let resp = client
            .post(format!("{}/api/orchestrator/dispatch", base_url))
            .bearer_auth("orch-key")
            .json(&serde_json::json!({ "repo": "JZacharie/Amaraki", "issue_number": 35 }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["error"], "quota_insufficient");
        assert_eq!(body["quota_gate"]["required_tokens"], 1_500_000);
        assert_eq!(body["quota_gate"]["remaining_tokens"], 1_000_000);
    }

    #[tokio::test]
    async fn test_orchestrator_dispatch_blocks_closed_issue_with_409() {
        let (gh_url, o2_url) =
            spawn_mock_github_and_o2("closed", "", serde_json::json!([]), 100_000).await;
        let base_url = spawn_test_orchestrator_app(
            test_auth("orch-key"),
            gh_url,
            o2_url,
            Duration::from_millis(100),
        )
        .await;
        let client = reqwest::Client::new();

        let resp = client
            .post(format!("{}/api/orchestrator/dispatch", base_url))
            .bearer_auth("orch-key")
            .json(&serde_json::json!({ "repo": "JZacharie/Amaraki", "issue_number": 35 }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["error"], "issue_not_open");
    }
}
