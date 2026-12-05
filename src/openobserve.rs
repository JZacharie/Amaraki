use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tracing::debug;

const DEFAULT_OPENOBSERVE_ENDPOINT: &str =
    "http://o2-openobserve-router.openobserve.svc.cluster.local:5080/api/default";
const DEFAULT_OPENOBSERVE_AUTH: &str =
    "Basic bGxtLmRlZmF1bHRAc2EuaW50ZXJuYWw6S2hlbm8xUTNXTGl6UzYyWg==";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenUsageSummary {
    pub available: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub total_tokens: u64,
    pub source: String,
}

impl TokenUsageSummary {
    pub fn unavailable() -> Self {
        Self {
            available: false,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            total_tokens: 0,
            source: "openobserve".to_string(),
        }
    }
}

pub fn resolve_openobserve_config() -> (String, String) {
    let base = std::env::var("OPENOBSERVE_URL")
        .or_else(|_| std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT"))
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_OPENOBSERVE_ENDPOINT.to_string());

    let auth = std::env::var("OPENOBSERVE_AUTH_HEADER")
        .or_else(|_| std::env::var("OPENOBSERVE_AUTH"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_OPENOBSERVE_AUTH.to_string());

    (base, auth)
}

fn is_safe_sql_ident(val: &str) -> bool {
    !val.is_empty()
        && val.len() <= 128
        && val
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// Interroge OpenObserve (`antigravity_llm_usage`) pour obtenir les tokens consommés
/// par un Job/Pod depuis `started_at`. Retourne `available: false` en cas d'indisponibilité.
pub async fn fetch_job_token_usage(
    base_url: Option<&str>,
    auth_header: Option<&str>,
    job_id: &str,
    pod_name: Option<&str>,
    started_at: DateTime<Utc>,
) -> TokenUsageSummary {
    let (default_base, default_auth) = resolve_openobserve_config();
    let base = base_url
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(default_base);
    let auth = auth_header
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(default_auth);

    if !is_safe_sql_ident(job_id) {
        return TokenUsageSummary::unavailable();
    }

    let filter_clause = match pod_name.filter(|p| is_safe_sql_ident(p)) {
        Some(pod) => format!(
            "(hostname = '{}' OR hostname LIKE '{}%' OR conversation_id = '{}')",
            pod, job_id, job_id
        ),
        None => format!(
            "(hostname LIKE '{}%' OR conversation_id = '{}')",
            job_id, job_id
        ),
    };

    let sql = format!(
        "SELECT COALESCE(SUM(input_tokens), 0) AS input_tokens, \
         COALESCE(SUM(output_tokens), 0) AS output_tokens, \
         COALESCE(SUM(cache_read_tokens), 0) AS cache_read_tokens \
         FROM antigravity_llm_usage WHERE {}",
        filter_clause
    );

    let start_us = started_at.timestamp_micros().max(1);
    let end_us = Utc::now().timestamp_micros().max(start_us + 1_000_000);
    let search_url = format!("{}/_search", base);

    let body = serde_json::json!({
        "query": {
            "sql": sql,
            "start_time": start_us,
            "end_time": end_us,
            "from": 0,
            "size": 1
        }
    });

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
    {
        Ok(c) => c,
        Err(_) => return TokenUsageSummary::unavailable(),
    };

    let resp = match client
        .post(&search_url)
        .header(reqwest::header::AUTHORIZATION, auth)
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            debug!("[OPENOBSERVE] Indisponible pour job '{}': {}", job_id, e);
            return TokenUsageSummary::unavailable();
        }
    };

    if !resp.status().is_success() {
        debug!(
            "[OPENOBSERVE] Statut HTTP {} pour job '{}'",
            resp.status(),
            job_id
        );
        return TokenUsageSummary::unavailable();
    }

    let json: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(_) => return TokenUsageSummary::unavailable(),
    };

    let hit = json
        .get("hits")
        .and_then(|h| h.as_array())
        .and_then(|arr| arr.first());

    let (input_tokens, output_tokens, cache_read_tokens) = match hit {
        Some(row) => (
            extract_u64_field(row, "input_tokens"),
            extract_u64_field(row, "output_tokens"),
            extract_u64_field(row, "cache_read_tokens"),
        ),
        None => (0, 0, 0),
    };

    let total_tokens = input_tokens + output_tokens + cache_read_tokens;

    TokenUsageSummary {
        available: true,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        total_tokens,
        source: "openobserve".to_string(),
    }
}

fn extract_u64_field(row: &serde_json::Value, key: &str) -> u64 {
    row.get(key)
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().map(|n| n.max(0) as u64))
                .or_else(|| v.as_f64().map(|f| f.max(0.0).round() as u64))
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::post, Json, Router};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn test_fetch_job_token_usage_from_mock_openobserve() {
        let app = Router::new().route(
            "/_search",
            post(|Json(payload): Json<serde_json::Value>| async move {
                let sql = payload["query"]["sql"].as_str().unwrap_or("");
                assert!(sql.contains("antigravity_llm_usage"));
                assert!(sql.contains("agent-dev-123-pod"));
                Json(serde_json::json!({
                    "hits": [{
                        "input_tokens": 1200,
                        "output_tokens": 350,
                        "cache_read_tokens": 450
                    }]
                }))
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let summary = fetch_job_token_usage(
            Some(&format!("http://{}", addr)),
            Some("Basic dGVzdDp0ZXN0"),
            "agent-dev-123",
            Some("agent-dev-123-pod"),
            Utc::now() - chrono::Duration::minutes(5),
        )
        .await;

        assert!(summary.available);
        assert_eq!(summary.input_tokens, 1200);
        assert_eq!(summary.output_tokens, 350);
        assert_eq!(summary.cache_read_tokens, 450);
        assert_eq!(summary.total_tokens, 2000);
        assert_eq!(summary.source, "openobserve");
    }

    #[tokio::test]
    async fn test_fetch_job_token_usage_graceful_fallback_on_error() {
        let app = Router::new().route(
            "/_search",
            post(|| async { axum::http::StatusCode::SERVICE_UNAVAILABLE }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let summary = fetch_job_token_usage(
            Some(&format!("http://{}", addr)),
            None,
            "agent-dev-456",
            None,
            Utc::now(),
        )
        .await;

        assert!(!summary.available);
        assert_eq!(summary.total_tokens, 0);
        assert_eq!(summary.source, "openobserve");
    }

    #[tokio::test]
    async fn test_fetch_job_token_usage_rejects_unsafe_job_id() {
        let summary = fetch_job_token_usage(
            Some("http://127.0.0.1:1"),
            None,
            "bad'; DROP TABLE --",
            None,
            Utc::now(),
        )
        .await;
        assert!(!summary.available);
    }
}
