use axum::{body::Body, http::Request, Router};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use shipping::{app, shipment_properties, Config, Shipment, State, TYPE_ID};
use tower::ServiceExt;

fn config() -> Config {
    Config {
        port: 80,
        rabbit_host: std::env::var("RABBITMQ_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
        rabbit_port: std::env::var("RABBITMQ_TEST_PORT")
            .unwrap_or_else(|_| "1".into())
            .parse()
            .unwrap(),
        rabbit_user: "guest".into(),
        rabbit_password: "guest".into(),
        rabbit_vhost: "/".into(),
    }
}

async fn request(router: Router, method: &str, path: &str, body: &str) -> (u16, String, String) {
    let response = router
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status().as_u16();
    let content_type = response.headers()["content-type"]
        .to_str()
        .unwrap()
        .to_owned();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        content_type,
        String::from_utf8(bytes.to_vec()).unwrap(),
    )
}

#[test]
fn jackson_constructor_defaults_and_nulls() {
    let shipment = Shipment::from_value(json!({})).unwrap();
    assert!(uuid::Uuid::parse_str(shipment.id.as_ref().unwrap()).is_ok());
    assert_eq!(shipment.name.as_deref(), Some(""));
    assert_eq!(
        serde_json::to_string(&Shipment::from_value(json!({"id":null,"name":null})).unwrap())
            .unwrap(),
        r#"{"id":null,"name":null}"#
    );
    assert_eq!(
        Shipment::from_value(json!({"id":42,"name":true,"ignored":[]})).unwrap(),
        Shipment {
            id: Some("42".into()),
            name: Some("true".into())
        }
    );
    assert!(Shipment::from_value(json!({"name":[]})).is_err());
    assert!(Shipment::from_value(json!([])).is_err());
}

#[test]
fn java_message_properties() {
    let properties = shipment_properties();
    assert_eq!(
        properties.content_type().as_ref().unwrap().as_str(),
        "application/json"
    );
    assert_eq!(
        properties.content_encoding().as_ref().unwrap().as_str(),
        "UTF-8"
    );
    assert_eq!(*properties.delivery_mode(), Some(2));
    assert_eq!(*properties.priority(), Some(0));
    let headers = properties.headers().as_ref().unwrap();
    assert_eq!(
        headers.inner().get("__TypeId__"),
        Some(&lapin::types::AMQPValue::LongString(TYPE_ID.into()))
    );
}

#[tokio::test]
async fn read_routes_and_content_types() {
    let router = app(State::new(config()));
    let (status, content_type, body) = request(router.clone(), "GET", "/shipping", "").await;
    assert_eq!(status, 200);
    assert_eq!(content_type, "text/plain;charset=UTF-8");
    assert_eq!(body, "GET ALL Shipping Resource.");
    assert_eq!(
        request(router.clone(), "GET", "/shipping/customer%20order", "")
            .await
            .2,
        "GET Shipping Resource with id: customer order"
    );
    assert_eq!(request(router, "GET", "/shipping/", "").await.0, 200);
}

#[tokio::test]
async fn post_accepts_with_unavailable_rabbit_and_preserves_body() {
    let router = app(State::new(config()));
    let (status, content_type, body) = request(
        router.clone(),
        "POST",
        "/shipping",
        r#"{"id":"abc","name":null,"unknown":10}"#,
    )
    .await;
    assert_eq!(status, 201);
    assert_eq!(content_type, "application/json;charset=UTF-8");
    assert_eq!(body, r#"{"id":"abc","name":null}"#);
    let (status, _, body) = request(router, "POST", "/shipping", "{}").await;
    assert_eq!(status, 201);
    let value: Value = serde_json::from_str(&body).unwrap();
    assert!(uuid::Uuid::parse_str(value["id"].as_str().unwrap()).is_ok());
    assert_eq!(value["name"], "");
}

#[tokio::test]
async fn error_routes() {
    let router = app(State::new(config()));
    for body in ["", "null", "{", r#"{"name":[]}"#] {
        let (status, _, body) = request(router.clone(), "POST", "/shipping", body).await;
        assert_eq!(status, 400);
        let error: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(error["error"], "Bad Request");
        assert_eq!(error["path"], "/shipping");
        assert!(error["timestamp"].is_number());
        assert_eq!(
            error["exception"],
            "org.springframework.http.converter.HttpMessageNotReadableException"
        );
    }
    let (status, content_type, body) = request(router.clone(), "GET", "/absent", "").await;
    assert_eq!(status, 404);
    assert_eq!(content_type, "application/hal+json;charset=UTF-8");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["message"],
        "No message available"
    );
    assert_eq!(request(router, "DELETE", "/shipping", "").await.0, 405);
}

#[tokio::test]
async fn health_reports_broker_down_without_failing_http() {
    let (status, _, body) = request(app(State::new(config())), "GET", "/health", "").await;
    assert_eq!(status, 200);
    let value: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["health"][0]["service"], "shipping-rabbitmq");
    assert_eq!(value["health"][0]["status"], "err");
    assert_eq!(value["health"][1]["status"], "OK");
    assert_eq!(value["health"][0]["date"], value["health"][1]["date"]);
}

#[tokio::test]
async fn prometheus_records_requests() {
    let router = app(State::new(config()));
    request(router.clone(), "GET", "/shipping", "").await;
    let (status, content_type, body) = request(router, "GET", "/metrics", "").await;
    assert_eq!(status, 200);
    assert!(content_type.starts_with("text/plain"));
    assert!(body.contains("request_duration_seconds_bucket{"));
    assert!(body.contains("route=\"/shipping\""));
    assert!(body.contains("service=\"shipping\""));
}

/// Run against an isolated RabbitMQ broker, never the shared stack:
/// RABBITMQ_INTEGRATION=1 RABBITMQ_TEST_HOST=... RABBITMQ_TEST_PORT=5672 cargo test rabbit_round_trip
#[tokio::test]
async fn rabbit_round_trip() {
    if std::env::var("RABBITMQ_INTEGRATION").as_deref() != Ok("1") {
        eprintln!("RabbitMQ integration not requested; set RABBITMQ_INTEGRATION=1");
        return;
    }
    let router = app(State::new(config()));
    let (status, _, body) = request(router.clone(), "GET", "/health", "").await;
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["health"][0]["status"],
        "OK"
    );
    let shipment = r#"{"id":"integration-order","name":"integration-customer"}"#;
    assert_eq!(request(router, "POST", "/shipping", shipment).await.0, 201);

    // Inspect the actual queued body and properties rather than just a 201.
    let cfg = config();
    let mut uri = url::Url::parse("amqp://localhost").unwrap();
    uri.set_host(Some(&cfg.rabbit_host)).unwrap();
    uri.set_port(Some(cfg.rabbit_port)).unwrap();
    uri.set_username(&cfg.rabbit_user).unwrap();
    uri.set_password(Some(&cfg.rabbit_password)).unwrap();
    uri.set_path("/%2f");
    let connection = lapin::Connection::connect(
        uri.as_str(),
        lapin::ConnectionProperties::default()
            .with_executor(tokio_executor_trait::Tokio::current())
            .with_reactor(tokio_reactor_trait::Tokio),
    )
    .await
    .unwrap();
    let channel = connection.create_channel().await.unwrap();
    let mut found = false;
    while let Some(delivery) = channel
        .basic_get("shipping-task", lapin::options::BasicGetOptions::default())
        .await
        .unwrap()
    {
        let value: Value = serde_json::from_slice(&delivery.data).unwrap();
        if value["id"] == "integration-order" {
            assert_eq!(delivery.data, shipment.as_bytes());
            assert_eq!(delivery.properties, shipment_properties());
            assert_eq!(delivery.exchange.as_str(), "");
            assert_eq!(delivery.routing_key.as_str(), "shipping-task");
            found = true;
        }
        delivery
            .ack(lapin::options::BasicAckOptions::default())
            .await
            .unwrap();
    }
    assert!(found, "published shipment was not delivered");
}
