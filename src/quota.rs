use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;
use tracing::{debug, warn};

const DEFAULT_OPENOBSERVE_URL: &str =
    "http://o2-openobserve-router.openobserve.svc.cluster.local:5080/api/default";
const DEFAULT_ACCOUNTS: [&str; 9] = [
    "ai1@zacharie.org",
    "ai2@zacharie.org",
    "ai3@zacharie.org",
    "ai4@zacharie.org",
    "ai5@zacharie.org",
    "ai6@zacharie.org",
    "ai7@zacharie.org",
    "joseph.zacharie.ai3@gmail.com",
    "alice.zachaire.lapirate@gmail.com",
];
const DEFAULT_QUOTA_5H_TOKENS: u64 = 5_000_000;
const DEFAULT_QUOTA_24H_TOKENS: u64 = 20_000_000;
const DEFAULT_TIMEOUT_MS: u64 = 5_000;
const DEFAULT_QUOTA_CACHE_PATH: &str = "/mnt/antigravity-auth/.quota-cache.json";
const LOW_THRESHOLD_PERCENT: f64 = 75.0;
const SATURATED_THRESHOLD_PERCENT: f64 = 95.0;

#[derive(Debug, Clone)]
pub struct QuotaConfig {
    pub openobserve_url: String,
    pub openobserve_auth: Option<String>,
    pub accounts: Vec<String>,
    pub quota_5h_tokens: u64,
    pub quota_24h_tokens: u64,
    pub timeout: Duration,
    pub quota_cache_path: Option<String>,
    pub user_map: HashMap<String, String>,
}

impl QuotaConfig {
    pub fn from_env() -> Self {
        let openobserve_url = std::env::var("OPENOBSERVE_URL")
            .ok()
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_OPENOBSERVE_URL.to_string());

        let openobserve_auth = std::env::var("OPENOBSERVE_AUTH")
            .or_else(|_| std::env::var("OPENOBSERVE_AUTH_HEADER"))
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        let accounts = std::env::var("ANTIGRAVITY_ACCOUNTS")
            .ok()
            .map(|raw| {
                raw.split(',')
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .filter(|list| !list.is_empty())
            .unwrap_or_else(|| DEFAULT_ACCOUNTS.iter().map(|s| (*s).to_string()).collect());

        let quota_5h_tokens = std::env::var("ANTIGRAVITY_QUOTA_5H_TOKENS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_QUOTA_5H_TOKENS);

        let quota_24h_tokens = std::env::var("ANTIGRAVITY_QUOTA_24H_TOKENS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_QUOTA_24H_TOKENS);

        let timeout_ms = std::env::var("OPENOBSERVE_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_TIMEOUT_MS);

        let quota_cache_path = std::env::var("ANTIGRAVITY_QUOTA_CACHE_PATH")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| Some(DEFAULT_QUOTA_CACHE_PATH.to_string()));

        let user_map = parse_user_map(
            std::env::var("ANTIGRAVITY_USER_MAP")
                .ok()
                .as_deref()
                .unwrap_or(""),
        );

        Self {
            openobserve_url,
            openobserve_auth,
            accounts,
            quota_5h_tokens,
            quota_24h_tokens,
            timeout: Duration::from_millis(timeout_ms),
            quota_cache_path,
            user_map,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WindowUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub used_tokens: u64,
    pub quota_tokens: u64,
    pub remaining_tokens: u64,
    pub usage_percent: f64,
    pub calls: u64,
}

impl WindowUsage {
    fn from_raw(raw: &RawUsage, quota_tokens: u64) -> Self {
        let used_tokens = raw.input_tokens.saturating_add(raw.output_tokens);
        let remaining_tokens = quota_tokens.saturating_sub(used_tokens);
        let usage_percent = compute_usage_percent(used_tokens, quota_tokens);
        Self {
            input_tokens: raw.input_tokens,
            output_tokens: raw.output_tokens,
            cache_read_tokens: raw.cache_read_tokens,
            used_tokens,
            quota_tokens,
            remaining_tokens,
            usage_percent,
            calls: raw.calls,
        }
    }

    fn unknown(quota_tokens: u64) -> Self {
        Self {
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            used_tokens: 0,
            quota_tokens,
            remaining_tokens: quota_tokens,
            usage_percent: 0.0,
            calls: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GoogleQuotaGroup {
    pub name: String,
    pub remaining_percent: f64,
    #[serde(default)]
    pub reset_time: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GoogleQuotaSnapshot {
    pub remaining_percent: f64,
    #[serde(default)]
    pub reset_time: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub groups: Vec<GoogleQuotaGroup>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct GoogleQuotaCacheFile {
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    accounts: HashMap<String, GoogleQuotaSnapshot>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct ReauthMarker {
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    detected_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AccountQuota {
    pub email: String,
    pub role: String,
    pub status: String,
    pub usage_percent: f64,
    pub used_tokens_5h: u64,
    pub remaining_tokens_5h: u64,
    pub usage_percent_5h: f64,
    pub used_tokens_24h: u64,
    pub remaining_tokens_24h: u64,
    pub usage_percent_24h: f64,
    pub window_5h: WindowUsage,
    pub window_24h: WindowUsage,
    pub recent_429_errors: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_quota: Option<GoogleQuotaSnapshot>,
    #[serde(default)]
    pub needs_reauth: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reauth_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reauth_detected_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuotaLimits {
    pub quota_5h_tokens: u64,
    pub quota_24h_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AntigravityQuotaResponse {
    pub telemetry_available: bool,
    pub status: String,
    pub can_launch: bool,
    pub recommended_account: Option<String>,
    pub recommended_role: Option<String>,
    pub accounts: Vec<AccountQuota>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reauth_required_accounts: Vec<String>,
    pub limits: QuotaLimits,
    pub checked_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct RawUsage {
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    calls: u64,
}

#[derive(Debug, Serialize)]
struct OpenObserveSearchRequest<'a> {
    query: OpenObserveSqlQuery<'a>,
}

#[derive(Debug, Serialize)]
struct OpenObserveSqlQuery<'a> {
    sql: &'a str,
    start_time: i64,
    end_time: i64,
    from: u64,
    size: u64,
}

#[derive(Debug, Deserialize)]
struct OpenObserveSearchResponse {
    #[serde(default)]
    hits: Vec<serde_json::Value>,
}

#[derive(Clone)]
pub struct AntigravityQuotaClient {
    config: QuotaConfig,
    http: reqwest::Client,
}

impl AntigravityQuotaClient {
    pub fn from_env() -> Self {
        Self::with_config(QuotaConfig::from_env())
    }

    pub fn with_config(config: QuotaConfig) -> Self {
        let http = reqwest::Client::builder()
            .timeout(config.timeout)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self { config, http }
    }

    pub async fn fetch_quota(&self) -> AntigravityQuotaResponse {
        let now = Utc::now();
        let now_us = now.timestamp_micros();
        let start_5h_us = now_us - 5 * 3600 * 1_000_000;
        let start_24h_us = now_us - 24 * 3600 * 1_000_000;
        let checked_at = now.to_rfc3339();

        let sql_usage = r#"SELECT "user", COUNT(*) AS calls, COALESCE(SUM(input_tokens), 0) AS input_tokens, COALESCE(SUM(output_tokens), 0) AS output_tokens, COALESCE(SUM(cache_read_tokens), 0) AS cache_read_tokens FROM antigravity_llm_usage WHERE event = 'post_invocation' GROUP BY "user""#;
        let sql_events_429 = r#"SELECT "user", COUNT(*) AS rate_limit_errors FROM antigravity_events WHERE (error LIKE '%429%' OR LOWER(error) LIKE '%resource_exhausted%' OR LOWER(error) LIKE '%rate_limit%' OR LOWER(error) LIKE '%quota%') GROUP BY "user""#;
        let sql_tools_429 = r#"SELECT "user", COUNT(*) AS rate_limit_errors FROM antigravity_tool_calls WHERE (error LIKE '%429%' OR LOWER(error) LIKE '%resource_exhausted%' OR LOWER(error) LIKE '%rate_limit%' OR LOWER(error) LIKE '%quota%') GROUP BY "user""#;

        let google_cache = self.read_google_quota_cache();

        let (res_5h, res_24h, res_events_429, res_tools_429) = tokio::join!(
            self.query_sql(sql_usage, start_5h_us, now_us),
            self.query_sql(sql_usage, start_24h_us, now_us),
            self.query_sql(sql_events_429, start_5h_us, now_us),
            self.query_sql(sql_tools_429, start_5h_us, now_us),
        );

        let mut openobserve_ok = true;
        let hits_5h = match res_5h {
            Ok(hits) => hits,
            Err(err) => {
                warn!("[QUOTA] OpenObserve 5h query failed: {}", err);
                if google_cache.accounts.is_empty() {
                    return self.degraded_response(checked_at, err);
                }
                openobserve_ok = false;
                vec![]
            }
        };

        let hits_24h = if openobserve_ok {
            match res_24h {
                Ok(hits) => hits,
                Err(err) => {
                    warn!("[QUOTA] OpenObserve 24h query failed: {}", err);
                    if google_cache.accounts.is_empty() {
                        return self.degraded_response(checked_at, err);
                    }
                    vec![]
                }
            }
        } else {
            vec![]
        };

        let primary_account = self.config.accounts.first().map(String::as_str);
        let usage_5h_map = remap_usage_map(
            parse_usage_hits(&hits_5h),
            &self.config.user_map,
            primary_account,
        );
        let usage_24h_map = remap_usage_map(
            parse_usage_hits(&hits_24h),
            &self.config.user_map,
            primary_account,
        );

        let mut errors_429_map: HashMap<String, u64> = HashMap::new();
        match res_events_429 {
            Ok(hits) => merge_error_hits(&mut errors_429_map, &hits),
            Err(err) => debug!(
                "[QUOTA] antigravity_events 429 query skipped/failed: {}",
                err
            ),
        }
        match res_tools_429 {
            Ok(hits) => merge_error_hits(&mut errors_429_map, &hits),
            Err(err) => debug!(
                "[QUOTA] antigravity_tool_calls 429 query skipped/failed: {}",
                err
            ),
        }
        let errors_429_map =
            remap_error_map(errors_429_map, &self.config.user_map, primary_account);

        let mut accounts = Vec::with_capacity(self.config.accounts.len());
        for (idx, email) in self.config.accounts.iter().enumerate() {
            let role = if idx == 0 { "primary" } else { "fallback" }.to_string();
            let raw_5h = usage_5h_map.get(email).cloned().unwrap_or_default();
            let raw_24h = usage_24h_map.get(email).cloned().unwrap_or_default();
            let recent_429_errors = *errors_429_map.get(email).unwrap_or(&0);

            let window_5h = WindowUsage::from_raw(&raw_5h, self.config.quota_5h_tokens);
            let window_24h = WindowUsage::from_raw(&raw_24h, self.config.quota_24h_tokens);
            let mut google_quota = google_cache.accounts.get(email).cloned();
            if let Some(ref mut gq) = google_quota {
                if gq.updated_at.is_none() {
                    gq.updated_at = google_cache.updated_at.clone();
                }
            }
            let oo_usage_percent = window_5h.usage_percent.max(window_24h.usage_percent);
            let google_used_percent = google_quota
                .as_ref()
                .map(|gq| {
                    ((100.0 - gq.remaining_percent).clamp(0.0, 100.0) * 100.0).round() / 100.0
                })
                .unwrap_or(0.0);
            let usage_percent = oo_usage_percent.max(google_used_percent);

            let google_saturated = google_quota
                .as_ref()
                .map(|gq| gq.remaining_percent <= 0.0)
                .unwrap_or(false);

            let reauth = self.read_reauth_marker(email);
            let needs_reauth = reauth.is_some();
            let reauth_reason = reauth.as_ref().and_then(|m| m.reason.clone());
            let reauth_detected_at = reauth.as_ref().and_then(|m| m.detected_at.clone());

            let status = if needs_reauth {
                "REAUTH_REQUIRED"
            } else if google_saturated
                || recent_429_errors > 0
                || usage_percent >= SATURATED_THRESHOLD_PERCENT
            {
                "SATURATED"
            } else if usage_percent >= LOW_THRESHOLD_PERCENT {
                "LOW"
            } else {
                "OK"
            }
            .to_string();

            accounts.push(AccountQuota {
                email: email.clone(),
                role,
                status,
                usage_percent,
                used_tokens_5h: window_5h.used_tokens,
                remaining_tokens_5h: window_5h.remaining_tokens,
                usage_percent_5h: window_5h.usage_percent,
                used_tokens_24h: window_24h.used_tokens,
                remaining_tokens_24h: window_24h.remaining_tokens,
                usage_percent_24h: window_24h.usage_percent,
                window_5h,
                window_24h,
                recent_429_errors,
                google_quota,
                needs_reauth,
                reauth_reason,
                reauth_detected_at,
            });
        }

        let reauth_required_accounts: Vec<String> = accounts
            .iter()
            .filter(|a| a.needs_reauth)
            .map(|a| a.email.clone())
            .collect();

        let recommended = accounts
            .iter()
            .filter(|a| a.status != "SATURATED" && !a.needs_reauth)
            .min_by_key(|a| {
                let status_rank = if a.status == "OK" { 0 } else { 1 };
                let role_rank = if a.role == "primary" { 0 } else { 1 };
                (status_rank, role_rank)
            });

        let can_launch = recommended.is_some();
        let recommended_account = recommended.map(|a| a.email.clone());
        let recommended_role = recommended.map(|a| a.role.clone());

        let global_status = if !can_launch {
            "SATURATED"
        } else if accounts.iter().any(|a| a.status == "OK") {
            if accounts.first().map(|a| a.status == "OK").unwrap_or(false) {
                "OK"
            } else {
                "LOW"
            }
        } else {
            "LOW"
        }
        .to_string();

        AntigravityQuotaResponse {
            telemetry_available: true,
            status: global_status,
            can_launch,
            recommended_account,
            recommended_role,
            accounts,
            reauth_required_accounts,
            limits: QuotaLimits {
                quota_5h_tokens: self.config.quota_5h_tokens,
                quota_24h_tokens: self.config.quota_24h_tokens,
            },
            checked_at,
            error: None,
        }
    }

    async fn query_sql(
        &self,
        sql: &str,
        start_time: i64,
        end_time: i64,
    ) -> Result<Vec<serde_json::Value>, String> {
        let url = format!("{}/_search?type=logs", self.config.openobserve_url);
        let payload = OpenObserveSearchRequest {
            query: OpenObserveSqlQuery {
                sql,
                start_time,
                end_time,
                from: 0,
                size: 100,
            },
        };

        let mut req = self.http.post(&url).json(&payload);
        if let Some(ref auth) = self.config.openobserve_auth {
            req = req.header(reqwest::header::AUTHORIZATION, auth);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| sanitize_error_message(&format!("OpenObserve request error: {}", e)))?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let snippet: String = body.chars().take(160).collect();
            return Err(sanitize_error_message(&format!(
                "OpenObserve HTTP {}: {}",
                status.as_u16(),
                snippet
            )));
        }

        let parsed: OpenObserveSearchResponse = resp
            .json()
            .await
            .map_err(|e| sanitize_error_message(&format!("OpenObserve JSON parse error: {}", e)))?;

        Ok(parsed.hits)
    }

    fn read_google_quota_cache(&self) -> GoogleQuotaCacheFile {
        let Some(ref path) = self.config.quota_cache_path else {
            return GoogleQuotaCacheFile::default();
        };
        let Ok(raw) = std::fs::read_to_string(path) else {
            return GoogleQuotaCacheFile::default();
        };
        serde_json::from_str::<GoogleQuotaCacheFile>(&raw).unwrap_or_default()
    }

    fn read_reauth_marker(&self, email: &str) -> Option<ReauthMarker> {
        let base_dir = self
            .config
            .quota_cache_path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).parent())
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("/mnt/antigravity-auth"));
        let acc_dir = base_dir.join(email);
        let marker_path = acc_dir.join(".reauth-required");
        let marker_meta = std::fs::metadata(&marker_path).ok()?;
        let marker_mtime = marker_meta.modified().ok();

        if let Some(m_time) = marker_mtime {
            for sub in ["antigravity-cli", "keyrings"] {
                let sub_dir = acc_dir.join(sub);
                if has_newer_file(&sub_dir, m_time) {
                    let _ = std::fs::remove_file(&marker_path);
                    return None;
                }
            }
        }

        let raw = std::fs::read_to_string(&marker_path).unwrap_or_default();
        let parsed = serde_json::from_str::<ReauthMarker>(&raw).unwrap_or_default();
        Some(ReauthMarker {
            reason: parsed
                .reason
                .or_else(|| Some("Authentification OAuth requise".to_string())),
            detected_at: parsed.detected_at,
        })
    }

    fn degraded_response(&self, checked_at: String, error: String) -> AntigravityQuotaResponse {
        let accounts = self
            .config
            .accounts
            .iter()
            .enumerate()
            .map(|(idx, email)| {
                let role = if idx == 0 { "primary" } else { "fallback" }.to_string();
                let window_5h = WindowUsage::unknown(self.config.quota_5h_tokens);
                let window_24h = WindowUsage::unknown(self.config.quota_24h_tokens);
                let reauth = self.read_reauth_marker(email);
                let needs_reauth = reauth.is_some();
                AccountQuota {
                    email: email.clone(),
                    role,
                    status: if needs_reauth {
                        "REAUTH_REQUIRED".to_string()
                    } else {
                        "UNKNOWN".to_string()
                    },
                    usage_percent: 0.0,
                    used_tokens_5h: 0,
                    remaining_tokens_5h: self.config.quota_5h_tokens,
                    usage_percent_5h: 0.0,
                    used_tokens_24h: 0,
                    remaining_tokens_24h: self.config.quota_24h_tokens,
                    usage_percent_24h: 0.0,
                    window_5h,
                    window_24h,
                    recent_429_errors: 0,
                    google_quota: None,
                    needs_reauth,
                    reauth_reason: reauth.as_ref().and_then(|m| m.reason.clone()),
                    reauth_detected_at: reauth.as_ref().and_then(|m| m.detected_at.clone()),
                }
            })
            .collect::<Vec<_>>();

        let reauth_required_accounts: Vec<String> = accounts
            .iter()
            .filter(|a| a.needs_reauth)
            .map(|a| a.email.clone())
            .collect();

        let recommended = accounts.iter().find(|a| !a.needs_reauth);
        let recommended_account = recommended.map(|a| a.email.clone());
        let recommended_role = recommended.map(|a| a.role.clone());

        AntigravityQuotaResponse {
            telemetry_available: false,
            status: "UNKNOWN".to_string(),
            can_launch: recommended.is_some(),
            recommended_account,
            recommended_role,
            accounts,
            reauth_required_accounts,
            limits: QuotaLimits {
                quota_5h_tokens: self.config.quota_5h_tokens,
                quota_24h_tokens: self.config.quota_24h_tokens,
            },
            checked_at,
            error: Some(error),
        }
    }
}

fn has_newer_file(dir: &std::path::Path, since: std::time::SystemTime) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if has_newer_file(&path, since) {
                return true;
            }
        } else if let Ok(meta) = entry.metadata() {
            if let Ok(modified) = meta.modified() {
                if modified > since {
                    return true;
                }
            }
        }
    }
    false
}

pub fn fallback_threshold_percent_from_env() -> f64 {
    if let Ok(raw) = std::env::var("ANTIGRAVITY_FALLBACK_THRESHOLD_PERCENT") {
        if let Ok(val) = raw.trim().parse::<f64>() {
            if val.is_finite() && (0.0..=100.0).contains(&val) {
                return val;
            }
        }
    }
    if let Ok(raw) = std::env::var("ANTIGRAVITY_FALLBACK_THRESHOLD_FRACTION") {
        if let Ok(val) = raw.trim().parse::<f64>() {
            if val.is_finite() && (0.0..=1.0).contains(&val) {
                return val * 100.0;
            }
        }
    }
    85.0
}

pub fn evaluate_quota_fallback_with_threshold(
    quota: &AntigravityQuotaResponse,
    threshold_percent: f64,
) -> Option<String> {
    if !quota.can_launch {
        return Some("all_antigravity_accounts_saturated".to_string());
    }
    if !quota.telemetry_available {
        return None;
    }
    if let Some(ref rec_email) = quota.recommended_account {
        if let Some(acc) = quota.accounts.iter().find(|a| &a.email == rec_email) {
            if acc.usage_percent >= threshold_percent {
                return Some(format!(
                    "recommended_account_usage_{:.1}%_gte_{:.1}%",
                    acc.usage_percent, threshold_percent
                ));
            }
        }
    }
    None
}

fn compute_usage_percent(used_tokens: u64, quota_tokens: u64) -> f64 {
    if quota_tokens == 0 {
        return 0.0;
    }
    let raw = (used_tokens as f64 / quota_tokens as f64) * 100.0;
    let clamped = raw.clamp(0.0, 100.0);
    (clamped * 100.0).round() / 100.0
}

fn extract_user_key(hit: &serde_json::Value) -> Option<String> {
    hit.get("user")
        .or_else(|| hit.get("user_email"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
}

fn extract_u64(hit: &serde_json::Value, key: &str) -> u64 {
    match hit.get(key) {
        Some(v) => {
            if let Some(u) = v.as_u64() {
                u
            } else if let Some(i) = v.as_i64() {
                u64::try_from(i).unwrap_or(0)
            } else if let Some(f) = v.as_f64() {
                if f.is_finite() && f > 0.0 {
                    f.round() as u64
                } else {
                    0
                }
            } else {
                0
            }
        }
        None => 0,
    }
}

fn parse_user_map(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in raw.split(',') {
        if let Some((k, v)) = pair.split_once('=') {
            let key = k.trim().to_lowercase();
            let val = v.trim().to_lowercase();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

fn resolve_mapped_account(
    user_key: &str,
    user_map: &HashMap<String, String>,
    primary_account: Option<&str>,
) -> String {
    if let Some(mapped) = user_map.get(user_key) {
        return mapped.clone();
    }
    if !user_key.contains('@') {
        if let Some(primary) = primary_account {
            return primary.to_string();
        }
    }
    user_key.to_string()
}

fn remap_usage_map(
    raw_map: HashMap<String, RawUsage>,
    user_map: &HashMap<String, String>,
    primary_account: Option<&str>,
) -> HashMap<String, RawUsage> {
    let mut remapped = HashMap::new();
    for (user, usage) in raw_map {
        let target = resolve_mapped_account(&user, user_map, primary_account);
        let entry = remapped.entry(target).or_insert_with(RawUsage::default);
        entry.input_tokens = entry.input_tokens.saturating_add(usage.input_tokens);
        entry.output_tokens = entry.output_tokens.saturating_add(usage.output_tokens);
        entry.cache_read_tokens = entry
            .cache_read_tokens
            .saturating_add(usage.cache_read_tokens);
        entry.calls = entry.calls.saturating_add(usage.calls);
    }
    remapped
}

fn remap_error_map(
    raw_map: HashMap<String, u64>,
    user_map: &HashMap<String, String>,
    primary_account: Option<&str>,
) -> HashMap<String, u64> {
    let mut remapped = HashMap::new();
    for (user, count) in raw_map {
        let target = resolve_mapped_account(&user, user_map, primary_account);
        let entry = remapped.entry(target).or_insert(0u64);
        *entry = entry.saturating_add(count);
    }
    remapped
}

fn parse_usage_hits(hits: &[serde_json::Value]) -> HashMap<String, RawUsage> {
    let mut map = HashMap::new();
    for hit in hits {
        if let Some(user) = extract_user_key(hit) {
            let entry = map.entry(user).or_insert_with(RawUsage::default);
            entry.input_tokens = entry
                .input_tokens
                .saturating_add(extract_u64(hit, "input_tokens"));
            entry.output_tokens = entry
                .output_tokens
                .saturating_add(extract_u64(hit, "output_tokens"));
            entry.cache_read_tokens = entry
                .cache_read_tokens
                .saturating_add(extract_u64(hit, "cache_read_tokens"));
            entry.calls = entry.calls.saturating_add(extract_u64(hit, "calls"));
        }
    }
    map
}

fn merge_error_hits(target: &mut HashMap<String, u64>, hits: &[serde_json::Value]) {
    for hit in hits {
        if let Some(user) = extract_user_key(hit) {
            let count = extract_u64(hit, "rate_limit_errors");
            let entry = target.entry(user).or_insert(0);
            *entry = entry.saturating_add(count);
        }
    }
}

fn sanitize_error_message(msg: &str) -> String {
    // Strip any embedded credentials or URLs from reqwest error strings
    let mut sanitized = msg.to_string();
    if let Some(idx) = sanitized.find("for url (") {
        sanitized.truncate(idx);
        sanitized = sanitized.trim().to_string();
    }
    sanitized
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
    use std::sync::Arc;

    #[derive(Clone)]
    struct MockO2State {
        status: StatusCode,
        usage_5h: Vec<serde_json::Value>,
        usage_24h: Vec<serde_json::Value>,
        events_429: Vec<serde_json::Value>,
        tools_429: Vec<serde_json::Value>,
    }

    async fn mock_o2_search(
        State(state): State<Arc<MockO2State>>,
        Json(body): Json<serde_json::Value>,
    ) -> (StatusCode, Json<serde_json::Value>) {
        if state.status != StatusCode::OK {
            return (
                state.status,
                Json(
                    serde_json::json!({ "code": state.status.as_u16(), "message": "upstream failure" }),
                ),
            );
        }

        let sql = body["query"]["sql"].as_str().unwrap_or("");
        let start_time = body["query"]["start_time"].as_i64().unwrap_or(0);
        let end_time = body["query"]["end_time"].as_i64().unwrap_or(0);
        let window_us = end_time - start_time;

        let hits = if sql.contains("antigravity_events") {
            state.events_429.clone()
        } else if sql.contains("antigravity_tool_calls") {
            state.tools_429.clone()
        } else if window_us <= 6 * 3600 * 1_000_000 {
            state.usage_5h.clone()
        } else {
            state.usage_24h.clone()
        };

        (StatusCode::OK, Json(serde_json::json!({ "hits": hits })))
    }

    async fn spawn_mock_o2(state: MockO2State) -> String {
        let app = Router::new()
            .route("/_search", post(mock_o2_search))
            .with_state(Arc::new(state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{}", addr)
    }

    fn test_config(url: String) -> QuotaConfig {
        QuotaConfig {
            openobserve_url: url,
            openobserve_auth: Some("Basic c2VjcmV0LXRva2Vu".to_string()),
            accounts: vec![
                "joseph.zacharie.ai3@gmail.com".to_string(),
                "joseph.zacharie@gmail.com".to_string(),
            ],
            quota_5h_tokens: 1_000_000,
            quota_24h_tokens: 4_000_000,
            timeout: Duration::from_secs(2),
            quota_cache_path: None,
            user_map: HashMap::new(),
        }
    }

    #[tokio::test]
    async fn test_quota_remaps_os_username_to_primary_or_mapped_account() {
        let url = spawn_mock_o2(MockO2State {
            status: StatusCode::OK,
            usage_5h: vec![
                serde_json::json!({
                    "user": "josep",
                    "calls": 10,
                    "input_tokens": 200_000,
                    "output_tokens": 50_000,
                    "cache_read_tokens": 100_000
                }),
                serde_json::json!({
                    "user": "altuser",
                    "calls": 2,
                    "input_tokens": 40_000,
                    "output_tokens": 10_000,
                    "cache_read_tokens": 0
                }),
            ],
            usage_24h: vec![],
            events_429: vec![serde_json::json!({
                "user": "josep",
                "rate_limit_errors": 1
            })],
            tools_429: vec![],
        })
        .await;

        let mut cfg = test_config(url);
        cfg.user_map = parse_user_map("altuser=joseph.zacharie@gmail.com");
        let client = AntigravityQuotaClient::with_config(cfg);
        let resp = client.fetch_quota().await;

        assert_eq!(resp.accounts[0].used_tokens_5h, 250_000);
        assert_eq!(resp.accounts[0].window_5h.calls, 10);
        assert_eq!(resp.accounts[0].recent_429_errors, 1);
        assert_eq!(resp.accounts[1].used_tokens_5h, 50_000);
        assert_eq!(resp.accounts[1].window_5h.calls, 2);
    }

    #[tokio::test]
    async fn test_quota_happy_path_primary_ok() {
        let url = spawn_mock_o2(MockO2State {
            status: StatusCode::OK,
            usage_5h: vec![
                serde_json::json!({
                    "user": "joseph.zacharie.ai3@gmail.com",
                    "calls": 12,
                    "input_tokens": 150_000,
                    "output_tokens": 50_000,
                    "cache_read_tokens": 300_000
                }),
                serde_json::json!({
                    "user": "joseph.zacharie@gmail.com",
                    "calls": 3,
                    "input_tokens": 40_000,
                    "output_tokens": 10_000,
                    "cache_read_tokens": 0
                }),
            ],
            usage_24h: vec![serde_json::json!({
                "user": "joseph.zacharie.ai3@gmail.com",
                "calls": 40,
                "input_tokens": 700_000,
                "output_tokens": 100_000,
                "cache_read_tokens": 900_000
            })],
            events_429: vec![],
            tools_429: vec![],
        })
        .await;

        let client = AntigravityQuotaClient::with_config(test_config(url));
        let resp = client.fetch_quota().await;

        assert!(resp.telemetry_available);
        assert_eq!(resp.status, "OK");
        assert!(resp.can_launch);
        assert_eq!(
            resp.recommended_account.as_deref(),
            Some("joseph.zacharie.ai3@gmail.com")
        );
        assert_eq!(resp.recommended_role.as_deref(), Some("primary"));
        assert_eq!(resp.accounts.len(), 2);

        let primary = &resp.accounts[0];
        assert_eq!(primary.role, "primary");
        assert_eq!(primary.status, "OK");
        assert_eq!(primary.used_tokens_5h, 200_000);
        assert_eq!(primary.remaining_tokens_5h, 800_000);
        assert_eq!(primary.usage_percent_5h, 20.0);
        assert_eq!(primary.used_tokens_24h, 800_000);
        assert_eq!(primary.remaining_tokens_24h, 3_200_000);
        assert_eq!(primary.usage_percent_24h, 20.0);
        assert_eq!(primary.recent_429_errors, 0);
        assert!(resp.error.is_none());
    }

    #[tokio::test]
    async fn test_quota_primary_saturated_recommends_fallback() {
        let url = spawn_mock_o2(MockO2State {
            status: StatusCode::OK,
            usage_5h: vec![serde_json::json!({
                "user": "joseph.zacharie.ai3@gmail.com",
                "calls": 50,
                "input_tokens": 400_000,
                "output_tokens": 100_000,
                "cache_read_tokens": 0
            })],
            usage_24h: vec![],
            events_429: vec![serde_json::json!({
                "user": "joseph.zacharie.ai3@gmail.com",
                "rate_limit_errors": 2
            })],
            tools_429: vec![serde_json::json!({
                "user": "joseph.zacharie.ai3@gmail.com",
                "rate_limit_errors": 1
            })],
        })
        .await;

        let client = AntigravityQuotaClient::with_config(test_config(url));
        let resp = client.fetch_quota().await;

        assert!(resp.telemetry_available);
        assert_eq!(resp.accounts[0].status, "SATURATED");
        assert_eq!(resp.accounts[0].recent_429_errors, 3);
        assert_eq!(resp.accounts[1].status, "OK");
        assert!(resp.can_launch);
        assert_eq!(
            resp.recommended_account.as_deref(),
            Some("joseph.zacharie@gmail.com")
        );
        assert_eq!(resp.recommended_role.as_deref(), Some("fallback"));
    }

    #[tokio::test]
    async fn test_quota_both_saturated_blocks_launch() {
        let url = spawn_mock_o2(MockO2State {
            status: StatusCode::OK,
            usage_5h: vec![
                serde_json::json!({
                    "user": "joseph.zacharie.ai3@gmail.com",
                    "calls": 100,
                    "input_tokens": 960_000,
                    "output_tokens": 40_000,
                    "cache_read_tokens": 0
                }),
                serde_json::json!({
                    "user": "joseph.zacharie@gmail.com",
                    "calls": 100,
                    "input_tokens": 950_000,
                    "output_tokens": 0,
                    "cache_read_tokens": 0
                }),
            ],
            usage_24h: vec![],
            events_429: vec![],
            tools_429: vec![],
        })
        .await;

        let client = AntigravityQuotaClient::with_config(test_config(url));
        let resp = client.fetch_quota().await;

        assert!(resp.telemetry_available);
        assert_eq!(resp.status, "SATURATED");
        assert!(!resp.can_launch);
        assert!(resp.recommended_account.is_none());
        assert!(resp.recommended_role.is_none());
    }

    #[tokio::test]
    async fn test_quota_graceful_degradation_on_http_error_and_no_secret_leak() {
        let url = spawn_mock_o2(MockO2State {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            usage_5h: vec![],
            usage_24h: vec![],
            events_429: vec![],
            tools_429: vec![],
        })
        .await;

        let client = AntigravityQuotaClient::with_config(test_config(url));
        let resp = client.fetch_quota().await;

        assert!(!resp.telemetry_available);
        assert_eq!(resp.status, "UNKNOWN");
        assert_eq!(resp.accounts.len(), 2);
        assert_eq!(resp.accounts[0].status, "UNKNOWN");
        assert_eq!(resp.accounts[1].status, "UNKNOWN");
        let err = resp.error.unwrap_or_default();
        assert!(err.contains("500"));
        assert!(!err.contains("c2VjcmV0LXRva2Vu"));
    }

    #[tokio::test]
    async fn test_quota_graceful_degradation_on_unreachable_host() {
        let mut cfg = test_config("http://127.0.0.1:1".to_string());
        cfg.timeout = Duration::from_millis(300);
        let client = AntigravityQuotaClient::with_config(cfg);
        let resp = client.fetch_quota().await;

        assert!(!resp.telemetry_available);
        assert_eq!(resp.status, "UNKNOWN");
        let serialized = serde_json::to_string(&resp).unwrap();
        assert!(!serialized.contains("c2VjcmV0LXRva2Vu"));
    }

    #[tokio::test]
    async fn test_quota_uses_real_google_cache_even_if_openobserve_unreachable() {
        let tmp_path =
            std::env::temp_dir().join(format!("amaraki-quota-cache-{}.json", uuid::Uuid::new_v4()));
        let cache_json = r#"{
            "updated_at": "2026-12-05T16:20:00Z",
            "accounts": {
                "joseph.zacharie.ai3@gmail.com": {
                    "remaining_percent": 12.5,
                    "reset_time": "2026-12-12T09:56:25Z",
                    "groups": [{"name": "Gemini Models", "remaining_percent": 12.5, "reset_time": "2026-12-12T09:56:25Z"}]
                },
                "joseph.zacharie@gmail.com": {
                    "remaining_percent": 100.0,
                    "reset_time": "2026-12-12T16:21:47Z",
                    "groups": [{"name": "Gemini Models", "remaining_percent": 100.0}]
                }
            }
        }"#;
        std::fs::write(&tmp_path, cache_json).unwrap();

        let mut cfg = test_config("http://127.0.0.1:1".to_string());
        cfg.timeout = Duration::from_millis(150);
        cfg.quota_cache_path = Some(tmp_path.to_string_lossy().to_string());
        let client = AntigravityQuotaClient::with_config(cfg);
        let resp = client.fetch_quota().await;
        let _ = std::fs::remove_file(&tmp_path);

        assert!(resp.telemetry_available);
        assert_eq!(resp.status, "LOW");
        assert!(resp.can_launch);
        assert_eq!(
            resp.recommended_account.as_deref(),
            Some("joseph.zacharie@gmail.com")
        );
        assert_eq!(resp.accounts[0].status, "LOW");
        assert_eq!(resp.accounts[0].usage_percent, 87.5);
        assert_eq!(
            resp.accounts[0]
                .google_quota
                .as_ref()
                .unwrap()
                .remaining_percent,
            12.5
        );
        assert_eq!(resp.accounts[1].status, "OK");
        assert_eq!(resp.accounts[1].usage_percent, 0.0);
    }

    #[tokio::test]
    async fn test_quota_marks_reauth_required_and_excludes_from_recommendation() {
        let base_dir =
            std::env::temp_dir().join(format!("amaraki-reauth-test-{}", uuid::Uuid::new_v4()));
        let cache_path = base_dir.join(".quota-cache.json");
        let acc1 = "joseph.zacharie.ai3@gmail.com";
        let acc2 = "joseph.zacharie@gmail.com";
        std::fs::create_dir_all(base_dir.join(acc1)).unwrap();
        std::fs::write(
            &cache_path,
            r#"{"updated_at":"2027-01-01T15:00:00Z","accounts":{"joseph.zacharie.ai3@gmail.com":{"remaining_percent":100.0},"joseph.zacharie@gmail.com":{"remaining_percent":100.0}}}"#,
        )
        .unwrap();
        std::fs::write(
            base_dir.join(acc1).join(".reauth-required"),
            r#"{"email":"joseph.zacharie.ai3@gmail.com","reason":"agy exec: authentification OAuth requise","detected_at":"2027-01-01T15:28:02Z"}"#,
        )
        .unwrap();

        let mut cfg = test_config("http://127.0.0.1:1".to_string());
        cfg.timeout = Duration::from_millis(150);
        cfg.quota_cache_path = Some(cache_path.to_string_lossy().to_string());
        let client = AntigravityQuotaClient::with_config(cfg);
        let resp = client.fetch_quota().await;
        let _ = std::fs::remove_dir_all(&base_dir);

        assert_eq!(resp.accounts[0].status, "REAUTH_REQUIRED");
        assert!(resp.accounts[0].needs_reauth);
        assert_eq!(
            resp.accounts[0].reauth_reason.as_deref(),
            Some("agy exec: authentification OAuth requise")
        );
        assert_eq!(resp.reauth_required_accounts, vec![acc1.to_string()]);
        assert_eq!(resp.recommended_account.as_deref(), Some(acc2));
        assert!(resp.can_launch);
    }
}
