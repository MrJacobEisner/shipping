use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use shipping::amqp::{BoxFuture, Publisher};
use shipping::http::{AppState, router};
use shipping::metrics::Metrics;
use tower::ServiceExt;

#[derive(Default)]
struct MockPublisher {
    sent: Mutex<Vec<Vec<u8>>>,
    fail: AtomicBool,
    connected: AtomicBool,
}

impl Publisher for MockPublisher {
    fn publish<'a>(&'a self, body: &'a [u8]) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.sent.lock().unwrap().push(body.to_vec());
            if self.fail.load(Ordering::SeqCst) {
                Err("broker down".into())
            } else {
                Ok(())
            }
        })
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }
}

fn app() -> (Router, Arc<MockPublisher>) {
    let publisher = Arc::new(MockPublisher::default());
    publisher.connected.store(true, Ordering::SeqCst);
    let state = AppState {
        publisher: publisher.clone(),
        metrics: Arc::new(Metrics::new("shipping")),
    };
    (router(state), publisher)
}

struct Reply {
    status: StatusCode,
    content_type: String,
    allow: Option<String>,
    body: String,
}

async fn call(app: &Router, req: Request<Body>) -> Reply {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let header = |name| {
        res.headers()
            .get(name)
            .map(|v: &header::HeaderValue| v.to_str().unwrap().to_owned())
    };
    let content_type = header(header::CONTENT_TYPE).unwrap_or_default();
    let allow = header(header::ALLOW);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    Reply {
        status,
        content_type,
        allow,
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

fn get(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).unwrap()
}

fn post_json(uri: &str, body: &str) -> Request<Body> {
    Request::post(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap()
}

#[tokio::test]
async fn get_shipping_endpoints() {
    let (app, _) = app();
    for uri in ["/shipping", "/shipping/"] {
        let r = call(&app, get(uri)).await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(r.content_type, "text/plain;charset=UTF-8");
        assert_eq!(r.body, "GET ALL Shipping Resource.");
    }
    for uri in ["/shipping/abc", "/shipping/abc/"] {
        let r = call(&app, get(uri)).await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(r.body, "GET Shipping Resource with id: abc");
    }
}

#[tokio::test]
async fn post_publishes_exact_body_and_echoes_it() {
    let (app, publisher) = app();
    let body = r#"{"id":"57a98d98e4b00679b4a830af","name":"Eve_Berger","extra":true}"#;
    let r = call(&app, post_json("/shipping", body)).await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.content_type, "application/json;charset=UTF-8");
    let expected = r#"{"id":"57a98d98e4b00679b4a830af","name":"Eve_Berger"}"#;
    assert_eq!(r.body, expected);
    let sent = publisher.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0], expected.as_bytes());
}

#[tokio::test]
async fn post_accepts_even_when_queue_is_down() {
    let (app, publisher) = app();
    publisher.fail.store(true, Ordering::SeqCst);
    let r = call(&app, post_json("/shipping/", r#"{"id":"o1","name":"n"}"#)).await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.body, r#"{"id":"o1","name":"n"}"#);
    assert_eq!(publisher.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn post_rejects_malformed_json_like_spring() {
    let (app, publisher) = app();
    for body in ["{bad", "[1]", "", "null", r#"{"id":{"a":1}}"#] {
        let r = call(&app, post_json("/shipping", body)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "body {body:?}");
        assert_eq!(r.content_type, "application/json;charset=UTF-8");
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["status"], 400);
        assert_eq!(v["error"], "Bad Request");
        assert_eq!(
            v["exception"],
            "org.springframework.http.converter.HttpMessageNotReadableException"
        );
        assert_eq!(v["path"], "/shipping");
        assert!(v["timestamp"].is_i64());
    }
    assert!(publisher.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn post_requires_json_content_type() {
    let (app, publisher) = app();
    let req = Request::post("/shipping")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(r#"{"id":"a","name":"b"}"#))
        .unwrap();
    let r = call(&app, req).await;
    assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        v["message"],
        "Content type 'application/x-www-form-urlencoded' not supported"
    );
    assert!(publisher.sent.lock().unwrap().is_empty());

    let req = Request::post("/shipping")
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(r#"{"id":"a","name":"ü"}"#))
        .unwrap();
    let r = call(&app, req).await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.body, r#"{"id":"a","name":"ü"}"#);
}

#[tokio::test]
async fn health_reports_rabbitmq_state() {
    let (app, publisher) = app();
    let r = call(&app, get("/health")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.content_type, "application/json;charset=UTF-8");
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    let checks = v["health"].as_array().unwrap();
    assert_eq!(checks.len(), 2);
    assert_eq!(checks[0]["service"], "shipping-rabbitmq");
    assert_eq!(checks[0]["status"], "OK");
    assert_eq!(checks[1]["service"], "shipping");
    assert_eq!(checks[1]["status"], "OK");
    let date = checks[0]["date"].as_str().unwrap();
    assert_eq!(date.len(), "2026-11-29T00:40:25.429Z".len(), "{date}");
    assert!(chrono::DateTime::parse_from_rfc3339(date).is_ok() && date.ends_with('Z'));
    // Field order must match Jackson's bean property order.
    assert!(
        r.body
            .starts_with(r#"{"health":[{"service":"shipping-rabbitmq","status":"OK","date":""#)
    );

    publisher.connected.store(false, Ordering::SeqCst);
    let r = call(&app, get("/health/")).await;
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(v["health"][0]["status"], "err");
    assert_eq!(v["health"][1]["status"], "OK");
}

#[tokio::test]
async fn metrics_record_routes_like_java_interceptor() {
    let (app, _) = app();
    call(&app, get("/shipping/123")).await;
    call(&app, post_json("/shipping", r#"{"id":"a","name":"b"}"#)).await;
    call(&app, get("/health")).await;
    call(&app, get("/nope")).await;
    let r = call(&app, get("/metrics")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.content_type, "text/plain; version=0.0.4; charset=utf-8");
    let count_lines: Vec<&str> = r
        .body
        .lines()
        .filter(|l| l.starts_with("request_duration_seconds_count"))
        .collect();
    let has = |method: &str, route: &str, status: &str| {
        count_lines.iter().any(|l| {
            l.contains(&format!("method=\"{method}\""))
                && l.contains(&format!("route=\"{route}\""))
                && l.contains(&format!("status_code=\"{status}\""))
                && l.contains("service=\"shipping\"")
        })
    };
    assert!(has("GET", "/shipping/{id}", "200"), "{count_lines:?}");
    assert!(has("POST", "/shipping", "201"), "{count_lines:?}");
    assert!(has("GET", "/health", "200"), "{count_lines:?}");
    assert_eq!(
        count_lines.len(),
        3,
        "unmatched and /metrics requests are not recorded"
    );
    assert!(r.body.contains("process_resident_memory_bytes"));
}

#[tokio::test]
async fn unknown_paths_and_methods_use_spring_error_shape() {
    let (app, _) = app();
    let r = call(&app, get("/nonexistent")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["error"], "Not Found");
    assert_eq!(v["message"], "No message available");
    assert_eq!(v["path"], "/nonexistent");
    assert!(v.get("exception").is_none());

    let r = call(
        &app,
        Request::delete("/shipping").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["message"], "Request method 'DELETE' not supported");
    assert_eq!(v["path"], "/shipping");
    let allow = r.allow.expect("Allow header");
    assert!(allow.contains("GET") && allow.contains("POST"), "{allow}");
}

#[tokio::test]
async fn root_serves_hal_links() {
    let (app, _) = app();
    let req = Request::get("/")
        .header(header::HOST, "shipping")
        .header(header::ACCEPT, "application/json")
        .body(Body::empty())
        .unwrap();
    let r = call(&app, req).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.content_type, "application/json;charset=UTF-8");
    assert_eq!(
        r.body,
        "{\n  \"_links\" : {\n    \"profile\" : {\n      \"href\" : \"http://shipping/profile\"\n    }\n  }\n}"
    );
    let req = Request::get("/profile")
        .header(header::HOST, "shipping")
        .body(Body::empty())
        .unwrap();
    let r = call(&app, req).await;
    assert_eq!(r.content_type, "application/hal+json;charset=UTF-8");
    assert!(r.body.contains("\"self\""));
}
