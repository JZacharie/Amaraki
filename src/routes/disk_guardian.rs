use axum::{
    extract::State,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::disk_guardian::{self, GuardianConfig, GuardianReport};
use crate::metrics::MetricsStore;

#[derive(Clone)]
pub struct DiskGuardianApiState {
    pub k8s_client: Option<kube::Client>,
    pub metrics: Arc<MetricsStore>,
    pub last_report: Arc<RwLock<Option<GuardianReport>>>,
}

impl DiskGuardianApiState {
    pub fn new(k8s_client: Option<kube::Client>, metrics: Arc<MetricsStore>) -> Self {
        Self {
            k8s_client,
            metrics,
            last_report: Arc::new(RwLock::new(None)),
        }
    }
}

pub fn router(state: Arc<DiskGuardianApiState>) -> Router {
    Router::new()
        .route("/api/disk-guardian/config", get(get_config_handler))
        .route("/api/disk-guardian/status", get(get_status_handler))
        .route("/api/disk-guardian/run", post(run_guardian_handler))
        .with_state(state)
}

async fn get_config_handler() -> impl IntoResponse {
    match GuardianConfig::from_env() {
        Ok(cfg) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "config": cfg.to_public(),
            })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "ok": false,
                "error": err.to_string(),
            })),
        ),
    }
}

async fn get_status_handler(State(state): State<Arc<DiskGuardianApiState>>) -> impl IntoResponse {
    let report = state.last_report.read().await.clone();
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "last_report": report,
        })),
    )
}

async fn run_guardian_handler(State(state): State<Arc<DiskGuardianApiState>>) -> impl IntoResponse {
    match disk_guardian::run_from_env(state.k8s_client.clone(), Some(&state.metrics), false).await {
        Ok(report) => {
            *state.last_report.write().await = Some(report.clone());
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "report": report,
                })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "ok": false,
                "error": err.to_string(),
            })),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn spawn_test_app(state: Arc<DiskGuardianApiState>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let app = router(state);
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{}", addr)
    }

    #[tokio::test]
    async fn status_and_config_routes_return_sanitized_json() {
        let metrics = Arc::new(MetricsStore::new());
        let state = Arc::new(DiskGuardianApiState::new(None, metrics));
        let base_url = spawn_test_app(state).await;
        let client = reqwest::Client::new();

        let resp_status = client
            .get(format!("{}/api/disk-guardian/status", base_url))
            .send()
            .await
            .expect("status response");
        assert_eq!(resp_status.status(), reqwest::StatusCode::OK);
        let status_json: serde_json::Value = resp_status.json().await.expect("json");
        assert_eq!(status_json["ok"], true);
        assert!(status_json["last_report"].is_null());

        let resp_cfg = client
            .get(format!("{}/api/disk-guardian/config", base_url))
            .send()
            .await
            .expect("config response");
        assert_eq!(resp_cfg.status(), reqwest::StatusCode::OK);
        let cfg_json: serde_json::Value = resp_cfg.json().await.expect("json");
        assert_eq!(cfg_json["ok"], true);
        assert_eq!(cfg_json["config"]["slack_channel"], "#kusanagi-alerts");
        assert!(cfg_json["config"].get("slack_webhook_url").is_none());
        assert!(cfg_json["config"].get("github_token").is_none());
    }
}
