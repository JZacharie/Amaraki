use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;
use tokio::process::Command;
use tracing::{error, info, warn};

use crate::metrics::MetricsStore;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub const DEFAULT_PROXMOX_HOSTS: &[&str] = &["192.168.0.50", "192.168.0.55", "192.168.0.61"];
const DEFAULT_STATE_FILE: &str = "/tmp/amaraki-proxmox-update-state.json";
const DEFAULT_LOG_FILE: &str = "/tmp/amaraki-proxmox-update-log.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxmoxUpdateConfig {
    pub hosts: Vec<String>,
    pub api_port: u16,
    pub ssh_port: u16,
    pub root_password: String,
    pub slack_webhook_url: Option<String>,
    pub state_file: PathBuf,
    pub log_file: PathBuf,
    pub reboot_wait_timeout: Duration,
    pub reboot_poll_interval: Duration,
    #[serde(default)]
    pub vm_ip_overrides: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxmoxVm {
    pub vmid: u64,
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub tags: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SshOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateState {
    pub run_date: String,
    pub completed_vms: HashSet<String>,
    pub completed_hosts: HashSet<String>,
}

impl UpdateState {
    pub fn load_or_reset(path: &Path, today: &str) -> Self {
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Ok(state) = serde_json::from_str::<UpdateState>(&raw) {
                if state.run_date == today {
                    return state;
                }
            }
        }
        Self {
            run_date: today.to_string(),
            completed_vms: HashSet::new(),
            completed_hosts: HashSet::new(),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TargetOutcome {
    pub target: String,
    pub kind: String,
    pub status: String,
    pub rebooted: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProxmoxUpdateReport {
    pub run_date: String,
    pub started_at: String,
    pub finished_at: String,
    pub success_count: u64,
    pub failure_count: u64,
    pub skipped_count: u64,
    pub reboot_count: u64,
    pub outcomes: Vec<TargetOutcome>,
}

#[derive(Debug, Clone)]
pub struct ProxmoxTicket {
    pub ticket: String,
    #[allow(dead_code)]
    pub csrf_token: String,
}

pub trait ProxmoxApi: Send + Sync {
    fn authenticate<'a>(
        &'a self,
        host: &'a str,
        api_port: u16,
        password: &'a str,
    ) -> BoxFuture<'a, Result<ProxmoxTicket>>;
    fn list_nodes<'a>(
        &'a self,
        host: &'a str,
        api_port: u16,
        ticket: &'a ProxmoxTicket,
    ) -> BoxFuture<'a, Result<Vec<String>>>;
    fn list_vms<'a>(
        &'a self,
        host: &'a str,
        api_port: u16,
        node: &'a str,
        ticket: &'a ProxmoxTicket,
    ) -> BoxFuture<'a, Result<Vec<ProxmoxVm>>>;
    fn get_vm_ip<'a>(
        &'a self,
        host: &'a str,
        api_port: u16,
        node: &'a str,
        vmid: u64,
        ticket: &'a ProxmoxTicket,
    ) -> BoxFuture<'a, Result<Option<String>>>;
}

pub trait SshExecutor: Send + Sync {
    fn exec<'a>(
        &'a self,
        host_ip: &'a str,
        port: u16,
        password: &'a str,
        command: &'a str,
    ) -> BoxFuture<'a, Result<SshOutput>>;
    fn probe<'a>(&'a self, host_ip: &'a str, port: u16, password: &'a str) -> BoxFuture<'a, bool>;
}

pub trait SlackSender: Send + Sync {
    fn send<'a>(&'a self, message: &'a str) -> BoxFuture<'a, Result<()>>;
}

pub struct ReqwestProxmoxApi {
    client: reqwest::Client,
}

impl ReqwestProxmoxApi {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self { client })
    }
}

impl ProxmoxApi for ReqwestProxmoxApi {
    fn authenticate<'a>(
        &'a self,
        host: &'a str,
        api_port: u16,
        password: &'a str,
    ) -> BoxFuture<'a, Result<ProxmoxTicket>> {
        Box::pin(async move {
            let url = format!("https://{}:{}/api2/json/access/ticket", host, api_port);
            let resp = self
                .client
                .post(&url)
                .form(&[("username", "root@pam"), ("password", password)])
                .send()
                .await
                .with_context(|| format!("Proxmox auth request failed for {}", host))?;

            if !resp.status().is_success() {
                return Err(anyhow!("Proxmox auth HTTP {} for {}", resp.status(), host));
            }

            let body: serde_json::Value = resp.json().await?;
            let data = body
                .get("data")
                .ok_or_else(|| anyhow!("Missing 'data' in Proxmox auth response for {}", host))?;
            let ticket = data
                .get("ticket")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("Missing ticket in Proxmox auth response"))?
                .to_string();
            let csrf_token = data
                .get("CSRFPreventionToken")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            Ok(ProxmoxTicket { ticket, csrf_token })
        })
    }

    fn list_nodes<'a>(
        &'a self,
        host: &'a str,
        api_port: u16,
        ticket: &'a ProxmoxTicket,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(async move {
            let url = format!("https://{}:{}/api2/json/nodes", host, api_port);
            let resp = self
                .client
                .get(&url)
                .header("Cookie", format!("PVEAuthCookie={}", ticket.ticket))
                .send()
                .await?;

            if !resp.status().is_success() {
                return Err(anyhow!(
                    "Proxmox list_nodes HTTP {} for {}",
                    resp.status(),
                    host
                ));
            }

            let body: serde_json::Value = resp.json().await?;
            let nodes = body
                .get("data")
                .and_then(|d| d.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            item.get("node").and_then(|n| n.as_str()).map(String::from)
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(nodes)
        })
    }

    fn list_vms<'a>(
        &'a self,
        host: &'a str,
        api_port: u16,
        node: &'a str,
        ticket: &'a ProxmoxTicket,
    ) -> BoxFuture<'a, Result<Vec<ProxmoxVm>>> {
        Box::pin(async move {
            let url = format!(
                "https://{}:{}/api2/json/nodes/{}/qemu",
                host, api_port, node
            );
            let resp = self
                .client
                .get(&url)
                .header("Cookie", format!("PVEAuthCookie={}", ticket.ticket))
                .send()
                .await?;

            if !resp.status().is_success() {
                return Err(anyhow!(
                    "Proxmox list_vms HTTP {} for {}/{}",
                    resp.status(),
                    host,
                    node
                ));
            }

            let body: serde_json::Value = resp.json().await?;
            let vms = body
                .get("data")
                .and_then(|d| d.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let vmid = item.get("vmid")?.as_u64()?;
                            let name = item
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("unknown")
                                .to_string();
                            let status = item
                                .get("status")
                                .and_then(|v| v.as_str())
                                .unwrap_or("unknown")
                                .to_string();
                            let tags = item.get("tags").and_then(|v| v.as_str()).map(String::from);
                            Some(ProxmoxVm {
                                vmid,
                                name,
                                status,
                                tags,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(vms)
        })
    }

    fn get_vm_ip<'a>(
        &'a self,
        host: &'a str,
        api_port: u16,
        node: &'a str,
        vmid: u64,
        ticket: &'a ProxmoxTicket,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(async move {
            let url = format!(
                "https://{}:{}/api2/json/nodes/{}/qemu/{}/agent/network-get-interfaces",
                host, api_port, node, vmid
            );
            let resp = self
                .client
                .get(&url)
                .header("Cookie", format!("PVEAuthCookie={}", ticket.ticket))
                .send()
                .await?;

            if !resp.status().is_success() {
                return Ok(None);
            }

            let body: serde_json::Value = resp.json().await?;
            Ok(extract_first_ipv4_from_agent_response(&body))
        })
    }
}

pub fn extract_first_ipv4_from_agent_response(body: &serde_json::Value) -> Option<String> {
    let ifaces = body
        .get("data")
        .and_then(|d| d.get("result"))
        .and_then(|r| r.as_array())?;

    for iface in ifaces {
        let name = iface.get("name").and_then(|n| n.as_str()).unwrap_or("");
        if name == "lo" {
            continue;
        }
        if let Some(addrs) = iface.get("ip-addresses").and_then(|a| a.as_array()) {
            for addr in addrs {
                let ip_type = addr
                    .get("ip-address-type")
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                let ip = addr
                    .get("ip-address")
                    .and_then(|i| i.as_str())
                    .unwrap_or("");
                if ip_type == "ipv4"
                    && !ip.starts_with("127.")
                    && !ip.starts_with("169.254.")
                    && !ip.is_empty()
                {
                    return Some(ip.to_string());
                }
            }
        }
    }
    None
}

pub struct OpenSshExecutor;

impl SshExecutor for OpenSshExecutor {
    fn exec<'a>(
        &'a self,
        host_ip: &'a str,
        port: u16,
        password: &'a str,
        command: &'a str,
    ) -> BoxFuture<'a, Result<SshOutput>> {
        Box::pin(async move {
            let port_str = port.to_string();
            let target = format!("root@{}", host_ip);
            let out = Command::new("sshpass")
                .env("SSHPASS", password)
                .args([
                    "-e",
                    "ssh",
                    "-o",
                    "StrictHostKeyChecking=no",
                    "-o",
                    "UserKnownHostsFile=/dev/null",
                    "-o",
                    "ConnectTimeout=10",
                    "-p",
                    &port_str,
                    &target,
                    command,
                ])
                .output()
                .await
                .with_context(|| format!("Failed to spawn sshpass/ssh for {}", host_ip))?;

            Ok(SshOutput {
                exit_code: out.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&out.stdout).to_string(),
                stderr: String::from_utf8_lossy(&out.stderr).to_string(),
            })
        })
    }

    fn probe<'a>(&'a self, host_ip: &'a str, port: u16, password: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            matches!(
                self.exec(host_ip, port, password, "true").await,
                Ok(out) if out.exit_code == 0
            )
        })
    }
}

pub struct WebhookSlackSender {
    client: reqwest::Client,
    webhook_url: Option<String>,
}

impl WebhookSlackSender {
    pub fn new(webhook_url: Option<String>) -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            webhook_url: webhook_url.filter(|u| !u.trim().is_empty()),
        }
    }
}

impl SlackSender for WebhookSlackSender {
    fn send<'a>(&'a self, message: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let Some(url) = &self.webhook_url else {
                info!(slack_message = %message, "[PROXMOX_UPDATER] Slack webhook non configuré (message loggé)");
                return Ok(());
            };
            let resp = self
                .client
                .post(url)
                .json(&serde_json::json!({ "text": message }))
                .send()
                .await?;
            if !resp.status().is_success() {
                warn!(status = %resp.status(), "[PROXMOX_UPDATER] Échec envoi webhook Slack");
            }
            Ok(())
        })
    }
}

/// Résout le mot de passe root Proxmox depuis Vault (fichier monté ou API HTTP)
/// puis en repli depuis la variable d'environnement `PROXMOX_ROOT_PASSWORD`.
pub async fn resolve_proxmox_root_password() -> Result<String> {
    if let Ok(secret_file) = std::env::var("PROXMOX_ROOT_PASSWORD_FILE") {
        let trimmed_path = secret_file.trim();
        if !trimmed_path.is_empty() {
            if let Ok(raw) = std::fs::read_to_string(trimmed_path) {
                if let Some(pw) = parse_vault_password_payload(&raw) {
                    return Ok(pw);
                }
            }
        }
    }

    if let (Ok(vault_addr), Ok(vault_token)) =
        (std::env::var("VAULT_ADDR"), std::env::var("VAULT_TOKEN"))
    {
        let addr = vault_addr.trim().trim_end_matches('/');
        let token = vault_token.trim();
        if !addr.is_empty() && !token.is_empty() {
            let client = reqwest::Client::builder()
                .danger_accept_invalid_certs(true)
                .timeout(Duration::from_secs(5))
                .build()?;
            let url = format!("{}/v1/secret/data/proxmox/root", addr);
            if let Ok(resp) = client.get(&url).header("X-Vault-Token", token).send().await {
                if resp.status().is_success() {
                    if let Ok(text) = resp.text().await {
                        if let Some(pw) = parse_vault_password_payload(&text) {
                            return Ok(pw);
                        }
                    }
                }
            }
        }
    }

    if let Ok(env_pw) = std::env::var("PROXMOX_ROOT_PASSWORD") {
        if !env_pw.trim().is_empty() {
            return Ok(env_pw);
        }
    }

    Err(anyhow!(
        "Missing Proxmox root credentials: neither Vault (secret/data/proxmox/root / PROXMOX_ROOT_PASSWORD_FILE) nor PROXMOX_ROOT_PASSWORD is set"
    ))
}

pub fn parse_vault_password_payload(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(trimmed) {
        let candidates = [
            json.pointer("/data/data/password"),
            json.pointer("/data/data/root_password"),
            json.pointer("/data/password"),
            json.pointer("/password"),
            json.pointer("/root_password"),
        ];
        for cand in candidates.into_iter().flatten() {
            if let Some(s) = cand.as_str() {
                if !s.trim().is_empty() {
                    return Some(s.to_string());
                }
            }
        }
        return None;
    }
    Some(trimmed.to_string())
}

pub async fn load_config_from_env() -> Result<ProxmoxUpdateConfig> {
    let hosts: Vec<String> = match std::env::var("PROXMOX_HOSTS") {
        Ok(raw) if !raw.trim().is_empty() => raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        _ => DEFAULT_PROXMOX_HOSTS
            .iter()
            .map(|s| s.to_string())
            .collect(),
    };

    let api_port = std::env::var("PROXMOX_API_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(8006);
    let ssh_port = std::env::var("PROXMOX_SSH_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(22);
    let reboot_wait_timeout = Duration::from_secs(
        std::env::var("PROXMOX_REBOOT_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(300),
    );
    let reboot_poll_interval = Duration::from_secs(
        std::env::var("PROXMOX_REBOOT_POLL_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(5),
    );

    let state_file = std::env::var("PROXMOX_STATE_FILE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_STATE_FILE));
    let log_file = std::env::var("PROXMOX_LOG_FILE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_LOG_FILE));

    let root_password = resolve_proxmox_root_password().await?;
    let slack_webhook_url = std::env::var("SLACK_WEBHOOK_URL")
        .ok()
        .filter(|s| !s.trim().is_empty());

    Ok(ProxmoxUpdateConfig {
        hosts,
        api_port,
        ssh_port,
        root_password,
        slack_webhook_url,
        state_file,
        log_file,
        reboot_wait_timeout,
        reboot_poll_interval,
        vm_ip_overrides: HashMap::new(),
    })
}

fn apt_upgrade_command() -> &'static str {
    "DEBIAN_FRONTEND=noninteractive apt-get update && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y -o Dpkg::Options::='--force-confdef' -o Dpkg::Options::='--force-confold'"
}

fn reboot_check_command() -> &'static str {
    "if [ -f /var/run/reboot-required ]; then echo REBOOT_REQUIRED; else echo NO_REBOOT; fi"
}

fn reboot_trigger_command() -> &'static str {
    "nohup sh -c 'sleep 2 && systemctl reboot' >/dev/null 2>&1 &"
}

async fn wait_for_ssh(
    ssh: &dyn SshExecutor,
    ip: &str,
    port: u16,
    password: &str,
    timeout: Duration,
    poll_interval: Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    // Give the node/VM a moment to actually go down before polling
    tokio::time::sleep(poll_interval.min(Duration::from_secs(5))).await;
    while tokio::time::Instant::now() < deadline {
        if ssh.probe(ip, port, password).await {
            return true;
        }
        tokio::time::sleep(poll_interval).await;
    }
    false
}

pub async fn run_daily_proxmox_update(
    config: &ProxmoxUpdateConfig,
    api: &dyn ProxmoxApi,
    ssh: &dyn SshExecutor,
    slack: &dyn SlackSender,
    metrics: Option<&MetricsStore>,
) -> Result<ProxmoxUpdateReport> {
    let started_at = Utc::now();
    let today = started_at.format("%Y-%m-%d").to_string();
    let mut state = UpdateState::load_or_reset(&config.state_file, &today);
    let mut report = ProxmoxUpdateReport {
        run_date: today.clone(),
        started_at: started_at.to_rfc3339(),
        ..Default::default()
    };

    info!(
        hosts = ?config.hosts,
        "[PROXMOX_UPDATER] Démarrage de la mise à jour quotidienne Proxmox & VMs"
    );

    for host in &config.hosts {
        let host_key = format!("host:{}", host);
        if state.completed_hosts.contains(&host_key) {
            info!(host = %host, "[PROXMOX_UPDATER] Hyperviseur déjà traité aujourd'hui, ignoré");
            report.skipped_count += 1;
            report.outcomes.push(TargetOutcome {
                target: host.clone(),
                kind: "hypervisor".to_string(),
                status: "skipped".to_string(),
                rebooted: false,
                message: "Already completed today".to_string(),
            });
            continue;
        }

        // 1. Update hypervisor OS via SSH
        let mut host_needs_reboot = false;
        match ssh
            .exec(
                host,
                config.ssh_port,
                &config.root_password,
                apt_upgrade_command(),
            )
            .await
        {
            Ok(out) if out.exit_code == 0 => {
                info!(host = %host, "[PROXMOX_UPDATER] Hyperviseur mis à jour via apt-get");
                if let Ok(chk) = ssh
                    .exec(
                        host,
                        config.ssh_port,
                        &config.root_password,
                        reboot_check_command(),
                    )
                    .await
                {
                    host_needs_reboot = chk.stdout.contains("REBOOT_REQUIRED");
                }
            }
            Ok(out) => {
                error!(
                    host = %host,
                    exit_code = out.exit_code,
                    stderr = %out.stderr,
                    "[PROXMOX_UPDATER] Échec apt-get sur hyperviseur"
                );
                report.failure_count += 1;
                if let Some(m) = metrics {
                    m.record_proxmox_update_failure();
                }
                report.outcomes.push(TargetOutcome {
                    target: host.clone(),
                    kind: "hypervisor".to_string(),
                    status: "failed".to_string(),
                    rebooted: false,
                    message: format!("apt-get exited with {}: {}", out.exit_code, out.stderr),
                });
                continue;
            }
            Err(err) => {
                error!(host = %host, error = %err, "[PROXMOX_UPDATER] Hyperviseur injoignable en SSH, ignoré");
                report.failure_count += 1;
                if let Some(m) = metrics {
                    m.record_proxmox_update_failure();
                }
                report.outcomes.push(TargetOutcome {
                    target: host.clone(),
                    kind: "hypervisor".to_string(),
                    status: "unreachable".to_string(),
                    rebooted: false,
                    message: err.to_string(),
                });
                continue;
            }
        }

        // 2. Discover and update ALL VMs on this hypervisor (including video-only)
        match api
            .authenticate(host, config.api_port, &config.root_password)
            .await
        {
            Ok(ticket) => {
                let nodes = api
                    .list_nodes(host, config.api_port, &ticket)
                    .await
                    .unwrap_or_default();
                for node in nodes {
                    let vms = match api.list_vms(host, config.api_port, &node, &ticket).await {
                        Ok(list) => list,
                        Err(err) => {
                            warn!(host = %host, node = %node, error = %err, "[PROXMOX_UPDATER] Impossible de lister les VMs");
                            continue;
                        }
                    };

                    for vm in vms {
                        if vm.status != "running" {
                            report.skipped_count += 1;
                            continue;
                        }
                        let vm_key = format!("vm:{}:{}:{}", host, node, vm.vmid);
                        if state.completed_vms.contains(&vm_key) {
                            report.skipped_count += 1;
                            continue;
                        }

                        let vm_ip = if let Some(override_ip) = config
                            .vm_ip_overrides
                            .get(&vm.vmid.to_string())
                            .or_else(|| config.vm_ip_overrides.get(&vm.name))
                        {
                            Some(override_ip.clone())
                        } else {
                            api.get_vm_ip(host, config.api_port, &node, vm.vmid, &ticket)
                                .await
                                .ok()
                                .flatten()
                        };

                        let Some(ip) = vm_ip else {
                            warn!(
                                host = %host,
                                vmid = vm.vmid,
                                vm_name = %vm.name,
                                "[PROXMOX_UPDATER] IP introuvable pour la VM (guest-agent indisponible), ignorée"
                            );
                            report.failure_count += 1;
                            if let Some(m) = metrics {
                                m.record_proxmox_update_failure();
                            }
                            report.outcomes.push(TargetOutcome {
                                target: format!("{} ({})", vm.name, vm.vmid),
                                kind: "vm".to_string(),
                                status: "unreachable".to_string(),
                                rebooted: false,
                                message: "No IPv4 address resolved".to_string(),
                            });
                            continue;
                        };

                        match ssh
                            .exec(
                                &ip,
                                config.ssh_port,
                                &config.root_password,
                                apt_upgrade_command(),
                            )
                            .await
                        {
                            Ok(out) if out.exit_code == 0 => {
                                let vm_needs_reboot = ssh
                                    .exec(
                                        &ip,
                                        config.ssh_port,
                                        &config.root_password,
                                        reboot_check_command(),
                                    )
                                    .await
                                    .map(|r| r.stdout.contains("REBOOT_REQUIRED"))
                                    .unwrap_or(false);

                                let mut rebooted = false;
                                if vm_needs_reboot {
                                    let _ = slack
                                        .send(&format!(
                                            "🔄 [Proxmox Updater] Redémarrage imminent de la VM `{}` (ID {}, IP `{}` sur `{}`)",
                                            vm.name, vm.vmid, ip, host
                                        ))
                                        .await;
                                    let _ = ssh
                                        .exec(
                                            &ip,
                                            config.ssh_port,
                                            &config.root_password,
                                            reboot_trigger_command(),
                                        )
                                        .await;
                                    let back_online = wait_for_ssh(
                                        ssh,
                                        &ip,
                                        config.ssh_port,
                                        &config.root_password,
                                        config.reboot_wait_timeout,
                                        config.reboot_poll_interval,
                                    )
                                    .await;
                                    rebooted = true;
                                    report.reboot_count += 1;
                                    if back_online {
                                        let _ = slack
                                            .send(&format!(
                                                "✅ [Proxmox Updater] VM `{}` (IP `{}`) de nouveau en ligne après redémarrage.",
                                                vm.name, ip
                                            ))
                                            .await;
                                    } else {
                                        let _ = slack
                                            .send(&format!(
                                                "⚠️ [Proxmox Updater] Timeout en attendant le retour SSH de la VM `{}` (IP `{}`).",
                                                vm.name, ip
                                            ))
                                            .await;
                                    }
                                }

                                report.success_count += 1;
                                if let Some(m) = metrics {
                                    m.record_proxmox_update_success();
                                }
                                state.completed_vms.insert(vm_key);
                                let _ = state.save(&config.state_file);
                                report.outcomes.push(TargetOutcome {
                                    target: format!("{} ({})", vm.name, ip),
                                    kind: "vm".to_string(),
                                    status: "succeeded".to_string(),
                                    rebooted,
                                    message: "Updated successfully".to_string(),
                                });
                            }
                            Ok(out) => {
                                error!(
                                    vm = %vm.name,
                                    ip = %ip,
                                    exit_code = out.exit_code,
                                    "[PROXMOX_UPDATER] Échec apt-get sur VM"
                                );
                                report.failure_count += 1;
                                if let Some(m) = metrics {
                                    m.record_proxmox_update_failure();
                                }
                                report.outcomes.push(TargetOutcome {
                                    target: format!("{} ({})", vm.name, ip),
                                    kind: "vm".to_string(),
                                    status: "failed".to_string(),
                                    rebooted: false,
                                    message: format!(
                                        "apt-get exit {}: {}",
                                        out.exit_code, out.stderr
                                    ),
                                });
                            }
                            Err(err) => {
                                warn!(vm = %vm.name, ip = %ip, error = %err, "[PROXMOX_UPDATER] VM injoignable en SSH, ignorée");
                                report.failure_count += 1;
                                if let Some(m) = metrics {
                                    m.record_proxmox_update_failure();
                                }
                                report.outcomes.push(TargetOutcome {
                                    target: format!("{} ({})", vm.name, ip),
                                    kind: "vm".to_string(),
                                    status: "unreachable".to_string(),
                                    rebooted: false,
                                    message: err.to_string(),
                                });
                            }
                        }
                    }
                }
            }
            Err(err) => {
                warn!(host = %host, error = %err, "[PROXMOX_UPDATER] API Proxmox inaccessible pour lister les VMs");
            }
        }

        // 3. Reboot hypervisor sequentially AFTER all its VMs have been processed
        let mut host_rebooted = false;
        if host_needs_reboot {
            let _ = slack
                .send(&format!(
                    "🔄 [Proxmox Updater] Redémarrage imminent de l'hyperviseur Proxmox `{}`",
                    host
                ))
                .await;
            let _ = ssh
                .exec(
                    host,
                    config.ssh_port,
                    &config.root_password,
                    reboot_trigger_command(),
                )
                .await;
            let back_online = wait_for_ssh(
                ssh,
                host,
                config.ssh_port,
                &config.root_password,
                config.reboot_wait_timeout,
                config.reboot_poll_interval,
            )
            .await;
            host_rebooted = true;
            report.reboot_count += 1;
            if back_online {
                let _ = slack
                    .send(&format!(
                        "✅ [Proxmox Updater] Hyperviseur Proxmox `{}` de nouveau en ligne après redémarrage.",
                        host
                    ))
                    .await;
            } else {
                let _ = slack
                    .send(&format!(
                        "⚠️ [Proxmox Updater] Timeout en attendant le retour SSH de l'hyperviseur `{}`.",
                        host
                    ))
                    .await;
            }
        }

        report.success_count += 1;
        if let Some(m) = metrics {
            m.record_proxmox_update_success();
        }
        state.completed_hosts.insert(host_key);
        let _ = state.save(&config.state_file);
        report.outcomes.push(TargetOutcome {
            target: host.clone(),
            kind: "hypervisor".to_string(),
            status: "succeeded".to_string(),
            rebooted: host_rebooted,
            message: "Updated successfully".to_string(),
        });
    }

    report.finished_at = Utc::now().to_rfc3339();
    if let Some(parent) = config.log_file.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    if let Ok(log_json) = serde_json::to_string_pretty(&report) {
        let _ = std::fs::write(&config.log_file, log_json);
    }

    let _ = slack
        .send(&format!(
            "📊 [Proxmox Updater] Fin du run ({}) : {} succès, {} échec(s), {} ignoré(s), {} redémarrage(s).",
            report.run_date,
            report.success_count,
            report.failure_count,
            report.skipped_count,
            report.reboot_count
        ))
        .await;

    Ok(report)
}

pub async fn run_from_env(metrics: Option<&MetricsStore>) -> Result<ProxmoxUpdateReport> {
    let config = load_config_from_env().await?;
    let api = ReqwestProxmoxApi::new()?;
    let ssh = OpenSshExecutor;
    let slack = WebhookSlackSender::new(config.slack_webhook_url.clone());
    run_daily_proxmox_update(&config, &api, &ssh, &slack, metrics).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct MockProxmoxApi {
        vms: Vec<ProxmoxVm>,
        ips: HashMap<u64, String>,
    }

    impl ProxmoxApi for MockProxmoxApi {
        fn authenticate<'a>(
            &'a self,
            _host: &'a str,
            _api_port: u16,
            _password: &'a str,
        ) -> BoxFuture<'a, Result<ProxmoxTicket>> {
            Box::pin(async move {
                Ok(ProxmoxTicket {
                    ticket: "PVE:mock".to_string(),
                    csrf_token: "csrf".to_string(),
                })
            })
        }

        fn list_nodes<'a>(
            &'a self,
            _host: &'a str,
            _api_port: u16,
            _ticket: &'a ProxmoxTicket,
        ) -> BoxFuture<'a, Result<Vec<String>>> {
            Box::pin(async move { Ok(vec!["pve1".to_string()]) })
        }

        fn list_vms<'a>(
            &'a self,
            _host: &'a str,
            _api_port: u16,
            _node: &'a str,
            _ticket: &'a ProxmoxTicket,
        ) -> BoxFuture<'a, Result<Vec<ProxmoxVm>>> {
            Box::pin(async move { Ok(self.vms.clone()) })
        }

        fn get_vm_ip<'a>(
            &'a self,
            _host: &'a str,
            _api_port: u16,
            _node: &'a str,
            vmid: u64,
            _ticket: &'a ProxmoxTicket,
        ) -> BoxFuture<'a, Result<Option<String>>> {
            Box::pin(async move { Ok(self.ips.get(&vmid).cloned()) })
        }
    }

    struct MockSshExecutor {
        unreachable_ips: HashSet<String>,
        reboot_required_ips: HashSet<String>,
        calls: Mutex<Vec<(String, String)>>,
    }

    impl SshExecutor for MockSshExecutor {
        fn exec<'a>(
            &'a self,
            host_ip: &'a str,
            _port: u16,
            _password: &'a str,
            command: &'a str,
        ) -> BoxFuture<'a, Result<SshOutput>> {
            Box::pin(async move {
                self.calls
                    .lock()
                    .unwrap()
                    .push((host_ip.to_string(), command.to_string()));
                if self.unreachable_ips.contains(host_ip) {
                    return Err(anyhow!("Connection timed out to {}", host_ip));
                }
                if command.contains("/var/run/reboot-required") {
                    let stdout = if self.reboot_required_ips.contains(host_ip) {
                        "REBOOT_REQUIRED\n".to_string()
                    } else {
                        "NO_REBOOT\n".to_string()
                    };
                    return Ok(SshOutput {
                        exit_code: 0,
                        stdout,
                        stderr: String::new(),
                    });
                }
                Ok(SshOutput {
                    exit_code: 0,
                    stdout: "ok".to_string(),
                    stderr: String::new(),
                })
            })
        }

        fn probe<'a>(
            &'a self,
            host_ip: &'a str,
            _port: u16,
            _password: &'a str,
        ) -> BoxFuture<'a, bool> {
            let reachable = !self.unreachable_ips.contains(host_ip);
            Box::pin(async move { reachable })
        }
    }

    struct MockSlackSender {
        messages: Mutex<Vec<String>>,
    }

    impl SlackSender for MockSlackSender {
        fn send<'a>(&'a self, message: &'a str) -> BoxFuture<'a, Result<()>> {
            self.messages.lock().unwrap().push(message.to_string());
            Box::pin(async move { Ok(()) })
        }
    }

    #[test]
    fn test_parse_vault_password_payload() {
        assert_eq!(
            parse_vault_password_payload(r#"{"data":{"data":{"password":"s3cr3t"}}}"#),
            Some("s3cr3t".to_string())
        );
        assert_eq!(
            parse_vault_password_payload("plain-pass\n"),
            Some("plain-pass".to_string())
        );
        assert_eq!(parse_vault_password_payload("   "), None);
    }

    #[test]
    fn test_extract_first_ipv4_from_agent_response() {
        let payload = serde_json::json!({
            "data": {
                "result": [
                    {
                        "name": "lo",
                        "ip-addresses": [{ "ip-address-type": "ipv4", "ip-address": "127.0.0.1" }]
                    },
                    {
                        "name": "eth0",
                        "ip-addresses": [
                            { "ip-address-type": "ipv6", "ip-address": "fe80::1" },
                            { "ip-address-type": "ipv4", "ip-address": "192.168.0.120" }
                        ]
                    }
                ]
            }
        });
        assert_eq!(
            extract_first_ipv4_from_agent_response(&payload),
            Some("192.168.0.120".to_string())
        );
    }

    #[tokio::test]
    async fn test_daily_update_includes_video_only_vms_and_sequential_reboots() {
        let tmp = std::env::temp_dir();
        let state_file = tmp.join(format!("amaraki-pve-state-{}.json", uuid::Uuid::new_v4()));
        let log_file = tmp.join(format!("amaraki-pve-log-{}.json", uuid::Uuid::new_v4()));

        let config = ProxmoxUpdateConfig {
            hosts: vec!["192.168.0.50".to_string(), "192.168.0.55".to_string()],
            api_port: 8006,
            ssh_port: 22,
            root_password: "test-password".to_string(),
            slack_webhook_url: None,
            state_file: state_file.clone(),
            log_file: log_file.clone(),
            reboot_wait_timeout: Duration::from_millis(200),
            reboot_poll_interval: Duration::from_millis(10),
            vm_ip_overrides: HashMap::new(),
        };

        let api = MockProxmoxApi {
            vms: vec![
                ProxmoxVm {
                    vmid: 101,
                    name: "k-vitesse-video".to_string(),
                    status: "running".to_string(),
                    tags: Some("video-only".to_string()),
                },
                ProxmoxVm {
                    vmid: 102,
                    name: "unreachable-vm".to_string(),
                    status: "running".to_string(),
                    tags: None,
                },
            ],
            ips: HashMap::from([
                (101, "192.168.0.101".to_string()),
                (102, "192.168.0.102".to_string()),
            ]),
        };

        let ssh = MockSshExecutor {
            unreachable_ips: HashSet::from(["192.168.0.102".to_string()]),
            reboot_required_ips: HashSet::from([
                "192.168.0.101".to_string(),
                "192.168.0.50".to_string(),
            ]),
            calls: Mutex::new(Vec::new()),
        };
        let slack = MockSlackSender {
            messages: Mutex::new(Vec::new()),
        };
        let metrics = MetricsStore::new();

        let report = run_daily_proxmox_update(&config, &api, &ssh, &slack, Some(&metrics))
            .await
            .expect("update run should succeed");

        // 2 hypervisors + 2 VMs on first host + 2 VMs on second host (same mock API) = 4 successes, 2 unreachable
        assert_eq!(report.success_count, 4);
        assert_eq!(report.failure_count, 2);
        assert!(report.reboot_count >= 2);

        let msgs = slack.messages.lock().unwrap();
        assert!(msgs
            .iter()
            .any(|m| m.contains("Redémarrage imminent de la VM `k-vitesse-video`")));
        assert!(msgs
            .iter()
            .any(|m| m.contains("de nouveau en ligne après redémarrage")));
        assert!(msgs
            .iter()
            .any(|m| m.contains("Redémarrage imminent de l'hyperviseur Proxmox `192.168.0.50`")));
        assert!(msgs.iter().any(|m| m.contains("Fin du run")));
        drop(msgs);

        // Verify Prometheus counters incremented
        let prom = metrics.to_prometheus_text("amaraki").await;
        assert!(prom.contains("amr_proxmox_update_success_total 4"));
        assert!(prom.contains("amr_proxmox_update_failure_total 2"));

        // Second run on same day skips already-completed hosts (idempotency)
        let report2 = run_daily_proxmox_update(&config, &api, &ssh, &slack, None)
            .await
            .expect("idempotent run should succeed");
        assert_eq!(report2.skipped_count, 2);
        assert_eq!(report2.success_count, 0);

        let _ = std::fs::remove_file(state_file);
        let _ = std::fs::remove_file(log_file);
    }
}
