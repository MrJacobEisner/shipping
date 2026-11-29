use axum::http::{HeaderMap, HeaderValue};
use serde_json::json;
use std::{env, time::Duration};
use tokio::sync::mpsc;
use uuid::Uuid;

#[derive(Clone)]
pub struct Zipkin {
    spans: mpsc::Sender<serde_json::Value>,
}

pub struct Span {
    id: String,
    trace_id: String,
    parent_id: Option<String>,
    timestamp: i64,
    sampled: bool,
}

impl Span {
    pub fn new(headers: &HeaderMap) -> Self {
        let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
        let hex_id = |name, lengths: &[usize]| {
            header(name)
                .filter(|value| {
                    lengths.contains(&value.len()) && value.bytes().all(|b| b.is_ascii_hexdigit())
                })
                .map(str::to_ascii_lowercase)
        };
        Self {
            id: Uuid::new_v4().simple().to_string()[..16].to_owned(),
            trace_id: hex_id("x-b3-traceid", &[16, 32])
                .unwrap_or_else(|| Uuid::new_v4().simple().to_string()),
            parent_id: hex_id("x-b3-spanid", &[16]),
            timestamp: chrono::Utc::now().timestamp_micros(),
            sampled: header("x-b3-sampled") != Some("0"),
        }
    }

    pub fn add_response_headers(&self, headers: &mut HeaderMap) {
        if let (Ok(trace_id), Ok(span_id)) = (
            HeaderValue::from_str(&self.trace_id),
            HeaderValue::from_str(&self.id),
        ) {
            headers.insert("x-b3-traceid", trace_id);
            headers.insert("x-b3-spanid", span_id);
        }
    }
}

impl Zipkin {
    pub fn from_env() -> Option<Self> {
        let enabled = env::var("ZIPKIN_ENABLED").or_else(|_| env::var("zipkin_enabled"));
        if !enabled.is_ok_and(|value| value.eq_ignore_ascii_case("true")) {
            return None;
        }
        let host = env::var("ZIPKIN_HOST")
            .or_else(|_| env::var("zipkin_host"))
            .unwrap_or_else(|_| "zipkin".into());
        let endpoint = format!("http://{host}:9411/api/v2/spans");
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .expect("valid Zipkin client settings");
        let (spans, mut queue) = mpsc::channel(256);
        tokio::spawn(async move {
            while let Some(span) = queue.recv().await {
                let mut batch = vec![span];
                while batch.len() < 64 {
                    match queue.try_recv() {
                        Ok(span) => batch.push(span),
                        Err(_) => break,
                    }
                }
                if let Err(error) = client
                    .post(&endpoint)
                    .json(&batch)
                    .send()
                    .await
                    .and_then(|response| response.error_for_status())
                {
                    tracing::debug!(%error, "Zipkin report failed");
                }
            }
        });
        Some(Self { spans })
    }

    pub fn report(&self, span: Span, method: &str, route: &str, status: &str, elapsed: Duration) {
        if !span.sampled {
            return;
        }
        let mut payload = json!({
            "id": span.id,
            "traceId": span.trace_id,
            "kind": "SERVER",
            "name": format!("{method} {route}"),
            "timestamp": span.timestamp,
            "duration": elapsed.as_micros().max(1) as u64,
            "localEndpoint": {"serviceName": "shipping"},
            "tags": {"http.method": method, "http.route": route, "http.status_code": status}
        });
        if let Some(parent_id) = span.parent_id {
            payload["parentId"] = json!(parent_id);
        }
        if self.spans.try_send(payload).is_err() {
            tracing::debug!("Zipkin report queue is unavailable");
        }
    }
}
