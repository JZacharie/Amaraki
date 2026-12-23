//! Phase 2 — Talent Broker client (Amaraki#96)
//! Coordinates Mnemosyne mission contracts + Pylos ephemeral Virtual Keys +
//! dynamic per-mission ConfigMap generation for isolated Specialist Pods.

use crate::k8s::McpServerConfig;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;
use tracing::{info, warn};

pub const SQUAD_NS_STANDARD: &str = "s9-squad-standard";
pub const SQUAD_NS_SENSITIVE: &str = "s9-squad-sensitive";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissionContractPlan {
    pub mission_id: String,
    pub actor_name: String,
    pub actor_id: Option<i64>,
    pub competency_slug: String,
    pub competency_id: Option<i64>,
    pub title: String,
    pub sensitivity_level: String,
    pub injected_skills: Vec<String>,
    pub allowed_mcps: Vec<String>,
    pub applied_rule_ids: Vec<i64>,
    pub budget_usd: Option<f64>,
    pub ttl_seconds: u64,
}

impl MissionContractPlan {
    /// Resolves the isolated Kubernetes execution namespace from the mission sensitivity level.
    pub fn execution_namespace(&self) -> &'static str {
        resolve_squad_namespace(&self.sensitivity_level)
    }
}

/// Maps sensitivity (`low|medium|high|critical`) to its isolated execution namespace.
pub fn resolve_squad_namespace(sensitivity_level: &str) -> &'static str {
    match sensitivity_level.trim().to_ascii_lowercase().as_str() {
        "high" | "critical" => SQUAD_NS_SENSITIVE,
        _ => SQUAD_NS_STANDARD,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveMissionLease {
    pub mission_id: String,
    pub execution_namespace: String,
    pub pylos_virtual_key: Option<String>,
    pub local_only: bool,
    pub contract_registered: bool,
}

/// Builds an ephemeral Kubernetes `ConfigMap` manifest scoped strictly to `mission_id`
/// containing ONLY the versioned Skills and MCP servers authorized by the mission contract.
pub fn build_ephemeral_contract_configmap(
    plan: &MissionContractPlan,
    catalog_mcps: &[McpServerConfig],
) -> serde_json::Value {
    let safe_id: String = plan
        .mission_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let cm_name = format!("mission-contract-{}", safe_id.trim_matches('-'));

    let mut mcp_map = serde_json::Map::new();
    for srv in catalog_mcps {
        if plan.allowed_mcps.iter().any(|allowed| allowed == &srv.name) {
            mcp_map.insert(
                srv.name.clone(),
                serde_json::to_value(srv).unwrap_or(json!({})),
            );
        }
    }

    let contract_payload = json!({
        "mission_id": plan.mission_id,
        "actor_name": plan.actor_name,
        "competency": plan.competency_slug,
        "sensitivity_level": plan.sensitivity_level,
        "execution_namespace": plan.execution_namespace(),
        "skills": plan.injected_skills,
        "applied_rule_ids": plan.applied_rule_ids,
        "mcp": mcp_map,
    });

    json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {
            "name": cm_name,
            "namespace": plan.execution_namespace(),
            "labels": {
                "app.kubernetes.io/managed-by": "amaraki",
                "s9.zacharie.org/component": "mission-contract",
                "s9.zacharie.org/mission-id": safe_id.trim_matches('-'),
                "s9.zacharie.org/sensitivity": plan.sensitivity_level
            }
        },
        "data": {
            "contract.json": contract_payload.to_string()
        }
    })
}

#[derive(Clone)]
pub struct TalentBrokerClient {
    http: reqwest::Client,
    mnemosyne_url: String,
    pylos_url: String,
    amaraki_api_key: Option<String>,
    pylos_admin_key: Option<String>,
}

impl TalentBrokerClient {
    pub fn from_env() -> Self {
        let mnemosyne_url = std::env::var("MNEMOSYNE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "http://mnemosyne.mnemosyne.svc.cluster.local:8080".to_string())
            .trim_end_matches('/')
            .to_string();

        let pylos_url = std::env::var("PYLOS_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "http://pylos.pylos.svc.cluster.local:3000".to_string())
            .trim_end_matches('/')
            .trim_end_matches("/v1")
            .to_string();

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            http,
            mnemosyne_url,
            pylos_url,
            amaraki_api_key: std::env::var("AMARAKI_API_KEY")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            pylos_admin_key: std::env::var("PYLOS_ADMIN_KEY")
                .ok()
                .filter(|s| !s.trim().is_empty()),
        }
    }

    /// Opens a mission contract in Mnemosyne and issues an ephemeral mission Virtual Key in Pylos.
    pub async fn open_mission_lease(&self, plan: &MissionContractPlan) -> ActiveMissionLease {
        let execution_namespace = plan.execution_namespace().to_string();
        let mut contract_registered = false;

        let contract_url = format!("{}/api/v1/talent/contracts", self.mnemosyne_url);
        let mut req = self.http.post(&contract_url).json(&json!({
            "mission_id": plan.mission_id,
            "actor_id": plan.actor_id,
            "competency_id": plan.competency_id,
            "title": plan.title,
            "sensitivity_level": plan.sensitivity_level,
            "injected_skills": plan.injected_skills,
            "allowed_mcps": plan.allowed_mcps,
            "applied_rule_ids": plan.applied_rule_ids,
            "budget_usd": plan.budget_usd,
            "created_by": "amaraki-talent-broker",
        }));
        if let Some(ref token) = self.amaraki_api_key {
            req = req.bearer_auth(token);
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                contract_registered = true;
                info!(mission_id = %plan.mission_id, ns = %execution_namespace, "Registered mission contract in Mnemosyne");
            }
            Ok(resp) => {
                warn!(mission_id = %plan.mission_id, status = %resp.status(), "Mnemosyne rejected mission contract registration");
            }
            Err(e) => {
                warn!(mission_id = %plan.mission_id, error = %e, "Failed to reach Mnemosyne for mission contract");
            }
        }

        let mut pylos_virtual_key = None;
        let mut local_only = matches!(
            plan.sensitivity_level.to_ascii_lowercase().as_str(),
            "high" | "critical"
        );

        let key_url = format!("{}/v1/missions/keys", self.pylos_url);
        let mut kreq = self.http.post(&key_url).json(&json!({
            "mission_id": plan.mission_id,
            "actor_name": plan.actor_name,
            "sensitivity_level": plan.sensitivity_level,
            "ttl_seconds": plan.ttl_seconds.clamp(60, 7200),
            "max_budget_usd": plan.budget_usd,
            "allowed_tools": plan.allowed_mcps,
        }));
        if let Some(ref admin_key) = self.pylos_admin_key {
            kreq = kreq.header("x-admin-key", admin_key);
        }
        match kreq.send().await {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(val) = resp.json::<serde_json::Value>().await {
                    pylos_virtual_key = val.get("key").and_then(|k| k.as_str()).map(String::from);
                    if let Some(lo) = val.get("local_only").and_then(|v| v.as_bool()) {
                        local_only = lo;
                    }
                    info!(mission_id = %plan.mission_id, local_only = local_only, "Issued ephemeral Pylos mission Virtual Key");
                }
            }
            Ok(resp) => {
                warn!(mission_id = %plan.mission_id, status = %resp.status(), "Pylos failed to issue ephemeral mission Virtual Key");
            }
            Err(e) => {
                warn!(mission_id = %plan.mission_id, error = %e, "Failed to reach Pylos for ephemeral mission Virtual Key");
            }
        }

        ActiveMissionLease {
            mission_id: plan.mission_id.clone(),
            execution_namespace,
            pylos_virtual_key,
            local_only,
            contract_registered,
        }
    }

    /// Closes the mission contract in Mnemosyne and revokes the ephemeral Pylos Virtual Key.
    pub async fn close_mission_lease(
        &self,
        mission_id: &str,
        status: &str,
        evaluation_score: Option<f64>,
    ) {
        let key_url = format!("{}/v1/missions/keys/{}", self.pylos_url, mission_id);
        let mut dreq = self.http.delete(&key_url);
        if let Some(ref admin_key) = self.pylos_admin_key {
            dreq = dreq.header("x-admin-key", admin_key);
        }
        if let Err(e) = dreq.send().await {
            warn!(mission_id = %mission_id, error = %e, "Failed to revoke Pylos mission key");
        }

        let contract_url = format!(
            "{}/api/v1/talent/contracts/{}",
            self.mnemosyne_url, mission_id
        );
        let mut creq = self.http.patch(&contract_url).json(&json!({
            "status": status,
            "evaluation_score": evaluation_score,
        }));
        if let Some(ref token) = self.amaraki_api_key {
            creq = creq.bearer_auth(token);
        }
        if let Err(e) = creq.send().await {
            warn!(mission_id = %mission_id, error = %e, "Failed to close Mnemosyne mission contract");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_squad_namespace() {
        assert_eq!(resolve_squad_namespace("low"), SQUAD_NS_STANDARD);
        assert_eq!(resolve_squad_namespace("medium"), SQUAD_NS_STANDARD);
        assert_eq!(resolve_squad_namespace("high"), SQUAD_NS_SENSITIVE);
        assert_eq!(resolve_squad_namespace("critical"), SQUAD_NS_SENSITIVE);
    }

    #[test]
    fn test_build_ephemeral_contract_configmap_filters_mcps() {
        let plan = MissionContractPlan {
            mission_id: "M-42".to_string(),
            actor_name: "agent-k8s".to_string(),
            actor_id: Some(1),
            competency_slug: "k8s-architecture".to_string(),
            competency_id: Some(2),
            title: "Audit network policies".to_string(),
            sensitivity_level: "high".to_string(),
            injected_skills: vec!["security-and-hardening@1.0.0".to_string()],
            allowed_mcps: vec!["kubernetes-mcp".to_string()],
            applied_rule_ids: vec![5, 6],
            budget_usd: Some(2.5),
            ttl_seconds: 1800,
        };

        let catalog = vec![
            McpServerConfig {
                name: "kubernetes-mcp".to_string(),
                server_type: Some("remote".to_string()),
                url: Some(
                    "http://kubernetes-mcp.kubernetes-mcp.svc.cluster.local:8080/sse".to_string(),
                ),
                command: None,
                args: vec![],
                headers: None,
                timeout: None,
            },
            McpServerConfig {
                name: "leclerc-mcp".to_string(),
                server_type: Some("remote".to_string()),
                url: Some("http://leclerc-mcp.leclerc-mcp.svc.cluster.local:8080/sse".to_string()),
                command: None,
                args: vec![],
                headers: None,
                timeout: None,
            },
        ];

        let cm = build_ephemeral_contract_configmap(&plan, &catalog);
        assert_eq!(cm["metadata"]["namespace"], SQUAD_NS_SENSITIVE);
        assert_eq!(cm["metadata"]["name"], "mission-contract-m-42");

        let payload: serde_json::Value =
            serde_json::from_str(cm["data"]["contract.json"].as_str().unwrap()).unwrap();
        assert!(payload["mcp"].get("kubernetes-mcp").is_some());
        assert!(payload["mcp"].get("leclerc-mcp").is_none());
        assert_eq!(payload["skills"][0], "security-and-hardening@1.0.0");
    }
}
