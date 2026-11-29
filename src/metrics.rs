use prometheus::{Encoder, HistogramOpts, HistogramVec, Registry, TextEncoder};

/// Bucket layout of the Java `simpleclient` default histogram.
pub const JAVA_BUCKETS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 2.5, 5.0, 7.5, 10.0,
];

pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

pub struct Metrics {
    registry: Registry,
    request_duration: HistogramVec,
    service: String,
}

impl Metrics {
    pub fn new(service: impl Into<String>) -> Self {
        let registry = Registry::new();
        let request_duration = HistogramVec::new(
            HistogramOpts::new("request_duration_seconds", "Request duration in seconds.")
                .buckets(JAVA_BUCKETS.to_vec()),
            &["service", "method", "route", "status_code"],
        )
        .expect("static histogram definition is valid");
        registry
            .register(Box::new(request_duration.clone()))
            .expect("histogram registered once");
        #[cfg(target_os = "linux")]
        registry
            .register(Box::new(
                prometheus::process_collector::ProcessCollector::for_self(),
            ))
            .expect("process collector registered once");
        Self {
            registry,
            request_duration,
            service: service.into(),
        }
    }

    pub fn observe(&self, method: &str, route: &str, status: u16, seconds: f64) {
        let status = status.to_string();
        self.request_duration
            .with_label_values(&[self.service.as_str(), method, route, status.as_str()])
            .observe(seconds);
    }

    pub fn render(&self) -> String {
        let mut buf = Vec::new();
        TextEncoder::new()
            .encode(&self.registry.gather(), &mut buf)
            .expect("text encoding into a Vec cannot fail");
        String::from_utf8(buf).expect("prometheus text format is UTF-8")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn histogram_matches_java_shape() {
        let m = Metrics::new("shipping");
        m.observe("POST", "/shipping", 201, 0.003);
        let out = m.render();
        assert!(out.contains("# TYPE request_duration_seconds histogram"));
        assert!(out.contains("# HELP request_duration_seconds Request duration in seconds."));
        for le in ["0.005", "0.075", "0.75", "7.5", "10", "+Inf"] {
            assert!(
                out.lines()
                    .any(|l| l.starts_with("request_duration_seconds_bucket")
                        && l.contains(&format!("le=\"{le}\""))),
                "missing bucket {le}:\n{out}"
            );
        }
        let count = out
            .lines()
            .find(|l| l.starts_with("request_duration_seconds_count"))
            .unwrap();
        for label in [
            "service=\"shipping\"",
            "method=\"POST\"",
            "route=\"/shipping\"",
            "status_code=\"201\"",
        ] {
            assert!(count.contains(label), "{count}");
        }
        assert!(count.ends_with(" 1"));
    }
}
