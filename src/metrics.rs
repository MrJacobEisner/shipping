use prometheus::{Encoder, HistogramOpts, HistogramVec, Registry, TextEncoder};

pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4;charset=utf-8";

/// Prometheus metrics, keeping the Java service's
/// `request_duration_seconds{service,method,route,status_code}` histogram.
pub struct Metrics {
    registry: Registry,
    request_duration: HistogramVec,
    service: String,
}

impl Metrics {
    pub fn new(service: impl Into<String>) -> Self {
        let registry = Registry::new();
        let request_duration = HistogramVec::new(
            HistogramOpts::new("request_duration_seconds", "Request duration in seconds."),
            &["service", "method", "route", "status_code"],
        )
        .expect("valid histogram definition");
        registry
            .register(Box::new(request_duration.clone()))
            .expect("register request_duration_seconds");
        #[cfg(target_os = "linux")]
        registry
            .register(Box::new(
                prometheus::process_collector::ProcessCollector::for_self(),
            ))
            .expect("register process collector");
        Self {
            registry,
            request_duration,
            service: service.into(),
        }
    }

    pub fn observe(&self, method: &str, route: &str, status: u16, seconds: f64) {
        self.request_duration
            .with_label_values(&[&self.service, method, route, &status.to_string()])
            .observe(seconds);
    }

    pub fn render(&self) -> String {
        let mut buffer = Vec::new();
        TextEncoder::new()
            .encode(&self.registry.gather(), &mut buffer)
            .expect("encode metrics");
        String::from_utf8(buffer).expect("metrics are utf-8")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_request_histogram() {
        let metrics = Metrics::new("shipping");
        metrics.observe("POST", "/shipping", 201, 0.002);
        let text = metrics.render();
        assert!(text.contains("# TYPE request_duration_seconds histogram"));
        assert!(text.contains(
            r#"request_duration_seconds_count{method="POST",route="/shipping",service="shipping",status_code="201"} 1"#
        ));
    }
}
