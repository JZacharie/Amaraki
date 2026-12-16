use crate::k8s;
use crate::metrics::MetricsStore;
use crate::mnemosyne::MnemosyneClient;
use crate::slack::SlackNotifier;
use crate::tts::GradiumTts;
use crate::workflow::{
    CreateWorkflowInput, GateDecision, HandoffInput, Workflow, WorkflowContextUpdate,
    WorkflowPhase, WorkflowStatus, WorkflowStore,
};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::{error, info, Instrument};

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
    #[serde(default)]
    pub traceparent: Option<String>,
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
pub struct HandoffRequest {
    pub to_agent: String,
    pub to_phase: WorkflowPhase,
    pub reason: String,
    #[serde(default)]
    pub human_validated: bool,
    #[serde(default)]
    pub context_update: Option<WorkflowContextUpdate>,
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
        .route("/api/v1/workflows/:id/handoff", post(handoff_handler))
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
    headers: HeaderMap,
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
    let incoming_traceparent = payload
        .traceparent
        .as_deref()
        .and_then(crate::otel::parse_traceparent)
        .map(|sc| crate::otel::format_span_context(&sc))
        .or_else(|| crate::otel::extract_traceparent_from_headers(&headers));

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
            traceparent: incoming_traceparent,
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
                    let handoff_meta = k8s::HandoffMetadata {
                        workflow_id: wf.id.clone(),
                        handoff_depth: wf.handoff_depth,
                        max_depth: wf.max_depth,
                        visited_agents: wf.visited_agents(),
                        traceparent: wf.traceparent.clone(),
                        stage: Some(wf.phase.as_str().to_string()),
                    };
                    let sanitized_agent = crate::otel::sanitize_otel_attribute(
                        &wf.agent_name,
                        crate::otel::MAX_OTEL_ATTR_LEN,
                    );
                    let gate_span = tracing::info_span!(
                        "amaraki.workflow.gate_approved",
                        workflow_id = %wf.id,
                        stage = %wf.phase.as_str(),
                        attempt = (wf.handoff_depth as u32) + 1,
                        agent_name = %sanitized_agent
                    );
                    crate::otel::attach_parent_traceparent(&gate_span, wf.traceparent.as_deref());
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
                        Some(&handoff_meta),
                    )
                    .instrument(gate_span)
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

pub async fn handoff_handler(
    State(state): State<Arc<WorkflowApiState>>,
    Path(id): Path<String>,
    Json(payload): Json<HandoffRequest>,
) -> Response {
    match state
        .store
        .handoff(
            &id,
            HandoffInput {
                to_agent: payload.to_agent,
                to_phase: payload.to_phase,
                reason: payload.reason,
                human_validated: payload.human_validated,
                context_update: payload.context_update,
            },
        )
        .await
    {
        Ok(mut wf) => {
            if wf.status == WorkflowStatus::Active {
                if let Some(ref client) = state.k8s_client {
                    let handoff_meta = k8s::HandoffMetadata {
                        workflow_id: wf.id.clone(),
                        handoff_depth: wf.handoff_depth,
                        max_depth: wf.max_depth,
                        visited_agents: wf.visited_agents(),
                        traceparent: wf.traceparent.clone(),
                        stage: Some(wf.phase.as_str().to_string()),
                    };
                    let sanitized_agent = crate::otel::sanitize_otel_attribute(
                        &wf.agent_name,
                        crate::otel::MAX_OTEL_ATTR_LEN,
                    );
                    let handoff_span = tracing::info_span!(
                        "amaraki.workflow.handoff",
                        workflow_id = %wf.id,
                        stage = %wf.phase.as_str(),
                        attempt = (wf.handoff_depth as u32) + 1,
                        agent_name = %sanitized_agent,
                        handoff_depth = wf.handoff_depth
                    );
                    crate::otel::attach_parent_traceparent(
                        &handoff_span,
                        wf.traceparent.as_deref(),
                    );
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
                        Some(&handoff_meta),
                    )
                    .instrument(handoff_span)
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
    async fn test_inception_to_construction_handoff_requires_hitl_and_preserves_context() {
        let state_path =
            std::env::temp_dir().join(format!("amaraki-wf-handoff-{}.json", uuid::Uuid::new_v4()));
        let base_url =
            spawn_workflow_test_app(state_path.clone(), "http://127.0.0.1:1".into()).await;
        let client = reqwest::Client::new();

        // 1. Create workflow in Inception with architect-inception
        let create_resp = client
            .post(format!("{}/api/v1/workflows", base_url))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "instruction": "Cadrer l'architecture du module paiement",
                "agent": "architect-inception",
                "bolts": [{
                    "title": "Inception",
                    "description": "Cadrage",
                    "phase": "inception"
                }, {
                    "title": "Construction",
                    "description": "Dev",
                    "phase": "construction"
                }]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::CREATED);
        let created: Workflow = create_resp.json().await.unwrap();
        assert_eq!(created.agent_name, "architect-inception");

        // Reset workflow back to Inception in store? CreateWorkflow fast-pathed to Construction
        // only on bolts[1] when low sensitivity; let's test explicit Inception workflow via store
        // or test Inception -> Construction handoff directly on a workflow in Inception phase:
        let create_inception = client
            .post(format!("{}/api/v1/workflows", base_url))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "instruction": "Cadrer l'architecture du module paiement",
                "agent": "architect-inception",
                "bolts": [{
                    "title": "Inception",
                    "description": "Cadrage",
                    "phase": "inception"
                }]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(create_inception.status(), StatusCode::CREATED);
        let wf_inc: Workflow = create_inception.json().await.unwrap();
        assert_eq!(wf_inc.phase, WorkflowPhase::Inception);

        // 2. Request handoff Inception -> Construction without human_validated -> 202 AwaitingHitl
        let handoff_resp = client
            .post(format!(
                "{}/api/v1/workflows/{}/handoff",
                base_url, wf_inc.id
            ))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "to_agent": "builder-construction",
                "to_phase": "construction",
                "reason": "Plan d'architecture validé en Inception",
                "human_validated": false,
                "context_update": {
                    "resolved_questions": ["Utiliser Stripe webhook v2"],
                    "decisions": ["Architecture hexagonale"],
                    "architecture_plan": "Module paiement isolé avec tests TDD"
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(handoff_resp.status(), StatusCode::ACCEPTED);
        let awaiting: Workflow = handoff_resp.json().await.unwrap();
        assert_eq!(awaiting.status, WorkflowStatus::AwaitingHitl);
        assert_eq!(
            awaiting
                .pending_gate
                .as_ref()
                .and_then(|g| g.target_agent.as_deref()),
            Some("builder-construction")
        );
        assert_eq!(
            awaiting.workflow_context.architecture_plan.as_deref(),
            Some("Module paiement isolé avec tests TDD")
        );

        // 3. Human approves the gate -> completes handoff to builder-construction in Construction
        let approve_resp = client
            .post(format!("{}/api/v1/workflows/{}/gate", base_url, wf_inc.id))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({ "decision": "approve" }))
            .send()
            .await
            .unwrap();
        assert_eq!(approve_resp.status(), StatusCode::OK);
        let handed_off: Workflow = approve_resp.json().await.unwrap();
        assert_eq!(handed_off.status, WorkflowStatus::Active);
        assert_eq!(handed_off.phase, WorkflowPhase::Construction);
        assert_eq!(handed_off.agent_name, "builder-construction");
        assert_eq!(handed_off.handoff_depth, 1);
        assert_eq!(handed_off.handoff_history.len(), 1);
        assert!(handed_off.handoff_history[0].human_validated);
        assert!(handed_off
            .state_markdown
            .contains("Architecture hexagonale"));
        assert!(handed_off.state_markdown.contains("Handoff History"));

        let _ = std::fs::remove_file(&state_path);
    }

    #[tokio::test]
    async fn test_handoff_cycle_detection_and_max_depth_enforcement() {
        let state_path =
            std::env::temp_dir().join(format!("amaraki-wf-bounds-{}.json", uuid::Uuid::new_v4()));
        let base_url =
            spawn_workflow_test_app(state_path.clone(), "http://127.0.0.1:1".into()).await;
        let client = reqwest::Client::new();

        let create_resp = client
            .post(format!("{}/api/v1/workflows", base_url))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "instruction": "Workflow borné multi-agents",
                "agent": "architect-inception",
                "bolts": [{
                    "title": "Inception",
                    "description": "Cadrage",
                    "phase": "inception"
                }]
            }))
            .send()
            .await
            .unwrap();
        let wf: Workflow = create_resp.json().await.unwrap();

        // Hop 1: architect-inception -> builder-construction
        let r1 = client
            .post(format!("{}/api/v1/workflows/{}/handoff", base_url, wf.id))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "to_agent": "builder-construction",
                "to_phase": "construction",
                "reason": "Hop 1",
                "human_validated": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);

        // Cycle check: builder-construction -> architect-inception must be rejected (409)
        let cycle_resp = client
            .post(format!("{}/api/v1/workflows/{}/handoff", base_url, wf.id))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "to_agent": "architect-inception",
                "to_phase": "inception",
                "reason": "Cycle attempt",
                "human_validated": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(cycle_resp.status(), StatusCode::CONFLICT);

        // Hop 2: builder-construction -> verifier-operations
        let r2 = client
            .post(format!("{}/api/v1/workflows/{}/handoff", base_url, wf.id))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "to_agent": "verifier-operations",
                "to_phase": "verification",
                "reason": "Hop 2",
                "human_validated": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);

        // Hop 3: verifier-operations -> opencode-openobserve (reaches max_depth = 3)
        let r3 = client
            .post(format!("{}/api/v1/workflows/{}/handoff", base_url, wf.id))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "to_agent": "opencode-openobserve",
                "to_phase": "operations",
                "reason": "Hop 3",
                "human_validated": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::OK);

        // Hop 4: exceeds max_depth (3/3) -> rejected (409)
        let r4 = client
            .post(format!("{}/api/v1/workflows/{}/handoff", base_url, wf.id))
            .bearer_auth("wf-test-key")
            .json(&serde_json::json!({
                "to_agent": "antigravity-mail",
                "to_phase": "operations",
                "reason": "Hop 4 exceeds max_depth",
                "human_validated": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r4.status(), StatusCode::CONFLICT);

        let _ = std::fs::remove_file(&state_path);
    }
}
