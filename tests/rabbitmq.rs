//! Integration tests against a real RabbitMQ broker.
//!
//! Skipped unless `SHIPPING_IT_RABBITMQ` is set to `host:port`, e.g.
//!
//! ```text
//! docker run -d --rm --name shipping-test-rabbit -p 18372:5672 rabbitmq:3.6.8
//! SHIPPING_IT_RABBITMQ=127.0.0.1:18372 cargo test --test rabbitmq
//! ```
//!
//! The tests consume from the shared `shipping-task` queue, so run them on a
//! dedicated broker that no other consumer (e.g. queue-master) is attached to.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use http_body_util::BodyExt;
use lapin::options::{
    BasicAckOptions, BasicGetOptions, ExchangeDeclareOptions, QueueDeclareOptions,
    QueuePurgeOptions,
};
use lapin::types::{AMQPValue, FieldTable, ShortString};
use lapin::{BasicProperties, Channel, Connection, ConnectionProperties, ExchangeKind};
use shipping::amqp::{self, RabbitPublisher, ShipmentPublisher};
use shipping::config::RabbitConfig;
use shipping::http::{router, AppState};
use shipping::metrics::Metrics;
use shipping::Shipment;
use tower::ServiceExt;

fn broker() -> Option<RabbitConfig> {
    let addr = std::env::var("SHIPPING_IT_RABBITMQ").ok()?;
    let (host, port) = addr
        .rsplit_once(':')
        .expect("SHIPPING_IT_RABBITMQ=host:port");
    Some(RabbitConfig {
        host: host.to_owned(),
        port: port.parse().expect("port"),
        ..RabbitConfig::default()
    })
}

/// Both tests share the `shipping-task` queue; serialise them.
static QUEUE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

macro_rules! require_broker {
    () => {
        match broker() {
            Some(c) => c,
            None => {
                eprintln!("SHIPPING_IT_RABBITMQ not set; skipping");
                return;
            }
        }
    };
}

async fn side_channel(cfg: &RabbitConfig) -> (Connection, Channel) {
    let conn = Connection::connect(&cfg.uri(), ConnectionProperties::default())
        .await
        .expect("connect to test broker");
    let ch = conn.create_channel().await.unwrap();
    (conn, ch)
}

async fn get_one(ch: &Channel) -> Option<lapin::message::BasicGetMessage> {
    for _ in 0..50 {
        if let Some(m) = ch
            .basic_get(amqp::QUEUE_NAME.into(), BasicGetOptions::default())
            .await
            .unwrap()
        {
            m.delivery.ack(BasicAckOptions::default()).await.unwrap();
            return Some(m);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

/// The exact properties captured from the Java `weaveworksdemos/shipping:0.4.8`
/// publisher (see docs/verification.md).
fn java_reference_properties() -> BasicProperties {
    let mut headers = FieldTable::default();
    headers.insert(
        "__TypeId__".into(),
        AMQPValue::LongString("works.weave.socks.shipping.entities.Shipment".into()),
    );
    BasicProperties::default()
        .with_content_type("application/json".into())
        .with_content_encoding("UTF-8".into())
        .with_headers(headers)
        .with_delivery_mode(2)
        .with_priority(0)
}

#[tokio::test]
async fn publishes_java_compatible_message_via_http() {
    let cfg = require_broker!();
    let _guard = QUEUE_LOCK.lock().await;
    let publisher = Arc::new(RabbitPublisher::start(cfg.clone()));
    assert!(
        publisher.wait_connected(Duration::from_secs(20)).await,
        "publisher did not connect"
    );
    assert!(publisher.is_healthy().await);

    let (conn, ch) = side_channel(&cfg).await;
    ch.queue_purge(amqp::QUEUE_NAME.into(), QueuePurgeOptions::default())
        .await
        .unwrap();

    let app = router(AppState {
        publisher: publisher.clone(),
        metrics: Metrics::new("shipping"),
        service_name: "shipping".into(),
    });
    let body = r#"{"id":"57a98d98e4b00679b4a830af","name":"order-1"}"#;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/shipping")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let msg = get_one(&ch).await.expect("message on shipping-task");
    let d = &msg.delivery;
    assert_eq!(d.data, body.as_bytes(), "body must be byte-identical");
    assert_eq!(d.exchange.as_str(), "");
    assert_eq!(d.routing_key.as_str(), "shipping-task");
    assert_eq!(d.properties, java_reference_properties());

    // health endpoint reports OK while connected
    let resp = app
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let v: serde_json::Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(v["health"][0]["status"], "OK");

    // null id survives the round trip exactly like Jackson
    let s = Shipment {
        id: None,
        name: Some("x".into()),
    };
    publisher.publish(&s).await.unwrap();
    let msg = get_one(&ch).await.expect("second message");
    assert_eq!(msg.delivery.data, br#"{"id":null,"name":"x"}"#);

    publisher.shutdown().await;
    conn.close(200, "done".into()).await.unwrap();
}

#[tokio::test]
async fn declares_java_topology() {
    let cfg = require_broker!();
    let _guard = QUEUE_LOCK.lock().await;
    let publisher = RabbitPublisher::start(cfg.clone());
    assert!(publisher.wait_connected(Duration::from_secs(20)).await);

    let (conn, ch) = side_channel(&cfg).await;
    // Passive declares fail (and close the channel) if the entity is missing.
    ch.exchange_declare(
        amqp::EXCHANGE_NAME.into(),
        ExchangeKind::Topic,
        ExchangeDeclareOptions {
            passive: true,
            ..Default::default()
        },
        FieldTable::default(),
    )
    .await
    .expect("exchange exists");
    ch.queue_declare(
        amqp::QUEUE_NAME.into(),
        QueueDeclareOptions {
            passive: true,
            ..Default::default()
        },
        FieldTable::default(),
    )
    .await
    .expect("queue exists");
    // Re-declaring with the Java arguments must be accepted (same flags).
    amqp::declare_topology(&ch)
        .await
        .expect("compatible redeclare");
    // A durable redeclare of the queue must be refused: proves it is non-durable.
    let ch2 = conn.create_channel().await.unwrap();
    let err = ch2
        .queue_declare(
            amqp::QUEUE_NAME.into(),
            QueueDeclareOptions {
                durable: true,
                ..Default::default()
            },
            FieldTable::default(),
        )
        .await;
    assert!(err.is_err(), "queue should be non-durable");

    // A message published to the topic exchange with the binding key lands in the queue.
    ch.queue_purge(amqp::QUEUE_NAME.into(), QueuePurgeOptions::default())
        .await
        .unwrap();
    ch.basic_publish(
        amqp::EXCHANGE_NAME.into(),
        amqp::ROUTING_KEY.into(),
        Default::default(),
        b"{}",
        BasicProperties::default(),
    )
    .await
    .unwrap()
    .await
    .unwrap();
    let m = get_one(&ch).await.expect("routed via binding");
    assert_eq!(m.delivery.exchange, ShortString::from(amqp::EXCHANGE_NAME));

    publisher.shutdown().await;
    let _ = conn.close(200, "done".into()).await;
}
