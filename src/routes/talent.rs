//! Protected HTTP routes wiring Phase 2 & Phase 4 capabilities:
//! - Talent Broker mission leases & ephemeral ConfigMap preview
//! - Engagement Lead Quality Gates, Pre-Prod Canary feedback & BMAD SRE FinOps feedback
//! - Post-Mortem / L&D HR evaluation loop

use crate::engagement_lead::{
    evaluate_quality_gates, render_contract_rules_block, BusinessRuleConstraint,
    PreProdCanaryFeedback, QualityGateInput,
};
use crate::postmortem_ld::{
    run_postmortem_ld_loop, MissionOutcomeMetrics, MissionTelemetryContext,
};
use crate::talent_broker::{
    build_ephemeral_contract_configmap, MissionContractPlan, TalentBrokerClient,
};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use tracing::info;

#[derive(Clone)]
pub struct TalentApiState {
    pub broker: Arc<TalentBrokerClient>,
    pub mnemosyne_url: String,
    pub amaraki_api_key: Option<String>,
}

impl TalentApiState {
    pub fn from_env() -> Self {
        let mnemosyne_url = std::env::var("MNEMOSYNE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "http://mnemosyne.mnemosyne.svc.cluster.local:8080".to_string());
        let amaraki_api_key = std::env::var("AMARAKI_API_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty());

        Self {
            broker: Arc::new(TalentBrokerClient::from_env()),
            mnemosyne_url,
            amaraki_api_key,
        }
    }
}

pub fn router(state: TalentApiState) -> Router {
    Router::new()
        .route("/api/v1/missions/lease", post(open_mission_lease_handler))
        .route(
            "/api/v1/missions/:mission_id/close",
            post(close_mission_and_evaluate_handler),
        )
        .route(
            "/api/v1/engagement/quality-gates",
            post(evaluate_quality_gates_handler),
        )
        .route(
            "/api/v1/engagement/canary-feedback",
            post(canary_feedback_handler),
        )
        .route("/api/v1/bmad/sre-feedback", post(sre_feedback_handler))
        .with_state(state)
}

#[derive(Debug, Deserialize)]
struct OpenMissionLeasePayload {
    pub plan: MissionContractPlan,
    #[serde(default)]
    pub rules: Vec<BusinessRuleConstraint>,
}

async fn open_mission_lease_handler(
    State(state): State<TalentApiState>,
    Json(payload): Json<OpenMissionLeasePayload>,
) -> impl IntoResponse {
    let lease = state.broker.open_mission_lease(&payload.plan).await;
    let contract_cm = build_ephemeral_contract_configmap(&payload.plan, &[]);
    let rules_block = render_contract_rules_block(
        &payload.plan.mission_id,
        &payload.plan.sensitivity_level,
        &payload.rules,
    );
    let telemetry = MissionTelemetryContext {
        mission_id: payload.plan.mission_id.clone(),
        actor_name: payload.plan.actor_name.clone(),
        competency_slug: payload.plan.competency_slug.clone(),
        skill_versions: payload.plan.injected_skills.clone(),
        sensitivity_level: payload.plan.sensitivity_level.clone(),
        execution_namespace: lease.execution_namespace.clone(),
    };

    (
        StatusCode::CREATED,
        Json(json!({
            "lease": lease,
            "contract_configmap": contract_cm,
            "contract_rules_prompt": rules_block,
            "otel_resource_attributes": telemetry.to_otel_resource_attributes(),
        })),
    )
}

async fn close_mission_and_evaluate_handler(
    State(state): State<TalentApiState>,
    Path(mission_id): Path<String>,
    Json(mut metrics): Json<MissionOutcomeMetrics>,
) -> impl IntoResponse {
    if metrics.mission_id.trim().is_empty() {
        metrics.mission_id = mission_id.clone();
    }
    let score = run_postmortem_ld_loop(
        &state.mnemosyne_url,
        state.amaraki_api_key.as_deref(),
        &metrics,
    )
    .await;

    let final_status = if metrics.succeeded {
        "completed"
    } else {
        "failed"
    };
    state
        .broker
        .close_mission_lease(&mission_id, final_status, Some(score))
        .await;

    (
        StatusCode::OK,
        Json(json!({
            "mission_id": mission_id,
            "status": final_status,
            "hr_evaluation_score": score,
        })),
    )
}

async fn evaluate_quality_gates_handler(Json(input): Json<QualityGateInput>) -> impl IntoResponse {
    let verdict = evaluate_quality_gates(&input);
    let code = if verdict.passed {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    (code, Json(verdict))
}

async fn canary_feedback_handler(Json(feedback): Json<PreProdCanaryFeedback>) -> impl IntoResponse {
    let next_stage = feedback.next_stage();
    info!(
        mission_id = %feedback.mission_id,
        reviewer = %feedback.reviewer,
        approved = feedback.approved_for_prod,
        next_stage = ?next_stage,
        "Processed Pre-Prod Canary human feedback"
    );
    (
        StatusCode::OK,
        Json(json!({
            "mission_id": feedback.mission_id,
            "approved_for_prod": feedback.approved_for_prod,
            "next_stage": next_stage,
            "requires_human_validation": next_stage.requires_human_validation(),
        })),
    )
}

async fn sre_feedback_handler(
    State(state): State<TalentApiState>,
    Json(event): Json<Value>,
) -> impl IntoResponse {
    let mission_id = event
        .get("mission_id")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let service_name = event
        .get("service_name")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    info!(
        mission_id = %mission_id,
        service = %service_name,
        "Received Agentic SRE Run H24 FinOps/resource drift feedback"
    );

    let url = format!(
        "{}/api/v1/memories/episodic",
        state.mnemosyne_url.trim_end_matches('/')
    );
    let client = reqwest::Client::new();
    let mut req = client.post(&url).json(&json!({
        "mission_id": mission_id,
        "actor_name": "kusanagi-agentic-sre",
        "category": "incident",
        "sensitivity_level": "medium",
        "domain": "sre-finops",
        "title": format!("Run H24 drift detected on {} (mission {})", service_name, mission_id),
        "summary": event.to_string(),
        "tags": ["agentic-sre", "finops-drift", service_name],
    }));
    if let Some(ref key) = state.amaraki_api_key {
        req = req.bearer_auth(key);
    }
    let _ = req.send().await;

    (
        StatusCode::ACCEPTED,
        Json(json!({
            "status": "accepted",
            "mission_id": mission_id,
            "service_name": service_name,
        })),
    )
}
