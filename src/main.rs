use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    middleware,
    routing::{get, post},
    Json, Router,
};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::{error, info, info_span, warn, Instrument};

mod auth;
mod capabilities;
mod code_graph;
mod disk_guardian;
mod dragonfly;
mod engagement_lead;
mod gatekeeper;
mod k8s;
mod memories;
mod metrics;
mod mnemosyne;
mod model_catalog;
mod model_selector_ui;
mod openobserve;
mod orchestrator;
mod otel;
mod postmortem_ld;
mod proxmox_updater;
mod quota;
mod routes;
mod slack;
mod talent_broker;
mod tts;
mod web;
mod webhook;
mod workflow;

use auth::{require_auth_middleware, AuthConfig};
use gatekeeper::{GatekeeperStore, PendingValidation, UserValidationIntent};
use metrics::MetricsStore;
use mnemosyne::MnemosyneClient;
use opentelemetry::trace::TracerProvider as _;
use slack::SlackNotifier;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use tts::GradiumTts;
use web::WebState;
use workflow::{CreateWorkflowInput, GateDecision, WorkflowStatus, WorkflowStore};

#[derive(Clone)]
pub struct AppState {
    pub k8s_client: Option<kube::Client>,
    pub namespace: String,
    pub agent_runner_image: String,
    pub metrics: Arc<MetricsStore>,
    pub auth: Arc<AuthConfig>,
    pub slack_notifier: Arc<SlackNotifier>,
    pub gatekeeper: Arc<GatekeeperStore>,
    pub gradium_tts: Arc<GradiumTts>,
    pub mnemosyne: Arc<MnemosyneClient>,
    pub workflows: Arc<WorkflowStore>,
}

#[derive(Deserialize, Debug)]
pub struct SlackEventPayload {
    pub token: Option<String>,
    pub team_id: Option<String>,
    pub api_app_id: Option<String>,
    pub event: Option<SlackEventDetail>,
    pub r#type: String,
    pub challenge: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct SlackEventDetail {
    pub r#type: String,
    pub channel: String,
    pub user: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    pub ts: String,
    pub thread_ts: Option<String>,
    #[serde(default)]
    pub files: Vec<SlackFileDetail>,
    pub bot_id: Option<String>,
    pub subtype: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct SlackFileDetail {
    pub id: String,
    pub name: Option<String>,
    pub mimetype: Option<String>,
    pub filetype: Option<String>,
    pub url_private_download: Option<String>,
    pub url_private: Option<String>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _otel_provider = otel::setup_otel();
    let otel_tracer = _otel_provider.as_ref().map(|p| p.tracer("amaraki"));

    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,amaraki=info".into());

    let otel_layer = otel_tracer
        .as_ref()
        .map(|tracer| tracing_opentelemetry::layer().with_tracer(tracer.clone()));

    tracing_subscriber::registry()
        .with(env_filter)
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .with(otel_layer)
        .init();

    info!("=== Démarrage d'Amaraki (Chief Section 9 Agent Orchestrator & Observability) ===");

    let namespace = std::env::var("POD_NAMESPACE").unwrap_or_else(|_| "amaraki".to_string());
    let agent_runner_image = std::env::var("AGENT_RUNNER_IMAGE")
        .unwrap_or_else(|_| "ghcr.io/jzacharie/opencode:latest".to_string());

    let metrics = Arc::new(MetricsStore::new());

    if std::env::args().any(|arg| arg == "--proxmox-update") {
        info!("=== Exécution directe du job Proxmox & VM Update (--proxmox-update) ===");
        match proxmox_updater::run_from_env(Some(&metrics)).await {
            Ok(report) => {
                info!(
                    success = report.success_count,
                    failure = report.failure_count,
                    skipped = report.skipped_count,
                    reboots = report.reboot_count,
                    "Mise à jour Proxmox terminée"
                );
                return Ok(());
            }
            Err(err) => {
                error!(error = %err, "Échec fatal de la mise à jour Proxmox");
                return Err(err.into());
            }
        }
    }

    if std::env::args().any(|arg| arg == "--disk-guardian" || arg == "--disk-guardian-dry-run") {
        let force_dry_run = std::env::args().any(|arg| arg == "--disk-guardian-dry-run");
        info!(
            dry_run = force_dry_run,
            "=== Exécution directe du Disk-Space Guardian (--disk-guardian) ==="
        );
        match disk_guardian::run_from_env(None, Some(&metrics), force_dry_run).await {
            Ok(report) => {
                info!(
                    pvcs_checked = report.pvcs_checked,
                    archive_pvcs_disabled = report.archive_pvcs_disabled,
                    db_alerts = report.db_alerts,
                    backups_missing_or_failed = report.backups_missing_or_failed,
                    node_disk_alerts = report.node_disk_alerts,
                    forecasts_generated = report.forecasts_generated,
                    issues_created = report.issues_created,
                    slack_alerts_sent = report.slack_alerts_sent,
                    errors = report.errors.len(),
                    "Scan Disk-Space Guardian terminé"
                );
                return Ok(());
            }
            Err(err) => {
                error!(error = %err, "Échec fatal du scan Disk-Space Guardian");
                return Err(err.into());
            }
        }
    }

    let auth = Arc::new(AuthConfig::from_env());

    // Tentative de connexion au cluster Kubernetes
    let k8s_client = match kube::Client::try_default().await {
        Ok(client) => {
            info!(
                "[ACTION] 🔌 Connexion réussie à l'API Kubernetes dans le namespace '{}'",
                namespace
            );
            metrics.set_k8s_connected(true);

            // Découverte initiale des agents déclarés dans les ConfigMaps
            match k8s::discover_all_agents(&client, &namespace, &metrics).await {
                Ok(count) => {
                    info!(
                        "[ACTION] 🔍 Découverte K8s: {} agent(s) découvert(s) depuis les ConfigMaps Kubernetes",
                        count
                    );
                    if count == 0 {
                        k8s::seed_default_agents(&metrics).await;
                    }
                }
                Err(e) => {
                    warn!("[ACTION] ⚠️ Impossible de lister les ConfigMaps ({}), chargement des agents par défaut", e);
                    k8s::seed_default_agents(&metrics).await;
                }
            }

            Some(client)
        }
        Err(e) => {
            warn!(
                "[ACTION] ⚠️ API Kubernetes non disponible (mode autonome/hors cluster : {}) - Mode simulé actif",
                e
            );
            metrics.set_k8s_connected(false);
            k8s::seed_default_agents(&metrics).await;
            None
        }
    };

    let slack_notifier = Arc::new(SlackNotifier::new());
    let gatekeeper = Arc::new(GatekeeperStore::new());
    let gradium_tts = Arc::new(GradiumTts::new());
    let quota_client = Arc::new(quota::AntigravityQuotaClient::from_env());
    let orchestrator_service = Arc::new(orchestrator::OrchestratorService::from_env(
        quota_client.clone(),
    ));
    let agent_registry = Arc::new(routes::agents::AgentRegistry::new());
    let mnemosyne_client = Arc::new(mnemosyne::MnemosyneClient::new());
    let workflow_store = Arc::new(WorkflowStore::new(Some(mnemosyne_client.clone())));
    workflow_store.hydrate_from_mnemosyne().await;

    // Restaure les gates HITL en attente dans GatekeeperStore après redémarrage du pod
    for wf in workflow_store.list().await {
        if wf.status == WorkflowStatus::AwaitingHitl {
            if let Some(ref gate) = wf.pending_gate {
                gatekeeper
                    .set_pending(
                        wf.session_key.clone(),
                        PendingValidation {
                            channel: wf.channel.clone(),
                            thread_ts: wf.thread_ts.clone(),
                            user: wf.user.clone(),
                            agent_name: wf.agent_name.clone(),
                            action_summary: gate.action_summary.clone(),
                            full_prompt: wf.instruction.clone(),
                            awaiting_clarification: false,
                            created_at: gate.requested_at,
                        },
                    )
                    .await;
            }
        }
    }

    let model_catalog = Arc::new(model_catalog::ModelCatalogService::from_env());

    let mut trigger_state_inner = routes::trigger::TriggerState::new(
        k8s_client.clone(),
        namespace.clone(),
        agent_runner_image.clone(),
        metrics.clone(),
        slack_notifier.clone(),
        gradium_tts.clone(),
        mnemosyne_client.clone(),
    );
    trigger_state_inner.orchestrator = Some(orchestrator_service.clone());
    trigger_state_inner.model_catalog = Some(model_catalog.clone());
    let trigger_state = Arc::new(trigger_state_inner);

    let model_api_state = Arc::new(routes::models::ModelApiState {
        catalog: model_catalog.clone(),
        trigger: trigger_state.clone(),
    });

    let orchestrator_api_state = Arc::new(routes::orchestrator::OrchestratorApiState {
        orchestrator: orchestrator_service.clone(),
        k8s_client: k8s_client.clone(),
        namespace: namespace.clone(),
        agent_runner_image: agent_runner_image.clone(),
        metrics: metrics.clone(),
        slack_notifier: slack_notifier.clone(),
        gradium_tts: gradium_tts.clone(),
        mnemosyne: mnemosyne_client.clone(),
        sim_completion_delay: std::time::Duration::from_secs(2),
    });

    let workflow_api_state = Arc::new(routes::workflows::WorkflowApiState {
        store: workflow_store.clone(),
        mnemosyne: mnemosyne_client.clone(),
        k8s_client: k8s_client.clone(),
        namespace: namespace.clone(),
        agent_runner_image: agent_runner_image.clone(),
        metrics: metrics.clone(),
        slack_notifier: slack_notifier.clone(),
        gradium_tts: gradium_tts.clone(),
    });

    let state = Arc::new(AppState {
        k8s_client: k8s_client.clone(),
        namespace: namespace.clone(),
        agent_runner_image: agent_runner_image.clone(),
        metrics: metrics.clone(),
        auth: auth.clone(),
        slack_notifier: slack_notifier.clone(),
        gatekeeper: gatekeeper.clone(),
        gradium_tts: gradium_tts.clone(),
        mnemosyne: mnemosyne_client.clone(),
        workflows: workflow_store.clone(),
    });

    let web_state = Arc::new(WebState {
        metrics: metrics.clone(),
        auth: auth.clone(),
        namespace: namespace.clone(),
        k8s_client: k8s_client.clone(),
        agent_runner_image: agent_runner_image.clone(),
        slack_notifier: slack_notifier.clone(),
        gradium_tts: gradium_tts.clone(),
        quota_client: quota_client.clone(),
        memories_cache: Arc::new(memories::MemoriesCache::new()),
    });

    // Tâche d'arrière-plan : synchronisation périodique des Jobs Kubernetes et statut
    let bg_metrics = metrics.clone();
    let bg_k8s = k8s_client.clone();
    let bg_ns = namespace.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(5));
        loop {
            interval.tick().await;
            if let Some(ref client) = bg_k8s {
                if let Err(e) = k8s::sync_jobs(client, &bg_ns, &bg_metrics).await {
                    debug_log_sync_error(&e);
                }
            }
        }
    });

    // 1. Routes protégées par authentification (Dashboard & APIs de contrôle)
    let auth_layer_clone = auth.clone();
    let protected_routes = Router::new()
        .route("/", get(web::dashboard_html_handler))
        .route("/dashboard", get(web::dashboard_html_handler))
        .route(
            "/models",
            get(model_selector_ui::model_selector_html_handler),
        )
        .route(
            "/issues/:id/model-selector",
            get(model_selector_ui::model_selector_html_handler),
        )
        .route("/api/dashboard/stats", get(web::dashboard_stats_handler))
        .route("/api/agents/:name/config", get(web::agent_config_handler))
        .route(
            "/api/agents/capabilities",
            get(web::agents_capabilities_handler),
        )
        .route("/api/agents/memories", get(web::agents_memories_handler))
        .route(
            "/api/agents/:name/memories",
            get(web::agent_memory_detail_handler),
        )
        .route("/api/skills/catalog", get(web::skills_catalog_handler))
        .route(
            "/api/agents/:name/capabilities/preview",
            post(web::preview_agent_capabilities_handler),
        )
        .route(
            "/api/agents/:name/capabilities/pr",
            post(web::create_agent_capabilities_pr_handler),
        )
        .route("/api/auth/logout", post(web::logout_handler))
        .route("/api/auth/me", get(web::auth_me_handler))
        .route("/api/agents/test-trigger", post(web::test_trigger_handler))
        .route("/api/agents/callback", post(web::agent_callback_handler))
        .route("/api/slack/send", post(web::slack_send_handler))
        .route_layer(middleware::from_fn(move |req, next| {
            let auth = auth_layer_clone.clone();
            require_auth_middleware(auth, req, next)
        }))
        .with_state(web_state.clone());

    // 1b. Routes du registre dynamique d'agents (protégées par authentification)
    let auth_registry_clone = auth.clone();
    let agent_registry_routes = routes::agents::router(agent_registry.clone()).route_layer(
        middleware::from_fn(move |req, next| {
            let auth = auth_registry_clone.clone();
            require_auth_middleware(auth, req, next)
        }),
    );

    // 1c. Route d'orchestration API v1 (/api/v1/trigger protégée par Bearer AMARAKI_API_KEY)
    let auth_trigger_clone = auth.clone();
    let trigger_routes = routes::trigger::router(trigger_state.clone()).route_layer(
        middleware::from_fn(move |req, next| {
            let auth = auth_trigger_clone.clone();
            require_auth_middleware(auth, req, next)
        }),
    );

    // 1c-bis. Routes du catalogue de modèles & pré-calcul de coût (/api/v1/models, /api/v1/issue/:id/*)
    let auth_models_clone = auth.clone();
    let model_routes = routes::models::router(model_api_state).route_layer(middleware::from_fn(
        move |req, next| {
            let auth = auth_models_clone.clone();
            require_auth_middleware(auth, req, next)
        },
    ));

    // 1d. Routes AI-DLC Workflows & Bolts (/api/v1/workflows protégées par authentification)
    let auth_wf_clone = auth.clone();
    let workflow_routes = routes::workflows::router(workflow_api_state).route_layer(
        middleware::from_fn(move |req, next| {
            let auth = auth_wf_clone.clone();
            require_auth_middleware(auth, req, next)
        }),
    );

    // 1e. Routes de l'orchestrateur continu (/api/orchestrator/* protégées par authentification)
    let auth_orch_clone = auth.clone();
    let orchestrator_routes = routes::orchestrator::router(orchestrator_api_state).route_layer(
        middleware::from_fn(move |req, next| {
            let auth = auth_orch_clone.clone();
            require_auth_middleware(auth, req, next)
        }),
    );

    // 1e-bis. Routes Talent Broker, Engagement Lead, BMAD & Post-Mortem L&D
    let auth_talent_clone = auth.clone();
    let talent_routes = routes::talent::router(routes::talent::TalentApiState::from_env())
        .route_layer(middleware::from_fn(move |req, next| {
            let auth = auth_talent_clone.clone();
            require_auth_middleware(auth, req, next)
        }));

    // 1f. Route d'exécution manuelle Proxmox & VM Update (/api/proxmox/update protégée par auth)
    let auth_proxmox_clone = auth.clone();
    let metrics_proxmox_clone = metrics.clone();
    let proxmox_routes = Router::new()
        .route(
            "/api/proxmox/update",
            post(move || {
                let m = metrics_proxmox_clone.clone();
                async move {
                    match proxmox_updater::run_from_env(Some(&m)).await {
                        Ok(report) => (
                            StatusCode::OK,
                            Json(serde_json::json!({ "ok": true, "report": report })),
                        ),
                        Err(err) => (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
                        ),
                    }
                }
            }),
        )
        .route_layer(middleware::from_fn(move |req, next| {
            let auth = auth_proxmox_clone.clone();
            require_auth_middleware(auth, req, next)
        }));

    // 1g. Routes Disk-Space Guardian (/api/disk-guardian/* protégées par auth)
    let auth_guardian_clone = auth.clone();
    let disk_guardian_state = Arc::new(routes::disk_guardian::DiskGuardianApiState::new(
        k8s_client.clone(),
        metrics.clone(),
    ));
    let disk_guardian_routes = routes::disk_guardian::router(disk_guardian_state).route_layer(
        middleware::from_fn(move |req, next| {
            let auth = auth_guardian_clone.clone();
            require_auth_middleware(auth, req, next)
        }),
    );

    // 2. Routes publiques & endpoints d'ingestion/métriques
    let public_routes = Router::new()
        .route("/health", get(|| async { "OK - Amaraki active" }))
        .route("/logo.png", get(web::logo_handler))
        .route("/agents/avatars/:name", get(web::agent_avatar_handler))
        .route("/favicon.ico", get(web::logo_handler))
        .route("/login", get(web::login_html_handler))
        .route("/api/auth/login", post(web::login_handler))
        .route("/metrics", get(web::prometheus_metrics_handler))
        .route("/api/reports", get(web::agent_reports_handler))
        .route("/api/jobs/running", get(web::running_jobs_handler))
        .route("/api/jobs/recent", get(web::recent_jobs_handler))
        .route("/api/agents/live-map", get(web::agents_live_map_handler))
        .route("/api/code-graph", get(web::code_graph_handler))
        .route("/api/jobs/:job_id/logs", get(web::job_logs_handler))
        .route("/api/jobs/:job_id/stop", post(web::stop_job_handler))
        .route(
            "/api/quota/antigravity",
            get(web::antigravity_quota_handler),
        )
        .route(
            "/api/v1/openapi.json",
            get(routes::trigger::openapi_handler),
        )
        .route(
            "/api/otel/v1/metrics",
            get(web::opentelemetry_metrics_handler),
        )
        .with_state(web_state.clone());

    // 3. Route Slack Event Ingestion
    let slack_route = Router::new()
        .route("/slack/events", post(handle_slack_event))
        .with_state(state.clone());

    // Assemblage de l'application avec Access Logger global
    let auth_log_clone = auth.clone();
    let app = Router::new()
        .merge(public_routes)
        .merge(slack_route)
        .merge(protected_routes)
        .merge(agent_registry_routes)
        .merge(trigger_routes)
        .merge(model_routes)
        .merge(workflow_routes)
        .merge(orchestrator_routes)
        .merge(talent_routes)
        .merge(proxmox_routes)
        .merge(disk_guardian_routes)
        .layer(middleware::from_fn(move |req, next| {
            let auth = auth_log_clone.clone();
            auth::access_log_middleware(auth, req, next)
        }));

    let host = std::env::var("AMARAKI_HOST")
        .or_else(|_| std::env::var("ARAMAKI_HOST"))
        .unwrap_or_else(|_| "0.0.0.0".to_string());
    let port = std::env::var("PORT")
        .or_else(|_| std::env::var("AMARAKI_PORT"))
        .or_else(|_| std::env::var("ARAMAKI_PORT"))
        .unwrap_or_else(|_| "3000".to_string())
        .parse::<u16>()
        .unwrap_or(3000);

    let addr = SocketAddr::new(host.parse()?, port);
    info!(
        "[ACTION] 🌐 Interface Web & Orchestrateur Amaraki accessibles sur http://{}",
        addr
    );
    info!("Dashboard Web sécurisé : http://{}/", addr);
    info!("Endpoint Prometheus : http://{}/metrics", addr);
    info!(
        "Endpoint OpenTelemetry : http://{}/api/otel/v1/metrics",
        addr
    );

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

fn debug_log_sync_error(e: &kube::Error) {
    tracing::debug!("Sync jobs K8s: {}", e);
}

/// Vérifie la signature HMAC-SHA256 (`X-Slack-Signature` + `X-Slack-Request-Timestamp`)
/// envoyée par Slack pour prévenir l'usurpation et le rejeu (> 5 minutes).
pub fn verify_slack_signature(
    signing_secret: &str,
    timestamp_str: &str,
    signature_header: &str,
    body: &[u8],
    now_secs: i64,
) -> bool {
    let ts: i64 = match timestamp_str.trim().parse() {
        Ok(v) => v,
        Err(_) => return false,
    };
    if (now_secs - ts).abs() > 300 {
        return false;
    }

    let sig_hex = match signature_header.trim().strip_prefix("v0=") {
        Some(h) => h,
        None => return false,
    };
    let sig_bytes = match hex::decode(sig_hex) {
        Ok(b) => b,
        Err(_) => return false,
    };

    let mut mac = match Hmac::<Sha256>::new_from_slice(signing_secret.as_bytes()) {
        Ok(m) => m,
        Err(_) => return false,
    };
    mac.update(b"v0:");
    mac.update(timestamp_str.trim().as_bytes());
    mac.update(b":");
    mac.update(body);
    mac.verify_slice(&sig_bytes).is_ok()
}

pub fn is_audio_or_video_file(file: &SlackFileDetail) -> bool {
    let mime = file.mimetype.as_deref().unwrap_or("");
    let name = file.name.as_deref().unwrap_or("");
    let lower_name = name.to_lowercase();
    mime.starts_with("audio/")
        || mime.starts_with("video/")
        || lower_name.ends_with(".mp3")
        || lower_name.ends_with(".wav")
        || lower_name.ends_with(".m4a")
        || lower_name.ends_with(".ogg")
        || lower_name.ends_with(".mp4")
        || lower_name.ends_with(".mov")
        || lower_name.ends_with(".webm")
}

async fn handle_slack_event(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let client_ip = auth::extract_client_ip(&headers);
    let enforce_sig = std::env::var("AMARAKI_ENFORCE_SLACK_SIGNATURE")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);

    if client_ip != "cluster-local" {
        if let Ok(secret) = std::env::var("SLACK_SIGNING_SECRET") {
            let trimmed_secret = secret.trim();
            if !trimmed_secret.is_empty() {
                let ts = headers
                    .get("x-slack-request-timestamp")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                let sig = headers
                    .get("x-slack-signature")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                let now_secs = chrono::Utc::now().timestamp();
                if !verify_slack_signature(trimmed_secret, ts, sig, &body, now_secs) {
                    if enforce_sig {
                        warn!(
                            "[SECURITY] ⛔ Signature Slack invalide ou expirée sur /slack/events (ip: {})",
                            client_ip
                        );
                        return Err(StatusCode::UNAUTHORIZED);
                    }
                    warn!(
                        "[SECURITY] ⚠️ Signature Slack invalide ou absente sur /slack/events (ip: {}, mode permissif)",
                        client_ip
                    );
                }
            }
        }
    }

    let payload: SlackEventPayload =
        serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;

    // Challenge Slack URL verification
    if payload.r#type == "url_verification" {
        if let Some(challenge) = payload.challenge {
            return Ok(Json(serde_json::json!({ "challenge": challenge })));
        }
    }

    state.metrics.record_request(true);

    if let Some(event) = payload.event {
        // Ignorer les messages générés par les bots pour éviter toute boucle infinie
        if event.bot_id.is_some() || event.subtype.as_deref() == Some("bot_message") {
            return Ok(Json(serde_json::json!({ "status": "ignored_bot_message" })));
        }

        let user_id = event.user.as_deref().unwrap_or("inconnu");
        let text_content = event.text.clone().unwrap_or_default();
        let channel_type = if event.channel.starts_with('D') {
            "DM"
        } else {
            "Canal"
        };

        info!(
            "[SLACK] 📥 [{}] Message reçu de '{}' sur {} (thread: {:?}): \"{}\"",
            channel_type, user_id, event.channel, event.thread_ts, text_content
        );

        // Détection de fichiers audio ou vidéo
        let has_audio_video = event.files.iter().any(is_audio_or_video_file);

        let should_trigger = state
            .gatekeeper
            .should_trigger(
                &event.r#type,
                &text_content,
                &event.channel,
                user_id,
                event.thread_ts.as_deref(),
                has_audio_video,
                Some(&state.slack_notifier),
            )
            .await;

        if should_trigger {
            let prompt_preview = if text_content.chars().count() > 80 {
                let truncated: String = text_content.chars().take(77).collect();
                format!("{}...", truncated)
            } else {
                text_content.clone()
            };
            info!(
                "[ACTION] 📩 Déclencheur Amaraki activé (canal: '{}', user: '{}') - \"{}\"",
                event.channel, user_id, prompt_preview
            );
            let state_clone = state.clone();
            let channel_name = crate::otel::sanitize_otel_attribute(
                &event.channel,
                crate::otel::MAX_OTEL_ATTR_LEN,
            );
            let user_name =
                crate::otel::sanitize_otel_attribute(user_id, crate::otel::MAX_OTEL_ATTR_LEN);
            let safe_prompt_preview = crate::otel::sanitize_otel_attribute(
                &prompt_preview,
                crate::otel::MAX_OTEL_ATTR_LEN,
            );
            tokio::spawn(
                async move {
                    if let Err(e) = process_agent_request(state_clone, event).await {
                        error!("[ACTION] 💥 Erreur traitement agent: {:?}", e);
                    }
                }
                .instrument(info_span!(
                    "amaraki_agent_request",
                    "slack.channel" = %channel_name,
                    "slack.user" = %user_name,
                    "prompt.preview" = %safe_prompt_preview
                )),
            );
        }
    }

    Ok(Json(serde_json::json!({ "status": "ok" })))
}

fn strip_slack_mentions(text: &str) -> String {
    let mut result = String::new();
    let mut in_mention = false;
    for c in text.chars() {
        if c == '<' {
            in_mention = true;
        } else if in_mention && c == '>' {
            in_mention = false;
        } else if !in_mention {
            result.push(c);
        }
    }
    result.trim().to_string()
}

async fn evaluate_and_create_workflow(
    state: &Arc<AppState>,
    channel: &str,
    thread_id: &str,
    user: Option<&str>,
    session_key: &str,
    instruction_text: &str,
) -> Option<(String, String, String, Option<String>, Option<String>)> {
    let selection = state
        .mnemosyne
        .consult_for_task(instruction_text, None)
        .await;
    if !selection.allowed {
        state
            .mnemosyne
            .record_selection_decision(None, instruction_text, &selection);
        let deny_msg = format!(
            "⛔ *Chef Amaraki* : Exécution refusée par la politique Mnemosyne pour *{}* ({}).",
            selection.agent_name,
            selection
                .reason
                .as_deref()
                .unwrap_or("sensibilité restreinte")
        );
        state
            .slack_notifier
            .post_message(channel, &deny_msg, Some(thread_id))
            .await;
        state.metrics.record_request(false);
        return None;
    }

    let wf = state
        .workflows
        .create_workflow(CreateWorkflowInput {
            session_key: session_key.to_string(),
            channel: channel.to_string(),
            thread_ts: thread_id.to_string(),
            user: user.map(ToString::to_string),
            agent_name: selection.agent_name.clone(),
            instruction: instruction_text.to_string(),
            sensitivity_level: selection.sensitivity_level.clone(),
            action_summary: selection.action_summary.clone(),
            custom_bolts: None,
            traceparent: crate::otel::current_traceparent(),
        })
        .await;
    state
        .mnemosyne
        .record_workflow_decision(&wf, "workflow_created");

    if wf.status == WorkflowStatus::AwaitingHitl {
        let reason = wf
            .pending_gate
            .as_ref()
            .map(|g| g.reason.clone())
            .unwrap_or_else(|| "Validation HITL requise".to_string());
        state
            .gatekeeper
            .set_pending(
                session_key.to_string(),
                PendingValidation {
                    channel: channel.to_string(),
                    thread_ts: thread_id.to_string(),
                    user: user.map(ToString::to_string),
                    agent_name: wf.agent_name.clone(),
                    action_summary: selection.action_summary.clone(),
                    full_prompt: instruction_text.to_string(),
                    awaiting_clarification: false,
                    created_at: chrono::Utc::now(),
                },
            )
            .await;
        let gate_msg = format!(
            "🛡️ *Gate HITL AI-DLC* (workflow `{}`)\n• *Agent* : *{}*\n• *Sensibilité* : `{}`\n• *Raison* : {}\n• *Action* : _{}_\n\nRépondez *Oui* pour lancer la phase Construction, *Non* pour refuser ou *Stop* pour abandonner.",
            wf.id,
            wf.agent_name,
            selection.sensitivity_level,
            reason,
            selection.action_summary
        );
        state
            .slack_notifier
            .post_message(channel, &gate_msg, Some(thread_id))
            .await;
        return None;
    }

    Some((
        selection.agent_name,
        selection.action_summary,
        instruction_text.to_string(),
        Some(wf.id),
        Some(wf.state_markdown),
    ))
}

async fn process_agent_request(
    state: Arc<AppState>,
    event: SlackEventDetail,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut thread_id = event.thread_ts.clone().unwrap_or_else(|| event.ts.clone());
    let _session_key = GatekeeperStore::make_key(&event.channel, Some(&thread_id));

    let mut instruction_text = event.text.clone().unwrap_or_default();

    // 1. Traitement des médias (fichiers audio ou vidéo)
    let mut has_audio = false;
    for file in &event.files {
        let name = file.name.as_deref().unwrap_or("media.mp3");
        if is_audio_or_video_file(file) {
            has_audio = true;
            if let Some(download_url) = file
                .url_private_download
                .as_ref()
                .or(file.url_private.as_ref())
            {
                let slack_token = std::env::var("SLACK_BOT_TOKEN").ok();
                state
                    .slack_notifier
                    .post_message(
                        &event.channel,
                        "🎙️ *Chef Amaraki* : Fichier audio/vidéo détecté. Récupération du flux et transcription en cours...",
                        Some(&thread_id),
                    )
                    .await;

                match state
                    .gatekeeper
                    .transcribe_slack_media(download_url, slack_token.as_deref(), name)
                    .await
                {
                    Ok(transcription) => {
                        instruction_text = transcription;
                        let notice =
                            format!("📝 *Transcription vocale* : « {} »", instruction_text);
                        state
                            .slack_notifier
                            .post_message(&event.channel, &notice, Some(&thread_id))
                            .await;
                    }
                    Err(e) => {
                        error!("[GATEKEEPER] ❌ Erreur transcription audio: {:?}", e);
                        let fail_msg = "⚠️ *Chef Amaraki* : L'analyse audio a échoué (impossible de transcrire l'enregistrement). Aucune action n'est entreprise ni interprétée.";
                        state
                            .slack_notifier
                            .post_message(&event.channel, fail_msg, Some(&thread_id))
                            .await;
                        // On interrompt immédiatement sans chercher à interpréter
                        return Ok(());
                    }
                }
                break;
            } else {
                let fail_msg = "⚠️ *Chef Amaraki* : Impossible d'accéder au fichier audio joint (URL de téléchargement manquant).";
                state
                    .slack_notifier
                    .post_message(&event.channel, fail_msg, Some(&thread_id))
                    .await;
                return Ok(());
            }
        }
    }

    // Nettoyage de l'instruction (suppression des mentions Slack <@...>)
    let cleaned = strip_slack_mentions(&instruction_text);
    if cleaned.is_empty() {
        if has_audio {
            let fail_msg = "⚠️ *Chef Amaraki* : Aucun contenu vocal n'a pu être extrait du fichier audio. Aucune action n'est entreprise.";
            state
                .slack_notifier
                .post_message(&event.channel, fail_msg, Some(&thread_id))
                .await;
        } else {
            info!("[ACTION] Aucun texte ni instruction exploitable dans l'événement");
        }
        return Ok(());
    }
    instruction_text = cleaned;

    // 2. Unification Slack + Mnemosyne + Gates HITL (AI-DLC Inception -> Gate -> Construction)
    let session_key = GatekeeperStore::make_key(&event.channel, Some(&thread_id));
    let mut active_workflow = state
        .workflows
        .find_awaiting_gate_by_session(&session_key)
        .await;
    let pending_gate = state.gatekeeper.get_pending(&session_key).await;

    let (agent_name, action_summary, effective_instruction, workflow_id, aidlc_state_md) =
        if active_workflow.is_some() || pending_gate.is_some() {
            match GatekeeperStore::parse_validation(&instruction_text) {
                UserValidationIntent::Yes => {
                    state.gatekeeper.remove_pending(&session_key).await;
                    if let Some(wf) = active_workflow.take() {
                        match state
                            .workflows
                            .resolve_gate(&wf.id, GateDecision::Approve)
                            .await
                        {
                            Ok(resumed) => {
                                let msg = format!(
                                    "✅ *Gate HITL validé* (workflow `{}`) : reprise en phase `{}` pour *{}*...",
                                    resumed.id,
                                    resumed.phase.as_str(),
                                    resumed.agent_name
                                );
                                state
                                    .slack_notifier
                                    .post_message(&event.channel, &msg, Some(&thread_id))
                                    .await;
                                (
                                    resumed.agent_name.clone(),
                                    wf.pending_gate
                                        .map(|g| g.action_summary)
                                        .unwrap_or_else(|| "action validée".to_string()),
                                    resumed.instruction.clone(),
                                    Some(resumed.id.clone()),
                                    Some(resumed.state_markdown.clone()),
                                )
                            }
                            Err(e) => {
                                warn!("[WORKFLOW] ⚠️ Erreur reprise gate '{}': {}", wf.id, e);
                                return Ok(());
                            }
                        }
                    } else if let Some(pending) = pending_gate {
                        (
                            pending.agent_name,
                            pending.action_summary,
                            pending.full_prompt,
                            None,
                            None,
                        )
                    } else {
                        return Ok(());
                    }
                }
                UserValidationIntent::No => {
                    state.gatekeeper.remove_pending(&session_key).await;
                    if let Some(wf) = active_workflow.take() {
                        let _ = state
                            .workflows
                            .resolve_gate(&wf.id, GateDecision::Reject)
                            .await;
                    }
                    state
                        .slack_notifier
                        .post_message(
                            &event.channel,
                            "🛑 *Gate HITL refusé* : l'action a été annulée conformément à votre décision.",
                            Some(&thread_id),
                        )
                        .await;
                    return Ok(());
                }
                UserValidationIntent::Stop => {
                    state.gatekeeper.remove_pending(&session_key).await;
                    if let Some(wf) = active_workflow.take() {
                        let _ = state
                            .workflows
                            .resolve_gate(&wf.id, GateDecision::Abort)
                            .await;
                    }
                    state
                        .slack_notifier
                        .post_message(
                            &event.channel,
                            "⏹️ *Workflow interrompu* : exécution arrêtée à votre demande.",
                            Some(&thread_id),
                        )
                        .await;
                    return Ok(());
                }
                UserValidationIntent::NewInstruction(new_instr) => {
                    state.gatekeeper.remove_pending(&session_key).await;
                    if let Some(wf) = active_workflow.take() {
                        let _ = state
                            .workflows
                            .resolve_gate(&wf.id, GateDecision::Abort)
                            .await;
                    }
                    match evaluate_and_create_workflow(
                        &state,
                        &event.channel,
                        &thread_id,
                        event.user.as_deref(),
                        &session_key,
                        &new_instr,
                    )
                    .await
                    {
                        Some(res) => res,
                        None => return Ok(()),
                    }
                }
            }
        } else {
            match evaluate_and_create_workflow(
                &state,
                &event.channel,
                &thread_id,
                event.user.as_deref(),
                &session_key,
                &instruction_text,
            )
            .await
            {
                Some(res) => res,
                None => return Ok(()),
            }
        };
    instruction_text = effective_instruction;

    let user_str = event.user.as_deref().unwrap_or("inconnu");
    let is_joe = state.slack_notifier.is_joe_user(user_str).await;
    let launch_msg = if is_joe {
        format!(
            "🚀 *Chef Amaraki (Section 9)* : Instruction reçue de Joe pour *{}* (action: _{}_).\nLancement direct de la mission...",
            agent_name, action_summary
        )
    } else {
        format!(
            "🚀 *Chef Amaraki (Section 9)* : Requête reçue pour *{}* (action: _{}_).\nLancement direct de la mission...",
            agent_name, action_summary
        )
    };
    let is_moshi_trigger = event.user.as_deref() == Some("U_JOE") && event.thread_ts.is_none();
    if is_moshi_trigger {
        if let Some(real_ts) = state
            .slack_notifier
            .post_message_with_ts(&event.channel, &launch_msg, None)
            .await
        {
            thread_id = real_ts;
        }
    } else {
        state
            .slack_notifier
            .post_message(&event.channel, &launch_msg, Some(&thread_id))
            .await;
    }

    if let Some(ref client) = state.k8s_client {
        let exists =
            k8s::check_agent_configmap_exists(client, &state.namespace, &agent_name).await?;
        if !exists {
            let err_msg = format!(
                "⚠️ *Chef Amaraki* : Déploiement refusé. ConfigMap de l'agent `{}` introuvable dans le namespace `{}`.",
                agent_name, state.namespace
            );
            state
                .slack_notifier
                .post_message(&event.channel, &err_msg, Some(&thread_id))
                .await;
            state.metrics.record_request(false);
            return Ok(());
        }

        // Vérification de la disponibilité des MCP configurés pour cet agent
        let mcp_warnings =
            k8s::check_agent_mcp_readiness(client, &state.namespace, &agent_name).await;
        if !mcp_warnings.is_empty() {
            let mut warn_text = format!(
                "🛑 *Chef Amaraki (Lancement Refusé - Prérequis MCP Indisponibles)* :\nL'agent *{}* est temporairement *désactivé* car ses serveurs d'outils (MCP) ne sont pas opérationnels dans le cluster :\n",
                agent_name
            );
            for w in &mcp_warnings {
                warn_text.push_str(&format!("• {}\n", w));
            }
            warn_text.push_str("\n_Rapport Chef Amaraki : La mission ne peut pas être exécutée sans ces outils. Veuillez vérifier le déploiement ou l'intégration des services MCP requis._");
            state
                .slack_notifier
                .post_message(&event.channel, &warn_text, Some(&thread_id))
                .await;
            state.metrics.record_request(false);
            return Ok(());
        }

        let handoff_meta = if let Some(ref wf_id) = workflow_id {
            state
                .workflows
                .get(wf_id)
                .await
                .map(|wf| k8s::HandoffMetadata {
                    workflow_id: wf.id.clone(),
                    handoff_depth: wf.handoff_depth,
                    max_depth: wf.max_depth,
                    visited_agents: wf.visited_agents(),
                    traceparent: wf.traceparent.clone(),
                    stage: Some(wf.phase.as_str().to_string()),
                })
        } else {
            None
        };

        match k8s::spawn_agent_job_with_handoff(
            client,
            &state.namespace,
            &state.agent_runner_image,
            &agent_name,
            &instruction_text,
            &event.channel,
            &thread_id,
            &state.metrics,
            aidlc_state_md.as_deref(),
            handoff_meta.as_ref(),
        )
        .await
        {
            Ok(job_id) => {
                if let Some(ref wf_id) = workflow_id {
                    let _ = state
                        .workflows
                        .attach_job_to_current_bolt(wf_id, &job_id)
                        .await;
                }
                let success_msg = format!(
                    "✅ *Job K8s créé* : `{}`\n• *Agent* : *{}*\n• *Namespace* : `{}`\nL'agent exécute sa mission...",
                    job_id, agent_name, state.namespace
                );
                state
                    .slack_notifier
                    .post_message(&event.channel, &success_msg, Some(&thread_id))
                    .await;

                // Suivi en arrière-plan de l'exécution et remontée du résultat dans le fil Slack
                k8s::spawn_job_report_watcher(
                    client.clone(),
                    state.namespace.clone(),
                    job_id.clone(),
                    agent_name.clone(),
                    event.channel.clone(),
                    Some(thread_id.clone()),
                    state.slack_notifier.clone(),
                    state.gradium_tts.clone(),
                    state.metrics.clone(),
                );
            }
            Err(e) => {
                let err_msg = format!(
                    "💥 *Erreur de déploiement Job K8s* pour `{}` : {}",
                    agent_name, e
                );
                state
                    .slack_notifier
                    .post_message(&event.channel, &err_msg, Some(&thread_id))
                    .await;
                return Err(e.into());
            }
        }
    } else {
        let sim_id = format!(
            "{}-sim-{}",
            agent_name,
            &uuid::Uuid::new_v4().to_string()[..8]
        );
        let sim_msg = format!(
            "🤖 *Chef Amaraki* : [Mode autonome] Simulation de mission lancée pour `{}` (ID: `{}`).",
            agent_name, sim_id
        );
        state
            .slack_notifier
            .post_message(&event.channel, &sim_msg, Some(&thread_id))
            .await;

        if state.gradium_tts.is_configured() {
            let sim_speech = format!(
                "Chef Amaraki : En mode autonome, simulation de mission lancée pour {}.",
                agent_name
            );
            if let Ok(audio_bytes) = state.gradium_tts.synthesize(&sim_speech).await {
                state
                    .slack_notifier
                    .upload_audio(
                        &event.channel,
                        Some(&thread_id),
                        &audio_bytes,
                        "simulation_amaraki.wav",
                        &format!("Chef Amaraki - Simulation {}", agent_name),
                    )
                    .await;
            }
        }
        state
            .metrics
            .record_agent_spawn(
                &sim_id,
                &agent_name,
                "opencode/free-default-model",
                &event.channel,
                &instruction_text,
            )
            .await;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_verify_slack_signature_valid_and_invalid() {
        let secret = "test_slack_signing_secret";
        let ts = "1700000000";
        let body = br#"{"type":"url_verification","challenge":"abc"}"#;

        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(b"v0:");
        mac.update(ts.as_bytes());
        mac.update(b":");
        mac.update(body);
        let sig = format!("v0={}", hex::encode(mac.finalize().into_bytes()));

        assert!(verify_slack_signature(secret, ts, &sig, body, 1700000010));
        assert!(!verify_slack_signature(
            secret,
            ts,
            "v0=deadbeef",
            body,
            1700000010
        ));
        assert!(!verify_slack_signature(secret, ts, &sig, body, 1700000500));
    }

    #[test]
    fn test_is_audio_or_video_file_extensions() {
        for ext in [".mp3", ".wav", ".m4a", ".ogg", ".mp4", ".mov", ".webm"] {
            let f = SlackFileDetail {
                id: "F1".to_string(),
                name: Some(format!("voice{}", ext)),
                mimetype: None,
                filetype: None,
                url_private_download: None,
                url_private: None,
            };
            assert!(
                is_audio_or_video_file(&f),
                "Expected {} to be detected",
                ext
            );
        }
        let txt = SlackFileDetail {
            id: "F2".to_string(),
            name: Some("notes.txt".to_string()),
            mimetype: Some("text/plain".to_string()),
            filetype: None,
            url_private_download: None,
            url_private: None,
        };
        assert!(!is_audio_or_video_file(&txt));
    }

    #[tokio::test]
    async fn test_slack_process_agent_request_consults_mnemosyne_and_enforces_hitl_gate() {
        use axum::routing::get;
        use tokio::net::TcpListener;

        let mock_app = Router::new()
            .route(
                "/api/v1/search",
                get(|| async {
                    Json(serde_json::json!({
                        "results": [{
                            "agent_name": "opencode-cluster-remediator",
                            "description": "Corriger le cluster",
                            "sensitivity_level": "high",
                            "allowed": true
                        }]
                    }))
                }),
            )
            .route(
                "/api/v1/decisions",
                post(|| async { Json(serde_json::json!({ "status": "ok" })) }),
            )
            .route(
                "/api/v1/memories",
                post(|| async { Json(serde_json::json!({ "status": "ok" })) }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, mock_app).await.unwrap();
        });
        let mock_url = format!("http://{}", addr);

        let state_path =
            std::env::temp_dir().join(format!("amaraki-slack-hitl-{}.json", uuid::Uuid::new_v4()));
        let mnemosyne = Arc::new(MnemosyneClient::with_url_and_timeout(
            &mock_url,
            std::time::Duration::from_millis(200),
        ));
        let workflows = Arc::new(WorkflowStore::with_state_path(
            state_path.clone(),
            Some(mnemosyne.clone()),
        ));

        let app_state = Arc::new(AppState {
            k8s_client: None,
            namespace: "amaraki-qa".to_string(),
            agent_runner_image: "ghcr.io/jzacharie/opencode:latest".to_string(),
            metrics: Arc::new(MetricsStore::new()),
            auth: Arc::new(AuthConfig::from_env()),
            slack_notifier: Arc::new(SlackNotifier::new()),
            gatekeeper: Arc::new(GatekeeperStore::new()),
            gradium_tts: Arc::new(GradiumTts::new()),
            mnemosyne,
            workflows: workflows.clone(),
        });

        // 1. Initial Slack message triggers Mnemosyne & pauses on HITL gate
        let ev1 = SlackEventDetail {
            r#type: "app_mention".to_string(),
            channel: "C_AI".to_string(),
            user: Some("U_JOE".to_string()),
            text: Some("<@AMARAKI> Déploie le correctif en prod".to_string()),
            ts: "1700.10".to_string(),
            thread_ts: None,
            files: vec![],
            bot_id: None,
            subtype: None,
        };
        process_agent_request(app_state.clone(), ev1).await.unwrap();

        let paused = workflows
            .find_awaiting_gate_by_session("C_AI:1700.10")
            .await
            .expect("Workflow should be paused on HITL gate");
        assert_eq!(paused.agent_name, "opencode-cluster-remediator");
        assert_eq!(paused.status, WorkflowStatus::AwaitingHitl);

        // 2. Reply "Oui" in thread -> resumes workflow & spawns simulated execution
        let ev2 = SlackEventDetail {
            r#type: "message".to_string(),
            channel: "C_AI".to_string(),
            user: Some("U_JOE".to_string()),
            text: Some("Oui".to_string()),
            ts: "1700.11".to_string(),
            thread_ts: Some("1700.10".to_string()),
            files: vec![],
            bot_id: None,
            subtype: None,
        };
        process_agent_request(app_state.clone(), ev2).await.unwrap();

        let resumed = workflows.get(&paused.id).await.unwrap();
        assert_eq!(resumed.status, WorkflowStatus::Active);
        assert_eq!(resumed.phase, workflow::WorkflowPhase::Construction);

        let _ = std::fs::remove_file(&state_path);
    }
}
