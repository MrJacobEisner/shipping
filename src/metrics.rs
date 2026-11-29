use axum::{
    body::Body,
    extract::{Request, State},
    middleware::Next,
    response::{IntoResponse, Response},
};
use prometheus::{
    Encoder, HistogramOpts, HistogramVec, IntCounterVec, Opts, Registry, TextEncoder,
};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone)]
pub struct Metrics {
    pub registry: Arc<Registry>,
    pub request_duration: HistogramVec,
    pub http_requests: IntCounterVec,
}

impl Metrics {
    pub fn new() -> Self {
        let registry = Registry::new();

        let request_duration = HistogramVec::new(
            HistogramOpts::new(
                "request_duration_seconds",
                "Request duration in seconds.",
            )
            .buckets(vec![
                0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
            ]),
            &["service", "method", "route", "status_code"],
        )
        .expect("request_duration histogram");

        let http_requests = IntCounterVec::new(
            Opts::new("http_requests_total", "Total HTTP requests"),
            &["method", "route", "status_code"],
        )
        .expect("http_requests counter");

        registry
            .register(Box::new(request_duration.clone()))
            .expect("register request_duration");
        registry
            .register(Box::new(http_requests.clone()))
            .expect("register http_requests");

        // Process metrics (approximation of Java DefaultExports).
        let process_start = prometheus::Gauge::new(
            "process_start_time_seconds",
            "Start time of the process since unix epoch in seconds.",
        )
        .expect("process_start gauge");
        process_start.set(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0),
        );
        registry
            .register(Box::new(process_start))
            .expect("register process_start");

        Self {
            registry: Arc::new(registry),
            request_duration,
            http_requests,
        }
    }

    pub fn encode(&self) -> String {
        let encoder = TextEncoder::new();
        let metric_families = self.registry.gather();
        let mut buffer = Vec::new();
        encoder.encode(&metric_families, &mut buffer).unwrap_or_default();
        String::from_utf8(buffer).unwrap_or_default()
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

fn normalize_route(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("/shipping/") {
        if !rest.is_empty() && rest != "shipping" {
            return "/shipping/{id}".to_string();
        }
    }
    path.to_string()
}

pub async fn http_metrics_middleware(
    State(metrics): State<Metrics>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().to_string();
    let path = req.uri().path().to_string();
    let route = normalize_route(&path);
    let start = Instant::now();

    let response = next.run(req).await;
    let status = response.status().as_u16().to_string();
    let elapsed = start.elapsed().as_secs_f64();

    metrics
        .request_duration
        .with_label_values(&["shipping", &method, &route, &status])
        .observe(elapsed);
    metrics
        .http_requests
        .with_label_values(&[&method, &route, &status])
        .inc();

    response
}

pub fn metrics_response(body: String) -> Response {
    Response::builder()
        .status(200)
        .header(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )
        .body(Body::from(body))
        .unwrap()
        .into_response()
}
