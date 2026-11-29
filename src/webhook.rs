use serde::{Deserialize, Serialize};
use std::time::Duration;
use tracing::{error, info, warn};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MissionCallbackPayload {
    pub job_id: String,
    pub status: String,
    pub result_summary: String,
    pub duration_ms: u64,
    pub agent: String,
    pub timestamp: String,
}

/// Sends a webhook POST request with exponential backoff retry (e.g., 1s, 2s, 4s).
pub async fn send_webhook_with_retry(
    client: &reqwest::Client,
    callback_url: &str,
    payload: &MissionCallbackPayload,
    max_attempts: usize,
    base_backoff: Duration,
) -> Result<(), String> {
    let attempts = max_attempts.max(1);
    let mut last_error = String::new();

    for attempt in 1..=attempts {
        match client.post(callback_url).json(payload).send().await {
            Ok(resp) if resp.status().is_success() => {
                info!(
                    "[WEBHOOK] ✅ Callback Moshi livré pour job '{}' (tentative {}/{}, HTTP {})",
                    payload.job_id,
                    attempt,
                    attempts,
                    resp.status()
                );
                return Ok(());
            }
            Ok(resp) => {
                last_error = format!("HTTP {}", resp.status());
                warn!(
                    "[WEBHOOK] ⚠️ Échec callback Moshi pour job '{}' vers {} (tentative {}/{}): {}",
                    payload.job_id, callback_url, attempt, attempts, last_error
                );
            }
            Err(e) => {
                last_error = e.to_string();
                warn!(
                    "[WEBHOOK] ⚠️ Erreur réseau callback Moshi pour job '{}' vers {} (tentative {}/{}): {}",
                    payload.job_id, callback_url, attempt, attempts, last_error
                );
            }
        }

        if attempt < attempts {
            let factor = 1u32.checked_shl((attempt - 1) as u32).unwrap_or(1);
            let delay = base_backoff.saturating_mul(factor);
            tokio::time::sleep(delay).await;
        }
    }

    error!(
        "[WEBHOOK] ❌ Abandon callback Moshi pour job '{}' après {} tentatives: {}",
        payload.job_id, attempts, last_error
    );
    Err(last_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::StatusCode, routing::post, Json, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    fn sample_payload() -> MissionCallbackPayload {
        MissionCallbackPayload {
            job_id: "opencode-alexa-123".to_string(),
            status: "succeeded".to_string(),
            result_summary: "Lait ajouté à la liste".to_string(),
            duration_ms: 1450,
            agent: "opencode-alexa".to_string(),
            timestamp: "2026-11-29T08:00:00Z".to_string(),
        }
    }

    #[tokio::test]
    async fn test_webhook_retries_with_backoff_and_succeeds() {
        let counter = Arc::new(AtomicUsize::new(0));
        let received = Arc::new(Mutex::new(Vec::<MissionCallbackPayload>::new()));

        let app = Router::new().route(
            "/callback",
            post({
                let counter = counter.clone();
                let received = received.clone();
                move |Json(payload): Json<MissionCallbackPayload>| async move {
                    let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
                    if n < 3 {
                        StatusCode::INTERNAL_SERVER_ERROR
                    } else {
                        received.lock().await.push(payload);
                        StatusCode::OK
                    }
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let payload = sample_payload();
        let res = send_webhook_with_retry(
            &client,
            &format!("http://{}/callback", addr),
            &payload,
            3,
            Duration::from_millis(20),
        )
        .await;

        assert!(res.is_ok());
        assert_eq!(counter.load(Ordering::SeqCst), 3);
        let items = received.lock().await;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0], payload);
    }

    #[tokio::test]
    async fn test_webhook_fails_after_max_attempts() {
        let counter = Arc::new(AtomicUsize::new(0));

        let app = Router::new().route(
            "/callback",
            post({
                let counter = counter.clone();
                move || async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    StatusCode::BAD_GATEWAY
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let payload = sample_payload();
        let res = send_webhook_with_retry(
            &client,
            &format!("http://{}/callback", addr),
            &payload,
            3,
            Duration::from_millis(10),
        )
        .await;

        assert!(res.is_err());
        assert_eq!(counter.load(Ordering::SeqCst), 3);
    }
}
