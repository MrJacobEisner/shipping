use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::Value;
use shipping::{build_app, config::Config};
use tower::ServiceExt;

fn test_config() -> Config {
    Config {
        port: 0,
        rabbitmq_host: std::env::var("TEST_RABBITMQ_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
        rabbitmq_user: "guest".into(),
        rabbitmq_password: "guest".into(),
        queue_name: "shipping-task".into(),
        exchange_name: "shipping-task-exchange".into(),
    }
}

async fn body_string(res: axum::response::Response) -> String {
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn get_shipping_stub() {
    let app = build_app(test_config()).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/shipping")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_string(res).await;
    assert!(body.contains("Shipping"));
}

#[tokio::test]
async fn get_shipping_by_id_stub() {
    let app = build_app(test_config()).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/shipping/abc-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_string(res).await;
    assert!(body.contains("abc-123"));
}

#[tokio::test]
async fn post_shipping_creates_and_returns_body() {
    let app = build_app(test_config()).await;
    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/shipping")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"name":"order-42"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    let body: Value = serde_json::from_str(&body_string(res).await).unwrap();
    assert_eq!(body["name"], "order-42");
    assert!(body["id"].as_str().unwrap().len() > 0);
}

#[tokio::test]
async fn post_shipping_preserves_id() {
    let app = build_app(test_config()).await;
    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/shipping")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"id":"fixed-id","name":"order-1"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    let body: Value = serde_json::from_str(&body_string(res).await).unwrap();
    assert_eq!(body["id"], "fixed-id");
}

#[tokio::test]
async fn post_shipping_succeeds_when_rabbit_down() {
    let mut cfg = test_config();
    cfg.rabbitmq_host = "127.0.0.1".into();
    // Use an unused port so connection fails quickly.
    // Host with no AMQP listener: connect to high unused port via URI override.
    // Config only takes host; ensure we point at something unbound by using
    // an invalid hostname that fails DNS / connection.
    cfg.rabbitmq_host = "rabbitmq-definitely-down.invalid".into();

    let app = build_app(cfg).await;
    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/shipping")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"name":"tolerate-down"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    let body: Value = serde_json::from_str(&body_string(res).await).unwrap();
    assert_eq!(body["name"], "tolerate-down");
}

#[tokio::test]
async fn health_shape() {
    let app = build_app(test_config()).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = serde_json::from_str(&body_string(res).await).unwrap();
    let health = body["health"].as_array().expect("health array");
    assert_eq!(health.len(), 2);
    for entry in health {
        assert!(entry.get("serviceName").is_some());
        assert!(entry.get("status").is_some());
        assert!(entry.get("time").is_some());
    }
    let names: Vec<&str> = health
        .iter()
        .map(|h| h["serviceName"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"shipping"));
    assert!(names.contains(&"shipping-rabbitmq"));
}

#[tokio::test]
async fn metrics_prometheus() {
    let app = build_app(test_config()).await;
    // Generate a request so histogram has samples after middleware.
    let _ = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/shipping")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    let res = app
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_string(res).await;
    assert!(body.contains("request_duration_seconds"));
}
