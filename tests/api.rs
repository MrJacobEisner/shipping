//! HTTP contract tests against the router with an in-memory queue.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use serde_json::Value;
use shipping::{queue::BoxFuture, router, AppState, QueueError, ShipmentQueue};
use tower::ServiceExt;

#[derive(Default)]
struct FakeQueue {
    published: Mutex<Vec<Vec<u8>>>,
    down: AtomicBool,
}

impl ShipmentQueue for FakeQueue {
    fn publish(&self, payload: Vec<u8>) -> BoxFuture<'_, Result<(), QueueError>> {
        Box::pin(async move {
            if self.down.load(Ordering::SeqCst) {
                return Err(QueueError::Timeout);
            }
            self.published.lock().unwrap().push(payload);
            Ok(())
        })
    }

    fn ping(&self) -> BoxFuture<'_, bool> {
        Box::pin(async move { !self.down.load(Ordering::SeqCst) })
    }
}

fn app() -> (Router, Arc<FakeQueue>) {
    let queue = Arc::new(FakeQueue::default());
    (router(AppState::new(queue.clone(), 80)), queue)
}

struct Reply {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .unwrap_or_else(|| panic!("missing header {name}"))
            .to_str()
            .unwrap()
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

async fn send(
    app: &Router,
    method: Method,
    uri: &str,
    content_type: Option<&str>,
    body: &str,
) -> Reply {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(ct) = content_type {
        request = request.header(header::CONTENT_TYPE, ct);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Reply {
        status,
        headers,
        body: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

async fn post_json(app: &Router, body: &str) -> Reply {
    send(
        app,
        Method::POST,
        "/shipping",
        Some("application/json"),
        body,
    )
    .await
}

#[tokio::test]
async fn get_all_shipping() {
    let (app, _) = app();
    let reply = send(&app, Method::GET, "/shipping", None, "").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header("content-type"), "text/plain;charset=UTF-8");
    assert_eq!(reply.header("x-application-context"), "shipping:80");
    assert_eq!(reply.body, "GET ALL Shipping Resource.");
}

#[tokio::test]
async fn get_shipping_by_id() {
    let (app, _) = app();
    let reply = send(&app, Method::GET, "/shipping/abc", None, "").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, "GET Shipping Resource with id: abc");
}

#[tokio::test]
async fn post_shipment_is_queued_and_echoed() {
    let (app, queue) = app();
    let reply = post_json(
        &app,
        r#"{"id":"x1","name":"57a98d98e4b00679b4a830af","extra":1}"#,
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(
        reply.header("content-type"),
        "application/json;charset=UTF-8"
    );
    assert_eq!(
        reply.body,
        r#"{"id":"x1","name":"57a98d98e4b00679b4a830af"}"#
    );
    let published = queue.published.lock().unwrap();
    assert_eq!(published.len(), 1);
    assert_eq!(published[0], reply.body.as_bytes());
}

#[tokio::test]
async fn post_orders_style_request_with_charset() {
    let (app, queue) = app();
    let reply = send(
        &app,
        Method::POST,
        "/shipping",
        Some("application/json;charset=UTF-8"),
        r#"{"id":"0c9e6a42-0f0e-4b7d-b0a4-7e2a3c0b5b1d","name":"cust"}"#,
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.json()["name"], "cust");
    assert_eq!(queue.published.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn post_empty_object_gets_generated_id() {
    let (app, _) = app();
    let reply = post_json(&app, "{}").await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let body = reply.json();
    assert_eq!(body["name"], "");
    assert_eq!(body["id"].as_str().unwrap().len(), 36);
}

#[tokio::test]
async fn post_accepted_when_queue_down() {
    let (app, queue) = app();
    queue.down.store(true, Ordering::SeqCst);
    let reply = post_json(&app, r#"{"id":"a","name":"b"}"#).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.body, r#"{"id":"a","name":"b"}"#);
    assert!(queue.published.lock().unwrap().is_empty());
}

#[tokio::test]
async fn post_bad_bodies() {
    let (app, queue) = app();
    for body in ["{bad", "[1]", "42", r#"{"id":{"a":1}}"#, "null", ""] {
        let reply = post_json(&app, body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "body {body:?}");
        let json = reply.json();
        assert_eq!(json["status"], 400);
        assert_eq!(json["error"], "Bad Request");
        assert_eq!(json["path"], "/shipping");
    }
    let reply = send(&app, Method::POST, "/shipping", None, "").await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert!(queue.published.lock().unwrap().is_empty());
}

#[tokio::test]
async fn post_wrong_content_type() {
    let (app, _) = app();
    let reply = send(&app, Method::POST, "/shipping", Some("text/plain"), "x").await;
    assert_eq!(reply.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        reply.json()["message"],
        "Content type 'text/plain' not supported"
    );
}

#[tokio::test]
async fn health_reports_rabbitmq_state() {
    let (app, queue) = app();
    let reply = send(&app, Method::GET, "/health", None, "").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        reply.header("content-type"),
        "application/json;charset=UTF-8"
    );
    let body = reply.json();
    let checks = body["health"].as_array().unwrap();
    assert_eq!(checks.len(), 2);
    assert_eq!(checks[0]["service"], "shipping-rabbitmq");
    assert_eq!(checks[0]["status"], "OK");
    assert_eq!(checks[1]["service"], "shipping");
    assert_eq!(checks[1]["status"], "OK");
    let date = checks[0]["date"].as_str().unwrap();
    assert_eq!(date.len(), "2026-11-29T00:34:16.919Z".len());
    assert!(date.ends_with('Z'));

    queue.down.store(true, Ordering::SeqCst);
    let body = send(&app, Method::GET, "/health", None, "").await.json();
    assert_eq!(body["health"][0]["status"], "err");
    assert_eq!(body["health"][1]["status"], "OK");
}

#[tokio::test]
async fn unknown_path_is_spring_style_404() {
    let (app, _) = app();
    let reply = send(&app, Method::GET, "/nope", None, "").await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    let body = reply.json();
    assert_eq!(body["status"], 404);
    assert_eq!(body["error"], "Not Found");
    assert_eq!(body["message"], "No message available");
    assert_eq!(body["path"], "/nope");
}

#[tokio::test]
async fn unsupported_method_is_405_with_allow() {
    let (app, _) = app();
    let reply = send(&app, Method::DELETE, "/shipping", None, "").await;
    assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(reply.headers.get_all(header::ALLOW).iter().count(), 1);
    assert_eq!(reply.header("allow"), "GET, POST");
    assert_eq!(
        reply.json()["message"],
        "Request method 'DELETE' not supported"
    );

    let reply = send(&app, Method::OPTIONS, "/shipping", None, "").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header("allow"), "GET,HEAD,POST");
}

#[tokio::test]
async fn head_is_supported() {
    let (app, _) = app();
    let reply = send(&app, Method::HEAD, "/shipping", None, "").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.is_empty());
}

#[tokio::test]
async fn metrics_track_matched_routes() {
    let (app, _) = app();
    post_json(&app, r#"{"id":"a","name":"b"}"#).await;
    send(&app, Method::GET, "/shipping/123", None, "").await;
    send(&app, Method::GET, "/nope", None, "").await;
    let reply = send(&app, Method::GET, "/metrics", None, "").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        reply.header("content-type"),
        "text/plain; version=0.0.4;charset=utf-8"
    );
    let text = reply.body;
    assert!(text.contains(
        r#"request_duration_seconds_count{method="POST",route="/shipping",service="shipping",status_code="201"} 1"#
    ));
    assert!(text.contains(
        r#"request_duration_seconds_count{method="GET",route="/shipping/{id}",service="shipping",status_code="200"} 1"#
    ));
    assert!(!text.contains("/nope"));
    assert!(!text.contains(r#"route="/metrics""#));
}

#[tokio::test]
async fn post_bare_json_string_is_shipment_name() {
    let (app, queue) = app();
    let reply = post_json(&app, r#""cust-1""#).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let json = reply.json();
    assert_eq!(json["name"], "cust-1");
    assert_eq!(json["id"].as_str().unwrap().len(), 36);
    let published = queue.published.lock().unwrap();
    assert_eq!(published.len(), 1);
    let queued: Value = serde_json::from_slice(&published[0]).unwrap();
    assert_eq!(queued, json);
}

#[tokio::test]
async fn spring_trailing_slash_and_suffix_aliases() {
    let (app, queue) = app();
    for (path, body) in [
        ("/shipping/", "GET ALL Shipping Resource."),
        ("/shipping.json", "GET ALL Shipping Resource."),
        ("/shipping.v1.json", "GET ALL Shipping Resource."),
        ("/shipping//", "GET ALL Shipping Resource."),
        ("/shipping/abc/", "GET Shipping Resource with id: abc"),
        ("/shipping/abc.json", "GET Shipping Resource with id: abc"),
        ("/shipping/a.b.c", "GET Shipping Resource with id: a.b"),
        (
            "/shipping/report.v2%2Ejson",
            "GET Shipping Resource with id: report.v2",
        ),
        (
            "/shipping/abc.json/",
            "GET Shipping Resource with id: abc.json",
        ),
    ] {
        let reply = send(&app, Method::GET, path, None, "").await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(reply.body, body, "{path}");
        assert_eq!(reply.header("x-application-context"), "shipping:80");
    }
    for path in ["/health/", "/health.json", "/health.check.json"] {
        let reply = send(&app, Method::GET, path, None, "").await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(reply.json()["health"][1]["service"], "shipping");
    }
    let reply = send(&app, Method::GET, "/health.json/", None, "").await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(reply.json()["path"], "/health.json/");

    for path in ["/shipping/", "/shipping.json"] {
        let reply = send(
            &app,
            Method::POST,
            path,
            Some("application/json"),
            r#"{"name":"x"}"#,
        )
        .await;
        assert_eq!(reply.status, StatusCode::CREATED, "{path}");
        assert_eq!(reply.json()["name"], "x");
    }
    assert_eq!(queue.published.lock().unwrap().len(), 2);

    let reply = send(&app, Method::DELETE, "/shipping/", None, "").await;
    assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(reply.json()["path"], "/shipping/");
    let reply = send(&app, Method::POST, "/shipping/", Some("text/plain"), "x").await;
    assert_eq!(reply.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(reply.json()["path"], "/shipping/");

    let text = send(&app, Method::GET, "/metrics", None, "").await.body;
    for route in [
        "/shipping/",
        "/shipping.*",
        "/shipping/{id}/",
        "/shipping/{id}.*",
        "/health/",
        "/health.*",
    ] {
        assert!(text.contains(&format!(r#"route="{route}""#)), "{route}");
    }
}

#[tokio::test]
async fn rejected_requests_are_not_recorded_in_metrics() {
    let (app, _) = app();
    let custom = Method::from_bytes(b"FOO").unwrap();
    assert_eq!(
        send(&app, custom, "/shipping", None, "").await.status,
        StatusCode::METHOD_NOT_ALLOWED
    );
    send(&app, Method::DELETE, "/shipping", None, "").await;
    post_json(&app, "{bad").await;
    send(&app, Method::POST, "/shipping", Some("text/plain"), "x").await;
    let text = send(&app, Method::GET, "/metrics", None, "").await.body;
    assert!(!text.contains("request_duration_seconds_count"), "{text}");
}
