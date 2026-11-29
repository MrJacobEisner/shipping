//! Prometheus metrics.
//!
//! `request_duration_seconds` is a histogram with labels
//! `service`, `method`, `route`, `status_code` and the same buckets as the Java
//! simpleclient defaults, so existing dashboards/queries keep working. `route`
//! is the matched route template (`/shipping/{id}`), never the raw path.

use std::sync::Arc;
use std::time::Instant;

use axum::extract::{MatchedPath, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use prometheus::{Encoder, HistogramOpts, HistogramVec, Registry, TextEncoder};

pub const METRIC_NAME: &str = "request_duration_seconds";
pub const LABELS: [&str; 4] = ["service", "method", "route", "status_code"];
/// io.prometheus simpleclient `Histogram.DEFAULT_BUCKETS`.
pub const BUCKETS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 2.5, 5.0, 7.5, 10.0,
];

#[derive(Clone)]
pub struct Metrics {
    inner: Arc<Inner>,
}

struct Inner {
    registry: Registry,
    request_duration: HistogramVec,
    service: String,
}

impl Metrics {
    pub fn new(service: impl Into<String>) -> Self {
        let registry = Registry::new();
        let request_duration = HistogramVec::new(
            HistogramOpts::new(METRIC_NAME, "Request duration in seconds.")
                .buckets(BUCKETS.to_vec()),
            &LABELS,
        )
        .expect("valid histogram definition");
        registry
            .register(Box::new(request_duration.clone()))
            .expect("register histogram");

        #[cfg(target_os = "linux")]
        {
            let pc = prometheus::process_collector::ProcessCollector::for_self();
            // Not fatal if /proc is unavailable.
            let _ = registry.register(Box::new(pc));
        }

        Self {
            inner: Arc::new(Inner {
                registry,
                request_duration,
                service: service.into(),
            }),
        }
    }

    pub fn observe(&self, method: &str, route: &str, status: u16, seconds: f64) {
        self.inner
            .request_duration
            .with_label_values(&[
                self.inner.service.as_str(),
                method,
                route,
                &status.to_string(),
            ])
            .observe(seconds);
    }

    /// Text exposition format.
    pub fn render(&self) -> String {
        let mut buf = Vec::new();
        TextEncoder::new()
            .encode(&self.inner.registry.gather(), &mut buf)
            .expect("text encoding cannot fail");
        String::from_utf8(buf).expect("prometheus text is UTF-8")
    }
}

/// Axum middleware recording request latency for matched routes.
/// Unmatched requests (404) and `/metrics` itself are not recorded, like the
/// Java interceptor which only saw requests that hit a handler mapping.
pub async fn track(State(metrics): State<Metrics>, req: Request, next: Next) -> Response {
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned());
    let method = req.method().as_str().to_owned();
    let start = Instant::now();
    let resp = next.run(req).await;
    if let Some(route) = route.filter(|r| r != "/metrics") {
        metrics.observe(
            &method,
            &route,
            resp.status().as_u16(),
            start.elapsed().as_secs_f64(),
        );
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_histogram_with_java_labels_and_buckets() {
        let m = Metrics::new("shipping");
        m.observe("GET", "/shipping/{id}", 200, 0.03);
        let out = m.render();
        assert!(out.contains("# TYPE request_duration_seconds histogram"));
        assert!(out.contains("# HELP request_duration_seconds Request duration in seconds."));
        for le in ["0.005", "0.075", "0.75", "7.5", "10", "+Inf"] {
            assert!(
                out.contains(&format!(
                    "request_duration_seconds_bucket{{method=\"GET\",route=\"/shipping/{{id}}\",service=\"shipping\",status_code=\"200\",le=\"{le}\"}}"
                )),
                "missing bucket {le} in\n{out}"
            );
        }
        assert!(out.contains(
            "request_duration_seconds_count{method=\"GET\",route=\"/shipping/{id}\",service=\"shipping\",status_code=\"200\"} 1"
        ));
    }
}
