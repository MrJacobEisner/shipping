//! HTTP contract tests against the in-process router with a fake publisher.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use shipping::amqp::{PublishError, ShipmentPublisher};
use shipping::http::{router, AppState};
use shipping::metrics::Metrics;
use shipping::Shipment;
use tower::ServiceExt;

#[derive(Default)]
struct FakePublisher {
    sent: Mutex<Vec<Shipment>>,
    down: AtomicBool,
}

#[async_trait]
impl ShipmentPublisher for FakePublisher {
    async fn publish(&self, s: &Shipment) -> Result<(), PublishError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(PublishError::NotConnected);
        }
        self.sent.lock().unwrap().push(s.clone());
        Ok(())
    }
    async fn is_healthy(&self) -> bool {
        !self.down.load(Ordering::SeqCst)
    }
}

fn app() -> (Router, Arc<FakePublisher>, Metrics) {
    let fake = Arc::new(FakePublisher::default());
    let metrics = Metrics::new("shipping");
    let app = router(AppState {
        publisher: fake.clone(),
        metrics: metrics.clone(),
        service_name: "shipping".into(),
    });
    (app, fake, metrics)
}

struct Resp {
    status: StatusCode,
    content_type: Option<String>,
    allow: Option<String>,
    body: String,
}

async fn call(app: &Router, method: Method, uri: &str, ct: Option<&str>, body: &str) -> Resp {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(ct) = ct {
        req = req.header(header::CONTENT_TYPE, ct);
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let hdr = |n| {
        resp.headers()
            .get(n)
            .map(|v: &header::HeaderValue| v.to_str().unwrap().to_owned())
    };
    let content_type = hdr(header::CONTENT_TYPE);
    let allow = hdr(header::ALLOW);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    Resp {
        status,
        content_type,
        allow,
        body: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

const JSON: Option<&str> = Some("application/json");

#[tokio::test]
async fn get_all() {
    let (app, _, _) = app();
    let r = call(&app, Method::GET, "/shipping", None, "").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.content_type.as_deref(), Some("text/plain;charset=UTF-8"));
    assert_eq!(r.body, "GET ALL Shipping Resource.");
}

#[tokio::test]
async fn get_by_id_decodes_path() {
    let (app, _, _) = app();
    let r = call(&app, Method::GET, "/shipping/abc", None, "").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body, "GET Shipping Resource with id: abc");
    let r = call(&app, Method::GET, "/shipping/a%20b", None, "").await;
    assert_eq!(r.body, "GET Shipping Resource with id: a b");
}

#[tokio::test]
async fn post_publishes_and_echoes() {
    let (app, fake, _) = app();
    let r = call(
        &app,
        Method::POST,
        "/shipping",
        JSON,
        r#"{"id":"57a98d98e4b00679b4a830af","name":"order-1"}"#,
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(
        r.content_type.as_deref(),
        Some("application/json;charset=UTF-8")
    );
    assert_eq!(
        r.body,
        r#"{"id":"57a98d98e4b00679b4a830af","name":"order-1"}"#
    );
    assert_eq!(
        *fake.sent.lock().unwrap(),
        vec![Shipment::new("57a98d98e4b00679b4a830af", "order-1")]
    );
}

#[tokio::test]
async fn post_with_charset_and_defaults() {
    let (app, fake, _) = app();
    let r = call(
        &app,
        Method::POST,
        "/shipping",
        Some("application/json;charset=UTF-8"),
        "{}",
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert!(uuid::Uuid::parse_str(v["id"].as_str().unwrap()).is_ok());
    assert_eq!(v["name"], "");
    assert_eq!(fake.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn post_is_accepted_when_queue_is_down() {
    let (app, fake, _) = app();
    fake.down.store(true, Ordering::SeqCst);
    let r = call(
        &app,
        Method::POST,
        "/shipping",
        JSON,
        r#"{"id":"x","name":"y"}"#,
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.body, r#"{"id":"x","name":"y"}"#);
    assert!(fake.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn post_rejects_bad_input() {
    let (app, fake, _) = app();
    for (ct, body, status) in [
        (JSON, "{bad", StatusCode::BAD_REQUEST),
        (JSON, "", StatusCode::BAD_REQUEST),
        (JSON, "null", StatusCode::BAD_REQUEST),
        (JSON, "[]", StatusCode::BAD_REQUEST),
        (JSON, r#"{"id":{"a":1}}"#, StatusCode::BAD_REQUEST),
        (None, r#"{"id":"a"}"#, StatusCode::UNSUPPORTED_MEDIA_TYPE),
        (
            Some("text/plain"),
            r#"{"id":"a"}"#,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
    ] {
        let r = call(&app, Method::POST, "/shipping", ct, body).await;
        assert_eq!(r.status, status, "body {body:?} ct {ct:?}");
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["status"], status.as_u16());
        assert_eq!(v["path"], "/shipping");
    }
    assert!(fake.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn health_reports_rabbit_state() {
    let (app, fake, _) = app();
    let r = call(&app, Method::GET, "/health", None, "").await;
    assert_eq!(r.status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    let h = v["health"].as_array().unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!(h[0]["service"], "shipping-rabbitmq");
    assert_eq!(h[0]["status"], "OK");
    assert_eq!(h[1]["service"], "shipping");
    assert_eq!(h[1]["status"], "OK");
    let date = h[0]["date"].as_str().unwrap();
    assert!(chrono::DateTime::parse_from_rfc3339(date).is_ok(), "{date}");
    assert_eq!(date.len(), "2026-11-29T00:33:54.036Z".len());

    fake.down.store(true, Ordering::SeqCst);
    let r = call(&app, Method::GET, "/health", None, "").await;
    assert_eq!(r.status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["health"][0]["status"], "err");
    assert_eq!(v["health"][1]["status"], "OK");
}

#[tokio::test]
async fn unknown_route_and_wrong_method() {
    let (app, _, _) = app();
    let r = call(&app, Method::GET, "/nope", None, "").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = call(&app, Method::DELETE, "/shipping", None, "").await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    let allow = r.allow.unwrap();
    assert!(allow.contains("GET") && allow.contains("POST"), "{allow}");
}

#[tokio::test]
async fn metrics_record_route_templates() {
    let (app, _, _) = app();
    call(&app, Method::GET, "/shipping", None, "").await;
    call(&app, Method::GET, "/shipping/1", None, "").await;
    call(&app, Method::GET, "/shipping/2", None, "").await;
    call(&app, Method::POST, "/shipping", JSON, "{}").await;
    call(&app, Method::GET, "/health", None, "").await;
    call(&app, Method::GET, "/nope", None, "").await;
    let r = call(&app, Method::GET, "/metrics", None, "").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r
        .content_type
        .unwrap()
        .starts_with("text/plain; version=0.0.4"));
    let m = r.body;
    let count = |labels: &str| {
        m.lines()
            .find(|l| l.starts_with(&format!("request_duration_seconds_count{{{labels}}}")))
            .map(|l| l.rsplit(' ').next().unwrap().to_owned())
    };
    assert_eq!(
        count(r#"method="GET",route="/shipping",service="shipping",status_code="200""#).as_deref(),
        Some("1")
    );
    assert_eq!(
        count(r#"method="GET",route="/shipping/{id}",service="shipping",status_code="200""#)
            .as_deref(),
        Some("2")
    );
    assert_eq!(
        count(r#"method="POST",route="/shipping",service="shipping",status_code="201""#).as_deref(),
        Some("1")
    );
    assert_eq!(
        count(r#"method="GET",route="/health",service="shipping",status_code="200""#).as_deref(),
        Some("1")
    );
    assert!(!m.contains("route=\"/nope\""));
    assert!(!m.contains("route=\"/metrics\""));
}
