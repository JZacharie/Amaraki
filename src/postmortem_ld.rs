//! Phase 4 — OTLP Mission Correlation & Post-Mortem / L&D HR Evaluation Worker (#98)

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissionTelemetryContext {
    pub mission_id: String,
    pub actor_name: String,
    pub competency_slug: String,
    pub skill_versions: Vec<String>,
    pub sensitivity_level: String,
    pub execution_namespace: String,
}

impl MissionTelemetryContext {
    /// Produces uniform `OTEL_RESOURCE_ATTRIBUTES` propagated to Specialist Pods, Pylos, and Mnemosyne.
    pub fn to_otel_resource_attributes(&self) -> String {
        let skills = self.skill_versions.join(";");
        format!(
            "s9.mission_id={},s9.actor_name={},s9.competency={},s9.skill_versions={},s9.sensitivity={},s9.namespace={}",
            self.mission_id.trim(),
            self.actor_name.trim(),
            self.competency_slug.trim(),
            skills,
            self.sensitivity_level.trim(),
            self.execution_namespace.trim()
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissionOutcomeMetrics {
    pub mission_id: String,
    pub actor_id: Option<i64>,
    pub actor_name: String,
    pub competency_id: Option<i64>,
    pub competency_slug: String,
    pub sensitivity_level: String,
    pub succeeded: bool,
    pub quality_gates_passed: bool,
    pub test_pass_rate: f64, // 0.0..=1.0
    pub tool_error_count: u32,
    pub guardrail_violations: u32,
    pub actual_cost_usd: f64,
    pub budget_cap_usd: Option<f64>,
    pub summary: String,
    pub lessons_learned: Option<String>,
}

/// Computes an objective 0..=100 HR competency score from mission telemetry & quality metrics.
pub fn compute_hr_mission_score(m: &MissionOutcomeMetrics) -> f64 {
    // 45 pts: Mission completion
    let mut score = if m.succeeded { 45.0 } else { 10.0 };

    // 25 pts: Quality gates & test/lint pass rate
    let pass_rate = m.test_pass_rate.clamp(0.0, 1.0);
    score += pass_rate * 15.0;
    if m.quality_gates_passed {
        score += 10.0;
    }

    // 15 pts: FinOps budget discipline
    let budget_pts = match m.budget_cap_usd {
        Some(cap) if cap > 0.0 => {
            if m.actual_cost_usd <= cap {
                15.0
            } else {
                let overrun_ratio = ((m.actual_cost_usd - cap) / cap).min(1.0);
                (15.0 * (1.0 - overrun_ratio)).max(0.0)
            }
        }
        _ => 15.0,
    };
    score += budget_pts;

    // 15 pts: Operational hygiene (zero tool errors & zero guardrail violations)
    let penalty = (m.tool_error_count as f64 * 3.0) + (m.guardrail_violations as f64 * 10.0);
    score += (15.0 - penalty).max(0.0);

    score.clamp(0.0, 100.0)
}

/// Runs the Post-Mortem / L&D loop at mission end:
/// 1. Persists episodic memory in Mnemosyne (`/api/v1/memories/episodic`)
/// 2. Updates HR competency proficiency score (`/api/v1/talent/actors/{id}/competencies/{cid}/evaluate`)
pub async fn run_postmortem_ld_loop(
    mnemosyne_base_url: &str,
    amaraki_api_key: Option<&str>,
    metrics: &MissionOutcomeMetrics,
) -> f64 {
    let score = compute_hr_mission_score(metrics);
    let base = mnemosyne_base_url.trim_end_matches('/');
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    // 1. Capitalize episodic memory
    let ep_url = format!("{}/api/v1/memories/episodic", base);
    let mut ep_req = client.post(&ep_url).json(&json!({
        "mission_id": metrics.mission_id,
        "actor_name": metrics.actor_name,
        "category": if metrics.succeeded { "mission" } else { "postmortem" },
        "sensitivity_level": metrics.sensitivity_level,
        "domain": metrics.competency_slug,
        "title": format!("Post-Mortem mission {} (score {:.1}/100)", metrics.mission_id, score),
        "summary": metrics.summary,
        "lessons_learned": metrics.lessons_learned,
        "tags": [metrics.competency_slug, format!("score:{:.0}", score)],
    }));
    if let Some(key) = amaraki_api_key {
        ep_req = ep_req.bearer_auth(key);
    }
    if let Err(e) = ep_req.send().await {
        warn!(mission_id = %metrics.mission_id, error = %e, "Failed to persist episodic post-mortem in Mnemosyne");
    }

    // 2. Update actor competency proficiency score
    if let (Some(actor_id), Some(comp_id)) = (metrics.actor_id, metrics.competency_id) {
        let eval_url = format!(
            "{}/api/v1/talent/actors/{}/competencies/{}/evaluate",
            base, actor_id, comp_id
        );
        let mut eval_req = client.post(&eval_url).json(&json!({
            "score": score,
            "succeeded": metrics.succeeded,
        }));
        if let Some(key) = amaraki_api_key {
            eval_req = eval_req.bearer_auth(key);
        }
        match eval_req.send().await {
            Ok(resp) if resp.status().is_success() => {
                info!(
                    mission_id = %metrics.mission_id,
                    actor_id = actor_id,
                    competency_id = comp_id,
                    score = score,
                    "Updated actor competency HR score in Mnemosyne"
                );
            }
            Ok(resp) => {
                warn!(mission_id = %metrics.mission_id, status = %resp.status(), "Mnemosyne rejected HR evaluation update");
            }
            Err(e) => {
                warn!(mission_id = %metrics.mission_id, error = %e, "Failed to reach Mnemosyne for HR evaluation update");
            }
        }
    }

    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_otel_resource_attributes_propagation() {
        let ctx = MissionTelemetryContext {
            mission_id: "m-99".to_string(),
            actor_name: "agent-sec".to_string(),
            competency_slug: "security-sast".to_string(),
            skill_versions: vec!["sast@1.0.0".to_string(), "trivy@2.1.0".to_string()],
            sensitivity_level: "high".to_string(),
            execution_namespace: "s9-squad-sensitive".to_string(),
        };
        let attrs = ctx.to_otel_resource_attributes();
        assert!(attrs.contains("s9.mission_id=m-99"));
        assert!(attrs.contains("s9.competency=security-sast"));
        assert!(attrs.contains("s9.sensitivity=high"));
        assert!(attrs.contains("s9.namespace=s9-squad-sensitive"));
    }

    #[test]
    fn test_compute_hr_mission_score() {
        let perfect = MissionOutcomeMetrics {
            mission_id: "m-1".to_string(),
            actor_id: Some(1),
            actor_name: "a".to_string(),
            competency_id: Some(1),
            competency_slug: "k8s".to_string(),
            sensitivity_level: "medium".to_string(),
            succeeded: true,
            quality_gates_passed: true,
            test_pass_rate: 1.0,
            tool_error_count: 0,
            guardrail_violations: 0,
            actual_cost_usd: 1.0,
            budget_cap_usd: Some(2.0),
            summary: "ok".to_string(),
            lessons_learned: None,
        };
        assert_eq!(compute_hr_mission_score(&perfect), 100.0);

        let failed = MissionOutcomeMetrics {
            succeeded: false,
            quality_gates_passed: false,
            test_pass_rate: 0.4,
            tool_error_count: 2,
            guardrail_violations: 1,
            actual_cost_usd: 4.0,
            budget_cap_usd: Some(2.0),
            ..perfect
        };
        assert!(compute_hr_mission_score(&failed) < 25.0);
    }
}
