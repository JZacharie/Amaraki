use crate::k8s::AgentGitRepo;
use crate::metrics::AgentStats;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tracing::info;

const DEFAULT_GITHUB_API_URL: &str = "https://api.github.com";
const DEFAULT_GITOPS_REPO: &str = "JZacharie/jo3";
const DEFAULT_GITOPS_VALUES_PATH: &str = "values/ai/amaraki/values.yaml";
const DEFAULT_GITOPS_BASE_BRANCH: &str = "main";
const DEFAULT_SKILLS_BUILDER_URL: &str = "https://skills.sh";
const DEFAULT_NPM_REGISTRY_URL: &str = "https://registry.npmjs.org";
const DEFAULT_MNEMOSYNE_URL: &str = "http://mnemosyne.mnemosyne.svc.cluster.local:8080";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnownGitRepo {
    pub name: String,
    pub url: String,
    pub default_branch: String,
    pub default_path: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillInfo {
    pub id: String,
    pub name: String,
    pub provenance: String,
    pub provenance_url: String,
    pub description: String,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillCatalogEntry {
    pub id: String,
    pub name: String,
    pub source: String,
    pub description: String,
    pub provenance_url: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillsCatalogResponse {
    pub source: String,
    pub query: String,
    pub source_url: String,
    pub entries: Vec<SkillCatalogEntry>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentMemoryInfo {
    pub wiki_repo_attached: bool,
    pub wiki_writable: bool,
    pub wiki_path: String,
    pub wiki_branch: String,
    pub mnemosyne_url: String,
    pub mnemosyne_reachable: bool,
    pub mnemosyne_registered: bool,
    pub mnemosyne_sensitivity: Option<String>,
    pub mnemosyne_capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentCapabilitiesView {
    pub name: String,
    pub description: String,
    pub engine: String,
    pub model: String,
    pub thinking: String,
    pub max_iterations: u32,
    pub active_deadline_seconds: i64,
    pub service_account: Option<String>,
    pub system_prompt: Option<String>,
    pub mcp_servers: Vec<crate::k8s::McpServerConfig>,
    pub tools_exposed: Vec<String>,
    pub env: std::collections::HashMap<String, String>,
    pub skills: Vec<SkillInfo>,
    pub raw_skills: Vec<String>,
    pub git_repos: Vec<AgentGitRepo>,
    pub memory: AgentMemoryInfo,
    pub stats: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitOpsDiffPreview {
    pub agent_name: String,
    pub target_repo: String,
    pub target_path: String,
    pub base_branch: String,
    pub has_changes: bool,
    pub diff: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitOpsPrResult {
    pub status: String,
    pub agent_name: String,
    pub target_repo: String,
    pub target_path: String,
    pub branch: String,
    pub pr_url: String,
    pub pr_number: u64,
    pub diff: String,
}

/// Returns the catalog of known `JZacharie/*` ecosystem Git repositories.
pub fn known_git_repos() -> Vec<KnownGitRepo> {
    if let Ok(raw) = std::env::var("AMARAKI_KNOWN_REPOS_JSON") {
        if let Ok(parsed) = serde_json::from_str::<Vec<KnownGitRepo>>(&raw) {
            if !parsed.is_empty() {
                return parsed;
            }
        }
    }

    vec![
        KnownGitRepo {
            name: "wiki".to_string(),
            url: "https://github.com/JZacharie/amaraki-agent-memory.git".to_string(),
            default_branch: "main".to_string(),
            default_path: "wiki".to_string(),
            description: "Mémoire persistante Wiki & runbooks Section 9 (amaraki-agent-memory)"
                .to_string(),
        },
        KnownGitRepo {
            name: "jo3".to_string(),
            url: "https://github.com/JZacharie/jo3.git".to_string(),
            default_branch: "main".to_string(),
            default_path: "jo3".to_string(),
            description: "Cluster GitOps Kubernetes & manifests ArgoCD (JZacharie/jo3)".to_string(),
        },
        KnownGitRepo {
            name: "helmscharts".to_string(),
            url: "https://github.com/JZacharie/helmscharts.git".to_string(),
            default_branch: "main".to_string(),
            default_path: "helmscharts".to_string(),
            description: "Charts Helm Section 9 (Amaraki, Mnemosyne, Iris, Kusanagi, etc.)"
                .to_string(),
        },
        KnownGitRepo {
            name: "Amaraki".to_string(),
            url: "https://github.com/JZacharie/Amaraki.git".to_string(),
            default_branch: "main".to_string(),
            default_path: "Amaraki".to_string(),
            description: "Orchestrateur autonome Section 9 & portail Web".to_string(),
        },
        KnownGitRepo {
            name: "Pylos".to_string(),
            url: "https://github.com/JZacharie/Pylos.git".to_string(),
            default_branch: "main".to_string(),
            default_path: "Pylos".to_string(),
            description: "Agent/service Pylos".to_string(),
        },
        KnownGitRepo {
            name: "Mnemosyne".to_string(),
            url: "https://github.com/JZacharie/Mnemosyne.git".to_string(),
            default_branch: "main".to_string(),
            default_path: "Mnemosyne".to_string(),
            description: "Mémoire sémantique RAG, registre acteurs & décisions".to_string(),
        },
        KnownGitRepo {
            name: "Kusanagi".to_string(),
            url: "https://github.com/JZacharie/Kusanagi.git".to_string(),
            default_branch: "main".to_string(),
            default_path: "Kusanagi".to_string(),
            description: "Supervision cluster & agent Kusanagi".to_string(),
        },
        KnownGitRepo {
            name: "Iris".to_string(),
            url: "https://github.com/JZacharie/Iris.git".to_string(),
            default_branch: "main".to_string(),
            default_path: "Iris".to_string(),
            description: "Portail / agrégateur de rapports Iris".to_string(),
        },
        KnownGitRepo {
            name: "Moshi".to_string(),
            url: "https://github.com/JZacharie/Moshi.git".to_string(),
            default_branch: "main".to_string(),
            default_path: "Moshi".to_string(),
            description: "Interface vocale & conversationnelle Moshi".to_string(),
        },
        KnownGitRepo {
            name: "leclerc-mcp".to_string(),
            url: "https://github.com/JZacharie/leclerc-mcp.git".to_string(),
            default_branch: "main".to_string(),
            default_path: "leclerc-mcp".to_string(),
            description: "Serveur MCP courses & catalogue Leclerc".to_string(),
        },
        KnownGitRepo {
            name: "alexa-mcp".to_string(),
            url: "https://github.com/JZacharie/alexa-mcp.git".to_string(),
            default_branch: "main".to_string(),
            default_path: "alexa-mcp".to_string(),
            description: "Serveur MCP domotique Alexa".to_string(),
        },
    ]
}

fn builtin_skills_catalog() -> Vec<SkillCatalogEntry> {
    vec![
        SkillCatalogEntry {
            id: "find-skills".to_string(),
            name: "find-skills".to_string(),
            source: "builtin".to_string(),
            description: "Découverte et installation de skills compatibles OpenCode / Antigravity"
                .to_string(),
            provenance_url: "https://skills.sh".to_string(),
            version: Some("1.0.0".to_string()),
        },
        SkillCatalogEntry {
            id: "test-driven-development".to_string(),
            name: "test-driven-development".to_string(),
            source: "builtin".to_string(),
            description: "Cycle Red-Green-Refactor obligatoire avant toute modification de code"
                .to_string(),
            provenance_url: "https://github.com/JZacharie/Amaraki".to_string(),
            version: Some("1.0.0".to_string()),
        },
        SkillCatalogEntry {
            id: "security-and-hardening".to_string(),
            name: "security-and-hardening".to_string(),
            source: "builtin".to_string(),
            description: "Durcissement OWASP, validation d'entrées, secrets et contrôle d'accès"
                .to_string(),
            provenance_url: "https://github.com/JZacharie/Amaraki".to_string(),
            version: Some("1.0.0".to_string()),
        },
        SkillCatalogEntry {
            id: "observability-and-instrumentation".to_string(),
            name: "observability-and-instrumentation".to_string(),
            source: "builtin".to_string(),
            description: "Logs structurés, métriques Prometheus et traces OpenTelemetry"
                .to_string(),
            provenance_url: "https://github.com/JZacharie/Amaraki".to_string(),
            version: Some("1.0.0".to_string()),
        },
        SkillCatalogEntry {
            id: "incremental-implementation".to_string(),
            name: "incremental-implementation".to_string(),
            source: "builtin".to_string(),
            description: "Livraison incrémentale en tranches vérifiables".to_string(),
            provenance_url: "https://github.com/JZacharie/Amaraki".to_string(),
            version: Some("1.0.0".to_string()),
        },
        SkillCatalogEntry {
            id: "planning".to_string(),
            name: "planning".to_string(),
            source: "builtin".to_string(),
            description: "Planification en tranches verticales avec contrats et modes de défaillance (superpowers)"
                .to_string(),
            provenance_url: "https://github.com/obra/superpowers".to_string(),
            version: Some("1.0.0".to_string()),
        },
        SkillCatalogEntry {
            id: "verification".to_string(),
            name: "verification".to_string(),
            source: "builtin".to_string(),
            description: "Porte de vérification stricte avec preuves fraîches avant toute PR (superpowers)"
                .to_string(),
            provenance_url: "https://github.com/obra/superpowers".to_string(),
            version: Some("1.0.0".to_string()),
        },
        SkillCatalogEntry {
            id: "systematic-debugging".to_string(),
            name: "systematic-debugging".to_string(),
            source: "builtin".to_string(),
            description: "Diagnostic structuré en 4 phases avant tout correctif CI/QA (superpowers)"
                .to_string(),
            provenance_url: "https://github.com/obra/superpowers".to_string(),
            version: Some("1.0.0".to_string()),
        },
        SkillCatalogEntry {
            id: "google-labs-code/stitch-skills@design-md".to_string(),
            name: "design-md".to_string(),
            source: "github".to_string(),
            description: "Synthèse de système de design sémantique DESIGN.md (Google Stitch)"
                .to_string(),
            provenance_url: "https://github.com/google-labs-code/stitch-skills".to_string(),
            version: None,
        },
        SkillCatalogEntry {
            id: "google-labs-code/stitch-skills@taste-design".to_string(),
            name: "taste-design".to_string(),
            source: "github".to_string(),
            description: "Conception d'interfaces Web UI soignées et cohérentes (Google Stitch)"
                .to_string(),
            provenance_url: "https://github.com/google-labs-code/stitch-skills".to_string(),
            version: None,
        },
        SkillCatalogEntry {
            id: "RinDig/icm-architect@icm-architect".to_string(),
            name: "icm-architect".to_string(),
            source: "github".to_string(),
            description: "Structuration de workspaces et mémoires agents selon ICM (Interpretable Context Methodology)"
                .to_string(),
            provenance_url: "https://github.com/RinDig/icm-architect".to_string(),
            version: None,
        },
        SkillCatalogEntry {
            id: "addyosmani/agent-skills@code-review-and-quality".to_string(),
            name: "code-review-and-quality".to_string(),
            source: "github".to_string(),
            description: "Checklist de revue de code, qualité et maintenabilité (addyosmani)"
                .to_string(),
            provenance_url: "https://github.com/addyosmani/agent-skills".to_string(),
            version: None,
        },
        SkillCatalogEntry {
            id: "addyosmani/agent-skills@security-and-hardening".to_string(),
            name: "security-and-hardening".to_string(),
            source: "github".to_string(),
            description: "Audit sécurité & bonnes pratiques OWASP (addyosmani)".to_string(),
            provenance_url: "https://github.com/addyosmani/agent-skills".to_string(),
            version: None,
        },
        SkillCatalogEntry {
            id: "addyosmani/agent-skills@frontend-ui-engineering".to_string(),
            name: "frontend-ui-engineering".to_string(),
            source: "github".to_string(),
            description: "Design système, accessibilité et ergonomie Web UI (addyosmani)"
                .to_string(),
            provenance_url: "https://github.com/addyosmani/agent-skills".to_string(),
            version: None,
        },
        SkillCatalogEntry {
            id: "addyosmani/agent-skills@api-and-interface-design".to_string(),
            name: "api-and-interface-design".to_string(),
            source: "github".to_string(),
            description: "Conception d'APIs REST robustes, contrats et gestion d'erreurs"
                .to_string(),
            provenance_url: "https://github.com/addyosmani/agent-skills".to_string(),
            version: None,
        },
    ]
}

/// Classifies a configured skill string into a rich [`SkillInfo`] with provenance metadata.
pub fn classify_skill(raw_id: &str) -> SkillInfo {
    let trimmed = raw_id.trim();
    if let Some(catalog_hit) = builtin_skills_catalog()
        .into_iter()
        .find(|s| s.id == trimmed)
    {
        return SkillInfo {
            id: catalog_hit.id,
            name: catalog_hit.name,
            provenance: catalog_hit.source,
            provenance_url: catalog_hit.provenance_url,
            description: catalog_hit.description,
            installed: true,
        };
    }

    if let Some(pkg) = trimmed.strip_prefix("npm:") {
        return SkillInfo {
            id: trimmed.to_string(),
            name: pkg.to_string(),
            provenance: "npm".to_string(),
            provenance_url: format!("https://www.npmjs.com/package/{}", pkg),
            description: format!("Paquet NPM public '{}'", pkg),
            installed: true,
        };
    }

    if let Some((repo_part, skill_part)) = trimmed.split_once('@') {
        if repo_part.contains('/') {
            return SkillInfo {
                id: trimmed.to_string(),
                name: skill_part.to_string(),
                provenance: "github".to_string(),
                provenance_url: format!("https://github.com/{}", repo_part),
                description: format!("Skill GitHub depuis {}", repo_part),
                installed: true,
            };
        }
    }

    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return SkillInfo {
            id: trimmed.to_string(),
            name: trimmed.rsplit('/').next().unwrap_or(trimmed).to_string(),
            provenance: "skills.sh".to_string(),
            provenance_url: trimmed.to_string(),
            description: "Skill distant (Skills Builder / URL)".to_string(),
            installed: true,
        };
    }

    SkillInfo {
        id: trimmed.to_string(),
        name: trimmed.to_string(),
        provenance: "skills.sh".to_string(),
        provenance_url: format!("https://skills.sh/?q={}", trimmed),
        description: "Skill configuré dans le manifeste agent".to_string(),
        installed: true,
    }
}

/// Fetches the Mnemosyne actors list once so capability views for many agents don't N+1 query Mnemosyne.
pub async fn fetch_mnemosyne_actors(
    mnemosyne_base_url: Option<&str>,
) -> (String, bool, Vec<serde_json::Value>) {
    let mnemosyne_url = mnemosyne_base_url
        .map(|s| s.trim_end_matches('/').to_string())
        .or_else(|| {
            std::env::var("MNEMOSYNE_URL")
                .ok()
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| DEFAULT_MNEMOSYNE_URL.to_string());

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let actors_url = format!("{}/api/v1/actors", mnemosyne_url);
    let mut req = client.get(&actors_url);
    if let Ok(key) = std::env::var("AMARAKI_API_KEY") {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            req = req.bearer_auth(trimmed);
        }
    }
    if let Ok(resp) = req.send().await {
        if resp.status().is_success() {
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                let list = val
                    .as_array()
                    .or_else(|| val.get("actors").and_then(|a| a.as_array()))
                    .cloned()
                    .unwrap_or_default();
                return (mnemosyne_url, true, list);
            }
            return (mnemosyne_url, true, Vec::new());
        }
    }
    (mnemosyne_url, false, Vec::new())
}

/// Builds memory inspection metadata using a pre-fetched Mnemosyne actors snapshot.
pub fn build_agent_memory_info_from_actors(
    agent_name: &str,
    git_repos: &[AgentGitRepo],
    mnemosyne_url: &str,
    mnemosyne_reachable: bool,
    actors: &[serde_json::Value],
) -> AgentMemoryInfo {
    let wiki_repo = git_repos
        .iter()
        .find(|r| r.url.contains("amaraki-agent-memory") || r.name.as_deref() == Some("wiki"));

    let wiki_repo_attached = wiki_repo.is_some();
    let wiki_writable = wiki_repo.and_then(|r| r.writable).unwrap_or(false);
    let wiki_branch = wiki_repo
        .and_then(|r| r.branch.clone())
        .unwrap_or_else(|| "main".to_string());
    let wiki_path = format!("~/workspace/wiki/agents/{}/memory.md", agent_name);

    let mut mnemosyne_registered = false;
    let mut mnemosyne_sensitivity = None;
    let mut mnemosyne_capabilities = Vec::new();

    if let Some(actor) = actors
        .iter()
        .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(agent_name))
    {
        mnemosyne_registered = true;
        mnemosyne_sensitivity = actor
            .get("sensitivity_level")
            .and_then(|s| s.as_str())
            .map(|s| s.to_string());
        if let Some(caps) = actor.get("capabilities").and_then(|c| c.as_array()) {
            mnemosyne_capabilities = caps
                .iter()
                .filter_map(|c| c.as_str().map(|s| s.to_string()))
                .collect();
        }
    }

    AgentMemoryInfo {
        wiki_repo_attached,
        wiki_writable,
        wiki_path,
        wiki_branch,
        mnemosyne_url: mnemosyne_url.to_string(),
        mnemosyne_reachable,
        mnemosyne_registered,
        mnemosyne_sensitivity,
        mnemosyne_capabilities,
    }
}

/// Builds memory inspection metadata (Wiki `amaraki-agent-memory` + Mnemosyne actor state).
#[cfg(test)]
pub async fn build_agent_memory_info(
    agent_name: &str,
    git_repos: &[AgentGitRepo],
    mnemosyne_base_url: Option<&str>,
) -> AgentMemoryInfo {
    let (mnemosyne_url, mnemosyne_reachable, actors) =
        fetch_mnemosyne_actors(mnemosyne_base_url).await;
    build_agent_memory_info_from_actors(
        agent_name,
        git_repos,
        &mnemosyne_url,
        mnemosyne_reachable,
        &actors,
    )
}

/// Builds the full [`AgentCapabilitiesView`] for an agent using a pre-fetched Mnemosyne snapshot.
pub fn build_agent_capabilities_view_with_actors(
    agent: &AgentStats,
    mnemosyne_url: &str,
    mnemosyne_reachable: bool,
    actors: &[serde_json::Value],
) -> AgentCapabilitiesView {
    let raw_skills = agent.skills.clone().unwrap_or_default();
    let skills = raw_skills.iter().map(|s| classify_skill(s)).collect();
    let git_repos = agent.git_repos.clone().unwrap_or_default();
    let memory = build_agent_memory_info_from_actors(
        &agent.name,
        &git_repos,
        mnemosyne_url,
        mnemosyne_reachable,
        actors,
    );

    AgentCapabilitiesView {
        name: agent.name.clone(),
        description: agent.description.clone(),
        engine: agent
            .engine
            .clone()
            .unwrap_or_else(|| "opencode".to_string()),
        model: agent.model.clone(),
        thinking: agent
            .thinking
            .clone()
            .unwrap_or_else(|| "Medium".to_string()),
        max_iterations: agent.max_iterations.unwrap_or(10),
        active_deadline_seconds: agent.active_deadline_seconds.unwrap_or(3600),
        service_account: agent.service_account.clone(),
        system_prompt: agent.system_prompt.clone(),
        mcp_servers: agent.mcp_servers.clone().unwrap_or_default(),
        tools_exposed: agent.tools_exposed.clone(),
        env: agent.env.clone(),
        skills,
        raw_skills,
        git_repos,
        memory,
        stats: serde_json::json!({
            "total_runs": agent.total_runs,
            "success_count": agent.success_count,
            "failure_count": agent.failure_count,
            "running_count": agent.running_count,
            "total_duration_secs": agent.total_duration_secs,
            "last_run": agent.last_run,
        }),
    }
}

/// Builds the full [`AgentCapabilitiesView`] for an agent.
pub async fn build_agent_capabilities_view(
    agent: &AgentStats,
    mnemosyne_base_url: Option<&str>,
) -> AgentCapabilitiesView {
    let (mnemosyne_url, mnemosyne_reachable, actors) =
        fetch_mnemosyne_actors(mnemosyne_base_url).await;
    build_agent_capabilities_view_with_actors(agent, &mnemosyne_url, mnemosyne_reachable, &actors)
}

/// Searches the configurable skills knowledge base (`builtin`, `skills.sh`, `github`, `npm`, `all`).
pub async fn fetch_skills_catalog(
    source: &str,
    query: &str,
    custom_source_url: Option<&str>,
    npm_registry_override: Option<&str>,
    github_api_override: Option<&str>,
) -> SkillsCatalogResponse {
    let normalized_source = if source.trim().is_empty() {
        "all"
    } else {
        source.trim()
    };
    let q_trimmed = query.trim();
    let q_lower = q_trimmed.to_lowercase();

    let skills_builder_url = custom_source_url
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .or_else(|| {
            std::env::var("SKILLS_BUILDER_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| DEFAULT_SKILLS_BUILDER_URL.to_string());

    let npm_base = npm_registry_override
        .unwrap_or(DEFAULT_NPM_REGISTRY_URL)
        .trim_end_matches('/');
    let github_api = github_api_override
        .unwrap_or(DEFAULT_GITHUB_API_URL)
        .trim_end_matches('/');

    let mut entries = Vec::new();
    let mut warnings = Vec::new();

    if normalized_source == "all"
        || normalized_source == "builtin"
        || normalized_source == "skills.sh"
    {
        for item in builtin_skills_catalog() {
            if normalized_source == "builtin" && item.source != "builtin" {
                continue;
            }
            if q_lower.is_empty()
                || item.id.to_lowercase().contains(&q_lower)
                || item.name.to_lowercase().contains(&q_lower)
                || item.description.to_lowercase().contains(&q_lower)
            {
                entries.push(item);
            }
        }
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .user_agent("Amaraki-Section9/0.1")
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    // GitHub skills repo discovery (e.g., addyosmani/agent-skills or custom owner/repo)
    if normalized_source == "github" || normalized_source == "all" {
        let gh_repo = custom_source_url
            .filter(|u| {
                let u = u.trim();
                !u.is_empty() && !u.starts_with("http") && u.contains('/')
            })
            .unwrap_or("addyosmani/agent-skills");

        let api_url = format!("{}/repos/{}/contents/skills", github_api, gh_repo);
        match client.get(&api_url).send().await {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(items) = resp.json::<Vec<serde_json::Value>>().await {
                    for item in items {
                        let item_type = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
                        if item_type != "dir" {
                            continue;
                        }
                        if let Some(name) = item.get("name").and_then(|n| n.as_str()) {
                            let id = format!("{}@{}", gh_repo, name);
                            if !entries.iter().any(|e| e.id == id)
                                && (q_lower.is_empty()
                                    || name.to_lowercase().contains(&q_lower)
                                    || id.to_lowercase().contains(&q_lower))
                            {
                                entries.push(SkillCatalogEntry {
                                    id,
                                    name: name.to_string(),
                                    source: "github".to_string(),
                                    description: format!("Skill GitHub depuis {}", gh_repo),
                                    provenance_url: format!("https://github.com/{}", gh_repo),
                                    version: None,
                                });
                            }
                        }
                    }
                }
            }
            Ok(resp) => {
                if normalized_source == "github" {
                    warnings.push(format!(
                        "GitHub API ({}) a retourné HTTP {}",
                        gh_repo,
                        resp.status()
                    ));
                }
            }
            Err(e) => {
                if normalized_source == "github" {
                    warnings.push(format!("GitHub API indisponible: {}", e));
                }
            }
        }
    }

    // NPM public registry search
    if normalized_source == "npm" || (normalized_source == "all" && !q_lower.is_empty()) {
        let search_term = if q_trimmed.is_empty() {
            "agent-skill"
        } else {
            q_trimmed
        };
        let npm_url = format!(
            "{}/-/v1/search?text={}&size=12",
            npm_base,
            url_encode_simple(search_term)
        );
        match client.get(&npm_url).send().await {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(val) = resp.json::<serde_json::Value>().await {
                    if let Some(objects) = val.get("objects").and_then(|o| o.as_array()) {
                        for obj in objects {
                            if let Some(pkg) = obj.get("package") {
                                let name = pkg.get("name").and_then(|n| n.as_str()).unwrap_or("");
                                if name.is_empty() {
                                    continue;
                                }
                                let desc = pkg
                                    .get("description")
                                    .and_then(|d| d.as_str())
                                    .unwrap_or("Paquet NPM");
                                let version = pkg
                                    .get("version")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                let id = format!("npm:{}", name);
                                if !entries.iter().any(|e| e.id == id) {
                                    entries.push(SkillCatalogEntry {
                                        id,
                                        name: name.to_string(),
                                        source: "npm".to_string(),
                                        description: desc.to_string(),
                                        provenance_url: format!(
                                            "https://www.npmjs.com/package/{}",
                                            name
                                        ),
                                        version,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            Ok(resp) => {
                if normalized_source == "npm" {
                    warnings.push(format!("Registre NPM a retourné HTTP {}", resp.status()));
                }
            }
            Err(e) => {
                if normalized_source == "npm" {
                    warnings.push(format!("Registre NPM indisponible: {}", e));
                }
            }
        }
    }

    SkillsCatalogResponse {
        source: normalized_source.to_string(),
        query: q_trimmed.to_string(),
        source_url: skills_builder_url,
        entries,
        warning: if warnings.is_empty() {
            None
        } else {
            Some(warnings.join(" ; "))
        },
    }
}

fn url_encode_simple(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn yaml_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{}\"", escaped)
}

fn render_skills_yaml(skills: &[String], indent: usize) -> Vec<String> {
    let pad = " ".repeat(indent);
    if skills.is_empty() {
        return vec![format!("{}skills: []", pad)];
    }
    let mut lines = vec![format!("{}skills:", pad)];
    for s in skills {
        lines.push(format!("{}  - {}", pad, yaml_quote(s)));
    }
    lines
}

fn render_git_repos_yaml(repos: &[AgentGitRepo], indent: usize) -> Vec<String> {
    let pad = " ".repeat(indent);
    if repos.is_empty() {
        return vec![format!("{}gitRepos: []", pad)];
    }
    let mut lines = vec![format!("{}gitRepos:", pad)];
    for repo in repos {
        lines.push(format!("{}  - url: {}", pad, yaml_quote(&repo.url)));
        if let Some(ref name) = repo.name {
            if !name.is_empty() {
                lines.push(format!("{}    name: {}", pad, yaml_quote(name)));
            }
        }
        if let Some(ref branch) = repo.branch {
            if !branch.is_empty() {
                lines.push(format!("{}    branch: {}", pad, yaml_quote(branch)));
            }
        }
        if let Some(ref path) = repo.path {
            if !path.is_empty() {
                lines.push(format!("{}    path: {}", pad, yaml_quote(path)));
            }
        }
        if let Some(writable) = repo.writable {
            lines.push(format!("{}    writable: {}", pad, writable));
        }
        let secret_ref = repo
            .secret_ref
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("amaraki-github-credentials");
        lines.push(format!("{}    secretRef: {}", pad, yaml_quote(secret_ref)));
        let token_key = repo
            .token_key
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("GITHUB_TOKEN");
        lines.push(format!("{}    tokenKey: {}", pad, yaml_quote(token_key)));
    }
    lines
}

fn leading_spaces(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ').count()
}

fn parse_yaml_scalar_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

/// Surgically updates `skills` and/or `gitRepos` for a specific agent in `values/ai/amaraki/values.yaml`,
/// preserving all comments, formatting, and unrelated agents.
pub fn update_agent_in_values_yaml(
    yaml_content: &str,
    agent_name: &str,
    new_skills: Option<&[String]>,
    new_git_repos: Option<&[AgentGitRepo]>,
) -> Result<(String, String), String> {
    let lines: Vec<&str> = yaml_content.lines().collect();

    // 1. Find top-level `agents:` line
    let agents_idx = lines
        .iter()
        .position(|l| l.trim() == "agents:")
        .ok_or_else(|| "Section 'agents:' introuvable dans values.yaml".to_string())?;

    // Find end of `agents:` section (next top-level non-comment, non-empty key at indent 0)
    let mut agents_end = lines.len();
    for (idx, line) in lines.iter().enumerate().skip(agents_idx + 1) {
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') && leading_spaces(line) == 0 {
            agents_end = idx;
            break;
        }
    }

    // 2. Locate the agent sub-block matching `name: <agent_name>`
    let mut target_block_start: Option<usize> = None;
    let mut target_block_end: usize = agents_end;
    let mut field_indent: usize = 4;

    let mut i = agents_idx + 1;
    while i < agents_end {
        let line = lines[i];
        let trimmed = line.trim();
        if !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && leading_spaces(line) == 2
            && trimmed.ends_with(':')
        {
            // Agent block starts at i; find where it ends
            let mut j = i + 1;
            let mut matched = false;
            while j < agents_end {
                let inner = lines[j];
                let inner_trimmed = inner.trim();
                if !inner_trimmed.is_empty()
                    && !inner_trimmed.starts_with('#')
                    && leading_spaces(inner) <= 2
                {
                    break;
                }
                if let Some(rest) = inner_trimmed.strip_prefix("name:") {
                    if parse_yaml_scalar_value(rest) == agent_name {
                        matched = true;
                        field_indent = leading_spaces(inner).max(4);
                    }
                }
                j += 1;
            }
            if matched {
                target_block_start = Some(i);
                target_block_end = j;
                break;
            }
            i = j;
        } else {
            i += 1;
        }
    }

    let block_start = target_block_start
        .ok_or_else(|| format!("Agent '{}' introuvable dans values.yaml", agent_name))?;

    let mut block_lines: Vec<String> = lines[block_start..target_block_end]
        .iter()
        .map(|s| (*s).to_string())
        .collect();

    if let Some(skills) = new_skills {
        block_lines = replace_or_insert_yaml_field(
            &block_lines,
            "skills",
            field_indent,
            render_skills_yaml(skills, field_indent),
            &["gitRepos", "mcpServers", "env"],
        );
    }

    if let Some(repos) = new_git_repos {
        block_lines = replace_or_insert_yaml_field(
            &block_lines,
            "gitRepos",
            field_indent,
            render_git_repos_yaml(repos, field_indent),
            &["mcpServers", "env"],
        );
    }

    let mut result_lines: Vec<String> = Vec::with_capacity(lines.len() + 20);
    result_lines.extend(lines[..block_start].iter().map(|s| (*s).to_string()));
    result_lines.extend(block_lines);
    result_lines.extend(lines[target_block_end..].iter().map(|s| (*s).to_string()));

    let mut updated = result_lines.join("\n");
    if yaml_content.ends_with('\n') && !updated.ends_with('\n') {
        updated.push('\n');
    }

    let diff = compute_line_diff(yaml_content, &updated);
    Ok((updated, diff))
}

fn replace_or_insert_yaml_field(
    block_lines: &[String],
    field_name: &str,
    field_indent: usize,
    replacement: Vec<String>,
    insert_before_fields: &[&str],
) -> Vec<String> {
    let key_prefix = format!("{}:", field_name);
    let existing_start = block_lines.iter().position(|l| {
        let t = l.trim();
        leading_spaces(l) == field_indent
            && (t == key_prefix || t.starts_with(&format!("{} ", key_prefix)))
    });

    if let Some(start) = existing_start {
        let mut end = start + 1;
        while end < block_lines.len() {
            let line = &block_lines[end];
            let trimmed = line.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with('#')
                && leading_spaces(line) <= field_indent
            {
                break;
            }
            end += 1;
        }
        let mut out = Vec::new();
        out.extend_from_slice(&block_lines[..start]);
        out.extend(replacement);
        out.extend_from_slice(&block_lines[end..]);
        return out;
    }

    // Insert before the first matching anchor field, or before trailing blank lines
    let mut insert_idx = block_lines.len();
    for anchor in insert_before_fields {
        let anchor_prefix = format!("{}:", anchor);
        if let Some(pos) = block_lines.iter().position(|l| {
            let t = l.trim();
            leading_spaces(l) == field_indent
                && (t == anchor_prefix || t.starts_with(&format!("{} ", anchor_prefix)))
        }) {
            insert_idx = pos;
            break;
        }
    }

    while insert_idx > 0 && block_lines[insert_idx - 1].trim().is_empty() {
        insert_idx -= 1;
    }

    let mut out = Vec::new();
    out.extend_from_slice(&block_lines[..insert_idx]);
    out.extend(replacement);
    out.extend_from_slice(&block_lines[insert_idx..]);
    out
}

/// Computes a readable line-level diff between `old` and `new` with context lines.
pub fn compute_line_diff(old: &str, new: &str) -> String {
    if old == new {
        return String::new();
    }

    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();

    // LCS-based diff for clean hunks
    let m = old_lines.len();
    let n = new_lines.len();
    let mut prefix = 0;
    while prefix < m && prefix < n && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < (m - prefix)
        && suffix < (n - prefix)
        && old_lines[m - 1 - suffix] == new_lines[n - 1 - suffix]
    {
        suffix += 1;
    }

    let ctx_before_start = prefix.saturating_sub(3);
    let old_mid_end = m - suffix;
    let new_mid_end = n - suffix;
    let ctx_after_end_old = (old_mid_end + 3).min(m);

    let mut out = Vec::new();
    out.push("--- a/values/ai/amaraki/values.yaml".to_string());
    out.push("+++ b/values/ai/amaraki/values.yaml".to_string());
    out.push(format!(
        "@@ -{},{} +{},{} @@",
        ctx_before_start + 1,
        ctx_after_end_old - ctx_before_start,
        ctx_before_start + 1,
        (new_mid_end - ctx_before_start) + (ctx_after_end_old - old_mid_end)
    ));

    for line in &old_lines[ctx_before_start..prefix] {
        out.push(format!(" {}", line));
    }
    for line in &old_lines[prefix..old_mid_end] {
        out.push(format!("-{}", line));
    }
    for line in &new_lines[prefix..new_mid_end] {
        out.push(format!("+{}", line));
    }
    for line in &old_lines[old_mid_end..ctx_after_end_old] {
        out.push(format!(" {}", line));
    }

    out.join("\n")
}

/// Fetches `values/ai/amaraki/values.yaml` (from local `GITOPS_VALUES_PATH` if set, or GitHub API)
/// and previews the YAML diff for the requested agent capability changes.
pub async fn preview_gitops_diff(
    agent_name: &str,
    new_skills: Option<&[String]>,
    new_git_repos: Option<&[AgentGitRepo]>,
    github_api_override: Option<&str>,
) -> Result<GitOpsDiffPreview, String> {
    let target_repo = std::env::var("GITOPS_REPO")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_GITOPS_REPO.to_string());
    let target_path = std::env::var("GITOPS_VALUES_PATH_REL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_GITOPS_VALUES_PATH.to_string());
    let base_branch = std::env::var("GITOPS_BASE_BRANCH")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_GITOPS_BASE_BRANCH.to_string());

    let current_yaml = if let Ok(local_path) = std::env::var("GITOPS_VALUES_LOCAL_FILE") {
        if !local_path.trim().is_empty() {
            tokio::fs::read_to_string(&local_path)
                .await
                .map_err(|e| format!("Impossible de lire {}: {}", local_path, e))?
        } else {
            fetch_github_file_content(
                github_api_override.unwrap_or(DEFAULT_GITHUB_API_URL),
                &target_repo,
                &target_path,
                &base_branch,
                resolve_github_token().as_deref(),
            )
            .await?
            .0
        }
    } else {
        fetch_github_file_content(
            github_api_override.unwrap_or(DEFAULT_GITHUB_API_URL),
            &target_repo,
            &target_path,
            &base_branch,
            resolve_github_token().as_deref(),
        )
        .await?
        .0
    };

    let (updated, diff) =
        update_agent_in_values_yaml(&current_yaml, agent_name, new_skills, new_git_repos)?;
    let has_changes = updated != current_yaml;

    Ok(GitOpsDiffPreview {
        agent_name: agent_name.to_string(),
        target_repo,
        target_path,
        base_branch,
        has_changes,
        diff,
    })
}

fn resolve_github_token() -> Option<String> {
    std::env::var("GITHUB_TOKEN")
        .ok()
        .or_else(|| std::env::var("GH_TOKEN").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

async fn fetch_github_file_content(
    github_api: &str,
    repo: &str,
    path: &str,
    branch: &str,
    token: Option<&str>,
) -> Result<(String, String), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("Amaraki-Section9/0.1")
        .build()
        .map_err(|e| format!("Erreur client HTTP: {}", e))?;

    let url = format!(
        "{}/repos/{}/contents/{}?ref={}",
        github_api.trim_end_matches('/'),
        repo,
        path,
        branch
    );
    let mut req = client
        .get(&url)
        .header("Accept", "application/vnd.github+json");
    if let Some(tok) = token {
        req = req.bearer_auth(tok);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("Erreur réseau GitHub ({}): {}", url, e))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!(
            "GitHub API GET {} a retourné {}: {}",
            path, status, body
        ));
    }

    let json_val: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Réponse GitHub invalide: {}", e))?;

    let sha = json_val
        .get("sha")
        .and_then(|s| s.as_str())
        .ok_or_else(|| "Champ 'sha' manquant dans la réponse GitHub".to_string())?
        .to_string();

    let encoded = json_val
        .get("content")
        .and_then(|c| c.as_str())
        .ok_or_else(|| "Champ 'content' manquant dans la réponse GitHub".to_string())?;
    let cleaned_b64: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    let decoded_bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned_b64.as_bytes())
        .map_err(|e| format!("Décodage base64 impossible: {}", e))?;
    let content =
        String::from_utf8(decoded_bytes).map_err(|e| format!("Contenu UTF-8 invalide: {}", e))?;

    Ok((content, sha))
}

/// Creates a GitOps Pull Request on `JZacharie/jo3` updating `values/ai/amaraki/values.yaml`.
pub async fn create_gitops_pr(
    agent_name: &str,
    new_skills: Option<&[String]>,
    new_git_repos: Option<&[AgentGitRepo]>,
    commit_message: Option<&str>,
    github_api_override: Option<&str>,
    token_override: Option<&str>,
) -> Result<GitOpsPrResult, String> {
    let token = token_override
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(resolve_github_token)
        .ok_or_else(|| {
            "GITHUB_TOKEN manquant dans l'environnement Amaraki pour créer la PR GitOps".to_string()
        })?;

    let github_api = github_api_override
        .unwrap_or(DEFAULT_GITHUB_API_URL)
        .trim_end_matches('/');
    let target_repo = std::env::var("GITOPS_REPO")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_GITOPS_REPO.to_string());
    let target_path = std::env::var("GITOPS_VALUES_PATH_REL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_GITOPS_VALUES_PATH.to_string());
    let base_branch = std::env::var("GITOPS_BASE_BRANCH")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_GITOPS_BASE_BRANCH.to_string());

    let (current_yaml, file_sha) = fetch_github_file_content(
        github_api,
        &target_repo,
        &target_path,
        &base_branch,
        Some(&token),
    )
    .await?;

    let (updated_yaml, diff) =
        update_agent_in_values_yaml(&current_yaml, agent_name, new_skills, new_git_repos)?;
    if updated_yaml == current_yaml {
        return Err("Aucune modification détectée par rapport à la branche main.".to_string());
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Amaraki-Section9/0.1")
        .build()
        .map_err(|e| format!("Erreur client HTTP: {}", e))?;

    // 1. Get base branch HEAD SHA
    let ref_url = format!(
        "{}/repos/{}/git/ref/heads/{}",
        github_api, target_repo, base_branch
    );
    let ref_resp = client
        .get(&ref_url)
        .header("Accept", "application/vnd.github+json")
        .bearer_auth(&token)
        .send()
        .await
        .map_err(|e| format!("Erreur lecture ref {}: {}", base_branch, e))?;
    if !ref_resp.status().is_success() {
        let status = ref_resp.status();
        let body = ref_resp.text().await.unwrap_or_default();
        return Err(format!(
            "GitHub ref {} -> {}: {}",
            base_branch, status, body
        ));
    }
    let ref_json: serde_json::Value = ref_resp
        .json()
        .await
        .map_err(|e| format!("Ref JSON invalide: {}", e))?;
    let base_sha = ref_json
        .pointer("/object/sha")
        .and_then(|s| s.as_str())
        .ok_or_else(|| "SHA de la branche de base introuvable".to_string())?;

    // 2. Create new branch
    let safe_agent: String = agent_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let branch_name = format!(
        "gitops/amaraki-{}-{}",
        safe_agent,
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    );
    let create_ref_url = format!("{}/repos/{}/git/refs", github_api, target_repo);
    let create_ref_resp = client
        .post(&create_ref_url)
        .header("Accept", "application/vnd.github+json")
        .bearer_auth(&token)
        .json(&serde_json::json!({
            "ref": format!("refs/heads/{}", branch_name),
            "sha": base_sha
        }))
        .send()
        .await
        .map_err(|e| format!("Erreur création branche {}: {}", branch_name, e))?;
    if !create_ref_resp.status().is_success() {
        let status = create_ref_resp.status();
        let body = create_ref_resp.text().await.unwrap_or_default();
        return Err(format!(
            "Échec création branche {} ({}): {}",
            branch_name, status, body
        ));
    }

    // 3. Commit updated values.yaml on the new branch
    let msg = commit_message
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| {
            format!(
                "chore(amaraki): update capabilities for agent {}",
                agent_name
            )
        });
    let encoded_content = base64::engine::general_purpose::STANDARD.encode(updated_yaml.as_bytes());
    let put_url = format!(
        "{}/repos/{}/contents/{}",
        github_api, target_repo, target_path
    );
    let put_resp = client
        .put(&put_url)
        .header("Accept", "application/vnd.github+json")
        .bearer_auth(&token)
        .json(&serde_json::json!({
            "message": msg,
            "content": encoded_content,
            "sha": file_sha,
            "branch": branch_name
        }))
        .send()
        .await
        .map_err(|e| format!("Erreur commit GitHub: {}", e))?;
    if !put_resp.status().is_success() {
        let status = put_resp.status();
        let body = put_resp.text().await.unwrap_or_default();
        return Err(format!("Échec commit GitHub ({}): {}", status, body));
    }

    // 4. Open Pull Request
    let pr_title = format!("chore(amaraki): update capabilities for {}", agent_name);
    let pr_body = format!(
        "## Mise à jour GitOps des capacités agent\n\n\
        - **Agent** : `{}`\n\
        - **Fichier** : `{}`\n\
        - **Origine** : Portail Web Amaraki (Section 9)\n\n\
        ### Aperçu du diff\n```diff\n{}\n```\n",
        agent_name, target_path, diff
    );
    let pr_url_endpoint = format!("{}/repos/{}/pulls", github_api, target_repo);
    let pr_resp = client
        .post(&pr_url_endpoint)
        .header("Accept", "application/vnd.github+json")
        .bearer_auth(&token)
        .json(&serde_json::json!({
            "title": pr_title,
            "head": branch_name,
            "base": base_branch,
            "body": pr_body
        }))
        .send()
        .await
        .map_err(|e| format!("Erreur ouverture PR GitHub: {}", e))?;
    if !pr_resp.status().is_success() {
        let status = pr_resp.status();
        let body = pr_resp.text().await.unwrap_or_default();
        return Err(format!("Échec création PR ({}): {}", status, body));
    }
    let pr_json: serde_json::Value = pr_resp
        .json()
        .await
        .map_err(|e| format!("Réponse PR invalide: {}", e))?;
    let pr_html_url = pr_json
        .get("html_url")
        .and_then(|u| u.as_str())
        .unwrap_or("")
        .to_string();
    let pr_number = pr_json.get("number").and_then(|n| n.as_u64()).unwrap_or(0);

    info!(
        "[GITOPS] 🚀 PR #{} créée sur {} pour '{}': {}",
        pr_number, target_repo, agent_name, pr_html_url
    );

    Ok(GitOpsPrResult {
        status: "ok".to_string(),
        agent_name: agent_name.to_string(),
        target_repo,
        target_path,
        branch: branch_name,
        pr_url: pr_html_url,
        pr_number,
        diff,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::State,
        routing::{get, post},
        Json, Router,
    };
    use std::sync::{Arc, Mutex};

    const SAMPLE_VALUES_YAML: &str = r#"# Amaraki values
agents:
  codeReviewer:
    enabled: true
    name: agent-code-reviewer
    engine: "antigravity"
    description: "Analyse le code"
    model: "Gemini 4 Hydrogen (Medium)"
    skills:
      - "find-skills"
    gitRepos:
      - url: "https://github.com/JZacharie/amaraki-agent-memory.git"
        name: "wiki"
        branch: "main"
        path: "wiki"
        writable: true
        secretRef: "amaraki-github-credentials"
        tokenKey: "GITHUB_TOKEN"
    mcpServers:
      - name: codebase-memory-mcp
        type: remote

  otherAgent:
    enabled: true
    name: opencode-mail
    model: "gpt-4o"
    mcpServers:
      - name: mail-mcp
"#;

    #[test]
    fn test_known_git_repos_contains_section9_ecosystem() {
        let repos = known_git_repos();
        let urls: Vec<&str> = repos.iter().map(|r| r.url.as_str()).collect();
        for expected in [
            "jo3",
            "helmscharts",
            "amaraki-agent-memory",
            "Amaraki",
            "Pylos",
            "Mnemosyne",
            "Kusanagi",
            "Iris",
            "Moshi",
            "leclerc-mcp",
            "alexa-mcp",
        ] {
            assert!(
                urls.iter().any(|u| u.contains(expected)),
                "Expected repo '{}' in known_git_repos",
                expected
            );
        }
    }

    #[test]
    fn test_classify_skill_provenances() {
        let builtin = classify_skill("find-skills");
        assert_eq!(builtin.provenance, "builtin");
        assert!(builtin.installed);

        let gh = classify_skill("addyosmani/agent-skills@code-review-and-quality");
        assert_eq!(gh.provenance, "github");
        assert!(gh.provenance_url.contains("addyosmani/agent-skills"));

        let npm = classify_skill("npm:@modelcontextprotocol/server-filesystem");
        assert_eq!(npm.provenance, "npm");
        assert_eq!(npm.name, "@modelcontextprotocol/server-filesystem");

        let dbg = classify_skill("systematic-debugging");
        assert_eq!(dbg.provenance, "builtin");
        assert!(dbg.installed);
        assert!(dbg.provenance_url.contains("obra/superpowers"));

        let stitch = classify_skill("google-labs-code/stitch-skills@design-md");
        assert_eq!(stitch.provenance, "github");
        assert!(stitch
            .provenance_url
            .contains("google-labs-code/stitch-skills"));

        let icm = classify_skill("RinDig/icm-architect@icm-architect");
        assert_eq!(icm.provenance, "github");
        assert_eq!(icm.name, "icm-architect");
        assert!(icm.installed);
        assert_eq!(
            icm.provenance_url,
            "https://github.com/RinDig/icm-architect"
        );
        assert!(icm.description.contains("ICM"));
    }

    #[test]
    fn test_update_agent_in_values_yaml_updates_existing_skills_and_repos() {
        let new_skills = vec!["find-skills".to_string(), "npm:@acme/my-skill".to_string()];
        let new_repos = vec![
            AgentGitRepo {
                url: "https://github.com/JZacharie/amaraki-agent-memory.git".to_string(),
                name: Some("wiki".to_string()),
                branch: Some("main".to_string()),
                path: Some("wiki".to_string()),
                writable: Some(true),
                secret_ref: None,
                token_key: None,
            },
            AgentGitRepo {
                url: "https://github.com/JZacharie/jo3.git".to_string(),
                name: Some("jo3".to_string()),
                branch: Some("main".to_string()),
                path: Some("jo3".to_string()),
                writable: Some(false),
                secret_ref: None,
                token_key: None,
            },
        ];

        let (updated, diff) = update_agent_in_values_yaml(
            SAMPLE_VALUES_YAML,
            "agent-code-reviewer",
            Some(&new_skills),
            Some(&new_repos),
        )
        .expect("YAML update should succeed");

        assert!(updated.contains("\"npm:@acme/my-skill\""));
        assert!(updated.contains("https://github.com/JZacharie/jo3.git"));
        assert!(updated.contains("writable: false"));
        // Unrelated agent untouched
        assert!(updated.contains("name: opencode-mail"));
        assert!(
            diff.contains("+\"npm:@acme/my-skill\"")
                || diff.contains("+      - \"npm:@acme/my-skill\"")
        );
    }

    #[test]
    fn test_update_agent_in_values_yaml_inserts_when_absent() {
        let new_skills = vec!["find-skills".to_string()];
        let (updated, _diff) = update_agent_in_values_yaml(
            SAMPLE_VALUES_YAML,
            "opencode-mail",
            Some(&new_skills),
            None,
        )
        .expect("Insert into opencode-mail should succeed");

        assert!(updated.contains(
            "name: opencode-mail\n    model: \"gpt-4o\"\n    skills:\n      - \"find-skills\""
        ));
    }

    #[tokio::test]
    async fn test_build_agent_memory_info_queries_mnemosyne() {
        let mock_mnemosyne = Router::new().route(
            "/api/v1/actors",
            get(|| async {
                Json(serde_json::json!({
                    "actors": [{
                        "name": "agent-code-reviewer",
                        "sensitivity_level": "internal",
                        "capabilities": ["rust", "security"]
                    }]
                }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, mock_mnemosyne).await.unwrap();
        });

        let repos = vec![AgentGitRepo {
            url: "https://github.com/JZacharie/amaraki-agent-memory.git".to_string(),
            name: Some("wiki".to_string()),
            branch: Some("main".to_string()),
            path: Some("wiki".to_string()),
            writable: Some(true),
            secret_ref: None,
            token_key: None,
        }];
        let info = build_agent_memory_info(
            "agent-code-reviewer",
            &repos,
            Some(&format!("http://{}", addr)),
        )
        .await;

        assert!(info.wiki_repo_attached);
        assert!(info.wiki_writable);
        assert_eq!(
            info.wiki_path,
            "~/workspace/wiki/agents/agent-code-reviewer/memory.md"
        );
        assert!(info.mnemosyne_reachable);
        assert!(info.mnemosyne_registered);
        assert_eq!(info.mnemosyne_sensitivity.as_deref(), Some("internal"));
        assert_eq!(info.mnemosyne_capabilities, vec!["rust", "security"]);
    }

    #[tokio::test]
    async fn test_fetch_skills_catalog_from_mock_npm_and_github() {
        let mock_app = Router::new()
            .route(
                "/-/v1/search",
                get(|| async {
                    Json(serde_json::json!({
                        "objects": [{
                            "package": {
                                "name": "@section9/opencode-skill-k8s",
                                "version": "1.2.3",
                                "description": "Kubernetes skill for OpenCode"
                            }
                        }]
                    }))
                }),
            )
            .route(
                "/repos/addyosmani/agent-skills/contents/skills",
                get(|| async {
                    Json(serde_json::json!([
                        { "name": "tdd-mastery", "type": "dir" }
                    ]))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, mock_app).await.unwrap();
        });
        let base = format!("http://{}", addr);

        let npm_res = fetch_skills_catalog("npm", "k8s", None, Some(&base), Some(&base)).await;
        assert!(npm_res
            .entries
            .iter()
            .any(|e| e.id == "npm:@section9/opencode-skill-k8s"));

        let gh_res = fetch_skills_catalog("github", "tdd", None, Some(&base), Some(&base)).await;
        assert!(gh_res
            .entries
            .iter()
            .any(|e| e.id == "addyosmani/agent-skills@tdd-mastery"));
    }

    #[tokio::test]
    async fn test_create_gitops_pr_end_to_end_mock_github() {
        #[derive(Default)]
        struct MockGhState {
            created_branch: Option<String>,
            committed_content: Option<String>,
            pr_title: Option<String>,
        }
        let state = Arc::new(Mutex::new(MockGhState::default()));

        let mock_gh = Router::new()
            .route(
                "/repos/JZacharie/jo3/contents/values/ai/amaraki/values.yaml",
                get(|| async {
                    let b64 = base64::engine::general_purpose::STANDARD
                        .encode(SAMPLE_VALUES_YAML.as_bytes());
                    Json(serde_json::json!({
                        "sha": "abc123sha",
                        "content": b64
                    }))
                })
                .put({
                    let st = state.clone();
                    move |Json(body): Json<serde_json::Value>| async move {
                        let mut guard = st.lock().unwrap();
                        guard.committed_content = body
                            .get("content")
                            .and_then(|c| c.as_str())
                            .map(|s| s.to_string());
                        Json(serde_json::json!({ "commit": { "sha": "newcommit" } }))
                    }
                }),
            )
            .route(
                "/repos/JZacharie/jo3/git/ref/heads/main",
                get(|| async {
                    Json(serde_json::json!({
                        "object": { "sha": "mainheadsha" }
                    }))
                }),
            )
            .route(
                "/repos/JZacharie/jo3/git/refs",
                post({
                    let st = state.clone();
                    move |Json(body): Json<serde_json::Value>| async move {
                        let mut guard = st.lock().unwrap();
                        guard.created_branch = body
                            .get("ref")
                            .and_then(|r| r.as_str())
                            .map(|s| s.to_string());
                        Json(serde_json::json!({ "ref": guard.created_branch }))
                    }
                }),
            )
            .route(
                "/repos/JZacharie/jo3/pulls",
                post({
                    let st = state.clone();
                    move |State(_): State<()>, Json(body): Json<serde_json::Value>| async move {
                        let mut guard = st.lock().unwrap();
                        guard.pr_title = body
                            .get("title")
                            .and_then(|t| t.as_str())
                            .map(|s| s.to_string());
                        Json(serde_json::json!({
                            "number": 42,
                            "html_url": "https://github.com/JZacharie/jo3/pull/42"
                        }))
                    }
                }),
            )
            .with_state(());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, mock_gh).await.unwrap();
        });

        let base = format!("http://{}", addr);
        let new_skills = vec![
            "find-skills".to_string(),
            "addyosmani/agent-skills@security-and-hardening".to_string(),
        ];

        let res = create_gitops_pr(
            "agent-code-reviewer",
            Some(&new_skills),
            None,
            None,
            Some(&base),
            Some("test-token"),
        )
        .await
        .expect("GitOps PR should succeed against mock GitHub");

        assert_eq!(res.pr_number, 42);
        assert_eq!(res.pr_url, "https://github.com/JZacharie/jo3/pull/42");
        assert!(res
            .branch
            .starts_with("gitops/amaraki-agent-code-reviewer-"));
        assert!(res
            .diff
            .contains("addyosmani/agent-skills@security-and-hardening"));

        let guard = state.lock().unwrap();
        assert!(guard.created_branch.is_some());
        assert!(guard.committed_content.is_some());
        assert!(guard
            .pr_title
            .as_deref()
            .unwrap_or("")
            .contains("agent-code-reviewer"));
    }
}
