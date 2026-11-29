use super::*;
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use lapin::{options::BasicGetOptions, Connection, ConnectionProperties};
use tower::ServiceExt;

async fn get(app: &Router, uri: &str) -> (StatusCode, String) {
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 100_000).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

async fn post(app: &Router, body: &str) -> (StatusCode, serde_json::Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/shipping")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 100_000).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or_default())
}

#[tokio::test]
async fn routes_and_metrics() {
    let app = router(App::new("amqp://127.0.0.1:1".into(), None));
    assert_eq!(
        get(&app, "/shipping").await,
        (StatusCode::OK, "GET ALL Shipping Resource.".into())
    );
    assert_eq!(
        get(&app, "/shipping/example").await,
        (
            StatusCode::OK,
            "GET Shipping Resource with id: example".into()
        )
    );
    let (status, metrics) = get(&app, "/metrics").await;
    assert_eq!(status, StatusCode::OK);
    assert!(metrics.contains(r#"request_duration_seconds_count{method="GET",route="/shipping/{id}",service="shipping",status_code="200"} 1"#));
}

#[tokio::test]
async fn broker_failure_keeps_checkout_contract() {
    let app = router(App::new("amqp://127.0.0.1:1".into(), None));
    let (status, health) = get(&app, "/health").await;
    assert_eq!(status, StatusCode::OK);
    let health: serde_json::Value = serde_json::from_str(&health).unwrap();
    assert_eq!(health["health"][0]["service"], "shipping-rabbitmq");
    assert_eq!(health["health"][0]["status"], "err");
    assert_eq!(health["health"][1]["service"], "shipping");
    assert_eq!(health["health"][1]["status"], "OK");
    assert_eq!(post(&app, "{bad json").await.0, StatusCode::BAD_REQUEST);
    let (status, shipment) = post(&app, "{}").await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(Uuid::parse_str(shipment["id"].as_str().unwrap()).is_ok());
    assert_eq!(shipment["name"], "");
    assert_eq!(
        post(&app, r#"{"id": null, "name": null}"#).await,
        (StatusCode::CREATED, json!({"id":null,"name":null}))
    );
}

#[tokio::test]
#[ignore = "requires a dedicated RabbitMQ broker"]
async fn publishes_legacy_shipment_message() {
    let uri = env::var("TEST_AMQP_URL").expect("configure a dedicated test RabbitMQ broker");
    let app = router(App::new(uri.clone(), None));
    let (status, health) = get(&app, "/health").await;
    assert_eq!(status, StatusCode::OK);
    let health: serde_json::Value = serde_json::from_str(&health).unwrap();
    assert_eq!(health["health"][0]["status"], "OK");

    let (status, shipment) = post(&app, r#"{"name":"order-91"}"#).await;
    assert_eq!(status, StatusCode::CREATED);
    let connection = Connection::connect(&uri, ConnectionProperties::default())
        .await
        .unwrap();
    let channel = connection.create_channel().await.unwrap();
    let message = channel
        .basic_get(rabbit::QUEUE, BasicGetOptions::default())
        .await
        .unwrap()
        .expect("one shipment published");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&message.data).unwrap(),
        shipment
    );
    assert_eq!(
        message.properties.content_type().as_ref().unwrap().as_str(),
        "application/json"
    );
    let headers = message.properties.headers().as_ref().unwrap();
    assert_eq!(
        headers.inner().get("__TypeId__"),
        Some(&lapin::types::AMQPValue::LongString(
            "works.weave.socks.shipping.entities.Shipment".into()
        ))
    );
    message
        .ack(lapin::options::BasicAckOptions::default())
        .await
        .unwrap();
    connection.close(200, "test complete").await.unwrap();
}
