use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

const DEFAULT_MAX_FILES: usize = 500;
const DEFAULT_MAX_FILE_BYTES: u64 = 256 * 1024;
const DEFAULT_MAX_SYMBOLS_PER_FILE: usize = 12;

const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".repowise",
    "__pycache__",
    ".venv",
    "venv",
    "dist",
    "build",
    ".next",
    "vendor",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CodeGraphSource {
    GraphifyReport,
    RepowiseIndex,
    BuiltinAstLite,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeGraphOptions {
    pub max_files: usize,
    pub max_file_bytes: u64,
    pub max_symbols_per_file: usize,
    pub context_char_budget: usize,
}

impl Default for CodeGraphOptions {
    fn default() -> Self {
        Self {
            max_files: DEFAULT_MAX_FILES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_symbols_per_file: DEFAULT_MAX_SYMBOLS_PER_FILE,
            context_char_budget: 4_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodeGraphNode {
    pub path: String,
    pub language: String,
    pub bytes: usize,
    pub lines: usize,
    pub symbols: Vec<String>,
    pub incoming_refs: usize,
    pub outgoing_refs: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodeGraphEdge {
    pub from: String,
    pub to: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TokenSavingsEstimate {
    pub raw_repo_bytes: usize,
    pub raw_repo_tokens_est: usize,
    pub context_bytes: usize,
    pub context_tokens_est: usize,
    pub compression_ratio: f64,
    pub savings_percent: f64,
    pub scan_duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeGraphSummary {
    pub source: CodeGraphSource,
    pub files_scanned: usize,
    pub edges_count: usize,
    pub languages: BTreeMap<String, usize>,
    pub hot_files: Vec<CodeGraphNode>,
    pub edges: Vec<CodeGraphEdge>,
    pub external_report_path: Option<String>,
    pub savings: TokenSavingsEstimate,
}

fn estimate_tokens(bytes: usize) -> usize {
    bytes.div_ceil(4)
}

fn detect_language(path: &Path) -> Option<&'static str> {
    let ext = path.extension().and_then(|e| e.to_str())?.to_lowercase();
    match ext.as_str() {
        "rs" => Some("rust"),
        "py" => Some("python"),
        "ts" | "tsx" => Some("typescript"),
        "js" | "jsx" | "mjs" | "cjs" => Some("javascript"),
        "go" => Some("go"),
        "yaml" | "yml" => Some("yaml"),
        "toml" => Some("toml"),
        "md" => Some("markdown"),
        _ => None,
    }
}

fn should_skip_dir(name: &str) -> bool {
    SKIP_DIRS.contains(&name)
}

fn collect_source_files(dir: &Path, max_files: usize, out: &mut Vec<PathBuf>) {
    if out.len() >= max_files {
        return;
    }
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        if out.len() >= max_files {
            return;
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            let name = match path.file_name().and_then(|n| n.to_str()) {
                Some(n) => n,
                None => continue,
            };
            if should_skip_dir(name) {
                continue;
            }
            collect_source_files(&path, max_files, out);
        } else if meta.is_file() && detect_language(&path).is_some() {
            out.push(path);
        }
    }
}

fn extract_ident(after_keyword: &str) -> Option<String> {
    let trimmed = after_keyword.trim_start();
    let ident: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if ident.is_empty() {
        None
    } else {
        Some(ident)
    }
}

fn extract_symbols(language: &str, content: &str, max_symbols: usize) -> Vec<String> {
    let mut symbols = Vec::new();
    let mut seen = BTreeSet::new();

    for raw_line in content.lines() {
        if symbols.len() >= max_symbols {
            break;
        }
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with("//")
            || line.starts_with('#')
            || line.starts_with("/*")
        {
            continue;
        }

        let candidate = match language {
            "rust" => {
                if let Some(rest) = line.strip_prefix("pub async fn ") {
                    extract_ident(rest).map(|n| format!("fn {}", n))
                } else if let Some(rest) = line.strip_prefix("pub fn ") {
                    extract_ident(rest).map(|n| format!("fn {}", n))
                } else if let Some(rest) = line.strip_prefix("pub(crate) fn ") {
                    extract_ident(rest).map(|n| format!("fn {}", n))
                } else if let Some(rest) = line.strip_prefix("pub(crate) async fn ") {
                    extract_ident(rest).map(|n| format!("fn {}", n))
                } else if let Some(rest) = line.strip_prefix("pub struct ") {
                    extract_ident(rest).map(|n| format!("struct {}", n))
                } else if let Some(rest) = line.strip_prefix("pub enum ") {
                    extract_ident(rest).map(|n| format!("enum {}", n))
                } else if let Some(rest) = line.strip_prefix("pub trait ") {
                    extract_ident(rest).map(|n| format!("trait {}", n))
                } else {
                    None
                }
            }
            "python" => {
                if let Some(rest) = line.strip_prefix("async def ") {
                    extract_ident(rest).map(|n| format!("def {}", n))
                } else if let Some(rest) = line.strip_prefix("def ") {
                    extract_ident(rest).map(|n| format!("def {}", n))
                } else if let Some(rest) = line.strip_prefix("class ") {
                    extract_ident(rest).map(|n| format!("class {}", n))
                } else {
                    None
                }
            }
            "typescript" | "javascript" => {
                if let Some(rest) = line.strip_prefix("export async function ") {
                    extract_ident(rest).map(|n| format!("fn {}", n))
                } else if let Some(rest) = line.strip_prefix("export function ") {
                    extract_ident(rest).map(|n| format!("fn {}", n))
                } else if let Some(rest) = line.strip_prefix("export class ") {
                    extract_ident(rest).map(|n| format!("class {}", n))
                } else if let Some(rest) = line.strip_prefix("export interface ") {
                    extract_ident(rest).map(|n| format!("interface {}", n))
                } else if let Some(rest) = line.strip_prefix("export type ") {
                    extract_ident(rest).map(|n| format!("type {}", n))
                } else {
                    None
                }
            }
            "go" => {
                if let Some(rest) = line.strip_prefix("func ") {
                    extract_ident(rest).map(|n| format!("func {}", n))
                } else if let Some(rest) = line.strip_prefix("type ") {
                    extract_ident(rest).map(|n| format!("type {}", n))
                } else {
                    None
                }
            }
            _ => None,
        };

        if let Some(sym) = candidate {
            if seen.insert(sym.clone()) {
                symbols.push(sym);
            }
        }
    }

    symbols
}

fn extract_raw_imports(language: &str, content: &str) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        match language {
            "rust" => {
                if let Some(rest) = line
                    .strip_prefix("use crate::")
                    .or_else(|| line.strip_prefix("pub use crate::"))
                {
                    if let Some(ident) = extract_ident(rest) {
                        if seen.insert((ident.clone(), "use_crate")) {
                            out.push((ident, "use_crate"));
                        }
                    }
                } else if let Some(rest) = line
                    .strip_prefix("mod ")
                    .or_else(|| line.strip_prefix("pub mod "))
                {
                    if let Some(ident) = extract_ident(rest) {
                        if line.ends_with(';') && seen.insert((ident.clone(), "mod")) {
                            out.push((ident, "mod"));
                        }
                    }
                }
            }
            "python" => {
                if let Some(rest) = line.strip_prefix("from ") {
                    let mod_name = rest
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim_start_matches('.')
                        .split('.')
                        .next()
                        .unwrap_or("");
                    if !mod_name.is_empty() && seen.insert((mod_name.to_string(), "import")) {
                        out.push((mod_name.to_string(), "import"));
                    }
                } else if let Some(rest) = line.strip_prefix("import ") {
                    let mod_name = rest
                        .split([',', ' '])
                        .next()
                        .unwrap_or("")
                        .split('.')
                        .next()
                        .unwrap_or("");
                    if !mod_name.is_empty() && seen.insert((mod_name.to_string(), "import")) {
                        out.push((mod_name.to_string(), "import"));
                    }
                }
            }
            _ => {}
        }
    }

    out
}

fn detect_external_index(root: &Path) -> (CodeGraphSource, Option<String>) {
    let graphify_report = root.join("graphify-out").join("GRAPH_REPORT.md");
    if graphify_report.is_file() {
        return (
            CodeGraphSource::GraphifyReport,
            Some("graphify-out/GRAPH_REPORT.md".to_string()),
        );
    }
    let repowise_dir = root.join(".repowise");
    if repowise_dir.is_dir() {
        return (
            CodeGraphSource::RepowiseIndex,
            Some(".repowise/".to_string()),
        );
    }
    (CodeGraphSource::BuiltinAstLite, None)
}

/// Construit un résumé compact de graphe de code pour un dépôt local afin d'injecter
/// un contexte ciblé avant l'exploration brute par les agents de code.
pub fn build_code_graph(
    root: &Path,
    options: &CodeGraphOptions,
) -> Result<CodeGraphSummary, std::io::Error> {
    let start = Instant::now();
    let (source, external_report_path) = detect_external_index(root);

    let mut files = Vec::new();
    collect_source_files(root, options.max_files, &mut files);

    let mut nodes: Vec<CodeGraphNode> = Vec::new();
    let mut languages: BTreeMap<String, usize> = BTreeMap::new();
    let mut raw_repo_bytes: usize = 0;
    let mut raw_imports_by_file: Vec<(String, Vec<(String, &'static str)>)> = Vec::new();
    let mut stem_to_paths: HashMap<String, Vec<String>> = HashMap::new();

    for file_path in files {
        let meta = match fs::metadata(&file_path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.len() > options.max_file_bytes {
            continue;
        }
        let lang = match detect_language(&file_path) {
            Some(l) => l,
            None => continue,
        };
        let content = match fs::read_to_string(&file_path) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let rel_path = file_path
            .strip_prefix(root)
            .unwrap_or(&file_path)
            .to_string_lossy()
            .replace('\\', "/");

        let bytes = content.len();
        let lines = content.lines().count();
        raw_repo_bytes = raw_repo_bytes.saturating_add(bytes);
        *languages.entry(lang.to_string()).or_insert(0) += 1;

        let symbols = extract_symbols(lang, &content, options.max_symbols_per_file);
        let imports = extract_raw_imports(lang, &content);
        raw_imports_by_file.push((rel_path.clone(), imports));

        if let Some(stem) = file_path.file_stem().and_then(|s| s.to_str()) {
            stem_to_paths
                .entry(stem.to_string())
                .or_default()
                .push(rel_path.clone());
        }

        nodes.push(CodeGraphNode {
            path: rel_path,
            language: lang.to_string(),
            bytes,
            lines,
            symbols,
            incoming_refs: 0,
            outgoing_refs: 0,
        });
    }

    let mut path_index: HashMap<String, usize> = HashMap::new();
    for (idx, node) in nodes.iter().enumerate() {
        path_index.insert(node.path.clone(), idx);
    }

    let mut edges: Vec<CodeGraphEdge> = Vec::new();
    let mut edge_seen: BTreeSet<(String, String)> = BTreeSet::new();

    for (from_path, imports) in raw_imports_by_file {
        let Some(&from_idx) = path_index.get(&from_path) else {
            continue;
        };
        for (target_stem, kind) in imports {
            let Some(candidates) = stem_to_paths.get(&target_stem) else {
                continue;
            };
            for to_path in candidates {
                if to_path == &from_path {
                    continue;
                }
                if !edge_seen.insert((from_path.clone(), to_path.clone())) {
                    continue;
                }
                if let Some(&to_idx) = path_index.get(to_path) {
                    nodes[from_idx].outgoing_refs += 1;
                    nodes[to_idx].incoming_refs += 1;
                    edges.push(CodeGraphEdge {
                        from: from_path.clone(),
                        to: to_path.clone(),
                        kind: kind.to_string(),
                    });
                }
            }
        }
    }

    // Rank hot files by incoming refs, then symbol count, then size
    nodes.sort_by(|a, b| {
        b.incoming_refs
            .cmp(&a.incoming_refs)
            .then_with(|| b.symbols.len().cmp(&a.symbols.len()))
            .then_with(|| b.bytes.cmp(&a.bytes))
            .then_with(|| a.path.cmp(&b.path))
    });

    let files_scanned = nodes.len();
    let edges_count = edges.len();
    let hot_files: Vec<CodeGraphNode> = nodes.into_iter().take(15).collect();
    let edges_capped: Vec<CodeGraphEdge> = edges.into_iter().take(40).collect();

    let scan_duration_ms = start.elapsed().as_millis() as u64;

    let mut summary = CodeGraphSummary {
        source,
        files_scanned,
        edges_count,
        languages,
        hot_files,
        edges: edges_capped,
        external_report_path,
        savings: TokenSavingsEstimate {
            raw_repo_bytes,
            raw_repo_tokens_est: estimate_tokens(raw_repo_bytes),
            context_bytes: 0,
            context_tokens_est: 0,
            compression_ratio: 0.0,
            savings_percent: 0.0,
            scan_duration_ms,
        },
    };

    let rendered = summary.render_context(options.context_char_budget);
    let context_bytes = rendered.len();
    let raw_tok = summary.savings.raw_repo_tokens_est;
    let ctx_tok = estimate_tokens(context_bytes);
    let compression_ratio = if ctx_tok > 0 {
        ((raw_tok as f64 / ctx_tok as f64) * 100.0).round() / 100.0
    } else {
        0.0
    };
    let savings_percent = if raw_tok > 0 {
        (((raw_tok.saturating_sub(ctx_tok)) as f64 / raw_tok as f64) * 1000.0).round() / 10.0
    } else {
        0.0
    };

    summary.savings.context_bytes = context_bytes;
    summary.savings.context_tokens_est = ctx_tok;
    summary.savings.compression_ratio = compression_ratio;
    summary.savings.savings_percent = savings_percent;

    Ok(summary)
}

impl CodeGraphSummary {
    /// Rend un résumé Markdown compact et strictement borné par `max_chars`
    /// prêt à être injecté dans `AGENTS.md` / `GEMINI.md` ou un prompt d'agent.
    pub fn render_context(&self, max_chars: usize) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "## Code Graph Context ({:?}, {} fichiers, {} arêtes)\n",
            self.source, self.files_scanned, self.edges_count
        ));
        if let Some(ref ext) = self.external_report_path {
            out.push_str(&format!("- Index externe détecté : `{}`\n", ext));
        }

        if !self.languages.is_empty() {
            let langs: Vec<String> = self
                .languages
                .iter()
                .map(|(k, v)| format!("{}:{}", k, v))
                .collect();
            out.push_str(&format!("- Langages : {}\n", langs.join(", ")));
        }

        out.push_str("\n### Fichiers centraux (par références entrantes)\n");
        for node in &self.hot_files {
            let syms = if node.symbols.is_empty() {
                String::new()
            } else {
                let preview: Vec<&str> = node.symbols.iter().take(5).map(String::as_str).collect();
                format!(" | {}", preview.join(", "))
            };
            let line = format!(
                "- `{}` ({} L, in:{} out:{}){}\n",
                node.path, node.lines, node.incoming_refs, node.outgoing_refs, syms
            );
            if out.len() + line.len() > max_chars {
                break;
            }
            out.push_str(&line);
        }

        if out.len() > max_chars {
            let mut cut = max_chars;
            while cut > 0 && !out.is_char_boundary(cut) {
                cut -= 1;
            }
            out.truncate(cut);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn create_temp_repo(prefix: &str) -> PathBuf {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("{}_{}_{}", prefix, std::process::id(), ts));
        fs::create_dir_all(&dir).expect("create temp repo");
        dir
    }

    #[test]
    fn test_build_code_graph_extracts_symbols_edges_and_skips_ignored_dirs() {
        let root = create_temp_repo("amaraki_cg_basic");
        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::create_dir_all(root.join("target")).expect("mkdir target");
        fs::create_dir_all(root.join("node_modules")).expect("mkdir node_modules");

        fs::write(
            root.join("src/main.rs"),
            "mod metrics;\nuse crate::metrics;\npub fn run_server() {}\n",
        )
        .expect("write main.rs");
        fs::write(
            root.join("src/metrics.rs"),
            "pub struct MetricsStore {}\npub fn record() {}\n",
        )
        .expect("write metrics.rs");
        fs::write(
            root.join("src/helper.py"),
            "import metrics\nclass Collector:\n    pass\ndef collect_all():\n    pass\n",
        )
        .expect("write helper.py");
        fs::write(
            root.join("src/view.ts"),
            "export interface AgentNode { id: string }\nexport function renderMap() {}\n",
        )
        .expect("write view.ts");
        fs::write(
            root.join("target/generated.rs"),
            "pub fn should_be_ignored() {}\n",
        )
        .expect("write target file");
        fs::write(
            root.join("node_modules/pkg.js"),
            "export function ignored_js() {}\n",
        )
        .expect("write node_modules file");

        let summary = build_code_graph(&root, &CodeGraphOptions::default()).expect("scan repo");
        let _ = fs::remove_dir_all(&root);

        assert_eq!(summary.source, CodeGraphSource::BuiltinAstLite);
        assert_eq!(summary.files_scanned, 4);
        assert!(summary.edges_count >= 1);
        assert_eq!(summary.hot_files[0].path, "src/metrics.rs");
        assert!(summary.hot_files[0].incoming_refs >= 1);
        assert!(summary.hot_files[0]
            .symbols
            .contains(&"struct MetricsStore".to_string()));
        assert!(summary.savings.raw_repo_bytes > 0);
        assert!(summary.savings.context_bytes > 0);
    }

    #[test]
    fn test_detects_graphify_report_and_respects_char_budget() {
        let root = create_temp_repo("amaraki_cg_graphify");
        fs::create_dir_all(root.join("graphify-out")).expect("mkdir graphify-out");
        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::write(root.join("graphify-out/GRAPH_REPORT.md"), "# Graph\n").expect("write report");
        fs::write(
            root.join("src/lib.rs"),
            "pub fn alpha() {}\npub fn beta() {}\npub fn gamma() {}\n",
        )
        .expect("write lib.rs");

        let opts = CodeGraphOptions {
            context_char_budget: 140,
            ..Default::default()
        };
        let summary = build_code_graph(&root, &opts).expect("scan repo");
        let _ = fs::remove_dir_all(&root);

        assert_eq!(summary.source, CodeGraphSource::GraphifyReport);
        assert_eq!(
            summary.external_report_path.as_deref(),
            Some("graphify-out/GRAPH_REPORT.md")
        );
        let rendered = summary.render_context(140);
        assert!(rendered.len() <= 140);
    }
}
