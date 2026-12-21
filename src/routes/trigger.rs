use crate::auth::extract_client_ip;
use crate::k8s;
use crate::metrics::MetricsStore;
use crate::mnemosyne::MnemosyneClient;
use crate::orchestrator::OrchestratorService;
use crate::slack::SlackNotifier;
use crate::tts::GradiumTts;
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use tracing::{error, info, warn, Instrument};

const DEFAULT_ESTIMATED_DURATION_SECS: u64 = 60;
const DEFAULT_RATE_LIMIT_MAX: usize = 60;
const DEFAULT_RATE_LIMIT_WINDOW_SECS: u64 = 60;

#[derive(Debug, Clone, Deserialize)]
pub struct TriggerPayload {
    pub instruction: String,
    #[serde(default)]
    pub context: Option<serde_json::Value>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub callback_url: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerResponse {
    pub job_id: String,
    pub estimated_duration: u64,
    pub agent_selected: String,
}

#[derive(Clone)]
pub struct RateLimiter {
    max_requests: usize,
    window: Duration,
    buckets: Arc<Mutex<HashMap<String, VecDeque<Instant>>>>,
}

impl RateLimiter {
    pub fn new(max_requests: usize, window: Duration) -> Self {
        Self {
            max_requests: max_requests.max(1),
            window,
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn check_and_record(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut buckets = self.buckets.lock().await;
        let queue = buckets.entry(key.to_string()).or_default();
        while let Some(&front) = queue.front() {
            if now.duration_since(front) >= self.window {
                queue.pop_front();
            } else {
                break;
            }
        }
        if queue.len() >= self.max_requests {
            return false;
        }
        queue.push_back(now);
        true
    }
}

#[derive(Clone)]
pub struct TriggerState {
    pub k8s_client: Option<kube::Client>,
    pub namespace: String,
    pub agent_runner_image: String,
    pub metrics: Arc<MetricsStore>,
    pub slack_notifier: Arc<SlackNotifier>,
    pub gradium_tts: Arc<GradiumTts>,
    pub mnemosyne: Arc<MnemosyneClient>,
    pub rate_limiter: Arc<RateLimiter>,
    pub sim_completion_delay: Duration,
    pub orchestrator: Option<Arc<OrchestratorService>>,
    pub model_catalog: Option<Arc<crate::model_catalog::ModelCatalogService>>,
}

impl TriggerState {
    pub fn new(
        k8s_client: Option<kube::Client>,
        namespace: String,
        agent_runner_image: String,
        metrics: Arc<MetricsStore>,
        slack_notifier: Arc<SlackNotifier>,
        gradium_tts: Arc<GradiumTts>,
        mnemosyne: Arc<MnemosyneClient>,
    ) -> Self {
        Self {
            k8s_client,
            namespace,
            agent_runner_image,
            metrics,
            slack_notifier,
            gradium_tts,
            mnemosyne,
            rate_limiter: Arc::new(RateLimiter::new(
                DEFAULT_RATE_LIMIT_MAX,
                Duration::from_secs(DEFAULT_RATE_LIMIT_WINDOW_SECS),
            )),
            sim_completion_delay: Duration::from_secs(2),
            orchestrator: None,
            model_catalog: None,
        }
    }
}

fn build_effective_prompt(payload: &TriggerPayload) -> String {
    let instruction = payload.instruction.trim();
    match (&payload.context, &payload.session_id) {
        (Some(ctx), Some(sid)) if !ctx.is_null() => format!(
            "{}\n\n[Session: {}]\n[Contexte: {}]",
            instruction,
            sid.trim(),
            ctx
        ),
        (Some(ctx), None) if !ctx.is_null() => {
            format!("{}\n\n[Contexte: {}]", instruction, ctx)
        }
        (_, Some(sid)) if !sid.trim().is_empty() => {
            format!("{}\n\n[Session: {}]", instruction, sid.trim())
        }
        _ => instruction.to_string(),
    }
}

pub async fn trigger_handler(
    State(state): State<Arc<TriggerState>>,
    headers: HeaderMap,
    Json(payload): Json<TriggerPayload>,
) -> Response {
    let client_ip = extract_client_ip(&headers);
    if !state.rate_limiter.check_and_record(&client_ip).await {
        warn!("[TRIGGER] ⛔ Rate limit dépassé pour ip={}", client_ip);
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({
                "error": "Trop de requêtes",
                "message": "Limite de débit dépassée, veuillez réessayer plus tard."
            })),
        )
            .into_response();
    }

    let instruction_trimmed = payload.instruction.trim();
    if instruction_trimmed.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "Validation échouée",
                "message": "Le champ 'instruction' ne peut pas être vide."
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
                    "error": "Validation échouée",
                    "message": format!("'callback_url' invalide (http:// ou https:// requis): {}", invalid)
                })),
            )
                .into_response();
        }
    };

    state.metrics.record_request(true);

    // Issue #5: Consult Mnemosyne before selecting agent
    let selection = state
        .mnemosyne
        .consult_for_task(instruction_trimmed, payload.agent.as_deref())
        .await;

    if !selection.allowed {
        state
            .mnemosyne
            .record_selection_decision(None, instruction_trimmed, &selection);
        warn!(
            "[TRIGGER] ⛔ Exécution refusée par Mnemosyne pour agent='{}': {:?}",
            selection.agent_name, selection.reason
        );
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "Exécution refusée par les règles Mnemosyne",
                "agent": selection.agent_name,
                "sensitivity_level": selection.sensitivity_level,
                "reason": selection.reason
            })),
        )
            .into_response();
    }

    let agent_name = selection.agent_name.clone();
    let estimated_duration = state
        .metrics
        .get_agent(&agent_name)
        .await
        .map(|a| a.average_duration_secs().round() as u64)
        .filter(|&d| d > 0)
        .unwrap_or(DEFAULT_ESTIMATED_DURATION_SECS);

    let channel = payload
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("api-v1-trigger")
        .to_string();
    let thread_id = payload
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("api-v1")
        .to_string();
    let effective_prompt = build_effective_prompt(&payload);
    let issue_ctx =
        crate::metrics::extract_issue_context(payload.context.as_ref(), &effective_prompt);

    if let (Some(ref catalog), Some(ref ctx)) = (&state.model_catalog, &issue_ctx) {
        if let Some(num) = ctx.number {
            let catalog_clone = catalog.clone();
            let metrics_clone = state.metrics.clone();
            let issue_id = num.to_string();
            let precalc_req = crate::model_catalog::PrecalcRequest {
                repo: ctx.repo.clone(),
                title: ctx.title.clone(),
                body: Some(instruction_trimmed.to_string()),
                url: ctx.url.clone(),
                labels: Vec::new(),
                refresh: false,
            };
            tokio::spawn(async move {
                if let Ok((_, elapsed)) = catalog_clone
                    .get_or_compute_precalc(&issue_id, &precalc_req, Some("auto-trigger"))
                    .await
                {
                    metrics_clone.record_precalc_duration(elapsed);
                }
            });
        }
    }

    // Verrou par dépôt Git (1 agent actif max par repo) si un contexte repo est détecté
    let repo_reservation =
        if let (Some(ref orch), Some(ref ctx)) = (&state.orchestrator, &issue_ctx) {
            if let Some(ref repo) = ctx.repo {
                let res = match orch
                    .repo_locks
                    .try_acquire_in_flight(repo, ctx.number, Some(&agent_name))
                    .await
                {
                    Ok(r) => r,
                    Err(blocking) => {
                        warn!(
                            "[TRIGGER] 🔒 Refus TOCTOU sur {} (issue {:?})",
                            repo, ctx.number
                        );
                        return (
                            StatusCode::CONFLICT,
                            Json(serde_json::json!({
                                "error": "repo_locked",
                                "message": format!("Un lancement est déjà en cours sur {}", repo),
                                "repo": repo,
                                "blocking_lock": blocking,
                            })),
                        )
                            .into_response();
                    }
                };

                let is_pr_fix = payload
                    .context
                    .as_ref()
                    .and_then(|c| c.get("pr_number"))
                    .and_then(|v| v.as_u64())
                    .is_some();

                if let Some(blocking) = orch
                    .find_repo_lock(
                        repo,
                        &state.metrics,
                        state.k8s_client.as_ref(),
                        &state.namespace,
                        !is_pr_fix,
                    )
                    .await
                {
                    res.release().await;
                    warn!(
                        "[TRIGGER] 🔒 Dépôt verrouillé {} (source={})",
                        repo, blocking.source
                    );
                    return (
                        StatusCode::CONFLICT,
                        Json(serde_json::json!({
                            "error": "repo_locked",
                            "message": format!("Un agent ou une PR est déjà actif sur {}", repo),
                            "repo": repo,
                            "blocking_lock": blocking,
                        })),
                    )
                        .into_response();
                }

                Some(res)
            } else {
                None
            }
        } else {
            None
        };

    info!(
        "[TRIGGER] 🚀 Déclenchement API v1: agent='{}', source='{}', session='{}', callback={}",
        agent_name,
        selection.source,
        channel,
        callback_url.as_deref().unwrap_or("none")
    );

    if let Some(ref client) = state.k8s_client {
        match k8s::check_agent_configmap_exists(client, &state.namespace, &agent_name).await {
            Ok(false) => {
                if let Some(res) = repo_reservation {
                    res.release().await;
                }
                state.metrics.record_request(false);
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({
                        "error": format!("ConfigMap de l'agent '{}' introuvable dans '{}'", agent_name, state.namespace)
                    })),
                )
                    .into_response();
            }
            Err(e) => {
                if let Some(res) = repo_reservation {
                    res.release().await;
                }
                state.metrics.record_request(false);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": e.to_string() })),
                )
                    .into_response();
            }
            Ok(true) => {}
        }

        let mcp_warnings =
            k8s::check_agent_mcp_readiness(client, &state.namespace, &agent_name).await;
        if !mcp_warnings.is_empty() {
            if let Some(res) = repo_reservation {
                res.release().await;
            }
            state.metrics.record_request(false);
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({
                    "error": "Serveurs MCP requis indisponibles",
                    "warnings": mcp_warnings
                })),
            )
                .into_response();
        }

        let incoming_traceparent = crate::otel::extract_traceparent_from_headers(&headers);
        let sanitized_agent =
            crate::otel::sanitize_otel_attribute(&agent_name, crate::otel::MAX_OTEL_ATTR_LEN);
        let sanitized_channel =
            crate::otel::sanitize_otel_attribute(&channel, crate::otel::MAX_OTEL_ATTR_LEN);
        let trigger_span = tracing::info_span!(
            "amaraki.trigger.dispatch",
            stage = "dispatch",
            attempt = 1_u32,
            agent_name = %sanitized_agent,
            channel = %sanitized_channel
        );
        crate::otel::attach_parent_traceparent(&trigger_span, incoming_traceparent.as_deref());

        match k8s::spawn_agent_job_with_issue(
            client,
            &state.namespace,
            &state.agent_runner_image,
            &agent_name,
            &effective_prompt,
            &channel,
            &thread_id,
            &state.metrics,
            issue_ctx.as_ref(),
        )
        .instrument(trigger_span)
        .await
        {
            Ok(job_id) => {
                if let Some(res) = repo_reservation {
                    res.release().await;
                }
                if let Some(cb_url) = callback_url {
                    state.metrics.register_job_callback(&job_id, cb_url).await;
                }
                state.mnemosyne.record_selection_decision(
                    Some(&job_id),
                    instruction_trimmed,
                    &selection,
                );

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

                (
                    StatusCode::ACCEPTED,
                    Json(TriggerResponse {
                        job_id,
                        estimated_duration,
                        agent_selected: agent_name,
                    }),
                )
                    .into_response()
            }
            Err(e) => {
                if let Some(res) = repo_reservation {
                    res.release().await;
                }
                error!("[TRIGGER] 💥 Erreur spawn K8s job: {}", e);
                state.metrics.record_request(false);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": e.to_string() })),
                )
                    .into_response()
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
            .mnemosyne
            .record_selection_decision(Some(&sim_id), instruction_trimmed, &selection);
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
        if issue_ctx.is_some() {
            state
                .metrics
                .set_execution_context(&sim_id, issue_ctx, None)
                .await;
        }
        if let Some(res) = repo_reservation {
            res.release().await;
        }

        let metrics_clone = state.metrics.clone();
        let sim_id_clone = sim_id.clone();
        let agent_clone = agent_name.clone();
        let delay = state.sim_completion_delay;
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let dur = delay.as_secs_f64();
            let summary = format!("Mission simulée accomplie par {}", agent_clone);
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

        (
            StatusCode::ACCEPTED,
            Json(TriggerResponse {
                job_id: sim_id,
                estimated_duration,
                agent_selected: agent_name,
            }),
        )
            .into_response()
    }
}

pub async fn openapi_handler() -> impl IntoResponse {
    Json(serde_json::json!({
        "openapi": "3.0.3",
        "info": {
            "title": "Amaraki Orchestrator API",
            "version": "1.0.0",
            "description": "API REST d'orchestration d'agents Section 9 (Moshi -> Amaraki -> K8s Jobs)"
        },
        "components": {
            "securitySchemes": {
                "BearerAuth": {
                    "type": "http",
                    "scheme": "bearer",
                    "description": "Token Bearer AMARAKI_API_KEY"
                }
            }
        },
        "paths": {
            "/api/v1/trigger": {
                "post": {
                    "summary": "Déclenche l'exécution d'un agent Section 9",
                    "security": [{ "BearerAuth": [] }],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "required": ["instruction"],
                                    "properties": {
                                        "instruction": { "type": "string" },
                                        "context": { "type": "object", "nullable": true },
                                        "session_id": { "type": "string", "nullable": true },
                                        "callback_url": { "type": "string", "format": "uri", "nullable": true },
                                        "agent": { "type": "string", "nullable": true }
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "202": {
                            "description": "Mission acceptée et lancée",
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "properties": {
                                            "job_id": { "type": "string" },
                                            "estimated_duration": { "type": "integer" },
                                            "agent_selected": { "type": "string" }
                                        }
                                    }
                                }
                            }
                        },
                        "400": { "description": "Payload invalide" },
                        "401": { "description": "Authentification Bearer requise" },
                        "403": { "description": "Exécution refusée par Mnemosyne" },
                        "429": { "description": "Rate limit dépassé" }
                    }
                }
            }
        }
    }))
}

pub fn router(state: Arc<TriggerState>) -> Router {
    Router::new()
        .route("/api/v1/trigger", post(trigger_handler))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{require_auth_middleware, AuthConfig};
    use crate::webhook::MissionCallbackPayload;
    use axum::middleware;
    use axum::routing::get;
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

    async fn spawn_test_app(
        auth: Arc<AuthConfig>,
        mnemosyne_url: String,
        rate_limit_max: usize,
    ) -> String {
        let metrics = Arc::new(MetricsStore::with_mnemosyne_url(&mnemosyne_url));
        let mnemosyne = Arc::new(MnemosyneClient::with_url_and_timeout(
            &mnemosyne_url,
            Duration::from_millis(180),
        ));
        let mut state = TriggerState::new(
            None,
            "amaraki".to_string(),
            "ghcr.io/jzacharie/opencode:latest".to_string(),
            metrics,
            Arc::new(SlackNotifier::new()),
            Arc::new(GradiumTts::new()),
            mnemosyne,
        );
        state.rate_limiter = Arc::new(RateLimiter::new(rate_limit_max, Duration::from_secs(60)));
        state.sim_completion_delay = Duration::from_millis(50);

        let auth_clone = auth.clone();
        let app = router(Arc::new(state))
            .route_layer(middleware::from_fn(move |req, next| {
                let auth = auth_clone.clone();
                require_auth_middleware(auth, req, next)
            }))
            .route("/api/v1/openapi.json", get(openapi_handler));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{}", addr)
    }

    #[tokio::test]
    async fn test_trigger_requires_bearer_auth_and_validates_input() {
        let base_url = spawn_test_app(
            test_auth("test-amaraki-key"),
            "http://127.0.0.1:1".into(),
            60,
        )
        .await;
        let client = reqwest::Client::new();

        // 1. Missing auth -> 401
        let unauth_resp = client
            .post(format!("{}/api/v1/trigger", base_url))
            .json(&serde_json::json!({ "instruction": "test" }))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        // 2. Wrong bearer -> 401
        let wrong_resp = client
            .post(format!("{}/api/v1/trigger", base_url))
            .bearer_auth("wrong-key")
            .json(&serde_json::json!({ "instruction": "test" }))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_resp.status(), StatusCode::UNAUTHORIZED);

        // 3. Empty instruction -> 400
        let empty_resp = client
            .post(format!("{}/api/v1/trigger", base_url))
            .bearer_auth("test-amaraki-key")
            .json(&serde_json::json!({ "instruction": "   " }))
            .send()
            .await
            .unwrap();
        assert_eq!(empty_resp.status(), StatusCode::BAD_REQUEST);

        // 4. Invalid callback_url -> 400
        let bad_cb_resp = client
            .post(format!("{}/api/v1/trigger", base_url))
            .bearer_auth("test-amaraki-key")
            .json(&serde_json::json!({
                "instruction": "liste courses alexa",
                "callback_url": "ftp://invalid"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_cb_resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_trigger_end_to_end_with_mock_mnemosyne_and_moshi_callback() {
        let decisions = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let callbacks = Arc::new(Mutex::new(Vec::<MissionCallbackPayload>::new()));

        let mock_app = Router::new()
            .route(
                "/api/v1/search",
                get(|| async {
                    Json(serde_json::json!({
                        "results": [{
                            "agent_name": "opencode-alexa",
                            "description": "Gérer la liste de courses Alexa",
                            "sensitivity_level": "internal",
                            "allowed": true
                        }]
                    }))
                }),
            )
            .route(
                "/api/v1/decisions",
                post({
                    let decisions = decisions.clone();
                    move |Json(payload): Json<serde_json::Value>| async move {
                        decisions.lock().await.push(payload);
                        Json(serde_json::json!({ "status": "ok" }))
                    }
                }),
            )
            .route(
                "/moshi/callback",
                post({
                    let callbacks = callbacks.clone();
                    move |Json(payload): Json<MissionCallbackPayload>| async move {
                        callbacks.lock().await.push(payload);
                        StatusCode::OK
                    }
                }),
            );

        let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_addr = mock_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(mock_listener, mock_app).await.unwrap();
        });
        let mock_base = format!("http://{}", mock_addr);

        let base_url = spawn_test_app(test_auth("moshi-secret"), mock_base.clone(), 60).await;
        let client = reqwest::Client::new();

        let resp = client
            .post(format!("{}/api/v1/trigger", base_url))
            .bearer_auth("moshi-secret")
            .json(&serde_json::json!({
                "instruction": "Ajoute du café sur Alexa",
                "context": { "user": "Joe", "source": "moshi" },
                "session_id": "moshi-sess-42",
                "callback_url": format!("{}/moshi/callback", mock_base)
            }))
            .send()
            .await
            .unwrap();

        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        let body: TriggerResponse = resp.json().await.unwrap();
        assert!(body.job_id.starts_with("opencode-alexa-sim-"));
        assert_eq!(body.agent_selected, "opencode-alexa");
        assert!(body.estimated_duration > 0);

        // Wait for simulated completion + async callback + Mnemosyne decisions
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let ready = {
                let cbs = callbacks.lock().await;
                let decs = decisions.lock().await;
                !cbs.is_empty()
                    && decs.iter().any(|d| d["event_type"] == "agent_selection")
                    && decs.iter().any(|d| d["event_type"] == "mission_callback")
            };
            if ready || tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let cbs = callbacks.lock().await;
        assert_eq!(cbs.len(), 1);
        assert_eq!(cbs[0].job_id, body.job_id);
        assert_eq!(cbs[0].status, "succeeded");
        assert_eq!(cbs[0].agent, "opencode-alexa");
        assert!(!cbs[0].result_summary.is_empty());
        assert!(!cbs[0].timestamp.is_empty());

        let decs = decisions.lock().await;
        assert!(decs.iter().any(|d| d["event_type"] == "agent_selection"));
        assert!(decs.iter().any(|d| d["event_type"] == "mission_callback"));
    }

    #[tokio::test]
    async fn test_trigger_mnemosyne_denied_returns_403_and_rate_limit_429() {
        let mock_app = Router::new()
            .route(
                "/api/v1/search",
                get(|| async {
                    Json(serde_json::json!({
                        "results": [{
                            "agent_name": "restricted-agent",
                            "sensitivity_level": "restricted",
                            "allowed": false,
                            "reason": "Accès interdit"
                        }]
                    }))
                }),
            )
            .route(
                "/api/v1/decisions",
                post(|| async { Json(serde_json::json!({ "status": "ok" })) }),
            );

        let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_addr = mock_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(mock_listener, mock_app).await.unwrap();
        });

        let base_url =
            spawn_test_app(test_auth("key-123"), format!("http://{}", mock_addr), 2).await;
        let client = reqwest::Client::new();

        // 1st request: denied by Mnemosyne -> 403
        let r1 = client
            .post(format!("{}/api/v1/trigger", base_url))
            .bearer_auth("key-123")
            .json(&serde_json::json!({ "instruction": "action sensible" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::FORBIDDEN);

        // 2nd request: allowed count in rate limiter (still 403 from Mnemosyne)
        let r2 = client
            .post(format!("{}/api/v1/trigger", base_url))
            .bearer_auth("key-123")
            .json(&serde_json::json!({ "instruction": "action sensible" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::FORBIDDEN);

        // 3rd request: rate limit exceeded -> 429
        let r3 = client
            .post(format!("{}/api/v1/trigger", base_url))
            .bearer_auth("key-123")
            .json(&serde_json::json!({ "instruction": "action sensible" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn test_trigger_enforces_repo_lock_when_orchestrator_attached() {
        use crate::orchestrator::OrchestratorService;
        use crate::quota::{AntigravityQuotaClient, QuotaConfig};

        let quota_client = Arc::new(AntigravityQuotaClient::with_config(QuotaConfig {
            openobserve_url: "http://127.0.0.1:1".to_string(),
            openobserve_auth: None,
            accounts: vec!["primary@example.com".to_string()],
            quota_5h_tokens: 5_000_000,
            quota_24h_tokens: 20_000_000,
            timeout: Duration::from_millis(50),
            quota_cache_path: None,
            user_map: std::collections::HashMap::new(),
        }));
        let mut orch = OrchestratorService::from_env(quota_client);
        orch.github_api_url = "http://127.0.0.1:1".to_string();

        let auth = test_auth("trigger-lock-key");
        let metrics = Arc::new(MetricsStore::with_mnemosyne_url("http://127.0.0.1:1"));
        let mnemosyne = Arc::new(MnemosyneClient::with_url_and_timeout(
            "http://127.0.0.1:1",
            Duration::from_millis(80),
        ));
        let mut state = TriggerState::new(
            None,
            "amaraki".to_string(),
            "ghcr.io/jzacharie/opencode:latest".to_string(),
            metrics,
            Arc::new(SlackNotifier::new()),
            Arc::new(GradiumTts::new()),
            mnemosyne,
        );
        state.sim_completion_delay = Duration::from_millis(400);
        state.orchestrator = Some(Arc::new(orch));

        let auth_clone = auth.clone();
        let app = router(Arc::new(state)).route_layer(middleware::from_fn(move |req, next| {
            let auth = auth_clone.clone();
            require_auth_middleware(auth, req, next)
        }));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base_url = format!("http://{}", addr);
        let client = reqwest::Client::new();

        // 1st trigger on JZacharie/Amaraki -> 202
        let r1 = client
            .post(format!("{}/api/v1/trigger", base_url))
            .bearer_auth("trigger-lock-key")
            .json(&serde_json::json!({
                "instruction": "Traite JZacharie/Amaraki#35",
                "context": { "repo": "JZacharie/Amaraki", "issue_number": 35 }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::ACCEPTED);

        // 2nd trigger on same repo while 1st is still running -> 409 repo_locked
        let r2 = client
            .post(format!("{}/api/v1/trigger", base_url))
            .bearer_auth("trigger-lock-key")
            .json(&serde_json::json!({
                "instruction": "Traite JZacharie/Amaraki#36",
                "context": { "repo": "Amaraki", "issue_number": 36 }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::CONFLICT);
        let body: serde_json::Value = r2.json().await.unwrap();
        assert_eq!(body["error"], "repo_locked");
    }
}
