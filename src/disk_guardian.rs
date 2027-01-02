use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use k8s_openapi::api::core::v1::{Node, PersistentVolumeClaim, Pod};
use kube::api::{Api, ListParams, Patch, PatchParams};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use tokio::process::Command;
use tracing::{error, info, warn};

use crate::metrics::MetricsStore;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub const ANNOTATION_STATUS_KEY: &str = "amaraki.io/disk-guardian-status";
pub const ANNOTATION_DISABLED_AT_KEY: &str = "amaraki.io/disk-guardian-disabled-at";
pub const ANNOTATION_REASON_KEY: &str = "amaraki.io/disk-guardian-reason";
pub const DEFAULT_SLACK_CHANNEL: &str = "#kusanagi-alerts";
pub const DEFAULT_GITHUB_REPO: &str = "JZacharie/Amaraki";
pub const DEFAULT_PVC_ARCHIVE_CLASS: &str = "archive";
pub const DEFAULT_USAGE_THRESHOLD_PERCENT: f64 = 80.0;
pub const DEFAULT_NODE_FREE_SPACE_THRESHOLD_GB: f64 = 15.0;
pub const DEFAULT_NODE_FREE_SPACE_THRESHOLD_PERCENT: f64 = 10.0;
pub const DEFAULT_BACKUP_MAX_AGE_HOURS: u64 = 24;
pub const DEFAULT_FORECAST_DAYS: u32 = 7;
pub const DEFAULT_FORECAST_HORIZON_DAYS: f64 = 14.0;
pub const GUARDIAN_ISSUE_LABELS: &[&str] = &["disk-space-guardian", "needs-review"];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum BackupTool {
    #[default]
    Velero,
    Restic,
}

impl BackupTool {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "velero" => Ok(Self::Velero),
            "restic" => Ok(Self::Restic),
            other => Err(anyhow!(
                "Unsupported GUARDIAN_BACKUP_TOOL '{}' (expected 'velero' or 'restic')",
                other
            )),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Velero => "velero",
            Self::Restic => "restic",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardianConfig {
    pub pvc_archive_class: String,
    pub usage_threshold_percent: f64,
    pub node_free_space_threshold_gb: f64,
    pub node_free_space_threshold_percent: f64,
    pub slack_channel: String,
    pub slack_webhook_url: Option<String>,
    pub backup_tool: BackupTool,
    pub backup_max_age_hours: u64,
    pub velero_api_url: Option<String>,
    pub restic_api_url: Option<String>,
    pub restic_repository: Option<String>,
    pub prometheus_url: Option<String>,
    pub github_repo: String,
    pub github_token: Option<String>,
    pub forecast_days: u32,
    pub forecast_horizon_days: f64,
    pub namespaces: Vec<String>,
    pub exclude_namespaces: Vec<String>,
    pub dry_run: bool,
    pub run_forecast: bool,
}

impl Default for GuardianConfig {
    fn default() -> Self {
        Self {
            pvc_archive_class: DEFAULT_PVC_ARCHIVE_CLASS.to_string(),
            usage_threshold_percent: DEFAULT_USAGE_THRESHOLD_PERCENT,
            node_free_space_threshold_gb: DEFAULT_NODE_FREE_SPACE_THRESHOLD_GB,
            node_free_space_threshold_percent: DEFAULT_NODE_FREE_SPACE_THRESHOLD_PERCENT,
            slack_channel: DEFAULT_SLACK_CHANNEL.to_string(),
            slack_webhook_url: None,
            backup_tool: BackupTool::Velero,
            backup_max_age_hours: DEFAULT_BACKUP_MAX_AGE_HOURS,
            velero_api_url: None,
            restic_api_url: None,
            restic_repository: None,
            prometheus_url: None,
            github_repo: DEFAULT_GITHUB_REPO.to_string(),
            github_token: None,
            forecast_days: DEFAULT_FORECAST_DAYS,
            forecast_horizon_days: DEFAULT_FORECAST_HORIZON_DAYS,
            namespaces: Vec::new(),
            exclude_namespaces: Vec::new(),
            dry_run: false,
            run_forecast: true,
        }
    }
}

/// Sanitized configuration view exposed via HTTP API (no secret values).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardianConfigPublic {
    pub pvc_archive_class: String,
    pub usage_threshold_percent: f64,
    pub node_free_space_threshold_gb: f64,
    pub node_free_space_threshold_percent: f64,
    pub slack_channel: String,
    pub slack_webhook_configured: bool,
    pub backup_tool: BackupTool,
    pub backup_max_age_hours: u64,
    pub velero_api_url: Option<String>,
    pub restic_api_url: Option<String>,
    pub restic_repository: Option<String>,
    pub prometheus_url: Option<String>,
    pub github_repo: String,
    pub github_token_configured: bool,
    pub forecast_days: u32,
    pub forecast_horizon_days: f64,
    pub namespaces: Vec<String>,
    pub exclude_namespaces: Vec<String>,
    pub dry_run: bool,
    pub run_forecast: bool,
}

impl GuardianConfig {
    pub fn to_public(&self) -> GuardianConfigPublic {
        GuardianConfigPublic {
            pvc_archive_class: self.pvc_archive_class.clone(),
            usage_threshold_percent: self.usage_threshold_percent,
            node_free_space_threshold_gb: self.node_free_space_threshold_gb,
            node_free_space_threshold_percent: self.node_free_space_threshold_percent,
            slack_channel: self.slack_channel.clone(),
            slack_webhook_configured: self
                .slack_webhook_url
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false),
            backup_tool: self.backup_tool,
            backup_max_age_hours: self.backup_max_age_hours,
            velero_api_url: self.velero_api_url.clone(),
            restic_api_url: self.restic_api_url.clone(),
            restic_repository: self.restic_repository.clone(),
            prometheus_url: self.prometheus_url.clone(),
            github_repo: self.github_repo.clone(),
            github_token_configured: self
                .github_token
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false),
            forecast_days: self.forecast_days,
            forecast_horizon_days: self.forecast_horizon_days,
            namespaces: self.namespaces.clone(),
            exclude_namespaces: self.exclude_namespaces.clone(),
            dry_run: self.dry_run,
            run_forecast: self.run_forecast,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.pvc_archive_class.trim().is_empty() {
            return Err(anyhow!("pvc_archive_class must not be empty"));
        }
        if !(1.0..=100.0).contains(&self.usage_threshold_percent) {
            return Err(anyhow!(
                "usage_threshold_percent ({}) must be in 1..=100",
                self.usage_threshold_percent
            ));
        }
        if self.node_free_space_threshold_gb < 0.0 {
            return Err(anyhow!(
                "node_free_space_threshold_gb ({}) must be >= 0",
                self.node_free_space_threshold_gb
            ));
        }
        if !(0.0..=100.0).contains(&self.node_free_space_threshold_percent) {
            return Err(anyhow!(
                "node_free_space_threshold_percent ({}) must be in 0..=100",
                self.node_free_space_threshold_percent
            ));
        }
        if self.forecast_days < 2 {
            return Err(anyhow!(
                "forecast_days ({}) must be >= 2 for linear regression",
                self.forecast_days
            ));
        }
        if self.forecast_horizon_days <= 0.0 {
            return Err(anyhow!(
                "forecast_horizon_days ({}) must be > 0",
                self.forecast_horizon_days
            ));
        }
        if !self.github_repo.contains('/') || self.github_repo.split('/').count() != 2 {
            return Err(anyhow!(
                "github_repo '{}' must be in 'owner/repo' format",
                self.github_repo
            ));
        }
        Ok(())
    }

    pub fn from_env() -> Result<Self> {
        let env_non_empty = |key: &str| -> Option<String> {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };

        let parse_csv = |key: &str| -> Vec<String> {
            env_non_empty(key)
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };

        let parse_f64 = |key: &str, default: f64| -> Result<f64> {
            match env_non_empty(key) {
                Some(raw) => raw
                    .parse::<f64>()
                    .with_context(|| format!("Invalid float for {}: '{}'", key, raw)),
                None => Ok(default),
            }
        };

        let parse_u64 = |key: &str, default: u64| -> Result<u64> {
            match env_non_empty(key) {
                Some(raw) => raw
                    .parse::<u64>()
                    .with_context(|| format!("Invalid integer for {}: '{}'", key, raw)),
                None => Ok(default),
            }
        };

        let parse_bool = |key: &str, default: bool| -> bool {
            match env_non_empty(key).map(|s| s.to_ascii_lowercase()) {
                Some(ref s) if matches!(s.as_str(), "1" | "true" | "yes" | "on") => true,
                Some(ref s) if matches!(s.as_str(), "0" | "false" | "no" | "off") => false,
                _ => default,
            }
        };

        let backup_tool = match env_non_empty("GUARDIAN_BACKUP_TOOL") {
            Some(raw) => BackupTool::parse(&raw)?,
            None => BackupTool::Velero,
        };

        let cfg = Self {
            pvc_archive_class: env_non_empty("GUARDIAN_PVC_ARCHIVE_CLASS")
                .unwrap_or_else(|| DEFAULT_PVC_ARCHIVE_CLASS.to_string()),
            usage_threshold_percent: parse_f64(
                "GUARDIAN_USAGE_THRESHOLD_PERCENT",
                DEFAULT_USAGE_THRESHOLD_PERCENT,
            )?,
            node_free_space_threshold_gb: parse_f64(
                "GUARDIAN_NODE_FREE_SPACE_THRESHOLD_GB",
                DEFAULT_NODE_FREE_SPACE_THRESHOLD_GB,
            )?,
            node_free_space_threshold_percent: parse_f64(
                "GUARDIAN_NODE_FREE_SPACE_THRESHOLD_PERCENT",
                DEFAULT_NODE_FREE_SPACE_THRESHOLD_PERCENT,
            )?,
            slack_channel: env_non_empty("GUARDIAN_SLACK_CHANNEL")
                .unwrap_or_else(|| DEFAULT_SLACK_CHANNEL.to_string()),
            slack_webhook_url: env_non_empty("KUSANAGI_SLACK_WEBHOOK")
                .or_else(|| env_non_empty("SLACK_WEBHOOK_URL")),
            backup_tool,
            backup_max_age_hours: parse_u64(
                "GUARDIAN_BACKUP_MAX_AGE_HOURS",
                DEFAULT_BACKUP_MAX_AGE_HOURS,
            )?,
            velero_api_url: env_non_empty("GUARDIAN_VELERO_API_URL"),
            restic_api_url: env_non_empty("GUARDIAN_RESTIC_API_URL"),
            restic_repository: env_non_empty("GUARDIAN_RESTIC_REPOSITORY"),
            prometheus_url: env_non_empty("GUARDIAN_PROMETHEUS_URL")
                .or_else(|| env_non_empty("PROMETHEUS_URL")),
            github_repo: env_non_empty("GUARDIAN_GITHUB_REPO")
                .unwrap_or_else(|| DEFAULT_GITHUB_REPO.to_string()),
            github_token: env_non_empty("GITHUB_BOT_TOKEN")
                .or_else(|| env_non_empty("GITHUB_TOKEN")),
            forecast_days: parse_u64("GUARDIAN_FORECAST_DAYS", u64::from(DEFAULT_FORECAST_DAYS))?
                as u32,
            forecast_horizon_days: parse_f64(
                "GUARDIAN_FORECAST_HORIZON_DAYS",
                DEFAULT_FORECAST_HORIZON_DAYS,
            )?,
            namespaces: parse_csv("GUARDIAN_NAMESPACES"),
            exclude_namespaces: parse_csv("GUARDIAN_EXCLUDE_NAMESPACES"),
            dry_run: parse_bool("GUARDIAN_DRY_RUN", false),
            run_forecast: parse_bool("GUARDIAN_RUN_FORECAST", true),
        };

        cfg.validate()?;
        Ok(cfg)
    }

    pub fn namespace_included(&self, ns: &str) -> bool {
        if self.exclude_namespaces.iter().any(|e| e == ns) {
            return false;
        }
        if self.namespaces.is_empty() {
            return true;
        }
        self.namespaces.iter().any(|i| i == ns)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PvcRecord {
    pub namespace: String,
    pub name: String,
    pub storage_class: Option<String>,
    pub phase: String,
    pub capacity_bytes: Option<u64>,
    #[serde(default)]
    pub annotations: HashMap<String, String>,
    #[serde(default)]
    pub labels: HashMap<String, String>,
}

impl PvcRecord {
    pub fn id(&self) -> String {
        format!("{}/{}", self.namespace, self.name)
    }

    pub fn is_already_disabled(&self) -> bool {
        self.annotations
            .get(ANNOTATION_STATUS_KEY)
            .map(|v| v.eq_ignore_ascii_case("disabled"))
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DbStorageMetric {
    pub cluster: String,
    pub namespace: String,
    pub instance: String,
    pub role: String,
    pub used_bytes: u64,
    pub capacity_bytes: u64,
}

impl DbStorageMetric {
    pub fn usage_percent(&self) -> f64 {
        if self.capacity_bytes == 0 {
            return 0.0;
        }
        (self.used_bytes as f64 / self.capacity_bytes as f64) * 100.0
    }

    pub fn id(&self) -> String {
        format!(
            "{}/{}/{}:{}",
            self.cluster, self.namespace, self.instance, self.role
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NodeDiskRecord {
    pub node: String,
    pub device_or_mount: String,
    pub source: String, // e.g. "k8s-node" or "proxbox"
    pub total_bytes: u64,
    pub free_bytes: u64,
}

impl NodeDiskRecord {
    pub fn free_gb(&self) -> f64 {
        self.free_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
    }

    pub fn free_percent(&self) -> f64 {
        if self.total_bytes == 0 {
            return 100.0;
        }
        (self.free_bytes as f64 / self.total_bytes as f64) * 100.0
    }

    pub fn id(&self) -> String {
        format!("{}:{}", self.node, self.device_or_mount)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BackupStatus {
    pub tool: BackupTool,
    pub present: bool,
    pub healthy: bool,
    pub last_backup_at: Option<DateTime<Utc>>,
    pub details: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsagePoint {
    pub day_offset: f64,
    pub usage_percent: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SaturationForecast {
    pub resource_id: String,
    pub resource_type: String,
    pub current_usage_percent: f64,
    pub slope_percent_per_day: f64,
    pub r_squared: f64,
    pub days_to_saturation: f64,
    pub recommended_actions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewIssueRequest {
    pub title: String,
    pub resource_type: String,
    pub resource_id: String,
    pub reason: String,
    pub suggested_actions: Vec<String>,
    pub labels: Vec<String>,
}

impl ReviewIssueRequest {
    pub fn render_body(&self) -> String {
        let mut body = String::new();
        body.push_str("## Disk-Space Guardian — Manual Review Required\n\n");
        body.push_str(&format!("- **Resource Type**: `{}`\n", self.resource_type));
        body.push_str(&format!(
            "- **Resource Identifier**: `{}`\n",
            self.resource_id
        ));
        body.push_str(&format!("- **Reason**: {}\n\n", self.reason));
        body.push_str("### Suggested Actions\n");
        for action in &self.suggested_actions {
            body.push_str(&format!("- {}\n", action));
        }
        body.push_str(
            "\n> Safety Policy: Disk-Space Guardian never deletes resources, opens PRs, or auto-merges changes.\n",
        );
        body
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreatedIssue {
    pub number: u64,
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AuditSeverity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardianAuditEntry {
    pub timestamp: DateTime<Utc>,
    pub action: String,
    pub resource_type: String,
    pub resource_id: String,
    pub severity: AuditSeverity,
    pub reason: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GuardianReport {
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub dry_run: bool,
    pub backup_tool: BackupTool,
    pub pvcs_checked: u64,
    pub archive_pvcs_inspected: u64,
    pub archive_pvcs_disabled: u64,
    pub db_metrics_checked: u64,
    pub db_alerts: u64,
    pub backups_missing_or_failed: u64,
    pub nodes_checked: u64,
    pub node_disk_alerts: u64,
    pub forecasts_generated: u64,
    pub slack_alerts_sent: u64,
    pub issues_created: u64,
    pub created_issues: Vec<CreatedIssue>,
    pub forecasts: Vec<SaturationForecast>,
    pub audit_log: Vec<GuardianAuditEntry>,
    pub errors: Vec<String>,
}

pub trait ClusterInspector: Send + Sync {
    fn list_pvcs<'a>(&'a self, config: &'a GuardianConfig)
        -> BoxFuture<'a, Result<Vec<PvcRecord>>>;

    fn list_pod_pvc_refs<'a>(
        &'a self,
        config: &'a GuardianConfig,
    ) -> BoxFuture<'a, Result<HashSet<(String, String)>>>;

    fn list_nodes<'a>(&'a self) -> BoxFuture<'a, Result<Vec<NodeDiskRecord>>>;

    fn annotate_pvc_disabled<'a>(
        &'a self,
        namespace: &'a str,
        name: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<()>>;
}

pub trait BackupVerifier: Send + Sync {
    fn tool(&self) -> BackupTool;

    fn verify_pvc_backup<'a>(
        &'a self,
        namespace: &'a str,
        pvc_name: &'a str,
    ) -> BoxFuture<'a, Result<BackupStatus>>;
}

pub trait MetricsQuerier: Send + Sync {
    fn query_db_storage_usage<'a>(&'a self) -> BoxFuture<'a, Result<Vec<DbStorageMetric>>>;

    fn query_node_disk_usage<'a>(&'a self) -> BoxFuture<'a, Result<Vec<NodeDiskRecord>>>;

    fn query_usage_history<'a>(
        &'a self,
        resource_id: &'a str,
        days: u32,
    ) -> BoxFuture<'a, Result<Vec<UsagePoint>>>;
}

pub trait AlertDispatcher: Send + Sync {
    fn send_slack_alert<'a>(
        &'a self,
        channel: &'a str,
        message: &'a str,
    ) -> BoxFuture<'a, Result<()>>;

    fn create_review_issue<'a>(
        &'a self,
        request: &'a ReviewIssueRequest,
    ) -> BoxFuture<'a, Result<CreatedIssue>>;
}

/// Ordinary least squares linear regression forecasting days until 100% usage.
/// Returns `None` if fewer than 2 points, flat/negative slope, already >= 100%, or beyond horizon.
pub fn compute_saturation_forecast(
    resource_id: &str,
    resource_type: &str,
    points: &[UsagePoint],
    horizon_days: f64,
    recommended_actions: Vec<String>,
) -> Option<SaturationForecast> {
    if points.len() < 2 {
        return None;
    }

    let n = points.len() as f64;
    let sum_x: f64 = points.iter().map(|p| p.day_offset).sum();
    let sum_y: f64 = points.iter().map(|p| p.usage_percent).sum();
    let mean_x = sum_x / n;
    let mean_y = sum_y / n;

    let mut ss_xx = 0.0;
    let mut ss_xy = 0.0;
    let mut ss_yy = 0.0;
    for p in points {
        let dx = p.day_offset - mean_x;
        let dy = p.usage_percent - mean_y;
        ss_xx += dx * dx;
        ss_xy += dx * dy;
        ss_yy += dy * dy;
    }

    if ss_xx <= f64::EPSILON {
        return None;
    }

    let slope = ss_xy / ss_xx;
    let intercept = mean_y - slope * mean_x;

    // Only alert on strictly growing usage trends.
    if slope <= 0.001 {
        return None;
    }

    let latest = points
        .iter()
        .max_by(|a, b| a.day_offset.total_cmp(&b.day_offset))?;

    let predicted_sat_x = (100.0 - intercept) / slope;
    let days_to_saturation = (predicted_sat_x - latest.day_offset).max(0.0);

    if days_to_saturation > horizon_days {
        return None;
    }

    let r_squared = if ss_yy <= f64::EPSILON {
        1.0
    } else {
        let mut ss_res = 0.0;
        for p in points {
            let pred = slope * p.day_offset + intercept;
            let err = p.usage_percent - pred;
            ss_res += err * err;
        }
        (1.0 - (ss_res / ss_yy)).clamp(0.0, 1.0)
    };

    Some(SaturationForecast {
        resource_id: resource_id.to_string(),
        resource_type: resource_type.to_string(),
        current_usage_percent: latest.usage_percent,
        slope_percent_per_day: slope,
        r_squared,
        days_to_saturation,
        recommended_actions,
    })
}

fn emit_audit(report: &mut GuardianReport, entry: GuardianAuditEntry) {
    match entry.severity {
        AuditSeverity::Info => info!(
            event = "disk_guardian_audit",
            action = %entry.action,
            resource_type = %entry.resource_type,
            resource_id = %entry.resource_id,
            reason = %entry.reason,
            outcome = %entry.outcome,
            "Disk-Space Guardian audit event"
        ),
        AuditSeverity::Warning => warn!(
            event = "disk_guardian_audit",
            action = %entry.action,
            resource_type = %entry.resource_type,
            resource_id = %entry.resource_id,
            reason = %entry.reason,
            outcome = %entry.outcome,
            "Disk-Space Guardian warning event"
        ),
        AuditSeverity::Critical => error!(
            event = "disk_guardian_audit",
            action = %entry.action,
            resource_type = %entry.resource_type,
            resource_id = %entry.resource_id,
            reason = %entry.reason,
            outcome = %entry.outcome,
            "Disk-Space Guardian critical event"
        ),
    }
    report.audit_log.push(entry);
}

fn make_audit(
    action: impl Into<String>,
    resource_type: impl Into<String>,
    resource_id: impl Into<String>,
    severity: AuditSeverity,
    reason: impl Into<String>,
    outcome: impl Into<String>,
) -> GuardianAuditEntry {
    GuardianAuditEntry {
        timestamp: Utc::now(),
        action: action.into(),
        resource_type: resource_type.into(),
        resource_id: resource_id.into(),
        severity,
        reason: reason.into(),
        outcome: outcome.into(),
    }
}

async fn send_slack_safe(
    config: &GuardianConfig,
    dispatcher: &dyn AlertDispatcher,
    report: &mut GuardianReport,
    message: &str,
) {
    if config.dry_run {
        report.slack_alerts_sent += 1;
        return;
    }
    match dispatcher
        .send_slack_alert(&config.slack_channel, message)
        .await
    {
        Ok(()) => {
            report.slack_alerts_sent += 1;
        }
        Err(err) => {
            let msg = format!("Failed to send Slack alert: {}", err);
            warn!(error = %err, channel = %config.slack_channel, "Slack alert dispatch failed");
            report.errors.push(msg);
        }
    }
}

async fn create_issue_safe(
    config: &GuardianConfig,
    dispatcher: &dyn AlertDispatcher,
    report: &mut GuardianReport,
    request: ReviewIssueRequest,
) {
    if config.dry_run {
        report.issues_created += 1;
        emit_audit(
            report,
            make_audit(
                "create_github_issue_dry_run",
                request.resource_type,
                request.resource_id,
                AuditSeverity::Warning,
                request.reason,
                format!("dry-run: would open '{}'", request.title),
            ),
        );
        return;
    }

    match dispatcher.create_review_issue(&request).await {
        Ok(created) => {
            report.issues_created += 1;
            emit_audit(
                report,
                make_audit(
                    "create_github_issue",
                    request.resource_type,
                    request.resource_id,
                    AuditSeverity::Warning,
                    request.reason,
                    format!("created issue #{} ({})", created.number, created.url),
                ),
            );
            report.created_issues.push(created);
        }
        Err(err) => {
            let msg = format!(
                "Failed to create GitHub issue for {}: {}",
                request.resource_id, err
            );
            warn!(error = %err, resource_id = %request.resource_id, "GitHub issue creation failed");
            report.errors.push(msg);
        }
    }
}

pub async fn run_guardian_scan(
    config: &GuardianConfig,
    cluster: &dyn ClusterInspector,
    backup: &dyn BackupVerifier,
    metrics_querier: &dyn MetricsQuerier,
    dispatcher: &dyn AlertDispatcher,
    metrics_store: Option<&MetricsStore>,
) -> Result<GuardianReport> {
    config.validate()?;

    let mut report = GuardianReport {
        started_at: Utc::now(),
        dry_run: config.dry_run,
        backup_tool: config.backup_tool,
        ..GuardianReport::default()
    };

    // 1. Inspect PVCs and active pod references
    let pvcs = cluster.list_pvcs(config).await?;
    let active_refs = cluster.list_pod_pvc_refs(config).await?;

    for pvc in &pvcs {
        if !config.namespace_included(&pvc.namespace) {
            continue;
        }
        report.pvcs_checked += 1;
        let pvc_id = pvc.id();
        let is_referenced = active_refs.contains(&(pvc.namespace.clone(), pvc.name.clone()));

        // 1a. Archive class PVC inspection
        let is_archive = pvc
            .storage_class
            .as_deref()
            .map(|sc| sc.eq_ignore_ascii_case(&config.pvc_archive_class))
            .unwrap_or(false);

        if is_archive {
            report.archive_pvcs_inspected += 1;

            let keep_annotated = pvc
                .annotations
                .get("amaraki.io/disk-guardian-hold")
                .map(|v| v.eq_ignore_ascii_case("true"))
                .unwrap_or(false);

            if keep_annotated {
                emit_audit(
                    &mut report,
                    make_audit(
                        "archive_pvc_uncertain",
                        "pvc",
                        &pvc_id,
                        AuditSeverity::Warning,
                        "Archive PVC carries explicit hold annotation; manual review required before disabling",
                        "review_requested",
                    ),
                );
                create_issue_safe(
                    config,
                    dispatcher,
                    &mut report,
                    ReviewIssueRequest {
                        title: format!("[Disk Guardian] Review archive PVC hold: {}", pvc_id),
                        resource_type: "PersistentVolumeClaim".to_string(),
                        resource_id: pvc_id.clone(),
                        reason: "Archive PVC has amaraki.io/disk-guardian-hold=true annotation; safe deletion/disabling cannot be determined automatically.".to_string(),
                        suggested_actions: vec![
                            format!("Verify whether PVC `{}` is still required by any batch or DR workflow", pvc_id),
                            "If obsolete, remove the hold annotation or archive snapshot and reclaim manually".to_string(),
                        ],
                        labels: GUARDIAN_ISSUE_LABELS.iter().map(|s| s.to_string()).collect(),
                    },
                )
                .await;
            } else if !is_referenced && !pvc.is_already_disabled() {
                if pvc.phase.eq_ignore_ascii_case("Bound")
                    || pvc.phase.eq_ignore_ascii_case("Available")
                    || pvc.phase.eq_ignore_ascii_case("Released")
                {
                    let reason = format!(
                        "Unreferenced PVC in storage class '{}' detected by Disk-Space Guardian",
                        config.pvc_archive_class
                    );
                    if config.dry_run {
                        report.archive_pvcs_disabled += 1;
                        emit_audit(
                            &mut report,
                            make_audit(
                                "disable_archive_pvc_dry_run",
                                "pvc",
                                &pvc_id,
                                AuditSeverity::Info,
                                &reason,
                                "dry-run: would annotate disabled",
                            ),
                        );
                    } else {
                        match cluster
                            .annotate_pvc_disabled(&pvc.namespace, &pvc.name, &reason)
                            .await
                        {
                            Ok(()) => {
                                report.archive_pvcs_disabled += 1;
                                emit_audit(
                                    &mut report,
                                    make_audit(
                                        "disable_archive_pvc",
                                        "pvc",
                                        &pvc_id,
                                        AuditSeverity::Info,
                                        &reason,
                                        "annotated_disabled",
                                    ),
                                );
                            }
                            Err(err) => {
                                let msg =
                                    format!("Failed to annotate archive PVC {}: {}", pvc_id, err);
                                report.errors.push(msg.clone());
                                create_issue_safe(
                                    config,
                                    dispatcher,
                                    &mut report,
                                    ReviewIssueRequest {
                                        title: format!(
                                            "[Disk Guardian] Unable to disable archive PVC: {}",
                                            pvc_id
                                        ),
                                        resource_type: "PersistentVolumeClaim".to_string(),
                                        resource_id: pvc_id.clone(),
                                        reason: msg,
                                        suggested_actions: vec![
                                            "Inspect RBAC permissions for patching PVC annotations"
                                                .to_string(),
                                            format!(
                                                "Verify status of `{}` before manual reclamation",
                                                pvc_id
                                            ),
                                        ],
                                        labels: GUARDIAN_ISSUE_LABELS
                                            .iter()
                                            .map(|s| s.to_string())
                                            .collect(),
                                    },
                                )
                                .await;
                            }
                        }
                    }
                } else {
                    // Uncertain lifecycle phase (Pending / Lost / Unknown / Terminating)
                    let reason = format!(
                        "Archive PVC is unreferenced but in uncertain phase '{}'",
                        pvc.phase
                    );
                    emit_audit(
                        &mut report,
                        make_audit(
                            "archive_pvc_uncertain",
                            "pvc",
                            &pvc_id,
                            AuditSeverity::Warning,
                            &reason,
                            "review_requested",
                        ),
                    );
                    create_issue_safe(
                        config,
                        dispatcher,
                        &mut report,
                        ReviewIssueRequest {
                            title: format!(
                                "[Disk Guardian] Uncertain archive PVC state: {}",
                                pvc_id
                            ),
                            resource_type: "PersistentVolumeClaim".to_string(),
                            resource_id: pvc_id.clone(),
                            reason,
                            suggested_actions: vec![
                                format!("Inspect events for PVC `{}`", pvc_id),
                                "Confirm whether finalizers or failed mounts are blocking cleanup"
                                    .to_string(),
                            ],
                            labels: GUARDIAN_ISSUE_LABELS
                                .iter()
                                .map(|s| s.to_string())
                                .collect(),
                        },
                    )
                    .await;
                }
            } else if is_referenced {
                emit_audit(
                    &mut report,
                    make_audit(
                        "archive_pvc_active",
                        "pvc",
                        &pvc_id,
                        AuditSeverity::Info,
                        "Archive PVC is referenced by an active pod",
                        "kept_active",
                    ),
                );
            }
        }

        // 1b. Backup verification for every PVC
        match backup.verify_pvc_backup(&pvc.namespace, &pvc.name).await {
            Ok(status) => {
                if !status.present || !status.healthy {
                    report.backups_missing_or_failed += 1;
                    let reason = format!(
                        "Backup check ({}) failed for PVC {}: present={}, healthy={} ({})",
                        status.tool.as_str(),
                        pvc_id,
                        status.present,
                        status.healthy,
                        status.details
                    );
                    emit_audit(
                        &mut report,
                        make_audit(
                            "backup_verification_failed",
                            "pvc",
                            &pvc_id,
                            AuditSeverity::Critical,
                            &reason,
                            "alert_and_issue",
                        ),
                    );
                    let slack_msg = format!(
                        ":warning: *Disk-Space Guardian* — Missing/failed `{}` backup for PVC `{}`\n• {}",
                        status.tool.as_str(),
                        pvc_id,
                        status.details
                    );
                    send_slack_safe(config, dispatcher, &mut report, &slack_msg).await;
                    create_issue_safe(
                        config,
                        dispatcher,
                        &mut report,
                        ReviewIssueRequest {
                            title: format!("[Disk Guardian] Missing/failed backup: {}", pvc_id),
                            resource_type: "PersistentVolumeClaim".to_string(),
                            resource_id: pvc_id.clone(),
                            reason,
                            suggested_actions: vec![
                                format!(
                                    "Check {} backup schedule and recent logs for namespace `{}`",
                                    status.tool.as_str(),
                                    pvc.namespace
                                ),
                                "Trigger a manual backup before performing any cleanup or resize"
                                    .to_string(),
                            ],
                            labels: GUARDIAN_ISSUE_LABELS
                                .iter()
                                .map(|s| s.to_string())
                                .collect(),
                        },
                    )
                    .await;
                }
            }
            Err(err) => {
                let msg = format!(
                    "Backup verification error ({}) for {}: {}",
                    backup.tool().as_str(),
                    pvc_id,
                    err
                );
                report.errors.push(msg.clone());
                emit_audit(
                    &mut report,
                    make_audit(
                        "backup_verification_error",
                        "pvc",
                        &pvc_id,
                        AuditSeverity::Warning,
                        &msg,
                        "error",
                    ),
                );
            }
        }
    }

    // 2. Database role storage monitoring
    let mut forecast_candidates: Vec<(String, String)> = Vec::new();
    match metrics_querier.query_db_storage_usage().await {
        Ok(db_metrics) => {
            for db in db_metrics {
                if !config.namespace_included(&db.namespace) {
                    continue;
                }
                report.db_metrics_checked += 1;
                let usage = db.usage_percent();
                let db_id = db.id();
                forecast_candidates.push((db_id.clone(), "database_role".to_string()));

                if usage >= config.usage_threshold_percent {
                    report.db_alerts += 1;
                    let reason = format!(
                        "DB role storage at {:.1}% (threshold {:.1}%)",
                        usage, config.usage_threshold_percent
                    );
                    emit_audit(
                        &mut report,
                        make_audit(
                            "db_storage_threshold_exceeded",
                            "database_role",
                            &db_id,
                            AuditSeverity::Critical,
                            &reason,
                            "alert_sent",
                        ),
                    );
                    let slack_msg = format!(
                        ":rotating_light: *Disk-Space Guardian* — DB storage saturation warning\n• Resource: `{}`\n• Usage: *{:.1}%* (threshold {:.1}%)\n• Action: Review WAL/retention, vacuum or expand PVC.",
                        db_id, usage, config.usage_threshold_percent
                    );
                    send_slack_safe(config, dispatcher, &mut report, &slack_msg).await;
                }
            }
        }
        Err(err) => {
            report
                .errors
                .push(format!("Failed to query DB storage metrics: {}", err));
        }
    }

    // 3. Node & ProxBox disk monitoring
    let mut nodes = match cluster.list_nodes().await {
        Ok(n) => n,
        Err(err) => {
            report
                .errors
                .push(format!("Failed to list cluster nodes: {}", err));
            Vec::new()
        }
    };
    match metrics_querier.query_node_disk_usage().await {
        Ok(metric_nodes) => {
            nodes.extend(metric_nodes);
        }
        Err(err) => {
            report.errors.push(format!(
                "Failed to query node/ProxBox disk metrics: {}",
                err
            ));
        }
    }

    for node in nodes {
        report.nodes_checked += 1;
        let free_gb = node.free_gb();
        let free_pct = node.free_percent();
        let node_id = node.id();
        forecast_candidates.push((node_id.clone(), node.source.clone()));

        if free_gb < config.node_free_space_threshold_gb
            || free_pct < config.node_free_space_threshold_percent
        {
            report.node_disk_alerts += 1;
            let reason = format!(
                "Low disk space on {} ({}): {:.1} GB free ({:.1}%) — thresholds: < {:.1} GB or < {:.1}%",
                node_id,
                node.source,
                free_gb,
                free_pct,
                config.node_free_space_threshold_gb,
                config.node_free_space_threshold_percent
            );
            emit_audit(
                &mut report,
                make_audit(
                    "node_disk_low_space",
                    &node.source,
                    &node_id,
                    AuditSeverity::Critical,
                    &reason,
                    "alert_sent",
                ),
            );
            let slack_msg = format!(
                ":warning: *Disk-Space Guardian* — Low disk space on `{}` ({})\n• Free: *{:.1} GB* (*{:.1}%*)\n• Threshold: {:.1} GB / {:.1}%\n• Action: Prune unused images/logs or expand storage.",
                node_id,
                node.source,
                free_gb,
                free_pct,
                config.node_free_space_threshold_gb,
                config.node_free_space_threshold_percent
            );
            send_slack_safe(config, dispatcher, &mut report, &slack_msg).await;
        }
    }

    // 4. Daily trend forecasting via linear regression
    if config.run_forecast {
        for (resource_id, resource_type) in forecast_candidates {
            match metrics_querier
                .query_usage_history(&resource_id, config.forecast_days)
                .await
            {
                Ok(points) => {
                    let actions = vec![
                        "Review retention policies and archived data".to_string(),
                        "Plan proactive volume expansion before saturation".to_string(),
                        "Verify recent backup completion prior to maintenance".to_string(),
                    ];
                    if let Some(forecast) = compute_saturation_forecast(
                        &resource_id,
                        &resource_type,
                        &points,
                        config.forecast_horizon_days,
                        actions,
                    ) {
                        report.forecasts_generated += 1;
                        let reason = format!(
                            "Forecast saturation in {:.1} days (current {:.1}%, slope +{:.2}%/day, R²={:.2})",
                            forecast.days_to_saturation,
                            forecast.current_usage_percent,
                            forecast.slope_percent_per_day,
                            forecast.r_squared
                        );
                        emit_audit(
                            &mut report,
                            make_audit(
                                "saturation_forecast",
                                &resource_type,
                                &resource_id,
                                AuditSeverity::Warning,
                                &reason,
                                "forecast_alert_sent",
                            ),
                        );
                        let slack_msg = format!(
                            ":chart_with_upwards_trend: *Disk-Space Guardian Forecast*\n• Resource: `{}` (`{}`)\n• Estimated time to saturation: *{:.1} days*\n• Current usage: {:.1}% (+{:.2}%/day, R²={:.2})\n• Recommended actions: {}",
                            forecast.resource_id,
                            forecast.resource_type,
                            forecast.days_to_saturation,
                            forecast.current_usage_percent,
                            forecast.slope_percent_per_day,
                            forecast.r_squared,
                            forecast.recommended_actions.join(" | ")
                        );
                        send_slack_safe(config, dispatcher, &mut report, &slack_msg).await;
                        report.forecasts.push(forecast);
                    }
                }
                Err(err) => {
                    report.errors.push(format!(
                        "Failed to query usage history for {}: {}",
                        resource_id, err
                    ));
                }
            }
        }
    }

    report.finished_at = Utc::now();

    if let Some(store) = metrics_store {
        store.record_guardian_run(
            report.pvcs_checked,
            report.archive_pvcs_disabled,
            report.db_alerts,
            report.backups_missing_or_failed,
            report.node_disk_alerts,
            report.issues_created,
            report.slack_alerts_sent,
            report.forecasts_generated,
        );
    }

    Ok(report)
}

// ============================================================================
// Production Adapters
// ============================================================================

pub struct KubeClusterInspector {
    client: kube::Client,
}

impl KubeClusterInspector {
    pub fn new(client: kube::Client) -> Self {
        Self { client }
    }
}

impl ClusterInspector for KubeClusterInspector {
    fn list_pvcs<'a>(
        &'a self,
        config: &'a GuardianConfig,
    ) -> BoxFuture<'a, Result<Vec<PvcRecord>>> {
        Box::pin(async move {
            let api: Api<PersistentVolumeClaim> = Api::all(self.client.clone());
            let list = api
                .list(&ListParams::default())
                .await
                .context("Failed to list PVCs via Kubernetes API")?;

            let records = list
                .items
                .into_iter()
                .filter_map(|pvc| {
                    let ns = pvc.metadata.namespace?;
                    if !config.namespace_included(&ns) {
                        return None;
                    }
                    let name = pvc.metadata.name?;
                    let storage_class =
                        pvc.spec.as_ref().and_then(|s| s.storage_class_name.clone());
                    let phase = pvc
                        .status
                        .as_ref()
                        .and_then(|s| s.phase.clone())
                        .unwrap_or_else(|| "Unknown".to_string());
                    let annotations = pvc
                        .metadata
                        .annotations
                        .unwrap_or_default()
                        .into_iter()
                        .collect();
                    let labels = pvc
                        .metadata
                        .labels
                        .unwrap_or_default()
                        .into_iter()
                        .collect();

                    Some(PvcRecord {
                        namespace: ns,
                        name,
                        storage_class,
                        phase,
                        capacity_bytes: None,
                        annotations,
                        labels,
                    })
                })
                .collect();

            Ok(records)
        })
    }

    fn list_pod_pvc_refs<'a>(
        &'a self,
        config: &'a GuardianConfig,
    ) -> BoxFuture<'a, Result<HashSet<(String, String)>>> {
        Box::pin(async move {
            let api: Api<Pod> = Api::all(self.client.clone());
            let list = api
                .list(&ListParams::default())
                .await
                .context("Failed to list Pods via Kubernetes API")?;

            let mut refs = HashSet::new();
            for pod in list.items {
                let Some(ns) = pod.metadata.namespace else {
                    continue;
                };
                if !config.namespace_included(&ns) {
                    continue;
                }
                let phase = pod
                    .status
                    .as_ref()
                    .and_then(|s| s.phase.as_deref())
                    .unwrap_or("Unknown");
                if matches!(phase, "Succeeded" | "Failed") {
                    continue;
                }
                if let Some(spec) = pod.spec {
                    if let Some(volumes) = spec.volumes {
                        for vol in volumes {
                            if let Some(claim) = vol.persistent_volume_claim {
                                refs.insert((ns.clone(), claim.claim_name));
                            }
                        }
                    }
                }
            }
            Ok(refs)
        })
    }

    fn list_nodes<'a>(&'a self) -> BoxFuture<'a, Result<Vec<NodeDiskRecord>>> {
        Box::pin(async move {
            let api: Api<Node> = Api::all(self.client.clone());
            let list = api
                .list(&ListParams::default())
                .await
                .context("Failed to list Nodes via Kubernetes API")?;

            let mut out = Vec::new();
            for node in list.items {
                let Some(name) = node.metadata.name else {
                    continue;
                };
                let alloc = node
                    .status
                    .as_ref()
                    .and_then(|s| s.allocatable.as_ref())
                    .and_then(|a| a.get("ephemeral-storage"))
                    .map(|q| parse_k8s_quantity_bytes(&q.0));
                if let Some(total) = alloc {
                    if total > 0 {
                        // Node object only reports allocatable capacity; real free bytes come from PrometheusMetricsQuerier.
                        out.push(NodeDiskRecord {
                            node: name,
                            device_or_mount: "ephemeral-storage".to_string(),
                            source: "k8s-node-capacity".to_string(),
                            total_bytes: total,
                            free_bytes: total,
                        });
                    }
                }
            }
            Ok(out)
        })
    }

    fn annotate_pvc_disabled<'a>(
        &'a self,
        namespace: &'a str,
        name: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let api: Api<PersistentVolumeClaim> = Api::namespaced(self.client.clone(), namespace);
            let patch = serde_json::json!({
                "metadata": {
                    "annotations": {
                        ANNOTATION_STATUS_KEY: "disabled",
                        ANNOTATION_DISABLED_AT_KEY: Utc::now().to_rfc3339(),
                        ANNOTATION_REASON_KEY: reason
                    }
                }
            });
            api.patch(
                name,
                &PatchParams::apply("disk-space-guardian"),
                &Patch::Merge(&patch),
            )
            .await
            .with_context(|| format!("Failed to patch PVC {}/{}", namespace, name))?;
            Ok(())
        })
    }
}

fn parse_k8s_quantity_bytes(raw: &str) -> u64 {
    let trimmed = raw.trim();
    let suffixes: &[(&str, f64)] = &[
        ("Ki", 1024.0),
        ("Mi", 1024.0_f64.powi(2)),
        ("Gi", 1024.0_f64.powi(3)),
        ("Ti", 1024.0_f64.powi(4)),
        ("Pi", 1024.0_f64.powi(5)),
        ("K", 1000.0),
        ("M", 1000.0_f64.powi(2)),
        ("G", 1000.0_f64.powi(3)),
        ("T", 1000.0_f64.powi(4)),
        ("P", 1000.0_f64.powi(5)),
    ];
    for (suf, mult) in suffixes {
        if let Some(num) = trimmed.strip_suffix(suf) {
            if let Ok(v) = num.trim().parse::<f64>() {
                return (v * mult).max(0.0) as u64;
            }
        }
    }
    trimmed.parse::<u64>().unwrap_or(0)
}

pub struct VeleroBackupVerifier {
    api_url: Option<String>,
    max_age_hours: u64,
    client: reqwest::Client,
}

impl VeleroBackupVerifier {
    pub fn new(api_url: Option<String>, max_age_hours: u64) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            api_url,
            max_age_hours,
            client,
        }
    }
}

#[derive(Deserialize)]
struct VeleroBackupList {
    #[serde(default)]
    items: Vec<VeleroBackupItem>,
}

#[derive(Deserialize)]
struct VeleroBackupItem {
    #[serde(default)]
    spec: Option<VeleroBackupSpec>,
    #[serde(default)]
    status: Option<VeleroBackupStatus>,
}

#[derive(Deserialize)]
struct VeleroBackupSpec {
    #[serde(rename = "includedNamespaces", default)]
    included_namespaces: Vec<String>,
}

#[derive(Deserialize)]
struct VeleroBackupStatus {
    #[serde(default)]
    phase: Option<String>,
    #[serde(rename = "completionTimestamp", default)]
    completion_timestamp: Option<String>,
}

impl BackupVerifier for VeleroBackupVerifier {
    fn tool(&self) -> BackupTool {
        BackupTool::Velero
    }

    fn verify_pvc_backup<'a>(
        &'a self,
        namespace: &'a str,
        pvc_name: &'a str,
    ) -> BoxFuture<'a, Result<BackupStatus>> {
        Box::pin(async move {
            let Some(base_url) = self.api_url.as_deref() else {
                return Ok(BackupStatus {
                    tool: BackupTool::Velero,
                    present: false,
                    healthy: false,
                    last_backup_at: None,
                    details: format!(
                        "GUARDIAN_VELERO_API_URL is not configured; cannot verify backup for {}/{}",
                        namespace, pvc_name
                    ),
                });
            };
            let url = format!(
                "{}/apis/velero.io/v1/backups",
                base_url.trim_end_matches('/')
            );
            let resp = self
                .client
                .get(&url)
                .send()
                .await
                .with_context(|| format!("Velero API request failed for {}", url))?;
            if !resp.status().is_success() {
                return Err(anyhow!("Velero API returned HTTP {}", resp.status()));
            }
            let list: VeleroBackupList = resp
                .json()
                .await
                .context("Failed to parse Velero backups response")?;

            let mut latest: Option<DateTime<Utc>> = None;
            for item in list.items {
                let covers_ns = item
                    .spec
                    .as_ref()
                    .map(|s| {
                        s.included_namespaces.is_empty()
                            || s.included_namespaces
                                .iter()
                                .any(|n| n == "*" || n == namespace)
                    })
                    .unwrap_or(false);
                if !covers_ns {
                    continue;
                }
                let phase = item
                    .status
                    .as_ref()
                    .and_then(|s| s.phase.as_deref())
                    .unwrap_or("");
                if !phase.eq_ignore_ascii_case("Completed") {
                    continue;
                }
                if let Some(ts_raw) = item
                    .status
                    .as_ref()
                    .and_then(|s| s.completion_timestamp.as_deref())
                {
                    if let Ok(dt) = DateTime::parse_from_rfc3339(ts_raw) {
                        let utc = dt.with_timezone(&Utc);
                        if latest.map(|prev| utc > prev).unwrap_or(true) {
                            latest = Some(utc);
                        }
                    }
                }
            }

            let Some(last) = latest else {
                return Ok(BackupStatus {
                    tool: BackupTool::Velero,
                    present: false,
                    healthy: false,
                    last_backup_at: None,
                    details: format!(
                        "No completed Velero backup covering namespace '{}'",
                        namespace
                    ),
                });
            };

            let age_hours = (Utc::now() - last).num_hours().max(0) as u64;
            let healthy = age_hours <= self.max_age_hours;
            Ok(BackupStatus {
                tool: BackupTool::Velero,
                present: true,
                healthy,
                last_backup_at: Some(last),
                details: if healthy {
                    format!("Latest Completed backup {}h ago", age_hours)
                } else {
                    format!(
                        "Latest Completed backup is stale ({}h ago > {}h limit)",
                        age_hours, self.max_age_hours
                    )
                },
            })
        })
    }
}

pub struct ResticBackupVerifier {
    api_url: Option<String>,
    repository: Option<String>,
    max_age_hours: u64,
    client: reqwest::Client,
}

impl ResticBackupVerifier {
    pub fn new(api_url: Option<String>, repository: Option<String>, max_age_hours: u64) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            api_url,
            repository,
            max_age_hours,
            client,
        }
    }
}

#[derive(Deserialize)]
struct ResticSnapshot {
    #[serde(default)]
    time: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

impl BackupVerifier for ResticBackupVerifier {
    fn tool(&self) -> BackupTool {
        BackupTool::Restic
    }

    fn verify_pvc_backup<'a>(
        &'a self,
        namespace: &'a str,
        pvc_name: &'a str,
    ) -> BoxFuture<'a, Result<BackupStatus>> {
        Box::pin(async move {
            let snapshots: Vec<ResticSnapshot> = if let Some(url) = self.api_url.as_deref() {
                let endpoint = format!("{}/snapshots", url.trim_end_matches('/'));
                let resp = self
                    .client
                    .get(&endpoint)
                    .send()
                    .await
                    .with_context(|| format!("Restic API request failed for {}", endpoint))?;
                if !resp.status().is_success() {
                    return Err(anyhow!("Restic API returned HTTP {}", resp.status()));
                }
                resp.json()
                    .await
                    .context("Failed to parse Restic API snapshots JSON")?
            } else if let Some(repo) = self.repository.as_deref() {
                let output = Command::new("restic")
                    .args(["-r", repo, "snapshots", "--json"])
                    .output()
                    .await
                    .context("Failed to execute restic CLI")?;
                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    return Err(anyhow!("restic CLI failed: {}", stderr.trim()));
                }
                serde_json::from_slice(&output.stdout)
                    .context("Failed to parse restic CLI snapshots JSON")?
            } else {
                return Ok(BackupStatus {
                    tool: BackupTool::Restic,
                    present: false,
                    healthy: false,
                    last_backup_at: None,
                    details: format!(
                        "Neither GUARDIAN_RESTIC_API_URL nor GUARDIAN_RESTIC_REPOSITORY is configured for {}/{}",
                        namespace, pvc_name
                    ),
                });
            };

            let tag_match = format!("{}/{}", namespace, pvc_name);
            let latest = snapshots
                .into_iter()
                .filter(|s| {
                    s.tags
                        .iter()
                        .any(|t| t == &tag_match || t == pvc_name || t == namespace)
                })
                .filter_map(|s| s.time)
                .filter_map(|t| DateTime::parse_from_rfc3339(&t).ok())
                .map(|dt| dt.with_timezone(&Utc))
                .max();

            let Some(last) = latest else {
                return Ok(BackupStatus {
                    tool: BackupTool::Restic,
                    present: false,
                    healthy: false,
                    last_backup_at: None,
                    details: format!("No Restic snapshot matching tag '{}'", tag_match),
                });
            };

            let age_hours = (Utc::now() - last).num_hours().max(0) as u64;
            let healthy = age_hours <= self.max_age_hours;
            Ok(BackupStatus {
                tool: BackupTool::Restic,
                present: true,
                healthy,
                last_backup_at: Some(last),
                details: if healthy {
                    format!("Latest Restic snapshot {}h ago", age_hours)
                } else {
                    format!(
                        "Latest Restic snapshot is stale ({}h ago > {}h limit)",
                        age_hours, self.max_age_hours
                    )
                },
            })
        })
    }
}

pub struct PrometheusMetricsQuerier {
    base_url: Option<String>,
    client: reqwest::Client,
}

impl PrometheusMetricsQuerier {
    pub fn new(base_url: Option<String>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { base_url, client }
    }

    async fn query_instant(&self, promql: &str) -> Result<Vec<PromInstantResult>> {
        let Some(base) = self.base_url.as_deref() else {
            return Ok(Vec::new());
        };
        let url = format!("{}/api/v1/query", base.trim_end_matches('/'));
        let resp = self
            .client
            .get(&url)
            .query(&[("query", promql)])
            .send()
            .await
            .with_context(|| format!("Prometheus instant query failed: {}", promql))?;
        if !resp.status().is_success() {
            return Err(anyhow!("Prometheus returned HTTP {}", resp.status()));
        }
        let parsed: PromResponse<PromInstantResult> = resp
            .json()
            .await
            .context("Failed to parse Prometheus instant response")?;
        Ok(parsed.data.result)
    }
}

#[derive(Deserialize)]
struct PromResponse<T> {
    data: PromData<T>,
}

#[derive(Deserialize)]
struct PromData<T> {
    #[serde(default = "Vec::new", bound(deserialize = "T: Deserialize<'de>"))]
    result: Vec<T>,
}

#[derive(Deserialize)]
struct PromInstantResult {
    metric: HashMap<String, String>,
    value: (f64, String),
}

#[derive(Deserialize)]
struct PromRangeResult {
    #[serde(default)]
    values: Vec<(f64, String)>,
}

impl MetricsQuerier for PrometheusMetricsQuerier {
    fn query_db_storage_usage<'a>(&'a self) -> BoxFuture<'a, Result<Vec<DbStorageMetric>>> {
        Box::pin(async move {
            let results = self
                .query_instant("pg_database_size_bytes")
                .await
                .unwrap_or_default();
            let mut out = Vec::new();
            for item in results {
                let used = item.value.1.parse::<f64>().unwrap_or(0.0).max(0.0) as u64;
                let cap = item
                    .metric
                    .get("capacity_bytes")
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
                if cap == 0 {
                    continue;
                }
                out.push(DbStorageMetric {
                    cluster: item
                        .metric
                        .get("cluster")
                        .cloned()
                        .unwrap_or_else(|| "amaraki".to_string()),
                    namespace: item
                        .metric
                        .get("namespace")
                        .cloned()
                        .unwrap_or_else(|| "default".to_string()),
                    instance: item
                        .metric
                        .get("instance")
                        .cloned()
                        .unwrap_or_else(|| "unknown".to_string()),
                    role: item
                        .metric
                        .get("datname")
                        .or_else(|| item.metric.get("role"))
                        .cloned()
                        .unwrap_or_else(|| "default".to_string()),
                    used_bytes: used,
                    capacity_bytes: cap,
                });
            }
            Ok(out)
        })
    }

    fn query_node_disk_usage<'a>(&'a self) -> BoxFuture<'a, Result<Vec<NodeDiskRecord>>> {
        Box::pin(async move {
            let avail_results = self
                .query_instant("node_filesystem_avail_bytes{fstype!~\"tmpfs|overlay|squashfs\"}")
                .await?;
            let size_results = self
                .query_instant("node_filesystem_size_bytes{fstype!~\"tmpfs|overlay|squashfs\"}")
                .await?;

            let mut totals: HashMap<(String, String), u64> = HashMap::new();
            for item in size_results {
                let inst = item
                    .metric
                    .get("node")
                    .or_else(|| item.metric.get("instance"))
                    .cloned()
                    .unwrap_or_else(|| "unknown".to_string());
                let mount = item
                    .metric
                    .get("mountpoint")
                    .cloned()
                    .unwrap_or_else(|| "/".to_string());
                let bytes = item.value.1.parse::<f64>().unwrap_or(0.0).max(0.0) as u64;
                totals.insert((inst, mount), bytes);
            }

            let mut out = Vec::new();
            for item in avail_results {
                let inst = item
                    .metric
                    .get("node")
                    .or_else(|| item.metric.get("instance"))
                    .cloned()
                    .unwrap_or_else(|| "unknown".to_string());
                let mount = item
                    .metric
                    .get("mountpoint")
                    .cloned()
                    .unwrap_or_else(|| "/".to_string());
                let free = item.value.1.parse::<f64>().unwrap_or(0.0).max(0.0) as u64;
                let total = totals
                    .get(&(inst.clone(), mount.clone()))
                    .copied()
                    .unwrap_or(0);
                if total == 0 {
                    continue;
                }
                let source = if mount.to_ascii_lowercase().contains("proxbox")
                    || inst.to_ascii_lowercase().contains("proxbox")
                {
                    "proxbox"
                } else {
                    "k8s-node"
                };
                out.push(NodeDiskRecord {
                    node: inst,
                    device_or_mount: mount,
                    source: source.to_string(),
                    total_bytes: total,
                    free_bytes: free,
                });
            }
            Ok(out)
        })
    }

    fn query_usage_history<'a>(
        &'a self,
        resource_id: &'a str,
        days: u32,
    ) -> BoxFuture<'a, Result<Vec<UsagePoint>>> {
        Box::pin(async move {
            let Some(base) = self.base_url.as_deref() else {
                return Ok(Vec::new());
            };
            let end = Utc::now().timestamp();
            let start = end - i64::from(days) * 86_400;
            let (node, mount) = resource_id.split_once(':').unwrap_or((resource_id, "/"));
            let promql = format!(
                "(1 - (node_filesystem_avail_bytes{{instance=~\"{}.*\",mountpoint=\"{}\"}} / node_filesystem_size_bytes{{instance=~\"{}.*\",mountpoint=\"{}\"}})) * 100",
                node, mount, node, mount
            );
            let url = format!("{}/api/v1/query_range", base.trim_end_matches('/'));
            let resp = self
                .client
                .get(&url)
                .query(&[
                    ("query", promql.as_str()),
                    ("start", &start.to_string()),
                    ("end", &end.to_string()),
                    ("step", "21600"),
                ])
                .send()
                .await
                .with_context(|| format!("Prometheus range query failed for {}", resource_id))?;
            if !resp.status().is_success() {
                return Ok(Vec::new());
            }
            let parsed: PromResponse<PromRangeResult> = resp
                .json()
                .await
                .context("Failed to parse Prometheus range response")?;
            let Some(series) = parsed.data.result.into_iter().next() else {
                return Ok(Vec::new());
            };
            let points = series
                .values
                .into_iter()
                .filter_map(|(ts, val_str)| {
                    let val = val_str.parse::<f64>().ok()?;
                    Some(UsagePoint {
                        day_offset: (ts - start as f64) / 86_400.0,
                        usage_percent: val,
                    })
                })
                .collect();
            Ok(points)
        })
    }
}

pub struct LiveAlertDispatcher {
    slack_webhook_url: Option<String>,
    github_repo: String,
    github_token: Option<String>,
    client: reqwest::Client,
}

impl LiveAlertDispatcher {
    pub fn new(
        slack_webhook_url: Option<String>,
        github_repo: String,
        github_token: Option<String>,
    ) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            slack_webhook_url,
            github_repo,
            github_token,
            client,
        }
    }
}

impl AlertDispatcher for LiveAlertDispatcher {
    fn send_slack_alert<'a>(
        &'a self,
        channel: &'a str,
        message: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let Some(webhook) = self.slack_webhook_url.as_deref() else {
                warn!(
                    channel = %channel,
                    "KUSANAGI_SLACK_WEBHOOK not configured; skipping Slack dispatch"
                );
                return Err(anyhow!("KUSANAGI_SLACK_WEBHOOK not configured"));
            };
            let payload = serde_json::json!({
                "channel": channel,
                "text": message,
            });
            let resp = self
                .client
                .post(webhook)
                .json(&payload)
                .send()
                .await
                .context("Slack webhook POST failed")?;
            if !resp.status().is_success() {
                return Err(anyhow!("Slack webhook returned HTTP {}", resp.status()));
            }
            Ok(())
        })
    }

    fn create_review_issue<'a>(
        &'a self,
        request: &'a ReviewIssueRequest,
    ) -> BoxFuture<'a, Result<CreatedIssue>> {
        Box::pin(async move {
            let Some(token) = self.github_token.as_deref() else {
                return Err(anyhow!("GITHUB_BOT_TOKEN not configured"));
            };
            let url = format!("https://api.github.com/repos/{}/issues", self.github_repo);
            let payload = serde_json::json!({
                "title": request.title,
                "body": request.render_body(),
                "labels": request.labels,
            });
            let resp = self
                .client
                .post(&url)
                .header("Authorization", format!("Bearer {}", token))
                .header("Accept", "application/vnd.github+json")
                .header("User-Agent", "amaraki-disk-space-guardian")
                .json(&payload)
                .send()
                .await
                .context("GitHub issue creation request failed")?;
            if !resp.status().is_success() {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                return Err(anyhow!("GitHub API returned HTTP {}: {}", status, body));
            }
            let created: serde_json::Value = resp
                .json()
                .await
                .context("Failed to parse GitHub issue response")?;
            let number = created
                .get("number")
                .and_then(|v| v.as_u64())
                .ok_or_else(|| anyhow!("Missing issue number in GitHub response"))?;
            let html_url = created
                .get("html_url")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            Ok(CreatedIssue {
                number,
                url: html_url,
                title: request.title.clone(),
            })
        })
    }
}

pub fn build_backup_verifier(config: &GuardianConfig) -> Box<dyn BackupVerifier> {
    match config.backup_tool {
        BackupTool::Velero => Box::new(VeleroBackupVerifier::new(
            config.velero_api_url.clone(),
            config.backup_max_age_hours,
        )),
        BackupTool::Restic => Box::new(ResticBackupVerifier::new(
            config.restic_api_url.clone(),
            config.restic_repository.clone(),
            config.backup_max_age_hours,
        )),
    }
}

pub async fn run_from_env(
    k8s_client: Option<kube::Client>,
    metrics_store: Option<&MetricsStore>,
    force_dry_run: bool,
) -> Result<GuardianReport> {
    let mut config = GuardianConfig::from_env()?;
    if force_dry_run {
        config.dry_run = true;
    }

    let client = match k8s_client {
        Some(c) => c,
        None => kube::Client::try_default()
            .await
            .context("Kubernetes client unavailable for Disk-Space Guardian")?,
    };
    let cluster = KubeClusterInspector::new(client);
    let backup = build_backup_verifier(&config);
    let metrics_querier = PrometheusMetricsQuerier::new(config.prometheus_url.clone());
    let dispatcher = LiveAlertDispatcher::new(
        config.slack_webhook_url.clone(),
        config.github_repo.clone(),
        config.github_token.clone(),
    );

    run_guardian_scan(
        &config,
        &cluster,
        backup.as_ref(),
        &metrics_querier,
        &dispatcher,
        metrics_store,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct TestCluster {
        pvcs: Vec<PvcRecord>,
        refs: HashSet<(String, String)>,
        nodes: Vec<NodeDiskRecord>,
        disabled: Arc<Mutex<Vec<(String, String, String)>>>,
        fail_annotate: bool,
    }

    impl ClusterInspector for TestCluster {
        fn list_pvcs<'a>(
            &'a self,
            _config: &'a GuardianConfig,
        ) -> BoxFuture<'a, Result<Vec<PvcRecord>>> {
            let out = self.pvcs.clone();
            Box::pin(async move { Ok(out) })
        }

        fn list_pod_pvc_refs<'a>(
            &'a self,
            _config: &'a GuardianConfig,
        ) -> BoxFuture<'a, Result<HashSet<(String, String)>>> {
            let out = self.refs.clone();
            Box::pin(async move { Ok(out) })
        }

        fn list_nodes<'a>(&'a self) -> BoxFuture<'a, Result<Vec<NodeDiskRecord>>> {
            let out = self.nodes.clone();
            Box::pin(async move { Ok(out) })
        }

        fn annotate_pvc_disabled<'a>(
            &'a self,
            namespace: &'a str,
            name: &'a str,
            reason: &'a str,
        ) -> BoxFuture<'a, Result<()>> {
            let fail = self.fail_annotate;
            let disabled = self.disabled.clone();
            let ns = namespace.to_string();
            let n = name.to_string();
            let r = reason.to_string();
            Box::pin(async move {
                if fail {
                    return Err(anyhow!("RBAC forbidden"));
                }
                if let Ok(mut guard) = disabled.lock() {
                    guard.push((ns, n, r));
                }
                Ok(())
            })
        }
    }

    struct TestBackup {
        tool: BackupTool,
        statuses: HashMap<String, BackupStatus>,
    }

    impl BackupVerifier for TestBackup {
        fn tool(&self) -> BackupTool {
            self.tool
        }

        fn verify_pvc_backup<'a>(
            &'a self,
            namespace: &'a str,
            pvc_name: &'a str,
        ) -> BoxFuture<'a, Result<BackupStatus>> {
            let key = format!("{}/{}", namespace, pvc_name);
            let status = self.statuses.get(&key).cloned().unwrap_or(BackupStatus {
                tool: self.tool,
                present: true,
                healthy: true,
                last_backup_at: Some(Utc::now()),
                details: "ok".to_string(),
            });
            Box::pin(async move { Ok(status) })
        }
    }

    struct TestMetrics {
        db: Vec<DbStorageMetric>,
        nodes: Vec<NodeDiskRecord>,
        history: HashMap<String, Vec<UsagePoint>>,
    }

    impl MetricsQuerier for TestMetrics {
        fn query_db_storage_usage<'a>(&'a self) -> BoxFuture<'a, Result<Vec<DbStorageMetric>>> {
            let out = self.db.clone();
            Box::pin(async move { Ok(out) })
        }

        fn query_node_disk_usage<'a>(&'a self) -> BoxFuture<'a, Result<Vec<NodeDiskRecord>>> {
            let out = self.nodes.clone();
            Box::pin(async move { Ok(out) })
        }

        fn query_usage_history<'a>(
            &'a self,
            resource_id: &'a str,
            _days: u32,
        ) -> BoxFuture<'a, Result<Vec<UsagePoint>>> {
            let out = self.history.get(resource_id).cloned().unwrap_or_default();
            Box::pin(async move { Ok(out) })
        }
    }

    struct TestDispatcher {
        slack_messages: Arc<Mutex<Vec<(String, String)>>>,
        issues: Arc<Mutex<Vec<ReviewIssueRequest>>>,
    }

    impl AlertDispatcher for TestDispatcher {
        fn send_slack_alert<'a>(
            &'a self,
            channel: &'a str,
            message: &'a str,
        ) -> BoxFuture<'a, Result<()>> {
            let msgs = self.slack_messages.clone();
            let ch = channel.to_string();
            let m = message.to_string();
            Box::pin(async move {
                if let Ok(mut guard) = msgs.lock() {
                    guard.push((ch, m));
                }
                Ok(())
            })
        }

        fn create_review_issue<'a>(
            &'a self,
            request: &'a ReviewIssueRequest,
        ) -> BoxFuture<'a, Result<CreatedIssue>> {
            let issues = self.issues.clone();
            let req = request.clone();
            Box::pin(async move {
                let num = if let Ok(mut guard) = issues.lock() {
                    guard.push(req.clone());
                    guard.len() as u64
                } else {
                    1
                };
                Ok(CreatedIssue {
                    number: num,
                    url: format!("https://github.com/JZacharie/Amaraki/issues/{}", num),
                    title: req.title,
                })
            })
        }
    }

    fn base_config() -> GuardianConfig {
        GuardianConfig {
            slack_channel: "#kusanagi-alerts".to_string(),
            usage_threshold_percent: 80.0,
            node_free_space_threshold_gb: 15.0,
            node_free_space_threshold_percent: 10.0,
            forecast_horizon_days: 14.0,
            ..GuardianConfig::default()
        }
    }

    #[tokio::test]
    async fn archive_pvc_unreferenced_is_disabled_and_active_kept() {
        let disabled = Arc::new(Mutex::new(Vec::new()));
        let cluster = TestCluster {
            pvcs: vec![
                PvcRecord {
                    namespace: "data".to_string(),
                    name: "stale-archive".to_string(),
                    storage_class: Some("archive".to_string()),
                    phase: "Bound".to_string(),
                    capacity_bytes: Some(10_000),
                    annotations: HashMap::new(),
                    labels: HashMap::new(),
                },
                PvcRecord {
                    namespace: "data".to_string(),
                    name: "active-archive".to_string(),
                    storage_class: Some("archive".to_string()),
                    phase: "Bound".to_string(),
                    capacity_bytes: Some(10_000),
                    annotations: HashMap::new(),
                    labels: HashMap::new(),
                },
                PvcRecord {
                    namespace: "data".to_string(),
                    name: "held-archive".to_string(),
                    storage_class: Some("archive".to_string()),
                    phase: "Bound".to_string(),
                    capacity_bytes: Some(10_000),
                    annotations: HashMap::from([(
                        "amaraki.io/disk-guardian-hold".to_string(),
                        "true".to_string(),
                    )]),
                    labels: HashMap::new(),
                },
            ],
            refs: HashSet::from([("data".to_string(), "active-archive".to_string())]),
            nodes: vec![],
            disabled: disabled.clone(),
            fail_annotate: false,
        };
        let backup = TestBackup {
            tool: BackupTool::Velero,
            statuses: HashMap::new(),
        };
        let metrics = TestMetrics {
            db: vec![],
            nodes: vec![],
            history: HashMap::new(),
        };
        let slack = Arc::new(Mutex::new(Vec::new()));
        let issues = Arc::new(Mutex::new(Vec::new()));
        let dispatcher = TestDispatcher {
            slack_messages: slack,
            issues: issues.clone(),
        };
        let store = MetricsStore::new();

        let report = run_guardian_scan(
            &base_config(),
            &cluster,
            &backup,
            &metrics,
            &dispatcher,
            Some(&store),
        )
        .await
        .expect("scan should succeed");

        assert_eq!(report.pvcs_checked, 3);
        assert_eq!(report.archive_pvcs_inspected, 3);
        assert_eq!(report.archive_pvcs_disabled, 1);
        assert_eq!(report.issues_created, 1);

        {
            let disabled_guard = disabled.lock().expect("lock");
            assert_eq!(disabled_guard.len(), 1);
            assert_eq!(disabled_guard[0].1, "stale-archive");

            let issues_guard = issues.lock().expect("lock");
            assert!(issues_guard[0].title.contains("held-archive"));
            assert!(issues_guard[0]
                .labels
                .contains(&"disk-space-guardian".to_string()));
            assert!(issues_guard[0].labels.contains(&"needs-review".to_string()));
        }

        let prom = store.to_prometheus_text("amaraki").await;
        assert!(prom.contains("guardian_runs_total 1"));
        assert!(prom.contains("guardian_pvc_checked_total 3"));
        assert!(prom.contains("guardian_pvc_disabled_total 1"));
        assert!(prom.contains("guardian_issues_created_total 1"));
    }

    #[tokio::test]
    async fn db_backup_node_and_forecast_alerts_fire_with_audit_entries() {
        let cluster = TestCluster {
            pvcs: vec![PvcRecord {
                namespace: "prod".to_string(),
                name: "pg-data".to_string(),
                storage_class: Some("fast".to_string()),
                phase: "Bound".to_string(),
                capacity_bytes: Some(100_000),
                annotations: HashMap::new(),
                labels: HashMap::new(),
            }],
            refs: HashSet::from([("prod".to_string(), "pg-data".to_string())]),
            nodes: vec![],
            disabled: Arc::new(Mutex::new(Vec::new())),
            fail_annotate: false,
        };
        let backup = TestBackup {
            tool: BackupTool::Restic,
            statuses: HashMap::from([(
                "prod/pg-data".to_string(),
                BackupStatus {
                    tool: BackupTool::Restic,
                    present: false,
                    healthy: false,
                    last_backup_at: None,
                    details: "No Restic snapshot found".to_string(),
                },
            )]),
        };
        let gib = 1024_u64 * 1024 * 1024;
        let metrics = TestMetrics {
            db: vec![
                DbStorageMetric {
                    cluster: "amaraki".to_string(),
                    namespace: "prod".to_string(),
                    instance: "pg-0".to_string(),
                    role: "app".to_string(),
                    used_bytes: 85 * gib,
                    capacity_bytes: 100 * gib,
                },
                DbStorageMetric {
                    cluster: "amaraki".to_string(),
                    namespace: "prod".to_string(),
                    instance: "pg-1".to_string(),
                    role: "readonly".to_string(),
                    used_bytes: 40 * gib,
                    capacity_bytes: 100 * gib,
                },
            ],
            nodes: vec![NodeDiskRecord {
                node: "proxbox-01".to_string(),
                device_or_mount: "/mnt/proxbox".to_string(),
                source: "proxbox".to_string(),
                total_bytes: 200 * gib,
                free_bytes: 10 * gib, // < 15 GB and 5% < 10%
            }],
            history: HashMap::from([(
                "proxbox-01:/mnt/proxbox".to_string(),
                vec![
                    UsagePoint {
                        day_offset: 0.0,
                        usage_percent: 60.0,
                    },
                    UsagePoint {
                        day_offset: 1.0,
                        usage_percent: 65.0,
                    },
                    UsagePoint {
                        day_offset: 2.0,
                        usage_percent: 70.0,
                    },
                    UsagePoint {
                        day_offset: 3.0,
                        usage_percent: 75.0,
                    },
                    UsagePoint {
                        day_offset: 4.0,
                        usage_percent: 80.0,
                    },
                ],
            )]),
        };
        let slack = Arc::new(Mutex::new(Vec::new()));
        let issues = Arc::new(Mutex::new(Vec::new()));
        let dispatcher = TestDispatcher {
            slack_messages: slack.clone(),
            issues: issues.clone(),
        };

        let mut cfg = base_config();
        cfg.backup_tool = BackupTool::Restic;

        let report = run_guardian_scan(&cfg, &cluster, &backup, &metrics, &dispatcher, None)
            .await
            .expect("scan should succeed");

        assert_eq!(report.backups_missing_or_failed, 1);
        assert_eq!(report.db_metrics_checked, 2);
        assert_eq!(report.db_alerts, 1);
        assert_eq!(report.nodes_checked, 1);
        assert_eq!(report.node_disk_alerts, 1);
        assert_eq!(report.forecasts_generated, 1);
        assert_eq!(report.issues_created, 1);
        // 1 backup + 1 db + 1 node + 1 forecast = 4 Slack alerts
        assert_eq!(report.slack_alerts_sent, 4);
        assert!(!report.audit_log.is_empty());

        let slack_guard = slack.lock().expect("lock");
        assert!(slack_guard.iter().all(|(ch, _)| ch == "#kusanagi-alerts"));
        assert!(slack_guard
            .iter()
            .any(|(_, msg)| msg.contains("Forecast") && msg.contains("4.0 days")));
    }

    #[tokio::test]
    async fn dry_run_performs_no_mutations_or_external_dispatches() {
        let disabled = Arc::new(Mutex::new(Vec::new()));
        let cluster = TestCluster {
            pvcs: vec![PvcRecord {
                namespace: "data".to_string(),
                name: "old-pvc".to_string(),
                storage_class: Some("archive".to_string()),
                phase: "Bound".to_string(),
                capacity_bytes: Some(1000),
                annotations: HashMap::new(),
                labels: HashMap::new(),
            }],
            refs: HashSet::new(),
            nodes: vec![],
            disabled: disabled.clone(),
            fail_annotate: false,
        };
        let backup = TestBackup {
            tool: BackupTool::Velero,
            statuses: HashMap::from([(
                "data/old-pvc".to_string(),
                BackupStatus {
                    tool: BackupTool::Velero,
                    present: false,
                    healthy: false,
                    last_backup_at: None,
                    details: "missing".to_string(),
                },
            )]),
        };
        let metrics = TestMetrics {
            db: vec![],
            nodes: vec![],
            history: HashMap::new(),
        };
        let slack = Arc::new(Mutex::new(Vec::new()));
        let issues = Arc::new(Mutex::new(Vec::new()));
        let dispatcher = TestDispatcher {
            slack_messages: slack.clone(),
            issues: issues.clone(),
        };

        let mut cfg = base_config();
        cfg.dry_run = true;

        let report = run_guardian_scan(&cfg, &cluster, &backup, &metrics, &dispatcher, None)
            .await
            .expect("dry-run should succeed");

        assert!(report.dry_run);
        assert_eq!(report.archive_pvcs_disabled, 1);
        assert_eq!(report.issues_created, 1);
        assert_eq!(report.slack_alerts_sent, 1);
        assert!(disabled.lock().expect("lock").is_empty());
        assert!(slack.lock().expect("lock").is_empty());
        assert!(issues.lock().expect("lock").is_empty());
    }

    #[test]
    fn forecast_returns_none_for_flat_or_insufficient_series() {
        let flat = vec![
            UsagePoint {
                day_offset: 0.0,
                usage_percent: 50.0,
            },
            UsagePoint {
                day_offset: 3.0,
                usage_percent: 50.0,
            },
        ];
        assert!(compute_saturation_forecast("n:m", "node", &flat, 14.0, vec![]).is_none());

        let single = vec![UsagePoint {
            day_offset: 0.0,
            usage_percent: 95.0,
        }];
        assert!(compute_saturation_forecast("n:m", "node", &single, 14.0, vec![]).is_none());
    }

    #[test]
    fn config_validation_and_namespace_filtering() {
        let mut cfg = GuardianConfig::default();
        assert!(cfg.validate().is_ok());
        assert!(cfg.namespace_included("any-ns"));

        cfg.namespaces = vec!["prod".to_string(), "data".to_string()];
        cfg.exclude_namespaces = vec!["data".to_string()];
        assert!(cfg.namespace_included("prod"));
        assert!(!cfg.namespace_included("data"));
        assert!(!cfg.namespace_included("other"));

        cfg.usage_threshold_percent = 120.0;
        assert!(cfg.validate().is_err());

        assert_eq!(BackupTool::parse("velero").expect("ok"), BackupTool::Velero);
        assert_eq!(BackupTool::parse("RESTIC").expect("ok"), BackupTool::Restic);
        assert!(BackupTool::parse("unknown").is_err());
    }
}
