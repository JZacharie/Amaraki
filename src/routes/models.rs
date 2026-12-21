use crate::model_catalog::{
    sanitize_issue_id, IssueLaunchAuditEntry, ModelCatalogService, PrecalcRequest,
};
use crate::routes::trigger::{trigger_handler, TriggerPayload, TriggerState};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::{info, warn};

#[derive(Clone)]
pub struct ModelApiState {
    pub catalog: Arc<ModelCatalogService>,
    pub trigger: Arc<TriggerState>,
}

#[derive(Debug, Default, Deserialize)]
pub struct PrecalcQuery {
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub labels: Option<String>,
    #[serde(default)]
    pub refresh: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LaunchIssuePayload {
    pub model: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub instruction: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub callback_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchIssueResponse {
    pub ok: bool,
    pub issue_id: String,
    pub model: String,
    pub model_id: String,
    pub agent_selected: String,
    pub job_id: Option<String>,
    pub estimated_duration: Option<u64>,
    pub status: String,
    pub raw: serde_json::Value,
}

pub fn router(state: Arc<ModelApiState>) -> Router {
    Router::new()
        .route("/api/v1/models", get(list_models_handler))
        .route(
            "/api/v1/issue/:id/precalc",
            get(get_issue_precalc_handler).post(compute_issue_precalc_handler),
        )
        .route(
            "/api/v1/issue/:id/precalc/audit",
            get(get_issue_precalc_audit_handler),
        )
        .route("/api/v1/issue/:id/launch", post(launch_issue_handler))
        .with_state(state)
}

pub async fn list_models_handler(State(state): State<Arc<ModelApiState>>) -> Response {
    let catalog = state.catalog.get_catalog().await;
    (StatusCode::OK, Json(catalog)).into_response()
}

pub async fn get_issue_precalc_handler(
    State(state): State<Arc<ModelApiState>>,
    Path(id): Path<String>,
    Query(query): Query<PrecalcQuery>,
) -> Response {
    let labels = query
        .labels
        .as_deref()
        .map(|raw| {
            raw.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let req = PrecalcRequest {
        repo: query.repo,
        title: query.title,
        body: None,
        url: None,
        labels,
        refresh: query.refresh.unwrap_or(false),
    };

    match state
        .catalog
        .get_or_compute_precalc(&id, &req, Some("togusa-ui"))
        .await
    {
        Ok((result, elapsed)) => {
            state.trigger.metrics.record_precalc_duration(elapsed);
            (StatusCode::OK, Json(result)).into_response()
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid_issue_id",
                "message": err.message,
            })),
        )
            .into_response(),
    }
}

pub async fn compute_issue_precalc_handler(
    State(state): State<Arc<ModelApiState>>,
    Path(id): Path<String>,
    Json(payload): Json<PrecalcRequest>,
) -> Response {
    let mut req = payload;
    req.refresh = true;
    match state
        .catalog
        .get_or_compute_precalc(&id, &req, Some("api-precalc"))
        .await
    {
        Ok((result, elapsed)) => {
            state.trigger.metrics.record_precalc_duration(elapsed);
            (StatusCode::OK, Json(result)).into_response()
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid_issue_id",
                "message": err.message,
            })),
        )
            .into_response(),
    }
}

pub async fn get_issue_precalc_audit_handler(
    State(state): State<Arc<ModelApiState>>,
    Path(id): Path<String>,
) -> Response {
    let clean_id = match sanitize_issue_id(&id) {
        Ok(val) => val,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "invalid_issue_id",
                    "message": err.message,
                })),
            )
                .into_response();
        }
    };
    let entries = state.catalog.get_audit_for_issue(&clean_id).await;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "issue_id": clean_id,
            "entries": entries,
        })),
    )
        .into_response()
}

pub async fn launch_issue_handler(
    State(state): State<Arc<ModelApiState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(payload): Json<LaunchIssuePayload>,
) -> Response {
    let clean_id = match sanitize_issue_id(&id) {
        Ok(val) => val,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "invalid_issue_id",
                    "message": err.message,
                })),
            )
                .into_response();
        }
    };

    let selected = match state.catalog.find_model(&payload.model).await {
        Some(m) => m,
        None => {
            warn!(
                "[MODELS] ⛔ Modèle inconnu demandé pour issue='{}': '{}'",
                clean_id, payload.model
            );
            state
                .trigger
                .metrics
                .record_agent_launch(&payload.model, false)
                .await;
            state
                .catalog
                .record_audit(IssueLaunchAuditEntry {
                    timestamp: Utc::now(),
                    issue_id: clean_id.clone(),
                    event: "agent_launch_rejected".to_string(),
                    model_id: Some(payload.model.clone()),
                    model_name: None,
                    agent: payload.agent.clone(),
                    job_id: None,
                    actor: Some("togusa-ui".to_string()),
                    status: "rejected".to_string(),
                    detail: Some("Unknown model requested".to_string()),
                })
                .await;
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "unknown_model",
                    "message": format!("Model '{}' is not in the Amaraki model catalog", payload.model),
                })),
            )
                .into_response();
        }
    };

    let agent_name = payload
        .agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&selected.default_agent)
        .to_string();

    let repo = payload
        .repo
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let title = payload
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let issue_url = payload
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            repo.as_ref()
                .map(|r| format!("https://github.com/{}/issues/{}", r, clean_id))
        });

    let instruction = payload
        .instruction
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| match (&repo, &title) {
            (Some(r), Some(t)) => format!(
                "Handle issue {}#{} (« {} ») using model {} ({}).",
                r, clean_id, t, selected.name, selected.model_id
            ),
            (Some(r), None) => format!(
                "Handle issue {}#{} using model {} ({}).",
                r, clean_id, selected.name, selected.model_id
            ),
            _ => format!(
                "Handle issue #{} using model {} ({}).",
                clean_id, selected.name, selected.model_id
            ),
        });

    let context = serde_json::json!({
        "repo": repo,
        "issue_number": clean_id.parse::<u64>().ok(),
        "issue_id": clean_id,
        "issue_url": issue_url,
        "issue_title": title,
        "source": "togusa-model-selector",
        "selected_model_id": selected.id,
        "selected_model_name": selected.name,
        "selected_runtime_model": selected.model_id,
        "selected_provider": selected.provider,
    });

    info!(
        "[MODELS] 🎯 Sélection utilisateur enregistrée: issue='{}', model='{}' ({}), agent='{}'",
        clean_id, selected.name, selected.model_id, agent_name
    );

    state
        .catalog
        .record_audit(IssueLaunchAuditEntry {
            timestamp: Utc::now(),
            issue_id: clean_id.clone(),
            event: "model_selected".to_string(),
            model_id: Some(selected.id.clone()),
            model_name: Some(selected.name.clone()),
            agent: Some(agent_name.clone()),
            job_id: None,
            actor: Some("togusa-ui".to_string()),
            status: "selected".to_string(),
            detail: Some(format!("runtime_model={}", selected.model_id)),
        })
        .await;

    let trigger_payload = TriggerPayload {
        instruction,
        context: Some(context),
        session_id: payload
            .session_id
            .or_else(|| Some("togusa-model-selector".to_string())),
        callback_url: payload.callback_url,
        agent: Some(agent_name.clone()),
    };

    let trigger_response =
        trigger_handler(State(state.trigger.clone()), headers, Json(trigger_payload)).await;
    let status = trigger_response.status();
    let body_bytes = axum::body::to_bytes(trigger_response.into_body(), 1024 * 1024)
        .await
        .unwrap_or_default();
    let raw: serde_json::Value = serde_json::from_slice(&body_bytes)
        .unwrap_or_else(|_| serde_json::json!({ "raw": String::from_utf8_lossy(&body_bytes) }));

    let ok = status.is_success();
    state
        .trigger
        .metrics
        .record_agent_launch(&selected.id, ok)
        .await;

    let job_id = raw
        .get("job_id")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let estimated_duration = raw.get("estimated_duration").and_then(|v| v.as_u64());
    let agent_selected = raw
        .get("agent_selected")
        .and_then(|v| v.as_str())
        .unwrap_or(&agent_name)
        .to_string();

    state
        .catalog
        .record_audit(IssueLaunchAuditEntry {
            timestamp: Utc::now(),
            issue_id: clean_id.clone(),
            event: if ok {
                "agent_launch_succeeded".to_string()
            } else {
                "agent_launch_failed".to_string()
            },
            model_id: Some(selected.id.clone()),
            model_name: Some(selected.name.clone()),
            agent: Some(agent_selected.clone()),
            job_id: job_id.clone(),
            actor: Some("togusa-ui".to_string()),
            status: status.as_u16().to_string(),
            detail: raw
                .get("message")
                .or_else(|| raw.get("error"))
                .and_then(|v| v.as_str())
                .map(ToString::to_string),
        })
        .await;

    let resp = LaunchIssueResponse {
        ok,
        issue_id: clean_id,
        model: selected.name,
        model_id: selected.id,
        agent_selected,
        job_id,
        estimated_duration,
        status: if ok {
            "launched".to_string()
        } else {
            "failed".to_string()
        },
        raw,
    };

    (status, Json(resp)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{require_auth_middleware, AuthConfig};
    use crate::metrics::MetricsStore;
    use crate::mnemosyne::MnemosyneClient;
    use crate::slack::SlackNotifier;
    use crate::tts::GradiumTts;
    use axum::middleware;
    use std::collections::HashMap;
    use std::time::Duration;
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

    async fn spawn_test_server(api_key: &str) -> (String, Arc<MetricsStore>) {
        let metrics = Arc::new(MetricsStore::with_mnemosyne_url("http://127.0.0.1:9"));
        let mnemosyne = Arc::new(MnemosyneClient::with_url_and_timeout(
            "http://127.0.0.1:9",
            Duration::from_millis(120),
        ));
        let mut trigger_state = TriggerState::new(
            None,
            "amaraki".to_string(),
            "ghcr.io/jzacharie/opencode:latest".to_string(),
            metrics.clone(),
            Arc::new(SlackNotifier::new()),
            Arc::new(GradiumTts::new()),
            mnemosyne,
        );
        trigger_state.sim_completion_delay = Duration::from_millis(20);
        let catalog = Arc::new(ModelCatalogService::with_paths(None, None));
        let state = Arc::new(ModelApiState {
            catalog,
            trigger: Arc::new(trigger_state),
        });

        let auth = test_auth(api_key);
        let app = router(state).route_layer(middleware::from_fn(move |req, next| {
            let auth = auth.clone();
            require_auth_middleware(auth, req, next)
        }));

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().expect("local addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        (format!("http://{}", addr), metrics)
    }

    #[tokio::test]
    async fn models_precalc_launch_and_audit_flow_end_to_end() {
        let api_key = "test-model-selector-key";
        let (base_url, metrics) = spawn_test_server(api_key).await;
        let client = reqwest::Client::new();

        // 1. Auth required
        let unauth = client
            .get(format!("{}/api/v1/issue/92/precalc", base_url))
            .send()
            .await
            .expect("unauth request");
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // 2. Catalog endpoint returns 3 models
        let cat_resp = client
            .get(format!("{}/api/v1/models", base_url))
            .bearer_auth(api_key)
            .send()
            .await
            .expect("models request");
        assert_eq!(cat_resp.status(), StatusCode::OK);
        let cat_json: serde_json::Value = cat_resp.json().await.expect("models json");
        assert_eq!(cat_json["models"].as_array().map(|a| a.len()), Some(3));

        // 3. Precalc POST computes & persists
        let precalc_resp = client
            .post(format!("{}/api/v1/issue/92/precalc", base_url))
            .bearer_auth(api_key)
            .json(&serde_json::json!({
                "repo": "JZacharie/Amaraki",
                "title": "Add Web UI in Togusa",
                "body": "Full stack model selector feature",
                "labels": ["feature"]
            }))
            .send()
            .await
            .expect("precalc post");
        assert_eq!(precalc_resp.status(), StatusCode::OK);
        let precalc_json: serde_json::Value = precalc_resp.json().await.expect("precalc json");
        assert_eq!(precalc_json["source"], "computed");
        assert_eq!(precalc_json["models"].as_array().map(|a| a.len()), Some(3));

        // 4. Subsequent GET returns cached value
        let cached_resp = client
            .get(format!("{}/api/v1/issue/92/precalc", base_url))
            .bearer_auth(api_key)
            .send()
            .await
            .expect("precalc get");
        assert_eq!(cached_resp.status(), StatusCode::OK);
        let cached_json: serde_json::Value = cached_resp.json().await.expect("cached json");
        assert_eq!(cached_json["source"], "cached");

        // 5. Invalid model rejected with 400
        let bad_launch = client
            .post(format!("{}/api/v1/issue/92/launch", base_url))
            .bearer_auth(api_key)
            .json(&serde_json::json!({ "model": "nonexistent-model" }))
            .send()
            .await
            .expect("bad launch");
        assert_eq!(bad_launch.status(), StatusCode::BAD_REQUEST);

        // 6. Valid launch succeeds
        let launch_resp = client
            .post(format!("{}/api/v1/issue/92/launch", base_url))
            .bearer_auth(api_key)
            .json(&serde_json::json!({
                "model": "antigravity-neon-medium",
                "repo": "JZacharie/Amaraki",
                "title": "Add Web UI in Togusa"
            }))
            .send()
            .await
            .expect("valid launch");
        assert!(launch_resp.status().is_success());
        let launch_json: LaunchIssueResponse = launch_resp.json().await.expect("launch json");
        assert!(launch_json.ok);
        assert_eq!(launch_json.model_id, "antigravity-neon-medium");
        assert_eq!(launch_json.model, "Antigravity Neon – Medium");

        // 7. Audit trail contains compute, fetch, rejected, selected, and launched events
        let audit_resp = client
            .get(format!("{}/api/v1/issue/92/precalc/audit", base_url))
            .bearer_auth(api_key)
            .send()
            .await
            .expect("audit request");
        assert_eq!(audit_resp.status(), StatusCode::OK);
        let audit_json: serde_json::Value = audit_resp.json().await.expect("audit json");
        let events: Vec<&str> = audit_json["entries"]
            .as_array()
            .expect("entries array")
            .iter()
            .filter_map(|e| e["event"].as_str())
            .collect();
        assert!(events.contains(&"precalc_computed"));
        assert!(events.contains(&"precalc_fetch"));
        assert!(events.contains(&"agent_launch_rejected"));
        assert!(events.contains(&"model_selected"));
        assert!(events.contains(&"agent_launch_succeeded"));

        // 8. Prometheus output includes new metrics
        let prom = metrics.to_prometheus_text("amaraki").await;
        assert!(prom.contains("precalc_duration_seconds "));
        assert!(prom.contains("precalc_executions_total "));
        assert!(prom.contains("agent_launch_success_total{model=\"antigravity-neon-medium\"} 1"));
        assert!(prom.contains("agent_launch_failure_total{model=\"nonexistent-model\"} 1"));
    }
}
