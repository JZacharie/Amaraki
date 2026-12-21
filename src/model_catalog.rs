use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{info, warn};

const DEFAULT_CATALOG_JSON: &str = include_str!("../config/models.json");
const MAX_AUDIT_ENTRIES: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelCatalogFile {
    #[serde(default = "default_catalog_version")]
    pub version: String,
    pub models: Vec<ModelCatalogEntry>,
}

fn default_catalog_version() -> String {
    "1.0".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelCatalogEntry {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub model_id: String,
    pub default_agent: String,
    pub tier: String,
    pub description: String,
    pub base_token_cost: u64,
    pub cost_per_1k_tokens_usd: f64,
    pub base_est_time_secs: u64,
    pub complexity: String,
    pub max_concurrent_tasks: u32,
    pub memory_mb: u32,
    #[serde(default = "default_cpu_request")]
    pub cpu_request: String,
}

fn default_cpu_request() -> String {
    "500m".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PrecalcMetrics {
    pub id: String,
    pub model: String,
    pub provider: String,
    pub model_id: String,
    pub default_agent: String,
    pub tier: String,
    pub description: String,
    pub token_cost: u64,
    pub estimated_cost_usd: f64,
    pub est_time_secs: u64,
    pub complexity: String,
    pub capacity: String,
    pub max_concurrent_tasks: u32,
    pub memory_mb: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PrecalcRequest {
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PrecalcResult {
    pub issue_id: String,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    pub complexity_level: String,
    pub complexity_factor: f64,
    pub computed_at: DateTime<Utc>,
    pub catalog_version: String,
    pub source: String,
    pub models: Vec<PrecalcMetrics>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueLaunchAuditEntry {
    pub timestamp: DateTime<Utc>,
    pub issue_id: String,
    pub event: String,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub model_name: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelCatalogError {
    pub message: String,
}

impl std::fmt::Display for ModelCatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ModelCatalogError {}

#[derive(Clone)]
pub struct ModelCatalogService {
    catalog: Arc<RwLock<ModelCatalogFile>>,
    catalog_path: Option<PathBuf>,
    store: Arc<RwLock<HashMap<String, PrecalcResult>>>,
    store_path: Option<PathBuf>,
    audit: Arc<RwLock<VecDeque<IssueLaunchAuditEntry>>>,
}

impl ModelCatalogService {
    pub fn from_env() -> Self {
        let catalog_path = std::env::var("MODEL_CATALOG_PATH")
            .ok()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);
        let store_path = std::env::var("PRECALC_STORE_PATH")
            .ok()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);

        Self::with_paths(catalog_path, store_path)
    }

    pub fn with_paths(catalog_path: Option<PathBuf>, store_path: Option<PathBuf>) -> Self {
        let catalog = load_catalog(catalog_path.as_deref()).unwrap_or_else(|err| {
            warn!(
                "[MODEL_CATALOG] Impossible de charger le catalogue externe ({}); utilisation du catalogue intégré",
                err
            );
            parse_default_catalog()
        });

        let store = store_path
            .as_deref()
            .and_then(|p| load_store(p).ok())
            .unwrap_or_default();

        if !store.is_empty() {
            info!(
                "[MODEL_CATALOG] {} pré-calcul(s) rechargé(s) depuis le disque",
                store.len()
            );
        }

        Self {
            catalog: Arc::new(RwLock::new(catalog)),
            catalog_path,
            store: Arc::new(RwLock::new(store)),
            store_path,
            audit: Arc::new(RwLock::new(VecDeque::with_capacity(MAX_AUDIT_ENTRIES))),
        }
    }

    pub async fn get_catalog(&self) -> ModelCatalogFile {
        if let Some(ref path) = self.catalog_path {
            if let Ok(reloaded) = load_catalog(Some(path)) {
                let mut guard = self.catalog.write().await;
                if *guard != reloaded {
                    info!(
                        "[MODEL_CATALOG] Catalogue rechargé dynamiquement depuis {} ({} modèles)",
                        path.display(),
                        reloaded.models.len()
                    );
                    *guard = reloaded;
                }
            }
        }
        self.catalog.read().await.clone()
    }

    pub async fn find_model(&self, model_key: &str) -> Option<ModelCatalogEntry> {
        let needle = model_key.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return None;
        }
        let catalog = self.get_catalog().await;
        catalog.models.into_iter().find(|m| {
            m.id.to_ascii_lowercase() == needle
                || m.model_id.to_ascii_lowercase() == needle
                || m.name.to_ascii_lowercase() == needle
        })
    }

    pub async fn get_or_compute_precalc(
        &self,
        issue_id: &str,
        req: &PrecalcRequest,
        actor: Option<&str>,
    ) -> Result<(PrecalcResult, f64), ModelCatalogError> {
        let clean_id = sanitize_issue_id(issue_id)?;
        let started = std::time::Instant::now();

        if !req.refresh {
            let store = self.store.read().await;
            if let Some(existing) = store.get(&clean_id) {
                let mut cached = existing.clone();
                cached.source = "cached".to_string();
                let elapsed = started.elapsed().as_secs_f64();
                drop(store);
                self.record_audit(IssueLaunchAuditEntry {
                    timestamp: Utc::now(),
                    issue_id: clean_id,
                    event: "precalc_fetch".to_string(),
                    model_id: None,
                    model_name: None,
                    agent: None,
                    job_id: None,
                    actor: actor.map(ToString::to_string),
                    status: "cached".to_string(),
                    detail: Some("Returned persisted pre-calculation".to_string()),
                })
                .await;
                return Ok((cached, elapsed));
            }
        }

        let catalog = self.get_catalog().await;
        let (complexity_level, complexity_factor) = compute_complexity_profile(req);
        let models = catalog
            .models
            .iter()
            .map(|entry| compute_model_metrics(entry, &complexity_level, complexity_factor))
            .collect();

        let result = PrecalcResult {
            issue_id: clean_id.clone(),
            repo: req
                .repo
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            title: req
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            complexity_level: complexity_level.clone(),
            complexity_factor,
            computed_at: Utc::now(),
            catalog_version: catalog.version,
            source: "computed".to_string(),
            models,
        };

        {
            let mut store = self.store.write().await;
            store.insert(clean_id.clone(), result.clone());
            if let Some(ref path) = self.store_path {
                if let Err(err) = save_store(path, &store) {
                    warn!(
                        "[MODEL_CATALOG] Échec de persistance du pré-calcul dans {}: {}",
                        path.display(),
                        err
                    );
                }
            }
        }

        let elapsed = started.elapsed().as_secs_f64();
        info!(
            "[MODEL_CATALOG] Pré-calcul exécuté pour issue='{}' (complexity={}, factor={:.2}, models={}, duration_ms={:.2})",
            clean_id,
            complexity_level,
            complexity_factor,
            result.models.len(),
            elapsed * 1000.0
        );

        self.record_audit(IssueLaunchAuditEntry {
            timestamp: Utc::now(),
            issue_id: clean_id,
            event: "precalc_computed".to_string(),
            model_id: None,
            model_name: None,
            agent: None,
            job_id: None,
            actor: actor.map(ToString::to_string),
            status: "ok".to_string(),
            detail: Some(format!(
                "complexity={} factor={:.2} models={}",
                complexity_level,
                complexity_factor,
                result.models.len()
            )),
        })
        .await;

        Ok((result, elapsed))
    }

    pub async fn record_audit(&self, entry: IssueLaunchAuditEntry) {
        let mut audit = self.audit.write().await;
        if audit.len() >= MAX_AUDIT_ENTRIES {
            audit.pop_front();
        }
        audit.push_back(entry);
    }

    pub async fn get_audit_for_issue(&self, issue_id: &str) -> Vec<IssueLaunchAuditEntry> {
        let clean_id = issue_id.trim().to_string();
        let audit = self.audit.read().await;
        audit
            .iter()
            .filter(|e| e.issue_id == clean_id)
            .cloned()
            .collect()
    }
}

pub fn sanitize_issue_id(raw: &str) -> Result<String, ModelCatalogError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ModelCatalogError {
            message: "Issue id cannot be empty".to_string(),
        });
    }
    if trimmed.len() > 128 {
        return Err(ModelCatalogError {
            message: "Issue id exceeds maximum length of 128 characters".to_string(),
        });
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '#'))
    {
        return Err(ModelCatalogError {
            message: "Issue id contains unsupported characters".to_string(),
        });
    }
    Ok(trimmed.to_string())
}

fn compute_complexity_profile(req: &PrecalcRequest) -> (String, f64) {
    let mut score: f64 = 1.0;

    let body_len = req.body.as_deref().map(str::len).unwrap_or(0);
    let title_len = req.title.as_deref().map(str::len).unwrap_or(0);
    if body_len > 3000 {
        score += 0.55;
    } else if body_len > 1200 {
        score += 0.3;
    } else if body_len > 300 {
        score += 0.1;
    }
    if title_len > 80 {
        score += 0.05;
    }

    for label in &req.labels {
        let l = label.trim().to_ascii_lowercase();
        if l.contains("p0")
            || l.contains("critical")
            || l.contains("refactor")
            || l.contains("epic")
        {
            score += 0.4;
        } else if l.contains("feature") || l.contains("architecture") || l.contains("security") {
            score += 0.25;
        } else if l.contains("bug") || l.contains("p1") {
            score += 0.15;
        } else if l.contains("doc") || l.contains("chore") || l.contains("trivial") {
            score -= 0.2;
        }
    }

    let factor = score.clamp(0.75, 2.25);
    let rounded_factor = (factor * 100.0).round() / 100.0;
    let level = if rounded_factor >= 1.5 {
        "High"
    } else if rounded_factor >= 1.15 {
        "Medium"
    } else {
        "Low"
    };
    (level.to_string(), rounded_factor)
}

fn compute_model_metrics(
    entry: &ModelCatalogEntry,
    issue_complexity: &str,
    factor: f64,
) -> PrecalcMetrics {
    let token_cost = ((entry.base_token_cost as f64) * factor).round() as u64;
    let est_time_secs = ((entry.base_est_time_secs as f64) * factor).round() as u64;
    let estimated_cost_usd =
        (((token_cost as f64) / 1000.0) * entry.cost_per_1k_tokens_usd * 10000.0).round() / 10000.0;

    let effective_complexity = if issue_complexity == "High" && entry.complexity == "Low" {
        "Medium".to_string()
    } else {
        entry.complexity.clone()
    };

    let capacity = format!(
        "{} concurrent · {} RAM · {} CPU",
        entry.max_concurrent_tasks,
        format_memory(entry.memory_mb),
        entry.cpu_request
    );

    PrecalcMetrics {
        id: entry.id.clone(),
        model: entry.name.clone(),
        provider: entry.provider.clone(),
        model_id: entry.model_id.clone(),
        default_agent: entry.default_agent.clone(),
        tier: entry.tier.clone(),
        description: entry.description.clone(),
        token_cost,
        estimated_cost_usd,
        est_time_secs,
        complexity: effective_complexity,
        capacity,
        max_concurrent_tasks: entry.max_concurrent_tasks,
        memory_mb: entry.memory_mb,
    }
}

fn format_memory(memory_mb: u32) -> String {
    if memory_mb >= 1024 && memory_mb.is_multiple_of(1024) {
        format!("{} GiB", memory_mb / 1024)
    } else {
        format!("{} MiB", memory_mb)
    }
}

fn parse_default_catalog() -> ModelCatalogFile {
    serde_json::from_str(DEFAULT_CATALOG_JSON).unwrap_or_else(|_| ModelCatalogFile {
        version: "1.0".to_string(),
        models: Vec::new(),
    })
}

fn load_catalog(path: Option<&Path>) -> Result<ModelCatalogFile, ModelCatalogError> {
    let raw = match path {
        Some(p) => std::fs::read_to_string(p).map_err(|e| ModelCatalogError {
            message: format!("Failed to read catalog '{}': {}", p.display(), e),
        })?,
        None => DEFAULT_CATALOG_JSON.to_string(),
    };
    let parsed: ModelCatalogFile = serde_json::from_str(&raw).map_err(|e| ModelCatalogError {
        message: format!("Failed to parse catalog JSON: {}", e),
    })?;
    if parsed.models.is_empty() {
        return Err(ModelCatalogError {
            message: "Model catalog cannot be empty".to_string(),
        });
    }
    Ok(parsed)
}

fn load_store(path: &Path) -> Result<HashMap<String, PrecalcResult>, ModelCatalogError> {
    if !path.exists() {
        return Ok(HashMap::new());
    }
    let raw = std::fs::read_to_string(path).map_err(|e| ModelCatalogError {
        message: format!("Failed to read precalc store '{}': {}", path.display(), e),
    })?;
    serde_json::from_str(&raw).map_err(|e| ModelCatalogError {
        message: format!("Failed to parse precalc store JSON: {}", e),
    })
}

fn save_store(
    path: &Path,
    store: &HashMap<String, PrecalcResult>,
) -> Result<(), ModelCatalogError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| ModelCatalogError {
                message: format!(
                    "Failed to create precalc store directory '{}': {}",
                    parent.display(),
                    e
                ),
            })?;
        }
    }
    let serialized = serde_json::to_string_pretty(store).map_err(|e| ModelCatalogError {
        message: format!("Failed to serialize precalc store: {}", e),
    })?;
    let tmp_path = path.with_extension("json.tmp");
    std::fs::write(&tmp_path, serialized).map_err(|e| ModelCatalogError {
        message: format!(
            "Failed to write temp precalc store '{}': {}",
            tmp_path.display(),
            e
        ),
    })?;
    std::fs::rename(&tmp_path, path).map_err(|e| ModelCatalogError {
        message: format!(
            "Failed to persist precalc store '{}': {}",
            path.display(),
            e
        ),
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let nanos = Utc::now().timestamp_nanos_opt().unwrap_or(0);
        std::env::temp_dir().join(format!("amaraki-model-catalog-{}-{}.json", name, nanos))
    }

    #[tokio::test]
    async fn default_catalog_contains_three_required_models() {
        let svc = ModelCatalogService::with_paths(None, None);
        let catalog = svc.get_catalog().await;
        assert_eq!(catalog.models.len(), 3);
        let names: Vec<&str> = catalog.models.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"Antigravity Helium – Medium"));
        assert!(names.contains(&"Antigravity Neon – Medium"));
        assert!(names.contains(&"OpenCode with Strata"));
    }

    #[tokio::test]
    async fn precalc_scales_with_complexity_and_caches() {
        let svc = ModelCatalogService::with_paths(None, None);

        let simple_req = PrecalcRequest {
            repo: Some("JZacharie/Amaraki".to_string()),
            title: Some("Fix typo in docs".to_string()),
            labels: vec!["documentation".to_string()],
            ..Default::default()
        };
        let (simple, _) = svc
            .get_or_compute_precalc("92", &simple_req, Some("tester"))
            .await
            .expect("simple precalc should succeed");
        assert_eq!(simple.source, "computed");
        assert_eq!(simple.complexity_level, "Low");

        let (cached, _) = svc
            .get_or_compute_precalc("92", &PrecalcRequest::default(), Some("ui"))
            .await
            .expect("cached precalc should succeed");
        assert_eq!(cached.source, "cached");
        assert_eq!(cached.models[0].token_cost, simple.models[0].token_cost);

        let complex_req = PrecalcRequest {
            repo: Some("JZacharie/Amaraki".to_string()),
            title: Some("Major architecture refactor".to_string()),
            body: Some("x".repeat(3500)),
            labels: vec!["priority/P0".to_string(), "refactor".to_string()],
            refresh: true,
            ..Default::default()
        };
        let (complex, _) = svc
            .get_or_compute_precalc("92", &complex_req, Some("tester"))
            .await
            .expect("complex precalc should succeed");
        assert_eq!(complex.complexity_level, "High");
        assert!(complex.models[0].token_cost > simple.models[0].token_cost);
        assert!(complex.models[0].est_time_secs > simple.models[0].est_time_secs);
    }

    #[tokio::test]
    async fn precalc_persists_across_service_restarts() {
        let store_file = temp_path("persist");
        let svc1 = ModelCatalogService::with_paths(None, Some(store_file.clone()));
        let req = PrecalcRequest {
            repo: Some("JZacharie/Amaraki".to_string()),
            title: Some("Feature UI".to_string()),
            labels: vec!["feature".to_string()],
            ..Default::default()
        };
        let (computed, _) = svc1
            .get_or_compute_precalc("92", &req, Some("system"))
            .await
            .expect("first compute should succeed");

        let svc2 = ModelCatalogService::with_paths(None, Some(store_file.clone()));
        let (reloaded, _) = svc2
            .get_or_compute_precalc("92", &PrecalcRequest::default(), Some("ui"))
            .await
            .expect("reloaded fetch should succeed");
        assert_eq!(reloaded.source, "cached");
        assert_eq!(reloaded.models, computed.models);

        let _ = std::fs::remove_file(store_file);
    }

    #[tokio::test]
    async fn dynamic_catalog_loads_from_external_file() {
        let cat_file = temp_path("dynamic-cat");
        let custom = r#"{
            "version": "2.0",
            "models": [
                {
                    "id": "custom-model",
                    "name": "Custom Model",
                    "provider": "strata",
                    "model_id": "strata/custom",
                    "default_agent": "agent-ishikawa",
                    "tier": "custom",
                    "description": "Custom dynamic model",
                    "base_token_cost": 10000,
                    "cost_per_1k_tokens_usd": 0.0,
                    "base_est_time_secs": 90,
                    "complexity": "Low",
                    "max_concurrent_tasks": 3,
                    "memory_mb": 4096
                }
            ]
        }"#;
        std::fs::write(&cat_file, custom).expect("write custom catalog");

        let svc = ModelCatalogService::with_paths(Some(cat_file.clone()), None);
        let catalog = svc.get_catalog().await;
        assert_eq!(catalog.version, "2.0");
        assert_eq!(catalog.models.len(), 1);
        assert_eq!(catalog.models[0].id, "custom-model");

        let _ = std::fs::remove_file(cat_file);
    }

    #[tokio::test]
    async fn sanitize_issue_id_rejects_invalid_values() {
        assert!(sanitize_issue_id("").is_err());
        assert!(sanitize_issue_id("   ").is_err());
        assert!(sanitize_issue_id("bad/path/../escape").is_err());
        assert_eq!(sanitize_issue_id("92").unwrap(), "92");
        assert_eq!(sanitize_issue_id("PROJ-123").unwrap(), "PROJ-123");
    }
}
