use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{RwLock, Semaphore};

const DEFAULT_GITHUB_API_URL: &str = "https://api.github.com";
const DEFAULT_WIKI_REPO: &str = "JZacharie/amaraki-agent-memory";
const DEFAULT_WIKI_BRANCH: &str = "main";
const DEFAULT_MNEMOSYNE_URL: &str = "http://mnemosyne.mnemosyne.svc.cluster.local:8080";

const CACHE_TTL: Duration = Duration::from_secs(60);
const BLOATED_BYTES_THRESHOLD: usize = 20_480;
const BLOATED_LINES_THRESHOLD: usize = 250;
const MINIMAL_BYTES_THRESHOLD: usize = 200;
const LARGE_SECTION_BYTES_THRESHOLD: usize = 4_096;
const LARGE_SECTION_LINES_THRESHOLD: usize = 60;
const REPETITIVE_DATED_SECTIONS_THRESHOLD: usize = 5;

/// Strict validation for agent names used in API paths and external queries.
pub fn is_valid_agent_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WikiSummary {
    pub has_memory_md: bool,
    pub path: String,
    pub github_url: String,
    pub bytes: usize,
    pub lines: usize,
    pub sections: usize,
    pub estimated_tokens: usize,
    pub last_commit_date: Option<String>,
    pub health_status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MnemosyneSummary {
    pub reachable: bool,
    pub actor_found: bool,
    pub sensitivity_level: Option<String>,
    pub capabilities_count: usize,
    pub decisions_count: usize,
    pub memories_count: usize,
    pub audit_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentMemorySummary {
    pub agent_name: String,
    pub avatar_url: String,
    pub wiki: WikiSummary,
    pub mnemosyne: MnemosyneSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoriesGlobalSummary {
    pub total_agents: usize,
    pub agents_with_wiki: usize,
    pub total_bytes: usize,
    pub total_estimated_tokens: usize,
    pub bloated_count: usize,
    pub minimal_or_empty_count: usize,
    pub ok_count: usize,
    pub mnemosyne_reachable: bool,
    pub github_reachable: bool,
    pub github_error: Option<String>,
    pub mnemosyne_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentsMemoriesListResponse {
    pub status: String,
    pub count: usize,
    pub summary: MemoriesGlobalSummary,
    pub agents: Vec<AgentMemorySummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WikiFileEntry {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub sha: Option<String>,
    pub html_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WikiDetail {
    pub reachable: bool,
    pub error: Option<String>,
    pub has_memory_md: bool,
    pub github_dir_url: String,
    pub github_memory_url: String,
    pub files: Vec<WikiFileEntry>,
    pub memory_md_content: Option<String>,
    pub last_commit_date: Option<String>,
    pub last_commit_message: Option<String>,
    pub last_commit_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MnemosyneDetail {
    pub reachable: bool,
    pub error: Option<String>,
    pub actor: Option<serde_json::Value>,
    pub decisions: Vec<serde_json::Value>,
    pub search_results: Vec<serde_json::Value>,
    pub audit_entries: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SectionMetric {
    pub title: String,
    pub bytes: usize,
    pub lines: usize,
    pub estimated_tokens: usize,
    pub percentage: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiagnosticAnomaly {
    pub severity: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiagnosticRecommendation {
    pub priority: String,
    pub title: String,
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryDiagnostic {
    pub health_status: String,
    pub bytes: usize,
    pub lines: usize,
    pub estimated_tokens: usize,
    pub sections_count: usize,
    pub sections: Vec<SectionMetric>,
    pub anomalies: Vec<DiagnosticAnomaly>,
    pub recommendations: Vec<DiagnosticRecommendation>,
    pub optimization_prompt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentMemoryDetailResponse {
    pub status: String,
    pub agent_name: String,
    pub avatar_url: String,
    pub wiki: WikiDetail,
    pub mnemosyne: MnemosyneDetail,
    pub diagnostic: MemoryDiagnostic,
}

/// Short-TTL in-memory cache for GitHub Wiki & Mnemosyne queries.
#[derive(Default)]
pub struct MemoriesCache {
    list_entry: RwLock<Option<(Instant, AgentsMemoriesListResponse)>>,
    detail_entries: RwLock<HashMap<String, (Instant, AgentMemoryDetailResponse)>>,
}

impl MemoriesCache {
    pub fn new() -> Self {
        Self::default()
    }

    async fn get_list(&self) -> Option<AgentsMemoriesListResponse> {
        let guard = self.list_entry.read().await;
        if let Some((ts, ref resp)) = *guard {
            if ts.elapsed() < CACHE_TTL {
                return Some(resp.clone());
            }
        }
        None
    }

    async fn set_list(&self, resp: AgentsMemoriesListResponse) {
        let mut guard = self.list_entry.write().await;
        *guard = Some((Instant::now(), resp));
    }

    async fn get_detail(&self, agent_name: &str) -> Option<AgentMemoryDetailResponse> {
        let guard = self.detail_entries.read().await;
        if let Some((ts, ref resp)) = guard.get(agent_name) {
            if ts.elapsed() < CACHE_TTL {
                return Some(resp.clone());
            }
        }
        None
    }

    async fn set_detail(&self, agent_name: &str, resp: AgentMemoryDetailResponse) {
        let mut guard = self.detail_entries.write().await;
        guard.insert(agent_name.to_string(), (Instant::now(), resp));
    }
}

#[derive(Debug, Clone)]
pub struct MemoriesSourceConfig {
    pub github_api_url: String,
    pub wiki_repo: String,
    pub wiki_branch: String,
    pub github_token: Option<String>,
    pub mnemosyne_url: String,
    pub mnemosyne_api_key: Option<String>,
}

impl Default for MemoriesSourceConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

impl MemoriesSourceConfig {
    pub fn from_env() -> Self {
        let github_api_url = std::env::var("AMARAKI_GITHUB_API_URL")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_GITHUB_API_URL.to_string());

        let wiki_repo = std::env::var("AMARAKI_WIKI_REPO")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_WIKI_REPO.to_string());

        let wiki_branch = std::env::var("AMARAKI_WIKI_BRANCH")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_WIKI_BRANCH.to_string());

        let github_token = std::env::var("GITHUB_TOKEN")
            .ok()
            .or_else(|| std::env::var("GH_TOKEN").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mnemosyne_url = std::env::var("MNEMOSYNE_URL")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_MNEMOSYNE_URL.to_string());

        let mnemosyne_api_key = std::env::var("AMARAKI_API_KEY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        Self {
            github_api_url,
            wiki_repo,
            wiki_branch,
            github_token,
            mnemosyne_url,
            mnemosyne_api_key,
        }
    }
}

fn estimate_tokens(bytes: usize) -> usize {
    if bytes == 0 {
        0
    } else {
        (bytes / 4).max(1)
    }
}

fn classify_health(has_memory_md: bool, bytes: usize, lines: usize) -> &'static str {
    if !has_memory_md || bytes == 0 {
        "EMPTY"
    } else if bytes > BLOATED_BYTES_THRESHOLD || lines > BLOATED_LINES_THRESHOLD {
        "BLOATED"
    } else if bytes < MINIMAL_BYTES_THRESHOLD {
        "MINIMAL"
    } else {
        "OK"
    }
}

fn count_h2_sections(content: &str) -> usize {
    content
        .lines()
        .filter(|line| line.trim_start().starts_with("## "))
        .count()
}

fn split_markdown_sections(content: &str) -> Vec<(String, String)> {
    let mut sections: Vec<(String, String)> = Vec::new();
    let mut current_title = String::from("(En-tête)");
    let mut current_lines: Vec<&str> = Vec::new();

    for line in content.lines() {
        let trimmed = line.trim_start();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            if !current_lines.is_empty() || !sections.is_empty() {
                sections.push((current_title, current_lines.join("\n")));
            }
            current_title = heading.trim().to_string();
            current_lines = vec![line];
        } else {
            current_lines.push(line);
        }
    }
    if !current_lines.is_empty() {
        sections.push((current_title, current_lines.join("\n")));
    }
    sections
}

fn is_dated_section_title(title: &str) -> bool {
    let bytes = title.as_bytes();
    bytes.len() >= 10
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
}

/// Computes deterministic optimization metrics, anomalies, recommendations, and an actionable prompt.
pub fn compute_memory_diagnostic(
    agent_name: &str,
    content: Option<&str>,
    mnemosyne: &MnemosyneDetail,
) -> MemoryDiagnostic {
    let raw = content.unwrap_or("");
    let has_memory = content.is_some();
    let bytes = raw.len();
    let lines = if raw.is_empty() {
        0
    } else {
        raw.lines().count()
    };
    let estimated_tokens = estimate_tokens(bytes);
    let health_status = classify_health(has_memory, bytes, lines).to_string();

    let raw_sections = if raw.is_empty() {
        Vec::new()
    } else {
        split_markdown_sections(raw)
    };
    let sections_count = count_h2_sections(raw);

    let sections: Vec<SectionMetric> = raw_sections
        .iter()
        .map(|(title, body)| {
            let s_bytes = body.len();
            let s_lines = body.lines().count();
            let pct = if bytes > 0 {
                ((s_bytes as f64 / bytes as f64) * 100.0)
                    .round()
                    .clamp(0.0, 100.0) as u8
            } else {
                0
            };
            SectionMetric {
                title: title.clone(),
                bytes: s_bytes,
                lines: s_lines,
                estimated_tokens: estimate_tokens(s_bytes),
                percentage: pct,
            }
        })
        .collect();

    let mut anomalies = Vec::new();
    let mut recommendations = Vec::new();

    if !has_memory || bytes == 0 {
        anomalies.push(DiagnosticAnomaly {
            severity: "high".to_string(),
            code: "WIKI_MEMORY_MISSING".to_string(),
            message: format!(
                "Aucun fichier agents/{}/memory.md trouvé ou fichier vide.",
                agent_name
            ),
        });
        recommendations.push(DiagnosticRecommendation {
            priority: "P1".to_string(),
            title: "Initialiser memory.md structuré".to_string(),
            action: format!(
                "Créer agents/{}/memory.md avec les sections : Identité & Périmètre, Règles Stables, Préférences Opérationnelles, Apprentissages Récents.",
                agent_name
            ),
        });
    } else if bytes < MINIMAL_BYTES_THRESHOLD {
        anomalies.push(DiagnosticAnomaly {
            severity: "medium".to_string(),
            code: "WIKI_MEMORY_MINIMAL".to_string(),
            message: format!(
                "Mémoire squelette ({} octets, {} lignes) : aucun apprentissage persistant capitalisé.",
                bytes, lines
            ),
        });
        recommendations.push(DiagnosticRecommendation {
            priority: "P2".to_string(),
            title: "Enrichir la mémoire Wiki".to_string(),
            action: "Documenter les conventions découvertes, les pièges cluster/repo et les retours de PR validés.".to_string(),
        });
    }

    if bytes > BLOATED_BYTES_THRESHOLD || lines > BLOATED_LINES_THRESHOLD {
        anomalies.push(DiagnosticAnomaly {
            severity: "high".to_string(),
            code: "WIKI_MEMORY_BLOATED".to_string(),
            message: format!(
                "Mémoire volumineuse ({} octets / {} lignes, ~{} tokens) : risque de dilution du contexte LLM.",
                bytes, lines, estimated_tokens
            ),
        });
        recommendations.push(DiagnosticRecommendation {
            priority: "P1".to_string(),
            title: "Compacter et archiver les journaux anciens".to_string(),
            action: format!(
                "Déplacer les entrées détaillées > 7 jours vers agents/{}/reports/ ou archive.md et ne conserver que les règles synthétiques.",
                agent_name
            ),
        });
    }

    let large_sections: Vec<&SectionMetric> = sections
        .iter()
        .filter(|s| {
            s.bytes > LARGE_SECTION_BYTES_THRESHOLD || s.lines > LARGE_SECTION_LINES_THRESHOLD
        })
        .collect();
    if !large_sections.is_empty() {
        let names: Vec<&str> = large_sections.iter().map(|s| s.title.as_str()).collect();
        anomalies.push(DiagnosticAnomaly {
            severity: "medium".to_string(),
            code: "LARGE_SECTIONS".to_string(),
            message: format!(
                "{} section(s) dépassent 4 Ko ou 60 lignes : {}",
                large_sections.len(),
                names.join(", ")
            ),
        });
        recommendations.push(DiagnosticRecommendation {
            priority: "P2".to_string(),
            title: "Découper ou synthétiser les sections lourdes".to_string(),
            action: "Extraire les checklists stables vers AGENTS.md ou un skill dédié, et résumer les retours d'expérience en 3-5 puces.".to_string(),
        });
    }

    let dated_count = sections
        .iter()
        .filter(|s| is_dated_section_title(&s.title))
        .count();
    if dated_count >= REPETITIVE_DATED_SECTIONS_THRESHOLD {
        anomalies.push(DiagnosticAnomaly {
            severity: "medium".to_string(),
            code: "UNARCHIVED_DATED_LOGS".to_string(),
            message: format!(
                "{} sections datées détectées : accumulation de journaux chronologiques non archivés.",
                dated_count
            ),
        });
        recommendations.push(DiagnosticRecommendation {
            priority: "P2".to_string(),
            title: "Archiver les logs chronologiques (> 7 jours)".to_string(),
            action: "Consolider les enseignements récurrents dans une section « Règles apprises » et archiver l'historique daté.".to_string(),
        });
    }

    let mut line_counts: HashMap<String, usize> = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.len() > 24 && !trimmed.starts_with("|---") && !trimmed.starts_with("```") {
            *line_counts.entry(trimmed.to_string()).or_insert(0) += 1;
        }
    }
    let duplicate_lines = line_counts.values().filter(|&&c| c > 1).count();
    if duplicate_lines > 0 {
        anomalies.push(DiagnosticAnomaly {
            severity: "low".to_string(),
            code: "DUPLICATE_LINES".to_string(),
            message: format!(
                "{} ligne(s) non triviales dupliquées dans memory.md.",
                duplicate_lines
            ),
        });
        recommendations.push(DiagnosticRecommendation {
            priority: "P3".to_string(),
            title: "Dédupliquer les entrées répétitives".to_string(),
            action: "Fusionner les lignes redondantes pour réduire le bruit et la consommation de tokens.".to_string(),
        });
    }

    if bytes > 300 && sections_count == 0 {
        anomalies.push(DiagnosticAnomaly {
            severity: "medium".to_string(),
            code: "MISSING_STRUCTURE".to_string(),
            message: "Aucune section Markdown `## ` détectée malgré un contenu > 300 octets."
                .to_string(),
        });
        recommendations.push(DiagnosticRecommendation {
            priority: "P2".to_string(),
            title: "Structurer le document avec des titres ##".to_string(),
            action: "Organiser le contenu en sections thématiques claires (Règles, Architecture, Pièges connus).".to_string(),
        });
    }

    if mnemosyne.reachable {
        let has_mnemosyne_data = mnemosyne.actor.is_some()
            || !mnemosyne.decisions.is_empty()
            || !mnemosyne.search_results.is_empty();
        if bytes >= MINIMAL_BYTES_THRESHOLD && !has_mnemosyne_data {
            anomalies.push(DiagnosticAnomaly {
                severity: "low".to_string(),
                code: "MNEMOSYNE_DRIFT_MISSING".to_string(),
                message: "Mémoire Wiki présente mais aucune entrée/acteur indexé dans Mnemosyne."
                    .to_string(),
            });
            recommendations.push(DiagnosticRecommendation {
                priority: "P3".to_string(),
                title: "Synchroniser & indexer dans Mnemosyne".to_string(),
                action: format!(
                    "Vérifier l'enregistrement de '{}' dans Mnemosyne (/api/v1/actors) et indexer ses règles clés en RAG.",
                    agent_name
                ),
            });
        } else if bytes < MINIMAL_BYTES_THRESHOLD && mnemosyne.actor.is_some() {
            anomalies.push(DiagnosticAnomaly {
                severity: "low".to_string(),
                code: "WIKI_DRIFT_BEHIND_MNEMOSYNE".to_string(),
                message: "Acteur présent dans Mnemosyne mais mémoire Wiki absente ou minimale."
                    .to_string(),
            });
        }
    }

    let optimization_prompt = build_optimization_prompt(
        agent_name,
        &health_status,
        bytes,
        lines,
        estimated_tokens,
        &anomalies,
        &recommendations,
    );

    MemoryDiagnostic {
        health_status,
        bytes,
        lines,
        estimated_tokens,
        sections_count,
        sections,
        anomalies,
        recommendations,
        optimization_prompt,
    }
}

fn build_optimization_prompt(
    agent_name: &str,
    health_status: &str,
    bytes: usize,
    lines: usize,
    estimated_tokens: usize,
    anomalies: &[DiagnosticAnomaly],
    recommendations: &[DiagnosticRecommendation],
) -> String {
    if anomalies.is_empty() {
        return format!(
            "Audit mémoire de {} : statut OK ({} octets, {} lignes, ~{} tokens). Aucune compaction urgente requise ; continue de maintenir des entrées synthétiques.",
            agent_name, bytes, lines, estimated_tokens
        );
    }

    let anomaly_lines: Vec<String> = anomalies
        .iter()
        .map(|a| format!("- [{}] {}", a.severity.to_uppercase(), a.message))
        .collect();
    let rec_lines: Vec<String> = recommendations
        .iter()
        .map(|r| format!("- [{}] {} : {}", r.priority, r.title, r.action))
        .collect();

    format!(
        "Optimise la mémoire Wiki de l'agent `{}` (`~/workspace/wiki/agents/{}/memory.md` dans `JZacharie/amaraki-agent-memory`).\n\
        État actuel : {} ({} octets, {} lignes, ~{} tokens estimés).\n\n\
        Anomalies détectées :\n{}\n\n\
        Actions attendues :\n{}\n\n\
        Contraintes : conserve 100% des règles critiques, supprime les doublons, archive les logs datés > 7 jours si nécessaire, et vise < 15 Ko (< 200 lignes) avec des sections `##` claires.",
        agent_name,
        agent_name,
        health_status,
        bytes,
        lines,
        estimated_tokens,
        anomaly_lines.join("\n"),
        rec_lines.join("\n")
    )
}

fn build_http_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .user_agent("Amaraki-Section9/0.1")
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn github_get(client: &reqwest::Client, url: &str, token: Option<&str>) -> reqwest::RequestBuilder {
    let mut req = client
        .get(url)
        .header("Accept", "application/vnd.github+json");
    if let Some(tok) = token {
        req = req.bearer_auth(tok);
    }
    req
}

fn mnemosyne_get(
    client: &reqwest::Client,
    url: &str,
    api_key: Option<&str>,
) -> reqwest::RequestBuilder {
    let mut req = client.get(url);
    if let Some(key) = api_key {
        req = req.bearer_auth(key);
    }
    req
}

fn decode_github_base64_content(val: &serde_json::Value) -> Option<String> {
    let encoded = val.get("content").and_then(|c| c.as_str())?;
    let cleaned: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .ok()?;
    String::from_utf8(bytes).ok()
}

async fn fetch_github_agent_dirs(
    client: &reqwest::Client,
    cfg: &MemoriesSourceConfig,
) -> Result<Vec<String>, String> {
    let url = format!(
        "{}/repos/{}/contents/agents?ref={}",
        cfg.github_api_url, cfg.wiki_repo, cfg.wiki_branch
    );
    let resp = github_get(client, &url, cfg.github_token.as_deref())
        .send()
        .await
        .map_err(|e| format!("GitHub API inaccessible: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub API HTTP {}", resp.status()));
    }

    let val: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Réponse GitHub invalide: {}", e))?;

    let mut dirs = Vec::new();
    if let Some(arr) = val.as_array() {
        for item in arr {
            let is_dir = item.get("type").and_then(|t| t.as_str()) == Some("dir");
            if is_dir {
                if let Some(name) = item.get("name").and_then(|n| n.as_str()) {
                    if is_valid_agent_name(name) {
                        dirs.push(name.to_string());
                    }
                }
            }
        }
    }
    Ok(dirs)
}

async fn fetch_github_memory_md_summary(
    client: &reqwest::Client,
    cfg: &MemoriesSourceConfig,
    agent_name: &str,
) -> WikiSummary {
    let path = format!("agents/{}/memory.md", agent_name);
    let github_url = format!(
        "https://github.com/{}/blob/{}/{}",
        cfg.wiki_repo, cfg.wiki_branch, path
    );
    let content_url = format!(
        "{}/repos/{}/contents/{}?ref={}",
        cfg.github_api_url, cfg.wiki_repo, path, cfg.wiki_branch
    );

    let mut has_memory_md = false;
    let mut bytes = 0usize;
    let mut lines = 0usize;
    let mut sections = 0usize;

    if let Ok(resp) = github_get(client, &content_url, cfg.github_token.as_deref())
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                has_memory_md = true;
                if let Some(decoded) = decode_github_base64_content(&val) {
                    bytes = decoded.len();
                    lines = if decoded.is_empty() {
                        0
                    } else {
                        decoded.lines().count()
                    };
                    sections = count_h2_sections(&decoded);
                } else if let Some(size) = val.get("size").and_then(|s| s.as_u64()) {
                    bytes = size as usize;
                }
            }
        }
    }

    let mut last_commit_date = None;
    if has_memory_md {
        let commits_url = format!(
            "{}/repos/{}/commits?path={}&sha={}&per_page=1",
            cfg.github_api_url, cfg.wiki_repo, path, cfg.wiki_branch
        );
        if let Ok(resp) = github_get(client, &commits_url, cfg.github_token.as_deref())
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(arr) = resp.json::<Vec<serde_json::Value>>().await {
                    if let Some(first) = arr.first() {
                        last_commit_date = first
                            .pointer("/commit/committer/date")
                            .or_else(|| first.pointer("/commit/author/date"))
                            .and_then(|d| d.as_str())
                            .map(|s| s.to_string());
                    }
                }
            }
        }
    }

    let estimated_tokens = estimate_tokens(bytes);
    let health_status = classify_health(has_memory_md, bytes, lines).to_string();

    WikiSummary {
        has_memory_md,
        path,
        github_url,
        bytes,
        lines,
        sections,
        estimated_tokens,
        last_commit_date,
        health_status,
    }
}

fn extract_json_array(val: &serde_json::Value, keys: &[&str]) -> Vec<serde_json::Value> {
    if let Some(arr) = val.as_array() {
        return arr.clone();
    }
    for k in keys {
        if let Some(arr) = val.get(*k).and_then(|v| v.as_array()) {
            return arr.clone();
        }
    }
    Vec::new()
}

fn entry_matches_agent(entry: &serde_json::Value, agent_name: &str) -> bool {
    let target = agent_name.to_ascii_lowercase();
    for field in ["agent_name", "actor_name", "actor", "agent", "name"] {
        if let Some(s) = entry.get(field).and_then(|v| v.as_str()) {
            if s.to_ascii_lowercase() == target {
                return true;
            }
        }
    }
    false
}

struct MnemosyneGlobalSnapshot {
    reachable: bool,
    error: Option<String>,
    actors: Vec<serde_json::Value>,
    decisions: Vec<serde_json::Value>,
    audit: Vec<serde_json::Value>,
}

async fn fetch_mnemosyne_global_snapshot(
    client: &reqwest::Client,
    cfg: &MemoriesSourceConfig,
) -> MnemosyneGlobalSnapshot {
    let actors_url = format!("{}/api/v1/actors", cfg.mnemosyne_url);
    let decisions_url = format!("{}/api/v1/decisions?limit=200", cfg.mnemosyne_url);
    let audit_url = format!("{}/api/v1/audit?limit=200", cfg.mnemosyne_url);

    let (actors_res, decisions_res, audit_res) = tokio::join!(
        mnemosyne_get(client, &actors_url, cfg.mnemosyne_api_key.as_deref()).send(),
        mnemosyne_get(client, &decisions_url, cfg.mnemosyne_api_key.as_deref()).send(),
        mnemosyne_get(client, &audit_url, cfg.mnemosyne_api_key.as_deref()).send(),
    );

    let mut reachable = false;
    let mut error = None;
    let mut actors = Vec::new();
    let mut decisions = Vec::new();
    let mut audit = Vec::new();

    match actors_res {
        Ok(resp) if resp.status().is_success() => {
            reachable = true;
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                actors = extract_json_array(&val, &["actors", "items", "results"]);
            }
        }
        Ok(resp) => {
            error = Some(format!("Mnemosyne /api/v1/actors HTTP {}", resp.status()));
        }
        Err(e) => {
            error = Some(format!("Mnemosyne inaccessible: {}", e));
        }
    }

    if let Ok(resp) = decisions_res {
        if resp.status().is_success() {
            reachable = true;
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                decisions = extract_json_array(&val, &["decisions", "items", "results"]);
            }
        }
    }

    if let Ok(resp) = audit_res {
        if resp.status().is_success() {
            reachable = true;
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                audit = extract_json_array(&val, &["audit", "entries", "items", "results"]);
            }
        }
    }

    MnemosyneGlobalSnapshot {
        reachable,
        error,
        actors,
        decisions,
        audit,
    }
}

/// Lists all known Section 9 agents with Wiki (`amaraki-agent-memory`) & Mnemosyne summaries.
pub async fn list_agents_memories(
    known_agent_names: &[String],
    cache: &MemoriesCache,
    cfg: &MemoriesSourceConfig,
    force_refresh: bool,
) -> AgentsMemoriesListResponse {
    if !force_refresh {
        if let Some(cached) = cache.get_list().await {
            return cached;
        }
    }

    let gh_client = build_http_client(Duration::from_secs(5));
    let mn_client = build_http_client(Duration::from_secs(2));

    let (gh_dirs_res, mn_snapshot) = tokio::join!(
        fetch_github_agent_dirs(&gh_client, cfg),
        fetch_mnemosyne_global_snapshot(&mn_client, cfg),
    );

    let (github_reachable, github_error, gh_dirs) = match gh_dirs_res {
        Ok(dirs) => (true, None, dirs),
        Err(e) => (false, Some(e), Vec::new()),
    };

    let mut all_names: BTreeSet<String> = BTreeSet::new();
    for name in known_agent_names {
        if is_valid_agent_name(name) {
            all_names.insert(name.clone());
        }
    }
    for dir in gh_dirs {
        all_names.insert(dir);
    }

    let sem = Arc::new(Semaphore::new(6));
    let mut handles = Vec::new();
    for agent_name in all_names {
        let sem_clone = sem.clone();
        let client_clone = gh_client.clone();
        let cfg_clone = cfg.clone();
        handles.push(tokio::spawn(async move {
            let _permit = sem_clone.acquire().await;
            let wiki = if github_reachable {
                fetch_github_memory_md_summary(&client_clone, &cfg_clone, &agent_name).await
            } else {
                let path = format!("agents/{}/memory.md", agent_name);
                WikiSummary {
                    has_memory_md: false,
                    github_url: format!(
                        "https://github.com/{}/blob/{}/{}",
                        cfg_clone.wiki_repo, cfg_clone.wiki_branch, path
                    ),
                    path,
                    bytes: 0,
                    lines: 0,
                    sections: 0,
                    estimated_tokens: 0,
                    last_commit_date: None,
                    health_status: "EMPTY".to_string(),
                }
            };
            (agent_name, wiki)
        }));
    }

    let mut wiki_results = Vec::new();
    for h in handles {
        if let Ok(res) = h.await {
            wiki_results.push(res);
        }
    }
    wiki_results.sort_by(|a, b| a.0.cmp(&b.0));

    let mut agents = Vec::with_capacity(wiki_results.len());
    let mut agents_with_wiki = 0usize;
    let mut total_bytes = 0usize;
    let mut total_estimated_tokens = 0usize;
    let mut bloated_count = 0usize;
    let mut minimal_or_empty_count = 0usize;
    let mut ok_count = 0usize;

    for (agent_name, wiki) in wiki_results {
        if wiki.has_memory_md {
            agents_with_wiki += 1;
        }
        total_bytes += wiki.bytes;
        total_estimated_tokens += wiki.estimated_tokens;
        match wiki.health_status.as_str() {
            "BLOATED" => bloated_count += 1,
            "MINIMAL" | "EMPTY" => minimal_or_empty_count += 1,
            _ => ok_count += 1,
        }

        let actor = mn_snapshot
            .actors
            .iter()
            .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(agent_name.as_str()));
        let actor_found = actor.is_some();
        let sensitivity_level = actor
            .and_then(|a| a.get("sensitivity_level").and_then(|s| s.as_str()))
            .map(|s| s.to_string());
        let capabilities_count = actor
            .and_then(|a| a.get("capabilities").and_then(|c| c.as_array()))
            .map(|arr| arr.len())
            .unwrap_or(0);
        let decisions_count = mn_snapshot
            .decisions
            .iter()
            .filter(|d| entry_matches_agent(d, &agent_name))
            .count();
        let audit_count = mn_snapshot
            .audit
            .iter()
            .filter(|a| entry_matches_agent(a, &agent_name))
            .count();

        agents.push(AgentMemorySummary {
            avatar_url: format!("/agents/avatars/{}", agent_name),
            agent_name,
            wiki,
            mnemosyne: MnemosyneSummary {
                reachable: mn_snapshot.reachable,
                actor_found,
                sensitivity_level,
                capabilities_count,
                decisions_count,
                memories_count: capabilities_count + decisions_count,
                audit_count,
            },
        });
    }

    let resp = AgentsMemoriesListResponse {
        status: "ok".to_string(),
        count: agents.len(),
        summary: MemoriesGlobalSummary {
            total_agents: agents.len(),
            agents_with_wiki,
            total_bytes,
            total_estimated_tokens,
            bloated_count,
            minimal_or_empty_count,
            ok_count,
            mnemosyne_reachable: mn_snapshot.reachable,
            github_reachable,
            github_error,
            mnemosyne_error: mn_snapshot.error,
        },
        agents,
    };

    cache.set_list(resp.clone()).await;
    resp
}

async fn fetch_wiki_detail(
    client: &reqwest::Client,
    cfg: &MemoriesSourceConfig,
    agent_name: &str,
) -> WikiDetail {
    let dir_path = format!("agents/{}", agent_name);
    let memory_path = format!("{}/memory.md", dir_path);
    let github_dir_url = format!(
        "https://github.com/{}/tree/{}/{}",
        cfg.wiki_repo, cfg.wiki_branch, dir_path
    );
    let github_memory_url = format!(
        "https://github.com/{}/blob/{}/{}",
        cfg.wiki_repo, cfg.wiki_branch, memory_path
    );

    let dir_url = format!(
        "{}/repos/{}/contents/{}?ref={}",
        cfg.github_api_url, cfg.wiki_repo, dir_path, cfg.wiki_branch
    );
    let memory_url = format!(
        "{}/repos/{}/contents/{}?ref={}",
        cfg.github_api_url, cfg.wiki_repo, memory_path, cfg.wiki_branch
    );
    let commits_url = format!(
        "{}/repos/{}/commits?path={}&sha={}&per_page=1",
        cfg.github_api_url, cfg.wiki_repo, memory_path, cfg.wiki_branch
    );

    let (dir_res, mem_res, commit_res) = tokio::join!(
        github_get(client, &dir_url, cfg.github_token.as_deref()).send(),
        github_get(client, &memory_url, cfg.github_token.as_deref()).send(),
        github_get(client, &commits_url, cfg.github_token.as_deref()).send(),
    );

    let mut reachable = false;
    let mut error = None;
    let mut files = Vec::new();

    match dir_res {
        Ok(resp) if resp.status().is_success() => {
            reachable = true;
            if let Ok(arr) = resp.json::<Vec<serde_json::Value>>().await {
                for item in arr {
                    if let Some(name) = item.get("name").and_then(|v| v.as_str()) {
                        files.push(WikiFileEntry {
                            name: name.to_string(),
                            path: item
                                .get("path")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            size: item.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
                            sha: item
                                .get("sha")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                            html_url: item
                                .get("html_url")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                        });
                    }
                }
            }
        }
        Ok(resp) if resp.status().as_u16() == 404 => {
            reachable = true;
        }
        Ok(resp) => {
            error = Some(format!("GitHub API HTTP {}", resp.status()));
        }
        Err(e) => {
            error = Some(format!("GitHub API inaccessible: {}", e));
        }
    }

    let mut has_memory_md = false;
    let mut memory_md_content = None;
    if let Ok(resp) = mem_res {
        if resp.status().is_success() {
            reachable = true;
            has_memory_md = true;
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                memory_md_content = decode_github_base64_content(&val);
            }
        }
    }

    let mut last_commit_date = None;
    let mut last_commit_message = None;
    let mut last_commit_sha = None;
    if let Ok(resp) = commit_res {
        if resp.status().is_success() {
            if let Ok(arr) = resp.json::<Vec<serde_json::Value>>().await {
                if let Some(first) = arr.first() {
                    last_commit_sha = first
                        .get("sha")
                        .and_then(|s| s.as_str())
                        .map(|s| s.chars().take(7).collect());
                    last_commit_date = first
                        .pointer("/commit/committer/date")
                        .or_else(|| first.pointer("/commit/author/date"))
                        .and_then(|d| d.as_str())
                        .map(|s| s.to_string());
                    last_commit_message = first
                        .pointer("/commit/message")
                        .and_then(|m| m.as_str())
                        .and_then(|m| m.lines().next())
                        .map(|s| s.to_string());
                }
            }
        }
    }

    WikiDetail {
        reachable,
        error,
        has_memory_md,
        github_dir_url,
        github_memory_url,
        files,
        memory_md_content,
        last_commit_date,
        last_commit_message,
        last_commit_sha,
    }
}

async fn fetch_mnemosyne_detail(
    client: &reqwest::Client,
    cfg: &MemoriesSourceConfig,
    agent_name: &str,
) -> MnemosyneDetail {
    let actor_url = format!("{}/api/v1/actors/by-name/{}", cfg.mnemosyne_url, agent_name);
    let decisions_url = format!(
        "{}/api/v1/decisions?agent_name={}&limit=50",
        cfg.mnemosyne_url, agent_name
    );
    let search_v1_url = format!(
        "{}/api/v1/search?q={}&limit=15",
        cfg.mnemosyne_url, agent_name
    );
    let search_post_url = format!("{}/api/search", cfg.mnemosyne_url);
    let audit_url = format!(
        "{}/api/v1/audit?agent_name={}&limit=50",
        cfg.mnemosyne_url, agent_name
    );

    let mut post_req = client
        .post(&search_post_url)
        .json(&serde_json::json!({ "query": agent_name, "limit": 10 }));
    if let Some(ref key) = cfg.mnemosyne_api_key {
        post_req = post_req.bearer_auth(key);
    }

    let (actor_res, decisions_res, search_v1_res, search_post_res, audit_res) = tokio::join!(
        mnemosyne_get(client, &actor_url, cfg.mnemosyne_api_key.as_deref()).send(),
        mnemosyne_get(client, &decisions_url, cfg.mnemosyne_api_key.as_deref()).send(),
        mnemosyne_get(client, &search_v1_url, cfg.mnemosyne_api_key.as_deref()).send(),
        post_req.send(),
        mnemosyne_get(client, &audit_url, cfg.mnemosyne_api_key.as_deref()).send(),
    );

    let mut reachable = false;
    let mut error = None;
    let mut actor = None;

    match actor_res {
        Ok(resp) if resp.status().is_success() => {
            reachable = true;
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                if !val.is_null() {
                    actor = Some(val);
                }
            }
        }
        Ok(resp) if resp.status().as_u16() == 404 => {
            reachable = true;
        }
        Ok(resp) => {
            error = Some(format!("Mnemosyne HTTP {}", resp.status()));
        }
        Err(e) => {
            error = Some(format!("Mnemosyne inaccessible: {}", e));
        }
    }

    let mut decisions = Vec::new();
    if let Ok(resp) = decisions_res {
        if resp.status().is_success() {
            reachable = true;
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                let raw = extract_json_array(&val, &["decisions", "items", "results"]);
                decisions = raw
                    .into_iter()
                    .filter(|d| {
                        entry_matches_agent(d, agent_name)
                            || d.get("agent_name").is_none() && d.get("actor_name").is_none()
                    })
                    .take(25)
                    .collect();
            }
        }
    }

    let mut search_results = Vec::new();
    if let Ok(resp) = search_v1_res {
        if resp.status().is_success() {
            reachable = true;
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                search_results = extract_json_array(&val, &["results", "memories", "items"]);
            }
        }
    }
    if search_results.is_empty() {
        if let Ok(resp) = search_post_res {
            if resp.status().is_success() {
                reachable = true;
                if let Ok(val) = resp.json::<serde_json::Value>().await {
                    search_results = extract_json_array(&val, &["results", "chunks", "items"]);
                }
            }
        }
    }

    let mut audit_entries = Vec::new();
    if let Ok(resp) = audit_res {
        if resp.status().is_success() {
            reachable = true;
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                let raw = extract_json_array(&val, &["audit", "entries", "items", "results"]);
                audit_entries = raw
                    .into_iter()
                    .filter(|a| {
                        entry_matches_agent(a, agent_name)
                            || a.get("agent_name").is_none() && a.get("actor_name").is_none()
                    })
                    .take(25)
                    .collect();
            }
        }
    }

    if reachable {
        error = None;
    }

    MnemosyneDetail {
        reachable,
        error,
        actor,
        decisions,
        search_results,
        audit_entries,
    }
}

/// Fetches full Wiki & Mnemosyne details + optimization diagnostic for a single agent.
pub async fn get_agent_memory_detail(
    agent_name: &str,
    cache: &MemoriesCache,
    cfg: &MemoriesSourceConfig,
    force_refresh: bool,
) -> Result<AgentMemoryDetailResponse, String> {
    if !is_valid_agent_name(agent_name) {
        return Err("Nom d'agent invalide".to_string());
    }

    if !force_refresh {
        if let Some(cached) = cache.get_detail(agent_name).await {
            return Ok(cached);
        }
    }

    let gh_client = build_http_client(Duration::from_secs(5));
    let mn_client = build_http_client(Duration::from_secs(2));

    let (wiki, mnemosyne) = tokio::join!(
        fetch_wiki_detail(&gh_client, cfg, agent_name),
        fetch_mnemosyne_detail(&mn_client, cfg, agent_name),
    );

    let diagnostic =
        compute_memory_diagnostic(agent_name, wiki.memory_md_content.as_deref(), &mnemosyne);

    let resp = AgentMemoryDetailResponse {
        status: "ok".to_string(),
        agent_name: agent_name.to_string(),
        avatar_url: format!("/agents/avatars/{}", agent_name),
        wiki,
        mnemosyne,
        diagnostic,
    };

    cache.set_detail(agent_name, resp.clone()).await;
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Path as AxumPath, routing::get, routing::post, Json, Router};

    #[test]
    fn test_is_valid_agent_name() {
        assert!(is_valid_agent_name("agent-issue-delivery"));
        assert!(is_valid_agent_name("opencode_mnemosyne"));
        assert!(!is_valid_agent_name(""));
        assert!(!is_valid_agent_name("../etc/passwd"));
        assert!(!is_valid_agent_name("bad$name"));
        assert!(!is_valid_agent_name("agent/sub"));
    }

    #[test]
    fn test_compute_diagnostic_empty_and_minimal() {
        let mn = MnemosyneDetail {
            reachable: false,
            error: Some("offline".to_string()),
            actor: None,
            decisions: vec![],
            search_results: vec![],
            audit_entries: vec![],
        };

        let empty_diag = compute_memory_diagnostic("agent-test", None, &mn);
        assert_eq!(empty_diag.health_status, "EMPTY");
        assert_eq!(empty_diag.bytes, 0);
        assert!(empty_diag
            .anomalies
            .iter()
            .any(|a| a.code == "WIKI_MEMORY_MISSING"));

        let min_diag = compute_memory_diagnostic("agent-test", Some("# Memoire\n\nVide.\n"), &mn);
        assert_eq!(min_diag.health_status, "MINIMAL");
        assert!(min_diag
            .anomalies
            .iter()
            .any(|a| a.code == "WIKI_MEMORY_MINIMAL"));
    }

    #[test]
    fn test_compute_diagnostic_bloated_dated_and_duplicates() {
        let mut content = String::from("# Mémoire agent\n\n");
        for i in 1..=6 {
            content.push_str(&format!(
                "## 2026-12-0{} — Issue #{}\n- Ligne répétitive identique pour tester la déduplication complète.\n",
                i, i
            ));
        }
        content.push_str("## Section Géante\n");
        content.push_str(&"- Détail très long sur le cluster et la configuration.\n".repeat(380));

        let mn = MnemosyneDetail {
            reachable: true,
            error: None,
            actor: None,
            decisions: vec![],
            search_results: vec![],
            audit_entries: vec![],
        };

        let diag = compute_memory_diagnostic("agent-heavy", Some(&content), &mn);
        assert_eq!(diag.health_status, "BLOATED");
        assert!(diag.bytes > BLOATED_BYTES_THRESHOLD);
        assert!(diag.estimated_tokens > 5000);
        assert!(diag
            .anomalies
            .iter()
            .any(|a| a.code == "WIKI_MEMORY_BLOATED"));
        assert!(diag
            .anomalies
            .iter()
            .any(|a| a.code == "UNARCHIVED_DATED_LOGS"));
        assert!(diag.anomalies.iter().any(|a| a.code == "DUPLICATE_LINES"));
        assert!(diag
            .anomalies
            .iter()
            .any(|a| a.code == "MNEMOSYNE_DRIFT_MISSING"));
        assert!(diag.optimization_prompt.contains("agent-heavy"));
    }

    #[tokio::test]
    async fn test_list_and_detail_with_mock_github_and_mnemosyne() {
        let sample_md = "# Memoire agent-alpha\n\n## Règles\n- Toujours tester.\n";
        let sample_b64 = base64::engine::general_purpose::STANDARD.encode(sample_md.as_bytes());
        let sample_b64_clone = sample_b64.clone();

        let mock_gh = Router::new()
            .route(
                "/repos/JZacharie/amaraki-agent-memory/contents/agents",
                get(|| async {
                    Json(serde_json::json!([
                        { "name": "agent-alpha", "type": "dir" },
                        { "name": "agent-beta", "type": "dir" }
                    ]))
                }),
            )
            .route(
                "/repos/JZacharie/amaraki-agent-memory/contents/agents/:name",
                get(|AxumPath(name): AxumPath<String>| async move {
                    if name == "agent-alpha" {
                        Json(serde_json::json!([
                            {
                                "name": "memory.md",
                                "path": "agents/agent-alpha/memory.md",
                                "size": 52,
                                "sha": "abc123",
                                "html_url": "https://github.com/JZacharie/amaraki-agent-memory/blob/main/agents/agent-alpha/memory.md"
                            }
                        ]))
                    } else {
                        Json(serde_json::json!([]))
                    }
                }),
            )
            .route(
                "/repos/JZacharie/amaraki-agent-memory/contents/agents/:name/memory.md",
                get(move |AxumPath(name): AxumPath<String>| {
                    let b64 = sample_b64_clone.clone();
                    async move {
                        if name == "agent-alpha" {
                            (
                                axum::http::StatusCode::OK,
                                Json(serde_json::json!({
                                    "name": "memory.md",
                                    "size": 52,
                                    "content": b64
                                })),
                            )
                        } else {
                            (
                                axum::http::StatusCode::NOT_FOUND,
                                Json(serde_json::json!({ "message": "Not Found" })),
                            )
                        }
                    }
                }),
            )
            .route(
                "/repos/JZacharie/amaraki-agent-memory/commits",
                get(|| async {
                    Json(serde_json::json!([
                        {
                            "sha": "1234567890abcdef",
                            "commit": {
                                "message": "chore(memory): update agent-alpha",
                                "committer": { "date": "2026-12-06T07:00:00Z" }
                            }
                        }
                    ]))
                }),
            );

        let gh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gh_addr = gh_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(gh_listener, mock_gh).await.unwrap();
        });

        let mock_mn = Router::new()
            .route(
                "/api/v1/actors",
                get(|| async {
                    Json(serde_json::json!([
                        {
                            "name": "agent-alpha",
                            "sensitivity_level": "medium",
                            "capabilities": ["rust", "k8s"]
                        }
                    ]))
                }),
            )
            .route(
                "/api/v1/actors/by-name/:name",
                get(|AxumPath(name): AxumPath<String>| async move {
                    if name == "agent-alpha" {
                        (
                            axum::http::StatusCode::OK,
                            Json(serde_json::json!({
                                "name": "agent-alpha",
                                "sensitivity_level": "medium",
                                "capabilities": ["rust", "k8s"]
                            })),
                        )
                    } else {
                        (
                            axum::http::StatusCode::NOT_FOUND,
                            Json(serde_json::json!({ "error": "not found" })),
                        )
                    }
                }),
            )
            .route(
                "/api/v1/decisions",
                get(|| async {
                    Json(serde_json::json!({
                        "decisions": [
                            { "agent_name": "agent-alpha", "decision": "allow", "summary": "PR review" }
                        ]
                    }))
                }),
            )
            .route(
                "/api/v1/search",
                get(|| async {
                    Json(serde_json::json!({
                        "results": [
                            { "title": "Chunk Rust", "snippet": "cargo test --locked" }
                        ]
                    }))
                }),
            )
            .route(
                "/api/search",
                post(|| async { Json(serde_json::json!({ "results": [] })) }),
            )
            .route(
                "/api/v1/audit",
                get(|| async {
                    Json(serde_json::json!({
                        "entries": [
                            { "agent_name": "agent-alpha", "event_type": "spawn", "phase": "construction" }
                        ]
                    }))
                }),
            );

        let mn_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mn_addr = mn_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(mn_listener, mock_mn).await.unwrap();
        });

        let cfg = MemoriesSourceConfig {
            github_api_url: format!("http://{}", gh_addr),
            wiki_repo: DEFAULT_WIKI_REPO.to_string(),
            wiki_branch: DEFAULT_WIKI_BRANCH.to_string(),
            github_token: None,
            mnemosyne_url: format!("http://{}", mn_addr),
            mnemosyne_api_key: None,
        };
        let cache = MemoriesCache::new();

        let list = list_agents_memories(&["agent-gamma".to_string()], &cache, &cfg, false).await;
        assert_eq!(list.count, 3);
        assert!(list.summary.github_reachable);
        assert!(list.summary.mnemosyne_reachable);
        assert_eq!(list.summary.agents_with_wiki, 1);

        let alpha = list
            .agents
            .iter()
            .find(|a| a.agent_name == "agent-alpha")
            .unwrap();
        assert!(alpha.wiki.has_memory_md);
        assert_eq!(alpha.wiki.sections, 1);
        assert!(alpha.mnemosyne.actor_found);
        assert_eq!(alpha.mnemosyne.capabilities_count, 2);
        assert_eq!(alpha.mnemosyne.decisions_count, 1);

        let detail = get_agent_memory_detail("agent-alpha", &cache, &cfg, false)
            .await
            .unwrap();
        assert!(detail.wiki.has_memory_md);
        assert_eq!(detail.wiki.memory_md_content.as_deref(), Some(sample_md));
        assert_eq!(
            detail.wiki.last_commit_message.as_deref(),
            Some("chore(memory): update agent-alpha")
        );
        assert!(detail.mnemosyne.actor.is_some());
        assert_eq!(detail.mnemosyne.decisions.len(), 1);
        assert_eq!(detail.mnemosyne.search_results.len(), 1);
        assert_eq!(detail.mnemosyne.audit_entries.len(), 1);

        let invalid = get_agent_memory_detail("bad$agent", &cache, &cfg, false).await;
        assert!(invalid.is_err());
    }

    #[tokio::test]
    async fn test_graceful_degradation_when_sources_unreachable() {
        let cfg = MemoriesSourceConfig {
            github_api_url: "http://127.0.0.1:1".to_string(),
            wiki_repo: DEFAULT_WIKI_REPO.to_string(),
            wiki_branch: DEFAULT_WIKI_BRANCH.to_string(),
            github_token: None,
            mnemosyne_url: "http://127.0.0.1:1".to_string(),
            mnemosyne_api_key: None,
        };
        let cache = MemoriesCache::new();
        let list = list_agents_memories(&["agent-offline".to_string()], &cache, &cfg, true).await;
        assert_eq!(list.count, 1);
        assert!(!list.summary.github_reachable);
        assert!(!list.summary.mnemosyne_reachable);
        assert_eq!(list.agents[0].wiki.health_status, "EMPTY");

        let detail = get_agent_memory_detail("agent-offline", &cache, &cfg, true)
            .await
            .unwrap();
        assert!(!detail.wiki.reachable);
        assert!(!detail.mnemosyne.reachable);
        assert_eq!(detail.diagnostic.health_status, "EMPTY");
    }
}
