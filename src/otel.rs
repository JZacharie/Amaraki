//! Module OpenTelemetry OTLP pour exporter les traces et métriques d'Amaraki vers OpenObserve.
//!
//! Variables d'environnement :
//! - OTEL_EXPORTER_OTLP_ENDPOINT : Endpoint OTLP HTTP (défaut : "http://o2-openobserve-router.openobserve.svc.cluster.local:5080/api/default")
//! - OPENOBSERVE_AUTH : Header Authorization (défaut : "Basic bGxtLmRlZmF1bHRAc2EuaW50ZXJuYWw6S2hlbm8xUTNXTGl6UzYyWg==")
//! - OTEL_SERVICE_NAME : Nom du service (défaut : "amaraki")

use axum::http::HeaderMap;
use opentelemetry::trace::{
    SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState, TracerProvider as _,
};
use opentelemetry::Context;
use opentelemetry_otlp::{WithExportConfig, WithHttpConfig};
use opentelemetry_sdk::trace::SdkTracerProvider;
use std::collections::HashMap;
use tracing_opentelemetry::OpenTelemetrySpanExt;

pub fn setup_otel() -> Option<SdkTracerProvider> {
    let endpoint = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").unwrap_or_else(|_| {
        "http://o2-openobserve-router.openobserve.svc.cluster.local:5080/api/default".to_string()
    });

    let auth_header = std::env::var("OPENOBSERVE_AUTH").unwrap_or_else(|_| {
        "Basic bGxtLmRlZmF1bHRAc2EuaW50ZXJuYWw6S2hlbm8xUTNXTGl6UzYyWg==".to_string()
    });

    let service_name = std::env::var("OTEL_SERVICE_NAME").unwrap_or_else(|_| "amaraki".to_string());

    let traces_url = format!("{}/v1/traces", endpoint.trim_end_matches('/'));

    eprintln!(
        "[amaraki] 📡 OpenTelemetry OTLP — Initialisation de l'export vers OpenObserve (endpoint: {}, service: {})",
        traces_url, service_name
    );

    let mut headers = HashMap::new();
    headers.insert("Authorization".to_string(), auth_header);

    let exporter = match opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .with_endpoint(traces_url)
        .with_headers(headers)
        .build()
    {
        Ok(exp) => exp,
        Err(e) => {
            eprintln!(
                "[amaraki] ⚠️ Échec de la construction de l'exporteur OTLP : {}",
                e
            );
            return None;
        }
    };

    let provider = SdkTracerProvider::builder()
        .with_batch_exporter(exporter)
        .build();

    let _tracer = provider.tracer(service_name);
    opentelemetry::global::set_tracer_provider(provider.clone());

    eprintln!("[amaraki] ✅ OpenTelemetry OTLP — Export vers OpenObserve activé");
    Some(provider)
}

/// Parses a W3C `traceparent` header (`00-<32hex>-<16hex>-<2hex>`) into an OpenTelemetry
/// remote `SpanContext`. Returns `None` if malformed or if trace/span IDs are all zeros.
pub fn parse_traceparent(raw: &str) -> Option<SpanContext> {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() != 4 {
        return None;
    }
    let version = parts[0];
    let trace_hex = parts[1];
    let span_hex = parts[2];
    let flags_hex = parts[3];

    if version.len() != 2
        || !version.bytes().all(|b| b.is_ascii_hexdigit())
        || version.eq_ignore_ascii_case("ff")
    {
        return None;
    }
    if trace_hex.len() != 32 || !trace_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if span_hex.len() != 16 || !span_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if flags_hex.len() != 2 || !flags_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }

    let trace_id = TraceId::from_hex(&trace_hex.to_ascii_lowercase()).ok()?;
    let span_id = SpanId::from_hex(&span_hex.to_ascii_lowercase()).ok()?;
    if trace_id == TraceId::INVALID || span_id == SpanId::INVALID {
        return None;
    }
    let flags_byte = u8::from_str_radix(flags_hex, 16).ok()?;
    Some(SpanContext::new(
        trace_id,
        span_id,
        TraceFlags::new(flags_byte),
        true,
        TraceState::default(),
    ))
}

/// Formats a `SpanContext` into a canonical W3C `traceparent` string.
pub fn format_span_context(sc: &SpanContext) -> String {
    format!(
        "00-{}-{}-{:02x}",
        sc.trace_id(),
        sc.span_id(),
        sc.trace_flags().to_u8()
    )
}

/// Generates a random non-zero 16-byte trace ID (32 hex chars) and 8-byte span ID (16 hex chars).
fn new_random_span_id_hex() -> String {
    let bytes = *uuid::Uuid::new_v4().as_bytes();
    let hex_str = hex::encode(&bytes[..8]);
    if hex_str == "0000000000000000" {
        "0000000000000001".to_string()
    } else {
        hex_str
    }
}

fn new_random_trace_id_hex() -> String {
    let bytes = *uuid::Uuid::new_v4().as_bytes();
    let hex_str = hex::encode(bytes);
    if hex_str == "00000000000000000000000000000000" {
        "00000000000000000000000000000001".to_string()
    } else {
        hex_str
    }
}

/// Extracts the 32-hex `trace_id` from a valid W3C `traceparent` string.
pub fn extract_trace_id(traceparent: &str) -> Option<String> {
    parse_traceparent(traceparent).map(|sc| sc.trace_id().to_string())
}

/// Returns the active W3C `traceparent` from either the current `tracing` span's OpenTelemetry
/// context or `opentelemetry::Context::current()`, if valid.
pub fn current_traceparent() -> Option<String> {
    let tracing_ctx = tracing::Span::current().context();
    let tracing_sc = tracing_ctx.span().span_context().clone();
    if tracing_sc.is_valid() {
        return Some(format_span_context(&tracing_sc));
    }
    let otel_ctx = Context::current();
    let otel_sc = otel_ctx.span().span_context().clone();
    if otel_sc.is_valid() {
        return Some(format_span_context(&otel_sc));
    }
    None
}

/// Returns the active W3C `traceparent` if valid, or generates a fresh W3C `00-<trace_id>-<span_id>-01`.
pub fn current_or_new_traceparent() -> String {
    if let Some(tp) = current_traceparent() {
        return tp;
    }
    format!(
        "00-{}-{}-01",
        new_random_trace_id_hex(),
        new_random_span_id_hex()
    )
}

/// Derives a child W3C `traceparent` from an optional parent `traceparent` (preserving the
/// parent's `trace_id` with a fresh `span_id`), or falls back to `current_or_new_traceparent()`.
pub fn derive_child_traceparent(parent_traceparent: Option<&str>) -> String {
    if let Some(parent) = parent_traceparent.and_then(parse_traceparent) {
        return format!("00-{}-{}-01", parent.trace_id(), new_random_span_id_hex());
    }
    current_or_new_traceparent()
}

/// Attaches a remote parent `traceparent` to a `tracing::Span` so OpenTelemetry records
/// parent/child relationships across async stages and K8s Job boundaries.
pub fn attach_parent_traceparent(span: &tracing::Span, parent_traceparent: Option<&str>) {
    if let Some(sc) = parent_traceparent.and_then(parse_traceparent) {
        let parent_ctx = Context::new().with_remote_span_context(sc);
        let _ = span.set_parent(parent_ctx);
    }
}

/// Returns the W3C `traceparent` of a `tracing::Span` if it has a valid OpenTelemetry `SpanContext`.
pub fn span_traceparent(span: &tracing::Span) -> Option<String> {
    let ctx = span.context();
    let sc = ctx.span().span_context().clone();
    if sc.is_valid() {
        Some(format_span_context(&sc))
    } else {
        None
    }
}

/// Extracts and validates a W3C `traceparent` header from incoming HTTP request headers.
pub fn extract_traceparent_from_headers(headers: &HeaderMap) -> Option<String> {
    headers
        .get("traceparent")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_traceparent)
        .map(|sc| format_span_context(&sc))
}

/// Resolves the OTLP endpoint configured for Amaraki & downstream agent runners.
pub fn resolve_otlp_endpoint() -> String {
    std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            "http://o2-openobserve-router.openobserve.svc.cluster.local:5080/api/default"
                .to_string()
        })
}

/// Maximum length (in Unicode scalar values) for standard OTel span attributes.
pub const MAX_OTEL_ATTR_LEN: usize = 256;
/// Maximum length (in Unicode scalar values) for OTel tool/output preview attributes.
pub const MAX_OTEL_TOOL_OUTPUT_LEN: usize = 512;
/// Maximum length (in Unicode scalar values) for `OTEL_RESOURCE_ATTRIBUTES` values.
pub const MAX_OTEL_RESOURCE_VALUE_LEN: usize = 128;

/// Strips ANSI escape sequences (CSI/OSC) and control characters from untrusted external
/// strings, normalizes whitespace, and bounds the result to `max_chars` to prevent
/// telemetry poisoning, log/attribute injection, and unbounded payload export to OpenObserve.
pub fn sanitize_otel_attribute(raw: &str, max_chars: usize) -> String {
    let mut cleaned = String::with_capacity(raw.len().min(max_chars.saturating_mul(4)));
    let mut chars = raw.chars().peekable();
    let mut last_was_space = false;

    while let Some(c) = chars.next() {
        // Strip ANSI escape sequences: ESC [ ... <final_byte> or ESC ] ... (BEL | ESC \)
        if c == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }

        if c == '\0' {
            continue;
        }

        if c == '\n' || c == '\r' || c == '\t' || c == ' ' {
            if !cleaned.is_empty() && !last_was_space {
                cleaned.push(' ');
                last_was_space = true;
            }
            continue;
        }

        if c.is_control() {
            continue;
        }

        cleaned.push(c);
        last_was_space = false;
    }

    let trimmed = cleaned.trim_end();
    if max_chars == 0 {
        return String::new();
    }
    let char_count = trimmed.chars().count();
    if char_count <= max_chars {
        return trimmed.to_string();
    }
    if max_chars <= 3 {
        return trimmed.chars().take(max_chars).collect();
    }
    let mut bounded: String = trimmed.chars().take(max_chars - 3).collect();
    bounded.push_str("...");
    bounded
}

/// Sanitizes an untrusted value for inclusion in `OTEL_RESOURCE_ATTRIBUTES`,
/// additionally neutralising `,` and `=` delimiters to prevent attribute injection.
pub fn sanitize_otel_resource_value(raw: &str, max_chars: usize) -> String {
    sanitize_otel_attribute(raw, max_chars).replace([',', '='], "_")
}

/// Formats normalized `token_usage` attribute for OpenTelemetry spans.
pub fn format_token_usage_attr(
    input_tokens: u64,
    output_tokens: u64,
    total_tokens: u64,
    available: bool,
) -> String {
    if !available {
        return "unavailable".to_string();
    }
    format!(
        "input={};output={};total={}",
        input_tokens, output_tokens, total_tokens
    )
}

/// Normalized attributes for a multi-stage Amaraki workflow OTel span.
#[derive(Debug, Clone, Copy)]
pub struct StageSpanContext<'a> {
    pub workflow_id: &'a str,
    pub stage: &'a str,
    pub attempt: u32,
    pub agent_name: &'a str,
    pub model: Option<&'a str>,
    pub token_usage: Option<&'a str>,
    pub parent_traceparent: Option<&'a str>,
}

/// Creates a normalized `amaraki.workflow.stage` span correlated with `parent_traceparent`
/// and carrying sanitized `stage`, `attempt`, `agent_name`, `model`, and `token_usage`.
pub fn create_stage_span(ctx: &StageSpanContext<'_>) -> tracing::Span {
    let wf_id = sanitize_otel_attribute(ctx.workflow_id, MAX_OTEL_ATTR_LEN);
    let stage = sanitize_otel_attribute(ctx.stage, MAX_OTEL_ATTR_LEN);
    let agent = sanitize_otel_attribute(ctx.agent_name, MAX_OTEL_ATTR_LEN);
    let model = sanitize_otel_attribute(ctx.model.unwrap_or("unspecified"), MAX_OTEL_ATTR_LEN);
    let token_usage =
        sanitize_otel_attribute(ctx.token_usage.unwrap_or("pending"), MAX_OTEL_ATTR_LEN);
    let attempt = ctx.attempt.max(1);

    let span = tracing::info_span!(
        "amaraki.workflow.stage",
        workflow_id = %wf_id,
        stage = %stage,
        attempt = attempt,
        agent_name = %agent,
        model = %model,
        token_usage = %token_usage
    );
    attach_parent_traceparent(&span, ctx.parent_traceparent);
    span
}

/// Builds comma-separated `OTEL_RESOURCE_ATTRIBUTES` for a K8s agent runner Job.
#[allow(dead_code)]
pub fn build_otel_resource_attributes(
    job_id: &str,
    agent_name: &str,
    workflow_id: Option<&str>,
    issue_repo: Option<&str>,
    issue_number: Option<u64>,
) -> String {
    build_otel_resource_attributes_with_stage(
        job_id,
        agent_name,
        workflow_id,
        None,
        None,
        issue_repo,
        issue_number,
    )
}

/// Builds comma-separated `OTEL_RESOURCE_ATTRIBUTES` including optional multi-stage
/// `amaraki.stage` and `amaraki.attempt` metadata, with strict sanitization.
pub fn build_otel_resource_attributes_with_stage(
    job_id: &str,
    agent_name: &str,
    workflow_id: Option<&str>,
    stage: Option<&str>,
    attempt: Option<u32>,
    issue_repo: Option<&str>,
    issue_number: Option<u64>,
) -> String {
    let mut attrs = vec![
        format!(
            "amaraki.job_id={}",
            sanitize_otel_resource_value(job_id, MAX_OTEL_RESOURCE_VALUE_LEN)
        ),
        format!(
            "amaraki.agent={}",
            sanitize_otel_resource_value(agent_name, MAX_OTEL_RESOURCE_VALUE_LEN)
        ),
    ];
    if let Some(wf) = workflow_id.filter(|s| !s.trim().is_empty()) {
        attrs.push(format!(
            "amaraki.workflow_id={}",
            sanitize_otel_resource_value(wf, MAX_OTEL_RESOURCE_VALUE_LEN)
        ));
    }
    if let Some(st) = stage.filter(|s| !s.trim().is_empty()) {
        attrs.push(format!(
            "amaraki.stage={}",
            sanitize_otel_resource_value(st, MAX_OTEL_RESOURCE_VALUE_LEN)
        ));
    }
    if let Some(att) = attempt {
        attrs.push(format!("amaraki.attempt={}", att.max(1)));
    }
    if let Some(repo) = issue_repo.filter(|s| !s.trim().is_empty()) {
        attrs.push(format!(
            "issue.repo={}",
            sanitize_otel_resource_value(repo, MAX_OTEL_RESOURCE_VALUE_LEN)
        ));
    }
    if let Some(num) = issue_number {
        attrs.push(format!("issue.number={}", num));
    }
    attrs.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn test_parse_traceparent_valid_and_invalid() {
        let valid = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let sc = parse_traceparent(valid).expect("valid traceparent should parse");
        assert_eq!(
            sc.trace_id().to_string(),
            "4bf92f3577b34da6a3ce929d0e0e4736"
        );
        assert_eq!(sc.span_id().to_string(), "00f067aa0ba902b7");
        assert!(sc.is_sampled());
        assert_eq!(format_span_context(&sc), valid);

        assert!(parse_traceparent("").is_none());
        assert!(parse_traceparent("invalid").is_none());
        // All-zero trace_id is invalid per W3C spec
        assert!(
            parse_traceparent("00-00000000000000000000000000000000-00f067aa0ba902b7-01").is_none()
        );
        // All-zero span_id is invalid per W3C spec
        assert!(
            parse_traceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01").is_none()
        );
        // Version ff is invalid per W3C spec
        assert!(
            parse_traceparent("ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01").is_none()
        );
    }

    #[test]
    fn test_derive_child_traceparent_preserves_trace_id() {
        let parent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let child = derive_child_traceparent(Some(parent));
        assert_ne!(child, parent);
        assert_eq!(
            extract_trace_id(&child).as_deref(),
            Some("4bf92f3577b34da6a3ce929d0e0e4736")
        );
        assert!(parse_traceparent(&child).is_some());

        let fresh = derive_child_traceparent(None);
        assert!(parse_traceparent(&fresh).is_some());
        assert_ne!(extract_trace_id(&fresh), extract_trace_id(parent));
    }

    #[test]
    fn test_extract_traceparent_from_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "traceparent",
            HeaderValue::from_static("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"),
        );
        assert_eq!(
            extract_traceparent_from_headers(&headers).as_deref(),
            Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
        );

        headers.insert("traceparent", HeaderValue::from_static("bad-value"));
        assert!(extract_traceparent_from_headers(&headers).is_none());
    }

    #[test]
    fn test_attach_parent_traceparent_propagates_trace_id_to_child_span() {
        let provider = SdkTracerProvider::builder().build();
        let tracer = provider.tracer("amaraki-test");
        let otel_layer = tracing_opentelemetry::layer().with_tracer(tracer);
        let subscriber = tracing_subscriber::registry().with(otel_layer);

        let parent_tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

        tracing::subscriber::with_default(subscriber, || {
            let span = tracing::info_span!("amaraki.k8s.job.spawn", job_id = "dev-123");
            attach_parent_traceparent(&span, Some(parent_tp));
            let _guard = span.enter();

            let child_tp = span_traceparent(&span).expect("span should have OTel context");
            assert_eq!(
                extract_trace_id(&child_tp).as_deref(),
                Some("4bf92f3577b34da6a3ce929d0e0e4736")
            );
            assert_ne!(child_tp, parent_tp);

            // current_traceparent() inside the entered span must match the child span
            assert_eq!(current_traceparent().as_deref(), Some(child_tp.as_str()));
        });
    }

    #[test]
    fn test_build_otel_resource_attributes() {
        let attrs = build_otel_resource_attributes(
            "dev-1234",
            "opencode",
            Some("wf-abc"),
            Some("JZacharie/Amaraki"),
            Some(72),
        );
        assert!(attrs.contains("amaraki.job_id=dev-1234"));
        assert!(attrs.contains("amaraki.agent=opencode"));
        assert!(attrs.contains("amaraki.workflow_id=wf-abc"));
        assert!(attrs.contains("issue.repo=JZacharie/Amaraki"));
        assert!(attrs.contains("issue.number=72"));
    }

    #[test]
    fn test_sanitize_otel_attribute_strips_ansi_controls_and_bounds_utf8() {
        let poisoned =
            "feat(otel): \x1b[31mFAKE_ERROR\x1b[0m\n\r\t\0injected=line\x1b]0;title\x07  end";
        let sanitized = sanitize_otel_attribute(poisoned, MAX_OTEL_ATTR_LEN);
        assert_eq!(sanitized, "feat(otel): FAKE_ERROR injected=line end");
        assert!(!sanitized.contains('\x1b'));
        assert!(!sanitized.contains('\n'));
        assert!(!sanitized.contains('\r'));
        assert!(!sanitized.contains('\0'));

        // Multi-byte UTF-8 truncation must never panic and must respect max_chars
        let long_utf8 = "é🚀".repeat(20);
        let bounded = sanitize_otel_attribute(&long_utf8, 10);
        assert_eq!(bounded.chars().count(), 10);
        assert!(bounded.ends_with("..."));
    }

    #[test]
    fn test_sanitize_otel_resource_value_prevents_attribute_injection() {
        let poisoned_repo = "JZacharie/Amaraki,service.name=hijacked\n\x1b[31m=true";
        let attrs = build_otel_resource_attributes_with_stage(
            "job-1",
            "opencode",
            Some("wf-1"),
            Some("construction"),
            Some(2),
            Some(poisoned_repo),
            Some(78),
        );
        assert!(attrs.contains("amaraki.stage=construction"));
        assert!(attrs.contains("amaraki.attempt=2"));
        assert!(!attrs.contains(",service.name="));
        assert!(attrs.contains("issue.repo=JZacharie/Amaraki_service.name_hijacked _true"));
    }

    #[test]
    fn test_format_token_usage_attr() {
        assert_eq!(
            format_token_usage_attr(1200, 350, 1550, true),
            "input=1200;output=350;total=1550"
        );
        assert_eq!(format_token_usage_attr(0, 0, 0, false), "unavailable");
    }

    #[test]
    fn test_multistage_spans_correlate_on_single_trace_and_sanitize_attributes() {
        use std::sync::{Arc, Mutex};
        use tracing::field::{Field, Visit};
        use tracing_subscriber::layer::Context as LayerContext;
        use tracing_subscriber::Layer;

        #[derive(Default, Clone)]
        struct CapturedSpan {
            name: String,
            fields: HashMap<String, String>,
        }

        struct FieldVisitor<'a>(&'a mut HashMap<String, String>);
        impl<'a> Visit for FieldVisitor<'a> {
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                self.0
                    .insert(field.name().to_string(), format!("{:?}", value));
            }
            fn record_str(&mut self, field: &Field, value: &str) {
                self.0.insert(field.name().to_string(), value.to_string());
            }
            fn record_u64(&mut self, field: &Field, value: u64) {
                self.0.insert(field.name().to_string(), value.to_string());
            }
        }

        struct CaptureLayer(Arc<Mutex<Vec<CapturedSpan>>>);
        impl<S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>> Layer<S>
            for CaptureLayer
        {
            fn on_new_span(
                &self,
                attrs: &tracing::span::Attributes<'_>,
                _id: &tracing::span::Id,
                _ctx: LayerContext<'_, S>,
            ) {
                let mut fields = HashMap::new();
                attrs.record(&mut FieldVisitor(&mut fields));
                self.0.lock().unwrap().push(CapturedSpan {
                    name: attrs.metadata().name().to_string(),
                    fields,
                });
            }
        }

        let captured = Arc::new(Mutex::new(Vec::new()));
        let provider = SdkTracerProvider::builder().build();
        let tracer = provider.tracer("amaraki-multistage-test");
        let otel_layer = tracing_opentelemetry::layer().with_tracer(tracer);
        let subscriber = tracing_subscriber::registry()
            .with(otel_layer)
            .with(CaptureLayer(captured.clone()));

        let root_tp = "00-11112222333344445555666677778888-9999aaaabbbbcccc-01";

        tracing::subscriber::with_default(subscriber, || {
            let s1 = create_stage_span(&StageSpanContext {
                workflow_id: "wf-78",
                stage: "inception",
                attempt: 1,
                agent_name: "architect-inception",
                model: Some("claude-sonnet-4"),
                token_usage: Some("input=100;output=50;total=150"),
                parent_traceparent: Some(root_tp),
            });
            let tp1 = span_traceparent(&s1).expect("stage 1 traceparent");
            assert_eq!(
                extract_trace_id(&tp1).as_deref(),
                Some("11112222333344445555666677778888")
            );

            let s2 = create_stage_span(&StageSpanContext {
                workflow_id: "wf-78",
                stage: "construction",
                attempt: 2,
                agent_name: "builder\x1b[31m\n-evil",
                model: Some("gpt-5\0-codex"),
                token_usage: Some("input=500;output=200;total=700"),
                parent_traceparent: Some(&tp1),
            });
            let tp2 = span_traceparent(&s2).expect("stage 2 traceparent");
            assert_eq!(
                extract_trace_id(&tp2).as_deref(),
                Some("11112222333344445555666677778888")
            );
            assert_ne!(tp1, tp2);
        });

        let spans = captured.lock().unwrap();
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].name, "amaraki.workflow.stage");
        assert_eq!(
            spans[0].fields.get("stage").map(String::as_str),
            Some("inception")
        );
        assert_eq!(
            spans[0].fields.get("attempt").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            spans[0].fields.get("agent_name").map(String::as_str),
            Some("architect-inception")
        );
        assert_eq!(
            spans[0].fields.get("model").map(String::as_str),
            Some("claude-sonnet-4")
        );
        assert_eq!(
            spans[0].fields.get("token_usage").map(String::as_str),
            Some("input=100;output=50;total=150")
        );

        assert_eq!(
            spans[1].fields.get("stage").map(String::as_str),
            Some("construction")
        );
        assert_eq!(
            spans[1].fields.get("attempt").map(String::as_str),
            Some("2")
        );
        assert_eq!(
            spans[1].fields.get("agent_name").map(String::as_str),
            Some("builder -evil")
        );
        assert_eq!(
            spans[1].fields.get("model").map(String::as_str),
            Some("gpt-5-codex")
        );
    }
}
