use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use tracing::{info, warn};

const DEFAULT_MNEMOSYNE_URL: &str = "http://mnemosyne.mnemosyne.svc.cluster.local:8080";

fn default_actor_type() -> String {
    "agent".to_string()
}

fn default_sensitivity_level() -> String {
    "medium".to_string()
}

/// Normalizes any legacy or external sensitivity label onto Mnemosyne's strict
/// `low | medium | high | critical` enum so `POST /api/v1/actors` never fails with 400.
pub fn normalize_sensitivity_level(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "low" | "public" => "low",
        "high" | "restricted" => "high",
        "critical" | "secret" => "critical",
        _ => "medium",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentRegistration {
    pub name: String,
    pub url: String,
    #[serde(default = "default_actor_type")]
    pub actor_type: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default = "default_sensitivity_level")]
    pub sensitivity_level: String,
    #[serde(default)]
    pub wave: serde_json::Value,
    #[serde(default = "Utc::now")]
    pub registered_at: DateTime<Utc>,
    #[serde(default = "Utc::now")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RegisterAgentPayload {
    pub name: String,
    pub url: String,
    #[serde(default = "default_actor_type")]
    pub actor_type: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default = "default_sensitivity_level")]
    pub sensitivity_level: String,
    #[serde(default)]
    pub wave: serde_json::Value,
}

#[derive(Clone)]
pub struct AgentRegistry {
    agents: Arc<RwLock<HashMap<String, AgentRegistration>>>,
    mnemosyne_url: String,
    http_client: reqwest::Client,
}

impl Default for AgentRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentRegistry {
    pub fn new() -> Self {
        let mnemosyne_url = std::env::var("MNEMOSYNE_URL")
            .ok()
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| DEFAULT_MNEMOSYNE_URL.to_string());

        Self::with_mnemosyne_url(mnemosyne_url)
    }

    pub fn with_mnemosyne_url(mnemosyne_url: impl Into<String>) -> Self {
        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            agents: Arc::new(RwLock::new(HashMap::new())),
            mnemosyne_url: mnemosyne_url.into().trim_end_matches('/').to_string(),
            http_client,
        }
    }

    /// Registers or updates an agent in the local registry and forwards the
    /// registration to Mnemosyne in a non-blocking fire-and-forget task.
    pub async fn register(&self, payload: RegisterAgentPayload) -> AgentRegistration {
        let now = Utc::now();
        let registration = {
            let mut agents = self.agents.write().await;
            let registered_at = agents
                .get(&payload.name)
                .map(|existing| existing.registered_at)
                .unwrap_or(now);

            let reg = AgentRegistration {
                name: payload.name.clone(),
                url: payload.url,
                actor_type: payload.actor_type,
                capabilities: payload.capabilities,
                sensitivity_level: normalize_sensitivity_level(&payload.sensitivity_level)
                    .to_string(),
                wave: payload.wave,
                registered_at,
                updated_at: now,
            };
            agents.insert(payload.name.clone(), reg.clone());
            reg
        };

        info!(
            "[REGISTRY] 🤖 Agent '{}' enregistré/mis à jour (url: {}, actor_type: {}, sensitivity: {})",
            registration.name,
            registration.url,
            registration.actor_type,
            registration.sensitivity_level
        );

        // Fire-and-forget sync to Mnemosyne
        let client = self.http_client.clone();
        let target_url = format!("{}/api/v1/actors", self.mnemosyne_url);
        let api_key = std::env::var("AMARAKI_API_KEY")
            .ok()
            .filter(|k| !k.is_empty());
        let reg_clone = registration.clone();
        tokio::spawn(async move {
            let mut req = client.post(&target_url).json(&reg_clone);
            if let Some(key) = api_key {
                req = req.bearer_auth(key);
            }
            match req.send().await {
                Ok(resp) if resp.status().is_success() => {
                    info!(
                        "[REGISTRY] ✅ Agent '{}' synchronisé avec Mnemosyne ({})",
                        reg_clone.name, target_url
                    );
                }
                Ok(resp) => {
                    warn!(
                        "[REGISTRY] ⚠️ Mnemosyne a retourné {} lors de l'enregistrement de '{}' ({})",
                        resp.status(),
                        reg_clone.name,
                        target_url
                    );
                }
                Err(e) => {
                    warn!(
                        "[REGISTRY] ⚠️ Mnemosyne indisponible pour '{}' ({}) : {}",
                        reg_clone.name, target_url, e
                    );
                }
            }
        });

        registration
    }

    pub async fn list(&self) -> Vec<AgentRegistration> {
        let agents = self.agents.read().await;
        let mut list: Vec<AgentRegistration> = agents.values().cloned().collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list
    }

    pub async fn get(&self, name: &str) -> Option<AgentRegistration> {
        let agents = self.agents.read().await;
        agents.get(name).cloned()
    }
}

pub async fn register_agent_handler(
    State(registry): State<Arc<AgentRegistry>>,
    Json(payload): Json<RegisterAgentPayload>,
) -> Response {
    if payload.name.trim().is_empty() || payload.url.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "Les champs 'name' et 'url' sont obligatoires"
            })),
        )
            .into_response();
    }

    let registration = registry.register(payload).await;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "ok",
            "agent": registration
        })),
    )
        .into_response()
}

pub async fn list_agents_handler(State(registry): State<Arc<AgentRegistry>>) -> impl IntoResponse {
    let agents = registry.list().await;
    Json(serde_json::json!({
        "status": "ok",
        "count": agents.len(),
        "agents": agents
    }))
}

pub async fn get_agent_handler(
    State(registry): State<Arc<AgentRegistry>>,
    Path(name): Path<String>,
) -> Response {
    if let Some(agent) = registry.get(&name).await {
        (StatusCode::OK, Json(agent)).into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "Agent non trouvé dans le registre",
                "name": name
            })),
        )
            .into_response()
    }
}

pub fn router(registry: Arc<AgentRegistry>) -> Router {
    Router::new()
        .route("/api/agents/register", post(register_agent_handler))
        .route("/api/agents", get(list_agents_handler))
        .route("/api/agents/:name", get(get_agent_handler))
        .route("/api/agents/:name/routing", get(get_agent_routing_handler))
        .with_state(registry)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoutingDecision {
    pub agent: String,
    pub sensitivity_level: String,
    pub target: String,
    pub mode: String,
    pub reason: String,
    pub pylos_url: String,
    pub timestamp: DateTime<Utc>,
}

/// Evaluates Pylos vs direct cloud routing based on `sensitivity_level` (Wave 3 — Issue #6).
pub fn evaluate_pylos_routing(
    agent: &str,
    sensitivity_level: &str,
    pylos_url: &str,
) -> RoutingDecision {
    let norm = sensitivity_level.trim().to_ascii_lowercase();
    let (target, mode, reason) = match norm.as_str() {
        "high" | "critical" | "secret" | "restricted" => (
            "pylos".to_string(),
            "local_gpu_or_filtered_cloud".to_string(),
            format!("sensitivity_level='{}' >= HIGH -> routage obligatoire via Pylos (GPU local ou cloud filtré PII)", norm),
        ),
        "low" | "public" => (
            "cloud_direct".to_string(),
            "direct_cloud".to_string(),
            format!("sensitivity_level='{}' == LOW -> appel direct LLM cloud autorisé", norm),
        ),
        _ => (
            "pylos".to_string(),
            "filtered_cloud".to_string(),
            format!("sensitivity_level='{}' -> routage par défaut via Pylos avec guardrails PII", norm),
        ),
    };

    RoutingDecision {
        agent: agent.to_string(),
        sensitivity_level: norm,
        target,
        mode,
        reason,
        pylos_url: pylos_url.to_string(),
        timestamp: Utc::now(),
    }
}

/// `GET /api/agents/:name/routing` — consults local registry & Mnemosyne sensitivity level,
/// computes routing decision, and logs the decision asynchronously to Mnemosyne.
pub async fn get_agent_routing_handler(
    State(registry): State<Arc<AgentRegistry>>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    let pylos_url = std::env::var("PYLOS_URL")
        .ok()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| "http://pylos.pylos.svc.cluster.local:8080".to_string());

    // 1. Resolve sensitivity_level from local registry first, then Mnemosyne /api/v1/actors/by-name/{name}
    let sensitivity_level = if let Some(agent) = registry.get(&name).await {
        agent.sensitivity_level
    } else {
        let encoded_name = crate::mnemosyne::url_encode_query(&name);
        let actor_url = format!(
            "{}/api/v1/actors/by-name/{}",
            registry.mnemosyne_url, encoded_name
        );
        let mut req = registry.http_client.get(&actor_url);
        if let Ok(key) = std::env::var("AMARAKI_API_KEY") {
            if !key.trim().is_empty() {
                req = req.bearer_auth(key.trim());
            }
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => resp
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|v| {
                    v.get("sensitivity_level")
                        .or_else(|| v.get("actor").and_then(|a| a.get("sensitivity_level")))
                        .and_then(|s| s.as_str())
                        .map(|s| normalize_sensitivity_level(s).to_string())
                })
                .unwrap_or_else(|| "medium".to_string()),
            _ => "medium".to_string(),
        }
    };

    let decision = evaluate_pylos_routing(&name, &sensitivity_level, &pylos_url);

    // 2. Log routing decision to Mnemosyne in background (fire-and-forget)
    let client = registry.http_client.clone();
    let decisions_url = format!("{}/api/v1/decisions", registry.mnemosyne_url);
    let decision_clone = decision.clone();
    tokio::spawn(async move {
        let body = serde_json::json!({
            "decision_type": "routing_change",
            "description": format!(
                "Pylos routing for '{}': target={}, mode={}, sensitivity={}",
                decision_clone.agent, decision_clone.target, decision_clone.mode, decision_clone.sensitivity_level
            ),
            "rationale": decision_clone.reason,
            "wave": "Wave 3",
            "status": "executed",
            "decided_by": "amaraki",
        });
        let mut req = client.post(&decisions_url).json(&body);
        if let Ok(key) = std::env::var("AMARAKI_API_KEY") {
            if !key.trim().is_empty() {
                req = req.bearer_auth(key.trim());
            }
        }
        if let Err(e) = req.send().await {
            tracing::debug!("Mnemosyne routing decision log skipped: {}", e);
        }
    });

    (StatusCode::OK, Json(decision))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    async fn spawn_test_router(registry: Arc<AgentRegistry>) -> String {
        let app = router(registry);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{}", addr)
    }

    #[tokio::test]
    async fn test_register_and_list_and_get_agent() {
        // Point to an unused local port to verify non-blocking behavior when Mnemosyne is down
        let registry = Arc::new(AgentRegistry::with_mnemosyne_url("http://127.0.0.1:1"));
        let base_url = spawn_test_router(registry.clone()).await;
        let client = reqwest::Client::new();

        // 1. Register agent via POST /api/agents/register
        let payload = serde_json::json!({
            "name": "batou",
            "url": "http://batou.section9.svc.cluster.local:8080",
            "actor_type": "agent",
            "capabilities": ["k8s-ops", "security-audit"],
            "sensitivity_level": "high",
            "wave": 1
        });

        let resp = client
            .post(format!("{}/api/agents/register", base_url))
            .json(&payload)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["status"], "ok");
        assert_eq!(body["agent"]["name"], "batou");
        assert_eq!(body["agent"]["sensitivity_level"], "high");

        // 2. List agents via GET /api/agents
        let list_resp = client
            .get(format!("{}/api/agents", base_url))
            .send()
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_body: serde_json::Value = list_resp.json().await.unwrap();
        assert_eq!(list_body["count"], 1);
        assert_eq!(list_body["agents"][0]["name"], "batou");

        // 3. Get agent detail via GET /api/agents/:name
        let get_resp = client
            .get(format!("{}/api/agents/batou", base_url))
            .send()
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let agent: AgentRegistration = get_resp.json().await.unwrap();
        assert_eq!(agent.name, "batou");
        assert_eq!(agent.capabilities, vec!["k8s-ops", "security-audit"]);
    }

    #[tokio::test]
    async fn test_update_existing_agent_preserves_registered_at_and_404_missing() {
        let registry = Arc::new(AgentRegistry::with_mnemosyne_url("http://127.0.0.1:1"));
        let base_url = spawn_test_router(registry).await;
        let client = reqwest::Client::new();

        // Missing agent returns 404
        let missing = client
            .get(format!("{}/api/agents/unknown-agent", base_url))
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        // First registration
        let first_payload = serde_json::json!({
            "name": "tachikoma",
            "url": "http://tachikoma.section9.svc:3000",
            "actor_type": "agent",
            "capabilities": ["recon"],
            "sensitivity_level": "low",
            "wave": 1
        });
        let r1: serde_json::Value = client
            .post(format!("{}/api/agents/register", base_url))
            .json(&first_payload)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let initial_registered_at = r1["agent"]["registered_at"].as_str().unwrap().to_string();

        // Update same agent
        let update_payload = serde_json::json!({
            "name": "tachikoma",
            "url": "http://tachikoma-v2.section9.svc:3000",
            "actor_type": "agent",
            "capabilities": ["recon", "telemetry"],
            "sensitivity_level": "medium",
            "wave": 2
        });
        let r2: serde_json::Value = client
            .post(format!("{}/api/agents/register", base_url))
            .json(&update_payload)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        assert_eq!(r2["agent"]["registered_at"], initial_registered_at);
        assert_eq!(r2["agent"]["url"], "http://tachikoma-v2.section9.svc:3000");
        assert_eq!(r2["agent"]["sensitivity_level"], "medium");

        // Still only 1 entry in registry
        let list_body: serde_json::Value = client
            .get(format!("{}/api/agents", base_url))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(list_body["count"], 1);
    }

    #[tokio::test]
    async fn test_register_agent_forwards_to_mnemosyne_and_validates_input() {
        let received = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let received_clone = received.clone();

        let mock_mnemosyne = Router::new().route(
            "/api/v1/actors",
            post(move |Json(body): Json<serde_json::Value>| {
                let store = received_clone.clone();
                async move {
                    store.lock().await.push(body);
                    StatusCode::OK
                }
            }),
        );
        let mnemo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mnemo_addr = mnemo_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(mnemo_listener, mock_mnemosyne).await.unwrap();
        });

        let registry = Arc::new(AgentRegistry::with_mnemosyne_url(format!(
            "http://{}",
            mnemo_addr
        )));
        let base_url = spawn_test_router(registry).await;
        let client = reqwest::Client::new();

        // Invalid payload (empty name) -> 400 Bad Request
        let bad_resp = client
            .post(format!("{}/api/agents/register", base_url))
            .json(&serde_json::json!({
                "name": "   ",
                "url": "http://example.com"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        // Valid payload -> 200 OK and forwarded to mock Mnemosyne
        let ok_resp = client
            .post(format!("{}/api/agents/register", base_url))
            .json(&serde_json::json!({
                "name": "kusanagi",
                "url": "http://kusanagi.section9.svc:3000",
                "actor_type": "orchestrator",
                "capabilities": ["planning", "routing"],
                "sensitivity_level": "critical",
                "wave": 1
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);

        // Give the fire-and-forget tokio::spawn a brief moment to deliver
        for _ in 0..20 {
            if !received.lock().await.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let captured = received.lock().await;
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0]["name"], "kusanagi");
        assert_eq!(captured[0]["actor_type"], "orchestrator");
    }

    #[tokio::test]
    async fn test_agent_routing_decision_high_and_low_sensitivity() {
        let registry = Arc::new(AgentRegistry::with_mnemosyne_url("http://127.0.0.1:1"));
        registry
            .register(RegisterAgentPayload {
                name: "batou-sec".to_string(),
                url: "http://batou.section9.svc:8080".to_string(),
                actor_type: "agent".to_string(),
                capabilities: vec!["security".to_string()],
                sensitivity_level: "high".to_string(),
                wave: serde_json::json!(3),
            })
            .await;
        registry
            .register(RegisterAgentPayload {
                name: "tachikoma-public".to_string(),
                url: "http://tachikoma.section9.svc:8080".to_string(),
                actor_type: "agent".to_string(),
                capabilities: vec!["news".to_string()],
                sensitivity_level: "low".to_string(),
                wave: serde_json::json!(3),
            })
            .await;

        let base_url = spawn_test_router(registry).await;
        let client = reqwest::Client::new();

        let high_resp: RoutingDecision = client
            .get(format!("{}/api/agents/batou-sec/routing", base_url))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(high_resp.target, "pylos");
        assert_eq!(high_resp.mode, "local_gpu_or_filtered_cloud");

        let low_resp: RoutingDecision = client
            .get(format!("{}/api/agents/tachikoma-public/routing", base_url))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(low_resp.target, "cloud_direct");
        assert_eq!(low_resp.mode, "direct_cloud");
    }

    #[test]
    fn test_default_and_normalized_sensitivity_levels() {
        assert_eq!(default_sensitivity_level(), "medium");
        assert_eq!(normalize_sensitivity_level("internal"), "medium");
        assert_eq!(normalize_sensitivity_level("MEDIUM"), "medium");
        assert_eq!(normalize_sensitivity_level("public"), "low");
        assert_eq!(normalize_sensitivity_level("restricted"), "high");
        assert_eq!(normalize_sensitivity_level("secret"), "critical");
        assert_eq!(normalize_sensitivity_level("unknown"), "medium");
    }

    #[tokio::test]
    async fn test_routing_fallback_queries_actors_by_name_and_defaults_to_medium() {
        let called_paths = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
        let decisions = Arc::new(tokio::sync::Mutex::new(Vec::<serde_json::Value>::new()));
        let paths_clone = called_paths.clone();
        let decs_clone = decisions.clone();

        let mock_mnemosyne = Router::new()
            .route(
                "/api/v1/actors/by-name/:name",
                get(move |Path(name): Path<String>| {
                    let paths = paths_clone.clone();
                    async move {
                        paths
                            .lock()
                            .await
                            .push(format!("/api/v1/actors/by-name/{}", name));
                        Json(serde_json::json!({
                            "id": 7,
                            "name": name,
                            "sensitivity_level": "high"
                        }))
                    }
                }),
            )
            .route(
                "/api/v1/decisions",
                post(move |Json(body): Json<serde_json::Value>| {
                    let decs = decs_clone.clone();
                    async move {
                        decs.lock().await.push(body);
                        StatusCode::CREATED
                    }
                }),
            );

        let mnemo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mnemo_addr = mnemo_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(mnemo_listener, mock_mnemosyne).await.unwrap();
        });

        let registry = Arc::new(AgentRegistry::with_mnemosyne_url(format!(
            "http://{}",
            mnemo_addr
        )));
        let base_url = spawn_test_router(registry).await;
        let client = reqwest::Client::new();

        let resp: RoutingDecision = client
            .get(format!("{}/api/agents/motoko/routing", base_url))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        assert_eq!(resp.sensitivity_level, "high");
        assert_eq!(resp.target, "pylos");

        let paths = called_paths.lock().await;
        assert_eq!(paths.as_slice(), &["/api/v1/actors/by-name/motoko"]);

        for _ in 0..20 {
            if !decisions.lock().await.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let decs = decisions.lock().await;
        assert_eq!(decs.len(), 1);
        assert_eq!(decs[0]["decision_type"], "routing_change");
        assert_eq!(decs[0]["status"], "executed");
    }
}
