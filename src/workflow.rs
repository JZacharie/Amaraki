use crate::mnemosyne::MnemosyneClient;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{info, warn};

/// AI-DLC lifecycle phases: Inception -> Construction -> Verification -> Operations -> Completed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowPhase {
    Inception,
    Construction,
    Verification,
    Operations,
    Completed,
}

impl WorkflowPhase {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Inception => "inception",
            Self::Construction => "construction",
            Self::Verification => "verification",
            Self::Operations => "operations",
            Self::Completed => "completed",
        }
    }

    pub fn next(&self) -> Option<Self> {
        match self {
            Self::Inception => Some(Self::Construction),
            Self::Construction => Some(Self::Verification),
            Self::Verification => Some(Self::Operations),
            Self::Operations => Some(Self::Completed),
            Self::Completed => None,
        }
    }
}

/// Overall execution status of an AI-DLC workflow.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStatus {
    Active,
    AwaitingHitl,
    Completed,
    Rejected,
    Aborted,
    Failed,
}

impl WorkflowStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::AwaitingHitl => "awaiting_hitl",
            Self::Completed => "completed",
            Self::Rejected => "rejected",
            Self::Aborted => "aborted",
            Self::Failed => "failed",
        }
    }
}

/// Execution status of an individual Unit of Work / Bolt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BoltStatus {
    Pending,
    InProgress,
    AwaitingHitl,
    Completed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bolt {
    pub id: String,
    pub title: String,
    pub description: String,
    pub phase: WorkflowPhase,
    pub status: BoltStatus,
    pub job_id: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub output_summary: Option<String>,
}

pub const DEFAULT_MAX_HANDOFF_DEPTH: u8 = 3;

fn default_max_handoff_depth() -> u8 {
    DEFAULT_MAX_HANDOFF_DEPTH
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkflowArtifact {
    pub phase: WorkflowPhase,
    pub agent_name: String,
    pub kind: String,
    pub title: String,
    pub content: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct WorkflowContext {
    #[serde(default)]
    pub resolved_questions: Vec<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub architecture_plan: Option<String>,
    #[serde(default)]
    pub artifacts: Vec<WorkflowArtifact>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct WorkflowContextUpdate {
    #[serde(default)]
    pub resolved_questions: Vec<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub architecture_plan: Option<String>,
    #[serde(default)]
    pub artifacts: Vec<WorkflowArtifactInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkflowArtifactInput {
    pub kind: String,
    pub title: String,
    pub content: String,
}

impl WorkflowContext {
    pub fn merge(
        &mut self,
        update: WorkflowContextUpdate,
        phase: &WorkflowPhase,
        agent_name: &str,
    ) {
        self.resolved_questions.extend(update.resolved_questions);
        self.decisions.extend(update.decisions);
        if let Some(plan) = update.architecture_plan {
            if !plan.trim().is_empty() {
                self.architecture_plan = Some(plan);
            }
        }
        let now = Utc::now();
        for art in update.artifacts {
            self.artifacts.push(WorkflowArtifact {
                phase: phase.clone(),
                agent_name: agent_name.to_string(),
                kind: art.kind,
                title: art.title,
                content: art.content,
                created_at: now,
            });
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HandoffRecord {
    pub from_agent: String,
    pub to_agent: String,
    pub from_phase: WorkflowPhase,
    pub to_phase: WorkflowPhase,
    pub depth: u8,
    pub reason: String,
    pub human_validated: bool,
    pub job_id: Option<String>,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HitlGateContext {
    pub gate_id: String,
    pub reason: String,
    pub sensitivity_level: String,
    pub target_phase: WorkflowPhase,
    #[serde(default)]
    pub target_agent: Option<String>,
    pub action_summary: String,
    pub requested_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub decision: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workflow {
    pub id: String,
    pub session_key: String,
    pub channel: String,
    pub thread_ts: String,
    pub user: Option<String>,
    pub agent_name: String,
    pub instruction: String,
    pub phase: WorkflowPhase,
    pub status: WorkflowStatus,
    pub sensitivity_level: String,
    pub bolts: Vec<Bolt>,
    pub current_bolt_index: usize,
    pub pending_gate: Option<HitlGateContext>,
    #[serde(default)]
    pub workflow_context: WorkflowContext,
    #[serde(default)]
    pub handoff_history: Vec<HandoffRecord>,
    #[serde(default)]
    pub handoff_depth: u8,
    #[serde(default = "default_max_handoff_depth")]
    pub max_depth: u8,
    #[serde(default)]
    pub traceparent: Option<String>,
    pub state_markdown: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Workflow {
    /// Returns all distinct agents that have participated in this workflow (for cycle detection & K8s env).
    pub fn visited_agents(&self) -> Vec<String> {
        let mut visited = Vec::new();
        for h in &self.handoff_history {
            if !visited.contains(&h.from_agent) {
                visited.push(h.from_agent.clone());
            }
            if !visited.contains(&h.to_agent) {
                visited.push(h.to_agent.clone());
            }
        }
        if !visited.contains(&self.agent_name) {
            visited.push(self.agent_name.clone());
        }
        visited
    }

    /// Renders the persistent `aidlc-state.md` representation of this workflow.
    pub fn render_aidlc_state_md(&self) -> String {
        let mut out = String::new();
        out.push_str("# AI-DLC Workflow State (`aidlc-state.md`)\n\n");
        out.push_str(&format!("- **Workflow ID**: `{}`\n", self.id));
        out.push_str(&format!("- **Session Key**: `{}`\n", self.session_key));
        out.push_str(&format!("- **Agent**: `{}`\n", self.agent_name));
        out.push_str(&format!("- **Phase**: `{}`\n", self.phase.as_str()));
        out.push_str(&format!("- **Status**: `{}`\n", self.status.as_str()));
        out.push_str(&format!(
            "- **Sensitivity**: `{}`\n",
            self.sensitivity_level
        ));
        out.push_str(&format!(
            "- **Handoff Depth**: `{}/{}`\n",
            self.handoff_depth, self.max_depth
        ));
        if let Some(ref tp) = self.traceparent {
            out.push_str(&format!("- **Traceparent**: `{}`\n", tp));
        }
        out.push_str(&format!(
            "- **Updated At**: `{}`\n\n",
            self.updated_at.to_rfc3339()
        ));

        out.push_str("## Instruction\n\n");
        out.push_str(&format!("{}\n\n", self.instruction));

        if let Some(ref gate) = self.pending_gate {
            out.push_str("## Pending HITL Gate\n\n");
            out.push_str(&format!("- **Gate ID**: `{}`\n", gate.gate_id));
            out.push_str(&format!(
                "- **Target Phase**: `{}`\n",
                gate.target_phase.as_str()
            ));
            if let Some(ref target_agent) = gate.target_agent {
                out.push_str(&format!("- **Target Agent**: `{}`\n", target_agent));
            }
            out.push_str(&format!("- **Reason**: {}\n", gate.reason));
            out.push_str(&format!(
                "- **Action Summary**: {}\n\n",
                gate.action_summary
            ));
        }

        if self.workflow_context.architecture_plan.is_some()
            || !self.workflow_context.resolved_questions.is_empty()
            || !self.workflow_context.decisions.is_empty()
            || !self.workflow_context.artifacts.is_empty()
        {
            out.push_str("## Shared Workflow Context (`workflow_context`)\n\n");
            if let Some(ref plan) = self.workflow_context.architecture_plan {
                out.push_str("### Architecture Plan\n\n");
                out.push_str(&format!("{}\n\n", plan));
            }
            if !self.workflow_context.resolved_questions.is_empty() {
                out.push_str("### Resolved Questions\n\n");
                for q in &self.workflow_context.resolved_questions {
                    out.push_str(&format!("- {}\n", q));
                }
                out.push('\n');
            }
            if !self.workflow_context.decisions.is_empty() {
                out.push_str("### Decisions\n\n");
                for d in &self.workflow_context.decisions {
                    out.push_str(&format!("- {}\n", d));
                }
                out.push('\n');
            }
            if !self.workflow_context.artifacts.is_empty() {
                out.push_str("### Phase Artifacts\n\n");
                for art in &self.workflow_context.artifacts {
                    out.push_str(&format!(
                        "- **{}** (`{}` | `{}` / `{}`): {}\n",
                        art.title,
                        art.kind,
                        art.phase.as_str(),
                        art.agent_name,
                        art.content
                    ));
                }
                out.push('\n');
            }
        }

        if !self.handoff_history.is_empty() {
            out.push_str("## Handoff History\n\n");
            for h in &self.handoff_history {
                out.push_str(&format!(
                    "- Hop `{}/{}`: `{}` (`{}`) -> `{}` (`{}`) | validated={} | {}\n",
                    h.depth,
                    self.max_depth,
                    h.from_agent,
                    h.from_phase.as_str(),
                    h.to_agent,
                    h.to_phase.as_str(),
                    h.human_validated,
                    h.reason
                ));
            }
            out.push('\n');
        }

        out.push_str("## Units of Work (Bolts)\n\n");
        for (idx, bolt) in self.bolts.iter().enumerate() {
            let mark = match bolt.status {
                BoltStatus::Completed => "x",
                BoltStatus::InProgress => "~",
                BoltStatus::AwaitingHitl => "?",
                BoltStatus::Failed => "!",
                BoltStatus::Skipped => "-",
                BoltStatus::Pending => " ",
            };
            let current_marker =
                if idx == self.current_bolt_index && self.status != WorkflowStatus::Completed {
                    " *(current)*"
                } else {
                    ""
                };
            out.push_str(&format!(
                "- [{}] **{}** (`{}` | phase `{}`){}\n",
                mark,
                bolt.title,
                bolt.id,
                bolt.phase.as_str(),
                current_marker
            ));
            if let Some(ref jid) = bolt.job_id {
                out.push_str(&format!("  - Job: `{}`\n", jid));
            }
            if let Some(ref summary) = bolt.output_summary {
                out.push_str(&format!("  - Output: {}\n", summary));
            }
        }
        out
    }

    pub fn refresh_markdown(&mut self) {
        self.updated_at = Utc::now();
        self.state_markdown = self.render_aidlc_state_md();
    }
}

/// Selective HITL gate policy:
/// Triggers human approval when Mnemosyne reports `high`/`critical`/`restricted` sensitivity,
/// when transitioning to `Operations` (production/PR/deploy), or when the instruction contains
/// mutating/production keywords. Read-only `low`/`internal` tasks bypass the gate.
pub fn should_require_hitl(
    sensitivity_level: &str,
    instruction: &str,
    target_phase: &WorkflowPhase,
) -> Option<String> {
    let sens = sensitivity_level.trim().to_lowercase();
    if matches!(sens.as_str(), "high" | "critical" | "restricted") {
        return Some(format!(
            "Sensibilité '{}' détectée par Mnemosyne",
            sensitivity_level
        ));
    }

    if *target_phase == WorkflowPhase::Operations {
        return Some("Transition vers la phase Operations (mise en production / PR)".to_string());
    }

    let lower = instruction.to_lowercase();
    let mutating_keywords = [
        "deploy",
        "déploie",
        "deploie",
        "delete",
        "supprime",
        "drop ",
        "destroy",
        "merge",
        "production",
        "prod ",
        "rollback",
        "kubectl apply",
        "kubectl delete",
        "helm upgrade",
        "helm uninstall",
        "rm -rf",
        "force push",
        "push --force",
        "remediate",
        "remédie",
        "remedie",
        "corrige le cluster",
        "redémarre",
        "redemarre",
        "restart ",
        "scale ",
    ];

    for kw in mutating_keywords {
        if lower.contains(kw) {
            return Some(format!(
                "Action mutante/sensible détectée ('{}')",
                kw.trim()
            ));
        }
    }

    None
}

pub fn build_default_bolts(instruction: &str) -> Vec<Bolt> {
    let preview = if instruction.chars().count() > 140 {
        let t: String = instruction.chars().take(137).collect();
        format!("{}...", t)
    } else {
        instruction.to_string()
    };

    vec![
        Bolt {
            id: "bolt-1-inception".to_string(),
            title: "Inception & Plan".to_string(),
            description: format!("Cadrage brownfield et plan d'exécution pour : {}", preview),
            phase: WorkflowPhase::Inception,
            status: BoltStatus::InProgress,
            job_id: None,
            started_at: Some(Utc::now()),
            completed_at: None,
            output_summary: None,
        },
        Bolt {
            id: "bolt-2-construction".to_string(),
            title: "Construction".to_string(),
            description: "Implémentation incrémentale de la solution".to_string(),
            phase: WorkflowPhase::Construction,
            status: BoltStatus::Pending,
            job_id: None,
            started_at: None,
            completed_at: None,
            output_summary: None,
        },
        Bolt {
            id: "bolt-3-verification".to_string(),
            title: "Verification & QA".to_string(),
            description: "Tests unitaires, linters et validation QA".to_string(),
            phase: WorkflowPhase::Verification,
            status: BoltStatus::Pending,
            job_id: None,
            started_at: None,
            completed_at: None,
            output_summary: None,
        },
        Bolt {
            id: "bolt-4-operations".to_string(),
            title: "Operations & Delivery".to_string(),
            description: "Nettoyage QA, ouverture PR et notification".to_string(),
            phase: WorkflowPhase::Operations,
            status: BoltStatus::Pending,
            job_id: None,
            started_at: None,
            completed_at: None,
            output_summary: None,
        },
    ]
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateWorkflowInput {
    pub session_key: String,
    pub channel: String,
    pub thread_ts: String,
    pub user: Option<String>,
    pub agent_name: String,
    pub instruction: String,
    pub sensitivity_level: String,
    pub action_summary: String,
    pub custom_bolts: Option<Vec<(String, String, WorkflowPhase)>>,
    #[serde(default)]
    pub traceparent: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HandoffInput {
    pub to_agent: String,
    pub to_phase: WorkflowPhase,
    pub reason: String,
    #[serde(default)]
    pub human_validated: bool,
    #[serde(default)]
    pub context_update: Option<WorkflowContextUpdate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateDecision {
    Approve,
    Reject,
    Abort,
}

#[derive(Clone)]
pub struct WorkflowStore {
    workflows: Arc<RwLock<HashMap<String, Workflow>>>,
    state_path: PathBuf,
    mnemosyne: Option<Arc<MnemosyneClient>>,
}

impl WorkflowStore {
    pub fn default_state_path() -> PathBuf {
        if let Ok(path) = std::env::var("AMARAKI_WORKFLOW_STATE_PATH") {
            let trimmed = path.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        let preferred = Path::new("/var/lib/amaraki");
        if preferred.exists() || std::fs::create_dir_all(preferred).is_ok() {
            preferred.join("workflows.json")
        } else {
            PathBuf::from("/tmp/amaraki-workflows.json")
        }
    }

    pub fn new(mnemosyne: Option<Arc<MnemosyneClient>>) -> Self {
        Self::with_state_path(Self::default_state_path(), mnemosyne)
    }

    pub fn with_state_path(state_path: PathBuf, mnemosyne: Option<Arc<MnemosyneClient>>) -> Self {
        let initial = Self::load_from_disk(&state_path);
        if !initial.is_empty() {
            info!(
                "[WORKFLOW] 💾 {} workflow(s) restauré(s) depuis {}",
                initial.len(),
                state_path.display()
            );
        }
        Self {
            workflows: Arc::new(RwLock::new(initial)),
            state_path,
            mnemosyne,
        }
    }

    /// Hydrates workflows from Mnemosyne if local disk had no state (e.g. fresh pod).
    pub async fn hydrate_from_mnemosyne(&self) {
        let Some(ref mnemo) = self.mnemosyne else {
            return;
        };
        let remote = mnemo.load_workflow_states().await;
        if remote.is_empty() {
            return;
        }
        let mut lock = self.workflows.write().await;
        let mut restored = 0usize;
        for wf in remote {
            if !lock.contains_key(&wf.id) {
                lock.insert(wf.id.clone(), wf);
                restored += 1;
            }
        }
        if restored > 0 {
            info!(
                "[WORKFLOW] 🧠 {} workflow(s) hydraté(s) depuis Mnemosyne",
                restored
            );
            let snapshot: Vec<Workflow> = lock.values().cloned().collect();
            drop(lock);
            let _ = Self::persist_to_disk(&self.state_path, &snapshot);
        }
    }

    fn load_from_disk(path: &Path) -> HashMap<String, Workflow> {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return HashMap::new();
        };
        match serde_json::from_str::<Vec<Workflow>>(&raw) {
            Ok(list) => list.into_iter().map(|w| (w.id.clone(), w)).collect(),
            Err(e) => {
                warn!(
                    "[WORKFLOW] ⚠️ Impossible de désérialiser {}: {}",
                    path.display(),
                    e
                );
                HashMap::new()
            }
        }
    }

    fn persist_to_disk(path: &Path, workflows: &[Workflow]) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp_path = path.with_extension("json.tmp");
        let serialized = serde_json::to_string_pretty(workflows)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        std::fs::write(&tmp_path, serialized)?;
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    }

    async fn save_snapshot(&self, wf: &Workflow) {
        let snapshot: Vec<Workflow> = {
            let lock = self.workflows.read().await;
            lock.values().cloned().collect()
        };
        if let Err(e) = Self::persist_to_disk(&self.state_path, &snapshot) {
            warn!(
                "[WORKFLOW] ⚠️ Échec persistance disque ({}): {}",
                self.state_path.display(),
                e
            );
        }
        if let Some(ref mnemo) = self.mnemosyne {
            mnemo.save_workflow_state(wf);
        }
    }

    pub async fn create_workflow(&self, input: CreateWorkflowInput) -> Workflow {
        let now = Utc::now();
        let id = format!("wf-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let root_traceparent = input
            .traceparent
            .as_deref()
            .and_then(crate::otel::parse_traceparent)
            .map(|sc| crate::otel::format_span_context(&sc))
            .unwrap_or_else(crate::otel::current_or_new_traceparent);
        let sanitized_agent =
            crate::otel::sanitize_otel_attribute(&input.agent_name, crate::otel::MAX_OTEL_ATTR_LEN);
        let wf_span = tracing::info_span!(
            "amaraki.workflow.created",
            workflow_id = %id,
            stage = "inception",
            attempt = 1_u32,
            agent_name = %sanitized_agent,
            model = "unspecified",
            token_usage = "pending",
            traceparent = %root_traceparent
        );
        crate::otel::attach_parent_traceparent(&wf_span, Some(&root_traceparent));
        let _wf_guard = wf_span.enter();

        let mut bolts = match input.custom_bolts {
            Some(custom) if !custom.is_empty() => custom
                .into_iter()
                .enumerate()
                .map(|(i, (title, description, phase))| Bolt {
                    id: format!("bolt-{}-{}", i + 1, phase.as_str()),
                    title,
                    description,
                    phase,
                    status: if i == 0 {
                        BoltStatus::InProgress
                    } else {
                        BoltStatus::Pending
                    },
                    job_id: None,
                    started_at: if i == 0 { Some(now) } else { None },
                    completed_at: None,
                    output_summary: None,
                })
                .collect(),
            _ => build_default_bolts(&input.instruction),
        };

        let gate_reason = should_require_hitl(
            &input.sensitivity_level,
            &input.instruction,
            &WorkflowPhase::Inception,
        );

        let (status, pending_gate) = if let Some(reason) = gate_reason {
            if let Some(first) = bolts.first_mut() {
                first.status = BoltStatus::AwaitingHitl;
            }
            let gate = HitlGateContext {
                gate_id: format!("gate-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                reason,
                sensitivity_level: input.sensitivity_level.clone(),
                target_phase: WorkflowPhase::Construction,
                target_agent: None,
                action_summary: input.action_summary.clone(),
                requested_at: now,
                resolved_at: None,
                decision: None,
            };
            (WorkflowStatus::AwaitingHitl, Some(gate))
        } else {
            // Fast-path: Inception auto-approved, move directly to Construction
            if let Some(first) = bolts.first_mut() {
                if first.phase == WorkflowPhase::Inception {
                    first.status = BoltStatus::Completed;
                    first.completed_at = Some(now);
                    first.output_summary =
                        Some("Auto-approuvé (sensibilité faible / lecture seule)".to_string());
                }
            }
            if let Some(second) = bolts.get_mut(1) {
                second.status = BoltStatus::InProgress;
                second.started_at = Some(now);
            }
            (WorkflowStatus::Active, None)
        };

        let phase = if status == WorkflowStatus::AwaitingHitl {
            WorkflowPhase::Inception
        } else if bolts.len() > 1 {
            bolts[1].phase.clone()
        } else {
            WorkflowPhase::Inception
        };
        wf_span.record("stage", phase.as_str());
        let current_bolt_index = if status == WorkflowStatus::AwaitingHitl || bolts.len() <= 1 {
            0
        } else {
            1
        };

        let mut wf = Workflow {
            id: id.clone(),
            session_key: input.session_key,
            channel: input.channel,
            thread_ts: input.thread_ts,
            user: input.user,
            agent_name: input.agent_name,
            instruction: input.instruction,
            phase,
            status,
            sensitivity_level: input.sensitivity_level,
            bolts,
            current_bolt_index,
            pending_gate,
            workflow_context: WorkflowContext::default(),
            handoff_history: Vec::new(),
            handoff_depth: 0,
            max_depth: DEFAULT_MAX_HANDOFF_DEPTH,
            traceparent: Some(root_traceparent),
            state_markdown: String::new(),
            created_at: now,
            updated_at: now,
        };
        wf.refresh_markdown();

        {
            let mut lock = self.workflows.write().await;
            lock.insert(id, wf.clone());
        }
        self.save_snapshot(&wf).await;
        wf
    }

    pub async fn get(&self, id: &str) -> Option<Workflow> {
        let lock = self.workflows.read().await;
        lock.get(id).cloned()
    }

    pub async fn list(&self) -> Vec<Workflow> {
        let lock = self.workflows.read().await;
        let mut items: Vec<Workflow> = lock.values().cloned().collect();
        items.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        items
    }

    /// Finds the most recent workflow awaiting HITL for a given Slack session key (`channel:thread_ts`).
    pub async fn find_awaiting_gate_by_session(&self, session_key: &str) -> Option<Workflow> {
        let lock = self.workflows.read().await;
        lock.values()
            .filter(|w| w.session_key == session_key && w.status == WorkflowStatus::AwaitingHitl)
            .max_by_key(|w| w.updated_at)
            .cloned()
    }

    pub async fn resolve_gate(
        &self,
        workflow_id: &str,
        decision: GateDecision,
    ) -> Result<Workflow, String> {
        let mut wf = {
            let lock = self.workflows.read().await;
            lock.get(workflow_id)
                .cloned()
                .ok_or_else(|| format!("Workflow '{}' introuvable", workflow_id))?
        };

        if wf.status != WorkflowStatus::AwaitingHitl {
            return Err(format!(
                "Le workflow '{}' n'est pas en attente de validation HITL (statut: {})",
                workflow_id,
                wf.status.as_str()
            ));
        }

        let now = Utc::now();
        if let Some(ref mut gate) = wf.pending_gate {
            gate.resolved_at = Some(now);
            gate.decision = Some(match decision {
                GateDecision::Approve => "approved".to_string(),
                GateDecision::Reject => "rejected".to_string(),
                GateDecision::Abort => "aborted".to_string(),
            });
        }

        let pending_gate_snapshot = wf.pending_gate.clone();
        match decision {
            GateDecision::Approve => {
                wf.status = WorkflowStatus::Active;
                if let Some(bolt) = wf.bolts.get_mut(wf.current_bolt_index) {
                    if bolt.phase == WorkflowPhase::Inception {
                        bolt.status = BoltStatus::Completed;
                        bolt.completed_at = Some(now);
                        bolt.output_summary = Some("Validé par gate HITL".to_string());
                        if wf.current_bolt_index + 1 < wf.bolts.len() {
                            wf.current_bolt_index += 1;
                            let next_bolt = &mut wf.bolts[wf.current_bolt_index];
                            next_bolt.status = BoltStatus::InProgress;
                            next_bolt.started_at = Some(now);
                            wf.phase = next_bolt.phase.clone();
                        } else {
                            wf.phase = WorkflowPhase::Completed;
                            wf.status = WorkflowStatus::Completed;
                        }
                    } else {
                        bolt.status = BoltStatus::InProgress;
                        if let Some(ref gate) = pending_gate_snapshot {
                            wf.phase = gate.target_phase.clone();
                        }
                    }
                }
                if let Some(ref gate) = pending_gate_snapshot {
                    if let Some(ref target_agent) = gate.target_agent {
                        if target_agent != &wf.agent_name {
                            if wf.handoff_depth >= wf.max_depth {
                                return Err(format!(
                                    "Profondeur maximale de handoff atteinte ({}/{})",
                                    wf.handoff_depth, wf.max_depth
                                ));
                            }
                            if wf.visited_agents().contains(target_agent) {
                                return Err(format!(
                                    "Cycle de handoff détecté: '{}' a déjà participé au workflow '{}'",
                                    target_agent, wf.id
                                ));
                            }
                            let from_agent = wf.agent_name.clone();
                            let from_phase = wf
                                .bolts
                                .get(wf.current_bolt_index.saturating_sub(1))
                                .map(|b| b.phase.clone())
                                .unwrap_or_else(|| wf.phase.clone());
                            wf.handoff_depth += 1;
                            wf.handoff_history.push(HandoffRecord {
                                from_agent,
                                to_agent: target_agent.clone(),
                                from_phase,
                                to_phase: gate.target_phase.clone(),
                                depth: wf.handoff_depth,
                                reason: gate.action_summary.clone(),
                                human_validated: true,
                                job_id: None,
                                timestamp: now,
                            });
                            wf.agent_name = target_agent.clone();
                            wf.phase = gate.target_phase.clone();
                            wf.status = WorkflowStatus::Active;
                            if let Some(idx) =
                                wf.bolts.iter().position(|b| b.phase == gate.target_phase)
                            {
                                wf.current_bolt_index = idx;
                                wf.bolts[idx].status = BoltStatus::InProgress;
                                if wf.bolts[idx].started_at.is_none() {
                                    wf.bolts[idx].started_at = Some(now);
                                }
                            } else {
                                wf.bolts.push(Bolt {
                                    id: format!(
                                        "bolt-{}-{}",
                                        wf.bolts.len() + 1,
                                        gate.target_phase.as_str()
                                    ),
                                    title: format!("Handoff -> {}", target_agent),
                                    description: gate.action_summary.clone(),
                                    phase: gate.target_phase.clone(),
                                    status: BoltStatus::InProgress,
                                    job_id: None,
                                    started_at: Some(now),
                                    completed_at: None,
                                    output_summary: None,
                                });
                                wf.current_bolt_index = wf.bolts.len() - 1;
                            }
                        }
                    }
                }
                wf.pending_gate = None;
            }
            GateDecision::Reject => {
                wf.status = WorkflowStatus::Rejected;
                if let Some(bolt) = wf.bolts.get_mut(wf.current_bolt_index) {
                    bolt.status = BoltStatus::Failed;
                    bolt.completed_at = Some(now);
                    bolt.output_summary = Some("Refusé au gate HITL".to_string());
                }
            }
            GateDecision::Abort => {
                wf.status = WorkflowStatus::Aborted;
                if let Some(bolt) = wf.bolts.get_mut(wf.current_bolt_index) {
                    bolt.status = BoltStatus::Skipped;
                    bolt.completed_at = Some(now);
                    bolt.output_summary = Some("Abandonné par l'utilisateur".to_string());
                }
            }
        }

        let stage_span = crate::otel::create_stage_span(&crate::otel::StageSpanContext {
            workflow_id: &wf.id,
            stage: wf.phase.as_str(),
            attempt: (wf.handoff_depth as u32) + 1,
            agent_name: &wf.agent_name,
            model: None,
            token_usage: None,
            parent_traceparent: wf.traceparent.as_deref(),
        });
        let _stage_guard = stage_span.enter();

        wf.refresh_markdown();
        {
            let mut lock = self.workflows.write().await;
            lock.insert(wf.id.clone(), wf.clone());
        }
        self.save_snapshot(&wf).await;
        if let Some(ref mnemo) = self.mnemosyne {
            mnemo.record_workflow_decision(&wf, "hitl_gate_resolved");
        }
        Ok(wf)
    }

    pub async fn attach_job_to_current_bolt(
        &self,
        workflow_id: &str,
        job_id: &str,
    ) -> Result<Workflow, String> {
        let mut wf = {
            let lock = self.workflows.read().await;
            lock.get(workflow_id)
                .cloned()
                .ok_or_else(|| format!("Workflow '{}' introuvable", workflow_id))?
        };
        if let Some(bolt) = wf.bolts.get_mut(wf.current_bolt_index) {
            bolt.job_id = Some(job_id.to_string());
            bolt.status = BoltStatus::InProgress;
            if bolt.started_at.is_none() {
                bolt.started_at = Some(Utc::now());
            }
        }
        wf.refresh_markdown();
        {
            let mut lock = self.workflows.write().await;
            lock.insert(wf.id.clone(), wf.clone());
        }
        self.save_snapshot(&wf).await;
        Ok(wf)
    }

    pub async fn advance_bolt(
        &self,
        workflow_id: &str,
        output_summary: Option<String>,
        force_skip_hitl: bool,
    ) -> Result<Workflow, String> {
        let mut wf = {
            let lock = self.workflows.read().await;
            lock.get(workflow_id)
                .cloned()
                .ok_or_else(|| format!("Workflow '{}' introuvable", workflow_id))?
        };

        if wf.status == WorkflowStatus::AwaitingHitl {
            return Err("Workflow en attente de validation HITL".to_string());
        }
        if matches!(
            wf.status,
            WorkflowStatus::Completed | WorkflowStatus::Rejected | WorkflowStatus::Aborted
        ) {
            return Err(format!(
                "Workflow déjà terminé (statut: {})",
                wf.status.as_str()
            ));
        }

        let sanitized_output = output_summary.as_deref().map(|s| {
            crate::otel::sanitize_otel_attribute(s, crate::otel::MAX_OTEL_TOOL_OUTPUT_LEN)
        });
        let now = Utc::now();
        if let Some(bolt) = wf.bolts.get_mut(wf.current_bolt_index) {
            bolt.status = BoltStatus::Completed;
            bolt.completed_at = Some(now);
            bolt.output_summary = output_summary;
        }

        if wf.current_bolt_index + 1 >= wf.bolts.len() {
            wf.phase = WorkflowPhase::Completed;
            wf.status = WorkflowStatus::Completed;
        } else {
            wf.current_bolt_index += 1;
            let next_phase = wf.bolts[wf.current_bolt_index].phase.clone();
            if !force_skip_hitl {
                if let Some(reason) =
                    should_require_hitl(&wf.sensitivity_level, &wf.instruction, &next_phase)
                {
                    if next_phase == WorkflowPhase::Operations {
                        wf.bolts[wf.current_bolt_index].status = BoltStatus::AwaitingHitl;
                        wf.status = WorkflowStatus::AwaitingHitl;
                        wf.pending_gate = Some(HitlGateContext {
                            gate_id: format!("gate-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                            reason,
                            sensitivity_level: wf.sensitivity_level.clone(),
                            target_phase: next_phase.clone(),
                            target_agent: None,
                            action_summary: wf.bolts[wf.current_bolt_index].title.clone(),
                            requested_at: now,
                            resolved_at: None,
                            decision: None,
                        });
                        wf.phase = next_phase;
                        let stage_span =
                            crate::otel::create_stage_span(&crate::otel::StageSpanContext {
                                workflow_id: &wf.id,
                                stage: wf.phase.as_str(),
                                attempt: (wf.handoff_depth as u32) + 1,
                                agent_name: &wf.agent_name,
                                model: None,
                                token_usage: None,
                                parent_traceparent: wf.traceparent.as_deref(),
                            });
                        let _stage_guard = stage_span.enter();
                        if let Some(ref summary) = sanitized_output {
                            tracing::info!(
                                workflow_id = %wf.id,
                                stage = %wf.phase.as_str(),
                                output_summary = %summary,
                                "Workflow bolt awaiting HITL"
                            );
                        }
                        wf.refresh_markdown();
                        {
                            let mut lock = self.workflows.write().await;
                            lock.insert(wf.id.clone(), wf.clone());
                        }
                        self.save_snapshot(&wf).await;
                        return Ok(wf);
                    }
                }
            }
            wf.bolts[wf.current_bolt_index].status = BoltStatus::InProgress;
            wf.bolts[wf.current_bolt_index].started_at = Some(now);
            wf.phase = next_phase;
        }

        let stage_span = crate::otel::create_stage_span(&crate::otel::StageSpanContext {
            workflow_id: &wf.id,
            stage: wf.phase.as_str(),
            attempt: (wf.handoff_depth as u32) + 1,
            agent_name: &wf.agent_name,
            model: None,
            token_usage: None,
            parent_traceparent: wf.traceparent.as_deref(),
        });
        let _stage_guard = stage_span.enter();
        if let Some(ref summary) = sanitized_output {
            tracing::info!(
                workflow_id = %wf.id,
                stage = %wf.phase.as_str(),
                output_summary = %summary,
                "Workflow bolt advanced"
            );
        }

        wf.refresh_markdown();
        {
            let mut lock = self.workflows.write().await;
            lock.insert(wf.id.clone(), wf.clone());
        }
        self.save_snapshot(&wf).await;
        Ok(wf)
    }

    /// Bounded, cycle-checked handoff from the current phase/agent to another broad persona.
    /// Inception -> Construction and * -> Operations transitions require human validation
    /// (`human_validated = true` or resolution of the created HITL gate).
    pub async fn handoff(
        &self,
        workflow_id: &str,
        input: HandoffInput,
    ) -> Result<Workflow, String> {
        let mut wf = {
            let lock = self.workflows.read().await;
            lock.get(workflow_id)
                .cloned()
                .ok_or_else(|| format!("Workflow '{}' introuvable", workflow_id))?
        };

        if matches!(
            wf.status,
            WorkflowStatus::Completed
                | WorkflowStatus::Rejected
                | WorkflowStatus::Aborted
                | WorkflowStatus::Failed
        ) {
            return Err(format!(
                "Impossible d'effectuer un handoff sur un workflow terminé (statut: {})",
                wf.status.as_str()
            ));
        }

        let to_agent = input.to_agent.trim().to_string();
        if to_agent.is_empty() {
            return Err("Le champ 'to_agent' est requis pour un handoff".to_string());
        }

        if wf.handoff_depth >= wf.max_depth {
            return Err(format!(
                "Profondeur maximale de handoff atteinte ({}/{})",
                wf.handoff_depth, wf.max_depth
            ));
        }

        if wf.visited_agents().contains(&to_agent) {
            return Err(format!(
                "Cycle de handoff détecté: '{}' a déjà participé au workflow '{}'",
                to_agent, wf.id
            ));
        }

        if let Some(update) = input.context_update {
            let current_phase = wf.phase.clone();
            let current_agent = wf.agent_name.clone();
            wf.workflow_context
                .merge(update, &current_phase, &current_agent);
        }

        let needs_human_gate = !input.human_validated
            && ((wf.phase == WorkflowPhase::Inception
                && input.to_phase == WorkflowPhase::Construction)
                || input.to_phase == WorkflowPhase::Operations);

        let now = Utc::now();
        if needs_human_gate {
            let gate_reason = format!(
                "Validation humaine requise avant handoff {} ({}) -> {} ({})",
                wf.agent_name,
                wf.phase.as_str(),
                to_agent,
                input.to_phase.as_str()
            );
            wf.status = WorkflowStatus::AwaitingHitl;
            if let Some(bolt) = wf.bolts.get_mut(wf.current_bolt_index) {
                bolt.status = BoltStatus::AwaitingHitl;
            }
            wf.pending_gate = Some(HitlGateContext {
                gate_id: format!("gate-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                reason: gate_reason,
                sensitivity_level: wf.sensitivity_level.clone(),
                target_phase: input.to_phase,
                target_agent: Some(to_agent),
                action_summary: input.reason,
                requested_at: now,
                resolved_at: None,
                decision: None,
            });
            wf.refresh_markdown();
            {
                let mut lock = self.workflows.write().await;
                lock.insert(wf.id.clone(), wf.clone());
            }
            self.save_snapshot(&wf).await;
            if let Some(ref mnemo) = self.mnemosyne {
                mnemo.save_workflow_context(
                    &wf.id,
                    wf.phase.as_str(),
                    &wf.agent_name,
                    &wf.workflow_context,
                );
                mnemo.record_workflow_decision(&wf, "handoff_awaiting_hitl");
            }
            return Ok(wf);
        }

        let from_agent = wf.agent_name.clone();
        let from_phase = wf.phase.clone();

        if let Some(bolt) = wf.bolts.get_mut(wf.current_bolt_index) {
            bolt.status = BoltStatus::Completed;
            bolt.completed_at = Some(now);
            bolt.output_summary = Some(format!("Handoff vers {} : {}", to_agent, input.reason));
        }

        if let Some(idx) = wf.bolts.iter().position(|b| b.phase == input.to_phase) {
            wf.current_bolt_index = idx;
            wf.bolts[idx].status = BoltStatus::InProgress;
            if wf.bolts[idx].started_at.is_none() {
                wf.bolts[idx].started_at = Some(now);
            }
        }

        wf.handoff_depth += 1;
        wf.handoff_history.push(HandoffRecord {
            from_agent,
            to_agent: to_agent.clone(),
            from_phase,
            to_phase: input.to_phase.clone(),
            depth: wf.handoff_depth,
            reason: input.reason,
            human_validated: input.human_validated,
            job_id: None,
            timestamp: now,
        });
        wf.agent_name = to_agent;
        wf.phase = input.to_phase;
        wf.status = WorkflowStatus::Active;
        wf.pending_gate = None;
        let handoff_span = crate::otel::create_stage_span(&crate::otel::StageSpanContext {
            workflow_id: &wf.id,
            stage: wf.phase.as_str(),
            attempt: (wf.handoff_depth as u32) + 1,
            agent_name: &wf.agent_name,
            model: None,
            token_usage: None,
            parent_traceparent: wf.traceparent.as_deref(),
        });
        let _handoff_guard = handoff_span.enter();
        wf.refresh_markdown();

        {
            let mut lock = self.workflows.write().await;
            lock.insert(wf.id.clone(), wf.clone());
        }
        self.save_snapshot(&wf).await;
        if let Some(ref mnemo) = self.mnemosyne {
            mnemo.save_workflow_context(
                &wf.id,
                wf.phase.as_str(),
                &wf.agent_name,
                &wf.workflow_context,
            );
            mnemo.record_workflow_decision(&wf, "handoff_executed");
        }
        Ok(wf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_state_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "amaraki-wf-test-{}-{}.json",
            name,
            uuid::Uuid::new_v4()
        ))
    }

    #[tokio::test]
    async fn test_hitl_gate_pause_and_resume_across_restart() {
        let path = temp_state_path("restart");

        // 1. Sensitive task triggers HITL gate and pauses in Inception
        let store1 = WorkflowStore::with_state_path(path.clone(), None);
        let wf = store1
            .create_workflow(CreateWorkflowInput {
                session_key: "C123:1700.1".to_string(),
                channel: "C123".to_string(),
                thread_ts: "1700.1".to_string(),
                user: Some("U_JOE".to_string()),
                agent_name: "opencode-cluster-remediator".to_string(),
                instruction: "Déploie le fix en production sur jo3".to_string(),
                sensitivity_level: "high".to_string(),
                action_summary: "déploiement production".to_string(),
                custom_bolts: None,
                traceparent: None,
            })
            .await;

        assert_eq!(wf.status, WorkflowStatus::AwaitingHitl);
        assert_eq!(wf.phase, WorkflowPhase::Inception);
        assert!(wf.pending_gate.is_some());
        assert!(wf.state_markdown.contains("Pending HITL Gate"));

        // 2. Simulate Amaraki pod restart by creating a brand new WorkflowStore from same path
        let store2 = WorkflowStore::with_state_path(path.clone(), None);
        let paused = store2
            .find_awaiting_gate_by_session("C123:1700.1")
            .await
            .expect("Paused workflow should survive pod restart");
        assert_eq!(paused.id, wf.id);
        assert_eq!(paused.status, WorkflowStatus::AwaitingHitl);

        // 3. Approve gate -> resumes into Construction
        let resumed = store2
            .resolve_gate(&paused.id, GateDecision::Approve)
            .await
            .unwrap();
        assert_eq!(resumed.status, WorkflowStatus::Active);
        assert_eq!(resumed.phase, WorkflowPhase::Construction);
        assert!(resumed.pending_gate.is_none());
        assert_eq!(resumed.bolts[0].status, BoltStatus::Completed);
        assert_eq!(resumed.bolts[1].status, BoltStatus::InProgress);

        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn test_low_sensitivity_readonly_bypasses_hitl_and_advances_bolts() {
        let path = temp_state_path("fastpath");
        let store = WorkflowStore::with_state_path(path.clone(), None);

        let wf = store
            .create_workflow(CreateWorkflowInput {
                session_key: "C123:1700.2".to_string(),
                channel: "C123".to_string(),
                thread_ts: "1700.2".to_string(),
                user: Some("U_JOE".to_string()),
                agent_name: "antigravity-mail".to_string(),
                instruction: "Résume mes emails non lus".to_string(),
                sensitivity_level: "internal".to_string(),
                action_summary: "résumé emails".to_string(),
                custom_bolts: None,
                traceparent: None,
            })
            .await;

        assert_eq!(wf.status, WorkflowStatus::Active);
        assert_eq!(wf.phase, WorkflowPhase::Construction);
        assert!(wf.pending_gate.is_none());

        let wf = store
            .advance_bolt(&wf.id, Some("Code prêt".into()), false)
            .await
            .unwrap();
        assert_eq!(wf.phase, WorkflowPhase::Verification);

        // Transition to Operations triggers HITL gate
        let wf = store
            .advance_bolt(&wf.id, Some("Tests OK".into()), false)
            .await
            .unwrap();
        assert_eq!(wf.phase, WorkflowPhase::Operations);
        assert_eq!(wf.status, WorkflowStatus::AwaitingHitl);

        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn test_workflow_traceparent_generated_and_preserved_across_handoffs() {
        let path = temp_state_path("traceparent-handoff");
        let store = WorkflowStore::with_state_path(path.clone(), None);
        let incoming_tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

        let wf = store
            .create_workflow(CreateWorkflowInput {
                session_key: "C123:1700.3".to_string(),
                channel: "C123".to_string(),
                thread_ts: "1700.3".to_string(),
                user: Some("U_JOE".to_string()),
                agent_name: "po-agent".to_string(),
                instruction: "Triage issue #72".to_string(),
                sensitivity_level: "internal".to_string(),
                action_summary: "triage".to_string(),
                custom_bolts: None,
                traceparent: Some(incoming_tp.to_string()),
            })
            .await;

        assert_eq!(wf.traceparent.as_deref(), Some(incoming_tp));
        assert!(wf.state_markdown.contains(incoming_tp));

        // Handoff to dev agent in Construction
        let wf = store
            .handoff(
                &wf.id,
                HandoffInput {
                    to_agent: "dev-agent".to_string(),
                    to_phase: WorkflowPhase::Construction,
                    reason: "PO triage done".to_string(),
                    human_validated: false,
                    context_update: None,
                },
            )
            .await
            .expect("handoff should succeed");
        assert_eq!(wf.traceparent.as_deref(), Some(incoming_tp));

        // Handoff to review agent in Verification
        let wf = store
            .handoff(
                &wf.id,
                HandoffInput {
                    to_agent: "review-agent".to_string(),
                    to_phase: WorkflowPhase::Verification,
                    reason: "Dev done".to_string(),
                    human_validated: false,
                    context_update: None,
                },
            )
            .await
            .expect("second handoff should succeed");
        assert_eq!(wf.traceparent.as_deref(), Some(incoming_tp));

        let _ = std::fs::remove_file(&path);
    }
}
