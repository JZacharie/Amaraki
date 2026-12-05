use crate::k8s;
use crate::metrics::MetricsStore;
use crate::mnemosyne::MnemosyneClient;
use crate::slack::SlackNotifier;
use crate::tts::GradiumTts;
use crate::workflow::{
    CreateWorkflowInput, GateDecision, HandoffInput, Workflow, WorkflowPhase, WorkflowStatus,
    WorkflowStore,
};
use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::{error, info};

#[derive(Clone)]
pub struct WorkflowApiState {
    pub store: Arc<WorkflowStore>,
    pub mnemosyne: Arc<MnemosyneClient>,
    pub k8s_client: Option<kube::Client>,
    pub namespace: String,
    pub agent_runner_image: String,
    pub metrics: Arc<MetricsStore>,
    pub slack_notifier: Arc<SlackNotifier>,
    pub gradium_tts: Arc<GradiumTts>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateWorkflowRequest {
    pub instruction: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub thread_ts: Option<String>,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub bolts: Option<Vec<CreateBoltInput>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateBoltInput {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_construction_phase")]
    pub phase: WorkflowPhase,
}

fn default_construction_phase() -> WorkflowPhase {
    WorkflowPhase::Construction
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResolveGateRequest {
    pub decision: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AdvanceBoltRequest {
    #[serde(default)]
    pub output_summary: Option<String>,
    #[serde(default)]
    pub skip_hitl: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HandoffWorkflowRequest {
    pub target_agent: String,
    #[serde(default)]
    pub target_phase: Option<WorkflowPhase>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub resolved_questions: Vec<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub architecture_plan: Option<String>,
    #[serde(default)]
    pub artifacts: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub skip_hitl: bool,
}

pub fn build_job_handoff_context(wf: &Workflow) -> k8s::JobHandoffContext {
    let workflow_context_json = serde_json::to_string(&wf.workflow_context).ok();
    k8s::JobHandoffContext {
        workflow_id: wf.id.clone(),
        depth: wf.workflow_context.handoff_depth,
        max_depth: wf.workflow_context.max_depth,
        visited_agents: wf.workflow_context.visited_agents.clone(),
        workflow_context_json,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowListResponse {
    pub total: usize,
    pub workflows: Vec<Workflow>,
}

pub fn router(state: Arc<WorkflowApiState>) -> Router {
    Router::new()
        .route("/api/v1/workflows", get(list_workflows_handler))
        .route("/api/v1/workflows", post(create_workflow_handler))
        .route("/api/v1/workflows/:id", get(get_workflow_handler))
        .route(
            "/api/v1/workflows/:id/state.md",
            get(get_workflow_state_md_handler),
        )
        .route("/api/v1/workflows/:id/gate", post(resolve_gate_handler))
        .route("/api/v1/workflows/:id/advance", post(advance_bolt_handler))
        .route(
            "/api/v1/workflows/:id/handoff",
            post(handoff_workflow_handler),
        )
        .with_state(state)
}

pub async fn list_workflows_handler(State(state): State<Arc<WorkflowApiState>>) -> Response {
    let workflows = state.store.list().await;
    Json(WorkflowListResponse {
        total: workflows.len(),
        workflows,
    })
    .into_response()
}

pub async fn get_workflow_handler(
    State(state): State<Arc<WorkflowApiState>>,
    Path(id): Path<String>,
) -> Response {
    match state.store.get(&id).await {
        Some(wf) => Json(wf).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": format!("Workflow '{}' introuvable", id) })),
        )
            .into_response(),
    }
}

pub async fn get_workflow_state_md_handler(
    State(state): State<Arc<WorkflowApiState>>,
    Path(id): Path<String>,
) -> Response {
    match state.store.get(&id).await {
        Some(wf) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/markdown; charset=utf-8")],
            wf.state_markdown,
        )
            .into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": format!("Workflow '{}' introuvable", id) })),
        )
            .into_response(),
    }
}

pub async fn create_workflow_handler(
    State(state): State<Arc<WorkflowApiState>>,
    Json(payload): Json<CreateWorkflowRequest>,
) -> Response {
    let instruction = payload.instruction.trim();
    if instruction.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Le champ 'instruction' est requis" })),
        )
            .into_response();
    }

    let selection = state
        .mnemosyne
        .consult_for_task(instruction, payload.agent.as_deref())
        .await;

    if !selection.allowed {
        state
            .mnemosyne
            .record_selection_decision(None, instruction, &selection);
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "Exécution refusée par Mnemosyne",
                "agent": selection.agent_name,
                "sensitivity_level": selection.sensitivity_level,
                "reason": selection.reason
            })),
        )
            .into_response();
    }

    let channel = payload
        .channel
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("api-v1-workflows")
        .to_string();
    let thread_ts = payload
        .thread_ts
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("api-v1")
        .to_string();
    let session_key = crate::gatekeeper::GatekeeperStore::make_key(&channel, Some(&thread_ts));

    let custom_bolts = payload.bolts.map(|list| {
        list.into_iter()
            .map(|b| (b.title, b.description, b.phase))
            .collect()
    });

    let wf = state
        .store
        .create_workflow(CreateWorkflowInput {
            session_key,
            channel,
            thread_ts,
            user: payload.user,
            agent_name: selection.agent_name,
            instruction: instruction.to_string(),
            sensitivity_level: selection.sensitivity_level,
            action_summary: selection.action_summary,
            custom_bolts,
        })
        .await;

    state
        .mnemosyne
        .record_workflow_decision(&wf, "workflow_created");
    info!(
        "[WORKFLOW] 🆕 Workflow '{}' créé (agent='{}', phase='{}', status='{}')",
        wf.id,
        wf.agent_name,
        wf.phase.as_str(),
        wf.status.as_str()
    );

    let code = if wf.status == WorkflowStatus::AwaitingHitl {
        StatusCode::ACCEPTED
    } else {
        StatusCode::CREATED
    };
    (code, Json(wf)).into_response()
}

pub async fn resolve_gate_handler(
    State(state): State<Arc<WorkflowApiState>>,
    Path(id): Path<String>,
    Json(payload): Json<ResolveGateRequest>,
) -> Response {
    let decision = match payload.decision.trim().to_lowercase().as_str() {
        "approve" | "approved" | "yes" | "oui" | "ok" | "go" => GateDecision::Approve,
        "reject" | "rejected" | "no" | "non" => GateDecision::Reject,
        "abort" | "aborted" | "stop" | "cancel" => GateDecision::Abort,
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": format!("Décision HITL invalide: '{}' (attendu: approve, reject, abort)", other)
                })),
            )
                .into_response();
        }
    };

    match state.store.resolve_gate(&id, decision.clone()).await {
        Ok(mut wf) => {
            if decision == GateDecision::Approve && wf.status == WorkflowStatus::Active {
                if let Some(ref client) = state.k8s_client {
                    let handoff_ctx = build_job_handoff_context(&wf);
                    match k8s::spawn_agent_job_with_handoff(
                        client,
                        &state.namespace,
                        &state.agent_runner_image,
                        &wf.agent_name,
                        &wf.instruction,
                        &wf.channel,
                        &wf.thread_ts,
                        &state.metrics,
                        Some(&wf.state_markdown),
                        Some(&handoff_ctx),
                    )
                    .await
                    {
                        Ok(job_id) => {
                            if let Ok(updated) = state
                                .store
                                .attach_job_to_current_bolt(&wf.id, &job_id)
                                .await
                            {
                                wf = updated;
                            }
                            k8s::spawn_job_report_watcher(
                                client.clone(),
                                state.namespace.clone(),
                                job_id,
                                wf.agent_name.clone(),
                                wf.channel.clone(),
                                Some(wf.thread_ts.clone()),
                                state.slack_notifier.clone(),
                                state.gradium_tts.clone(),
                                state.metrics.clone(),
                            );
                        }
                        Err(e) => {
                            error!(
                                "[WORKFLOW] 💥 Erreur spawn K8s job après gate '{}': {}",
                                wf.id, e
                            );
                        }
                    }
                }
            }
            Json(wf).into_response()
        }
        Err(msg) => {
            let status = if msg.contains("introuvable") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::CONFLICT
            };
            (status, Json(serde_json::json!({ "error": msg }))).into_response()
        }
    }
}

pub async fn advance_bolt_handler(
    State(state): State<Arc<WorkflowApiState>>,
    Path(id): Path<String>,
    Json(payload): Json<AdvanceBoltRequest>,
) -> Response {
    match state
        .store
        .advance_bolt(&id, payload.output_summary, payload.skip_hitl)
        .await
    {
        Ok(wf) => Json(wf).into_response(),
        Err(msg) => {
            let status = if msg.contains("introuvable") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::CONFLICT
            };
            (status, Json(serde_json::json!({ "error": msg }))).into_response()
        }
    }
}

pub async fn handoff_workflow_handler(
    State(state): State<Arc<WorkflowApiState>>,
    Path(id): Path<String>,
    Json(payload): Json<HandoffWorkflowRequest>,
) -> Response {
    let input = HandoffInput {
        target_agent: payload.target_agent,
        target_phase: payload.target_phase,
        reason: payload.reason,
        resolved_questions: payload.resolved_questions,
        decisions: payload.decisions,
        architecture_plan: payload.architecture_plan,
        artifacts: payload.artifacts,
        skip_hitl: payload.skip_hitl,
    };

    match state.store.request_handoff(&id, input).await {
        Ok(mut wf) => {
            if wf.status == WorkflowStatus::Active {
                if let Some(ref client) = state.k8s_client {
                    let handoff_ctx = build_job_handoff_context(&wf);
                    match k8s::spawn_agent_job_with_handoff(
                        client,
                        &state.namespace,
                        &state.agent_runner_image,
                        &wf.agent_name,
                        &wf.instruction,
                        &wf.channel,
                        &wf.thread_ts,
                        &state.metrics,
                        Some(&wf.state_markdown),
                        Some(&handoff_ctx),
                    )
                    .await
                    {
                        Ok(job_id) => {
                            if let Ok(updated) = state
                                .store
                                .attach_job_to_current_bolt(&wf.id, &job_id)
                                .await
                            {
                                wf = updated;
                            }
                            k8s::spawn_job_report_watcher(
                                client.clone(),
                                state.namespace.clone(),
                                job_id,
                                wf.agent_name.clone(),
                                wf.channel.clone(),
                                Some(wf.thread_ts.clone()),
                                state.slack_notifier.clone(),
                                state.gradium_tts.clone(),
                                state.metrics.clone(),
                            );
                        }
                        Err(e) => {
                            error!(
                                "[WORKFLOW] 💥 Erreur spawn K8s job lors du handoff '{}': {}",
                                wf.id, e
                            );
                        }
                    }
                }
            }
            let code = if wf.status == WorkflowStatus::AwaitingHitl {
                StatusCode::ACCEPTED
            } else {
                StatusCode::OK
            };
            (code, Json(wf)).into_response()
        }
        Err(msg) => {
            let status = if msg.contains("introuvable") {
                StatusCode::NOT_FOUND
            } else if msg.contains("requis") {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::CONFLICT
            };
            (status, Json(serde_json::json!({ "error": msg }))).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{require_auth_middleware, AuthConfig};
    use axum::middleware;
    use tokio::net::TcpListener;

    async fn spawn_workflow_test_app(
        state_path: std::path::PathBuf,
        mnemosyne_url: String,
    ) -> String {
        let auth = Arc::new(AuthConfig {
            username: "admin".to_string(),
            password_hash: "pass".to_string(),
            api_key: Some("wf-test-key".to_string()),
            allow_anonymous_metrics: true,
            sessions: Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
        });
        let mnemosyne = Arc::new(MnemosyneClient::with_url_and_timeout(
            mnemosyne_url,
            std::time::Duration::from_millis(200),
        ));
        let store = Arc::new(WorkflowStore::with_state_path(
            state_path,
            Some(mnemosyne.clone()),
        ));
        let api_state = Arc::new(WorkflowApiState {
            store,
            mnemosyne,
            k8s_client: None,
            namespace: "amaraki-qa".into(),
            agent_runner_image: "ghcr.io/jzacharie/opencode:latest".into(),
            metrics: Arc::new(MetricsStore::new()),
            slack_notifier: Arc::new(SlackNotifier::new()),
            gradium_tts: Arc::new(GradiumTts::new()),
        });

        let auth_clone = auth.clone();
        let app = router(api_state).route_layer(middleware::from_fn(move |req, next| {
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

    #[tokio::test]
    async fn test_workflows_api_lifecycle_and_aidlc_state_md() {
        let state_path =
            std::env::temp_dir().join(format!("amaraki-wf-api-{}.json", uuid::Uuid::new_v4()));
        let base_url =
            spawn_workflow_test_app(state_path.clone(), "http://127.0.0.1:1".into()).await;
        let client = reqwest::Client::new();

        // Create sensitive workflow -> pauses at HITL gate (202 Accepted)
        let create_resp = client
            .post(format!("{}/api/v1/workflows", base_url))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "instruction": "Déploie le chart Helm en production",
                "agent": "opencode-cluster-remediator"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::ACCEPTED);
        let created: Workflow = create_resp.json().await.unwrap();
        assert_eq!(created.status, WorkflowStatus::AwaitingHitl);

        // Fetch aidlc-state.md
        let md_resp = client
            .get(format!(
                "{}/api/v1/workflows/{}/state.md",
                base_url, created.id
            ))
            .bearer_auth("wf-test-key")
            .send()
            .await
            .unwrap();
        assert_eq!(md_resp.status(), StatusCode::OK);
        let md = md_resp.text().await.unwrap();
        assert!(md.contains("aidlc-state.md"));
        assert!(md.contains(&created.id));

        // Approve gate
        let gate_resp = client
            .post(format!("{}/api/v1/workflows/{}/gate", base_url, created.id))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({ "decision": "approve" }))
            .send()
            .await
            .unwrap();
        assert_eq!(gate_resp.status(), StatusCode::OK);
        let resumed: Workflow = gate_resp.json().await.unwrap();
        assert_eq!(resumed.status, WorkflowStatus::Active);
        assert_eq!(resumed.phase, WorkflowPhase::Construction);

        // List workflows
        let list_resp = client
            .get(format!("{}/api/v1/workflows", base_url))
            .bearer_auth("wf-test-key")
            .send()
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_json: serde_json::Value = list_resp.json().await.unwrap();
        assert_eq!(list_json["total"], 1);

        let _ = std::fs::remove_file(&state_path);
    }

    #[tokio::test]
    async fn test_workflows_api_inception_to_construction_handoff_and_bounds() {
        let state_path = std::env::temp_dir().join(format!(
            "amaraki-wf-handoff-api-{}.json",
            uuid::Uuid::new_v4()
        ));
        let base_url =
            spawn_workflow_test_app(state_path.clone(), "http://127.0.0.1:1".into()).await;
        let client = reqwest::Client::new();

        // Create workflow starting in Inception (single Inception bolt first)
        let create_resp = client
            .post(format!("{}/api/v1/workflows", base_url))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "instruction": "Cadrer puis construire le nouveau module",
                "agent": "architect-inception",
                "bolts": [
                    { "title": "Inception", "description": "Cadrage", "phase": "inception" }
                ]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::CREATED);
        let created: Workflow = create_resp.json().await.unwrap();
        assert_eq!(created.phase, WorkflowPhase::Inception);
        assert_eq!(created.agent_name, "architect-inception");

        // Request handoff Inception -> Construction (triggers HITL gate -> 202 Accepted)
        let handoff_resp = client
            .post(format!(
                "{}/api/v1/workflows/{}/handoff",
                base_url, created.id
            ))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "target_agent": "builder-construction",
                "target_phase": "construction",
                "reason": "Cadrage terminé, passage en Construction",
                "resolved_questions": ["Q1: API REST ou gRPC ? REST"],
                "decisions": ["D1: Handoffs bornés à 3 sauts"],
                "architecture_plan": "Small Mob Broad Agents"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(handoff_resp.status(), StatusCode::ACCEPTED);
        let paused: Workflow = handoff_resp.json().await.unwrap();
        assert_eq!(paused.status, WorkflowStatus::AwaitingHitl);

        // Approve gate -> transitions to builder-construction in Construction with shared context
        let gate_resp = client
            .post(format!("{}/api/v1/workflows/{}/gate", base_url, created.id))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({ "decision": "approve" }))
            .send()
            .await
            .unwrap();
        assert_eq!(gate_resp.status(), StatusCode::OK);
        let resumed: Workflow = gate_resp.json().await.unwrap();
        assert_eq!(resumed.status, WorkflowStatus::Active);
        assert_eq!(resumed.phase, WorkflowPhase::Construction);
        assert_eq!(resumed.agent_name, "builder-construction");
        assert_eq!(resumed.workflow_context.handoff_depth, 1);
        assert_eq!(
            resumed.workflow_context.architecture_plan.as_deref(),
            Some("Small Mob Broad Agents")
        );

        // Cycle attempt back to architect-inception -> 409 Conflict
        let cycle_resp = client
            .post(format!(
                "{}/api/v1/workflows/{}/handoff",
                base_url, created.id
            ))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "target_agent": "architect-inception",
                "skip_hitl": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(cycle_resp.status(), StatusCode::CONFLICT);

        let _ = std::fs::remove_file(&state_path);
    }
}
