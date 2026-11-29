use std::{fmt, future::Future, pin::Pin, time::Duration};

use lapin::{
    options::{BasicPublishOptions, ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions},
    types::{AMQPValue, FieldTable, LongString},
    BasicProperties, Channel, Connection, ConnectionProperties, ExchangeKind,
};
use tokio::{sync::Mutex, time::timeout};

/// Queue (and routing key on the default exchange) that queue-master consumes.
pub const QUEUE_NAME: &str = "shipping-task";
pub const EXCHANGE_NAME: &str = "shipping-task-exchange";
/// Spring AMQP's `Jackson2JsonMessageConverter` type hint, kept for consumers
/// that map messages back to `works.weave.socks.shipping.entities.Shipment`.
pub const TYPE_ID_HEADER: &str = "__TypeId__";
pub const TYPE_ID: &str = "works.weave.socks.shipping.entities.Shipment";
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug)]
pub enum QueueError {
    Timeout,
    Amqp(lapin::Error),
}

impl fmt::Display for QueueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueueError::Timeout => write!(f, "timed out talking to RabbitMQ"),
            QueueError::Amqp(e) => write!(f, "RabbitMQ error: {e}"),
        }
    }
}

impl std::error::Error for QueueError {}

impl From<lapin::Error> for QueueError {
    fn from(e: lapin::Error) -> Self {
        QueueError::Amqp(e)
    }
}

/// Where accepted shipments are sent.
pub trait ShipmentQueue: Send + Sync + 'static {
    /// Publishes an already JSON-encoded shipment.
    fn publish(&self, payload: Vec<u8>) -> BoxFuture<'_, Result<(), QueueError>>;
    /// True when the broker is reachable.
    fn ping(&self) -> BoxFuture<'_, bool>;
}

/// The AMQP message properties the Java service produced via Spring AMQP.
pub fn message_properties() -> BasicProperties {
    let mut headers = FieldTable::default();
    headers.insert(
        TYPE_ID_HEADER.into(),
        AMQPValue::LongString(LongString::from(TYPE_ID)),
    );
    BasicProperties::default()
        .with_content_type("application/json".into())
        .with_content_encoding("UTF-8".into())
        .with_delivery_mode(2)
        .with_priority(0)
        .with_headers(headers)
}

struct Live {
    connection: Connection,
    channel: Channel,
}

impl Live {
    fn is_usable(&self) -> bool {
        self.connection.status().connected() && self.channel.status().connected()
    }
}

/// RabbitMQ publisher with a lazily (re)established, shared connection, like
/// Spring's `CachingConnectionFactory`. Declares the same queue, exchange and
/// binding as the Java service's `RabbitAdmin` on every new connection.
pub struct AmqpQueue {
    uri: String,
    timeout: Duration,
    live: Mutex<Option<Live>>,
}

impl AmqpQueue {
    pub fn new(uri: impl Into<String>) -> Self {
        Self::with_timeout(uri, DEFAULT_TIMEOUT)
    }

    pub fn with_timeout(uri: impl Into<String>, timeout: Duration) -> Self {
        Self {
            uri: uri.into(),
            timeout,
            live: Mutex::new(None),
        }
    }

    async fn channel(&self) -> Result<Channel, QueueError> {
        let mut live = self.live.lock().await;
        if let Some(current) = live.as_ref() {
            if current.is_usable() {
                return Ok(current.channel.clone());
            }
        }
        *live = None;
        let fresh = timeout(self.timeout, self.connect())
            .await
            .map_err(|_| QueueError::Timeout)??;
        let channel = fresh.channel.clone();
        *live = Some(fresh);
        Ok(channel)
    }

    async fn connect(&self) -> Result<Live, lapin::Error> {
        let connection = Connection::connect(&self.uri, ConnectionProperties::default()).await?;
        if let Err(e) = declare_topology(&connection).await {
            eprintln!("Failed to declare RabbitMQ queue/exchange/binding: {e}");
        }
        let channel = connection.create_channel().await?;
        Ok(Live {
            connection,
            channel,
        })
    }

    async fn reset(&self) {
        let mut live = self.live.lock().await;
        if live.as_ref().is_some_and(|l| !l.is_usable()) {
            *live = None;
        }
    }

    async fn try_publish(&self, payload: &[u8]) -> Result<(), QueueError> {
        let channel = self.channel().await?;
        let publish = async {
            channel
                .basic_publish(
                    "",
                    QUEUE_NAME,
                    BasicPublishOptions::default(),
                    payload,
                    message_properties(),
                )
                .await?
                .await?;
            Ok::<_, lapin::Error>(())
        };
        timeout(self.timeout, publish)
            .await
            .map_err(|_| QueueError::Timeout)??;
        Ok(())
    }
}

async fn declare_topology(connection: &Connection) -> Result<(), lapin::Error> {
    let channel = connection.create_channel().await?;
    channel
        .queue_declare(
            QUEUE_NAME,
            QueueDeclareOptions {
                durable: false,
                ..QueueDeclareOptions::default()
            },
            FieldTable::default(),
        )
        .await?;
    channel
        .exchange_declare(
            EXCHANGE_NAME,
            ExchangeKind::Topic,
            ExchangeDeclareOptions {
                durable: true,
                ..ExchangeDeclareOptions::default()
            },
            FieldTable::default(),
        )
        .await?;
    channel
        .queue_bind(
            QUEUE_NAME,
            EXCHANGE_NAME,
            QUEUE_NAME,
            QueueBindOptions::default(),
            FieldTable::default(),
        )
        .await?;
    channel.close(200, "declared").await
}

impl ShipmentQueue for AmqpQueue {
    fn publish(&self, payload: Vec<u8>) -> BoxFuture<'_, Result<(), QueueError>> {
        Box::pin(async move {
            let result = self.try_publish(&payload).await;
            if result.is_err() {
                self.reset().await;
            }
            result
        })
    }

    fn ping(&self) -> BoxFuture<'_, bool> {
        Box::pin(async move { self.channel().await.is_ok() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_match_spring_amqp() {
        let props = message_properties();
        assert_eq!(
            props.content_type().as_ref().unwrap().as_str(),
            "application/json"
        );
        assert_eq!(props.content_encoding().as_ref().unwrap().as_str(), "UTF-8");
        assert_eq!(*props.delivery_mode(), Some(2));
        assert_eq!(*props.priority(), Some(0));
        let headers = props.headers().as_ref().unwrap();
        assert_eq!(
            headers.inner().get(TYPE_ID_HEADER),
            Some(&AMQPValue::LongString(LongString::from(TYPE_ID)))
        );
    }

    #[tokio::test]
    async fn unreachable_broker_fails_fast() {
        let queue =
            AmqpQueue::with_timeout("amqp://guest:guest@127.0.0.1:1/%2f", Duration::from_secs(2));
        assert!(!queue.ping().await);
        assert!(queue.publish(b"{}".to_vec()).await.is_err());
    }
}
