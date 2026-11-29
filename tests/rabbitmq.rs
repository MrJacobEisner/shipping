//! Integration test against a real RabbitMQ broker. Skipped unless
//! `SHIPPING_TEST_AMQP_URI` is set, e.g.
//! `docker run -d -p 5672:5672 rabbitmq:3.6.8` and
//! `SHIPPING_TEST_AMQP_URI=amqp://guest:guest@localhost:5672/%2f cargo test`.

use lapin::{
    options::{BasicGetOptions, QueueDeclareOptions, QueuePurgeOptions},
    types::{AMQPValue, FieldTable, LongString},
    Connection, ConnectionProperties,
};
use shipping::{
    queue::{QUEUE_NAME, TYPE_ID, TYPE_ID_HEADER},
    AmqpQueue, ShipmentQueue,
};

#[tokio::test]
async fn publishes_spring_compatible_message() {
    let Ok(uri) = std::env::var("SHIPPING_TEST_AMQP_URI") else {
        eprintln!("SHIPPING_TEST_AMQP_URI not set; skipping");
        return;
    };

    let queue = AmqpQueue::new(uri.clone());
    assert!(queue.ping().await, "broker should be reachable");

    let connection = Connection::connect(&uri, ConnectionProperties::default())
        .await
        .unwrap();
    let channel = connection.create_channel().await.unwrap();
    let declared = channel
        .queue_declare(
            QUEUE_NAME,
            QueueDeclareOptions {
                passive: true,
                ..QueueDeclareOptions::default()
            },
            FieldTable::default(),
        )
        .await
        .expect("shipping-task queue declared by the service");
    assert_eq!(declared.name().as_str(), QUEUE_NAME);
    channel
        .queue_purge(QUEUE_NAME, QueuePurgeOptions::default())
        .await
        .unwrap();

    let payload = br#"{"id":"it-1","name":"integration"}"#.to_vec();
    queue.publish(payload.clone()).await.unwrap();

    let mut message = None;
    for _ in 0..20 {
        message = channel
            .basic_get(QUEUE_NAME, BasicGetOptions { no_ack: true })
            .await
            .unwrap();
        if message.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let message = message.expect("message delivered").delivery;
    assert_eq!(message.data, payload);
    assert_eq!(message.exchange.as_str(), "");
    assert_eq!(message.routing_key.as_str(), QUEUE_NAME);
    let props = &message.properties;
    assert_eq!(
        props.content_type().as_ref().unwrap().as_str(),
        "application/json"
    );
    assert_eq!(props.content_encoding().as_ref().unwrap().as_str(), "UTF-8");
    assert_eq!(*props.delivery_mode(), Some(2));
    assert_eq!(
        props
            .headers()
            .as_ref()
            .unwrap()
            .inner()
            .get(TYPE_ID_HEADER),
        Some(&AMQPValue::LongString(LongString::from(TYPE_ID)))
    );
}
