use lapin::{
    options::{
        BasicPublishOptions, ConfirmSelectOptions, ExchangeDeclareOptions, QueueBindOptions,
        QueueDeclareOptions,
    },
    types::{AMQPValue, FieldTable},
    BasicProperties, Channel, Connection, ConnectionProperties, ExchangeKind,
};
use std::time::Duration;
use tokio::{sync::Mutex, time::timeout};

pub const QUEUE: &str = "shipping-task";
const EXCHANGE: &str = "shipping-task-exchange";
const SHIPMENT_TYPE: &str = "works.weave.socks.shipping.entities.Shipment";
const BROKER_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Broker {
    uri: String,
    session: Mutex<Option<(Connection, Channel)>>,
}

impl Broker {
    pub fn new(uri: String) -> Self {
        Self {
            uri,
            session: Mutex::new(None),
        }
    }

    async fn channel(&self) -> lapin::Result<Channel> {
        let mut session = self.session.lock().await;
        if let Some((connection, channel)) = session.as_ref() {
            if connection.status().connected() && channel.status().connected() {
                return Ok(channel.clone());
            }
        }
        let connection = Connection::connect(&self.uri, ConnectionProperties::default()).await?;
        let channel = connection.create_channel().await?;
        channel
            .queue_declare(QUEUE, QueueDeclareOptions::default(), FieldTable::default())
            .await?;
        channel
            .exchange_declare(
                EXCHANGE,
                ExchangeKind::Topic,
                ExchangeDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                FieldTable::default(),
            )
            .await?;
        channel
            .queue_bind(
                QUEUE,
                EXCHANGE,
                QUEUE,
                QueueBindOptions::default(),
                FieldTable::default(),
            )
            .await?;
        channel
            .confirm_select(ConfirmSelectOptions::default())
            .await?;
        *session = Some((connection, channel.clone()));
        Ok(channel)
    }

    pub async fn publish(&self, body: &[u8]) {
        let result = timeout(BROKER_TIMEOUT, async {
            let channel = self.channel().await?;
            let mut headers = FieldTable::default();
            headers.insert(
                "__TypeId__".into(),
                AMQPValue::LongString(SHIPMENT_TYPE.into()),
            );
            let confirmation = channel
                .basic_publish(
                    "",
                    QUEUE,
                    BasicPublishOptions {
                        mandatory: true,
                        ..Default::default()
                    },
                    body,
                    BasicProperties::default()
                        .with_content_type("application/json".into())
                        .with_content_encoding("UTF-8".into())
                        .with_delivery_mode(2)
                        .with_headers(headers),
                )
                .await?
                .await?;
            Ok::<_, lapin::Error>(confirmation)
        })
        .await;

        match result {
            Ok(Ok(lapin::publisher_confirm::Confirmation::Ack(None))) => {}
            Ok(Ok(confirmation)) => tracing::warn!(?confirmation, "shipment was not routed"),
            Ok(Err(error)) => tracing::warn!(%error, "shipment publication failed"),
            Err(_) => tracing::warn!("shipment publication timed out"),
        }
    }

    pub async fn healthy(&self) -> bool {
        matches!(timeout(BROKER_TIMEOUT, self.channel()).await, Ok(Ok(_)))
    }
}
