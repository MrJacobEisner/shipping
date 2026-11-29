use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use lapin::options::{
    BasicPublishOptions, ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions,
};
use lapin::types::{AMQPValue, FieldTable, LongString};
use lapin::{BasicProperties, Channel, Connection, ConnectionProperties, ExchangeKind};
use tokio::sync::Notify;
use tracing::{info, warn};

use crate::config::RabbitConfig;
use crate::shipment::JAVA_TYPE_ID;

pub const QUEUE: &str = "shipping-task";
pub const EXCHANGE: &str = "shipping-task-exchange";
pub const BINDING_KEY: &str = "shipping-task";
/// `RabbitTemplate.convertAndSend("shipping-task", obj)` publishes to the
/// default (nameless) exchange with the queue name as routing key; the topic
/// exchange is declared and bound but not used for publishing.
pub const PUBLISH_EXCHANGE: &str = "";
pub const ROUTING_KEY: &str = "shipping-task";
pub const TYPE_ID_HEADER: &str = "__TypeId__";
pub const CONTENT_TYPE: &str = "application/json";
pub const CONTENT_ENCODING: &str = "UTF-8";
/// Spring AMQP's default `MessageDeliveryMode.PERSISTENT`.
pub const DELIVERY_MODE_PERSISTENT: u8 = 2;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(5);
const HEALTH_POLL: Duration = Duration::from_secs(1);
const MIN_RETRY: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(10);

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Abstraction over the broker so HTTP handlers can be tested without RabbitMQ.
pub trait Publisher: Send + Sync + 'static {
    /// Publish an already-serialised shipment body.
    fn publish<'a>(&'a self, body: &'a [u8]) -> BoxFuture<'a, Result<(), String>>;
    fn is_connected(&self) -> bool;
}

/// Message properties byte-for-byte equivalent to what Spring AMQP 1.6 with
/// `Jackson2JsonMessageConverter` emits for a `Shipment`.
pub fn message_properties() -> BasicProperties {
    let mut headers = FieldTable::default();
    headers.insert(
        TYPE_ID_HEADER.into(),
        AMQPValue::LongString(LongString::from(JAVA_TYPE_ID)),
    );
    BasicProperties::default()
        .with_content_type(CONTENT_TYPE.into())
        .with_content_encoding(CONTENT_ENCODING.into())
        .with_headers(headers)
        .with_delivery_mode(DELIVERY_MODE_PERSISTENT)
        .with_priority(0)
}

/// Declares the same topology as `RabbitMqConfiguration` (via `RabbitAdmin`).
pub async fn declare_topology(channel: &Channel) -> lapin::Result<()> {
    channel
        .exchange_declare(
            EXCHANGE.into(),
            ExchangeKind::Topic,
            ExchangeDeclareOptions {
                durable: true,
                ..Default::default()
            },
            FieldTable::default(),
        )
        .await?;
    channel
        .queue_declare(
            QUEUE.into(),
            QueueDeclareOptions {
                durable: false,
                exclusive: false,
                auto_delete: false,
                ..Default::default()
            },
            FieldTable::default(),
        )
        .await?;
    channel
        .queue_bind(
            QUEUE.into(),
            EXCHANGE.into(),
            BINDING_KEY.into(),
            QueueBindOptions::default(),
            FieldTable::default(),
        )
        .await
}

/// Keeps one connection + publishing channel alive, reconnecting with
/// exponential backoff whenever the broker is unreachable or the link drops.
pub struct RabbitPublisher {
    config: RabbitConfig,
    channel: RwLock<Option<Channel>>,
    broken: Notify,
}

impl RabbitPublisher {
    pub fn start(config: RabbitConfig) -> Arc<Self> {
        let publisher = Arc::new(Self {
            config,
            channel: RwLock::new(None),
            broken: Notify::new(),
        });
        tokio::spawn(Arc::clone(&publisher).supervise());
        publisher
    }

    fn current_channel(&self) -> Option<Channel> {
        self.channel
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_channel(&self, channel: Option<Channel>) {
        *self.channel.write().unwrap_or_else(|e| e.into_inner()) = channel;
    }

    async fn connect(&self) -> Result<(Connection, Channel), String> {
        let attempt = async {
            let conn = Connection::connect(
                &self.config.uri(),
                ConnectionProperties::default().with_connection_name("shipping".into()),
            )
            .await?;
            let channel = conn.create_channel().await?;
            declare_topology(&channel).await?;
            Ok::<_, lapin::Error>((conn, channel))
        };
        match tokio::time::timeout(CONNECT_TIMEOUT, attempt).await {
            Ok(result) => result.map_err(|e| e.to_string()),
            Err(_) => Err(format!("timed out after {CONNECT_TIMEOUT:?}")),
        }
    }

    async fn supervise(self: Arc<Self>) {
        let target = self.config.display_uri();
        let mut retry = MIN_RETRY;
        let mut failures: u64 = 0;
        loop {
            match self.connect().await {
                Ok((conn, channel)) => {
                    info!(%target, "connected to RabbitMQ; topology declared");
                    failures = 0;
                    retry = MIN_RETRY;
                    self.set_channel(Some(channel.clone()));
                    loop {
                        tokio::select! {
                            _ = self.broken.notified() => {}
                            _ = tokio::time::sleep(HEALTH_POLL) => {}
                        }
                        if !conn.status().connected() || !channel.status().connected() {
                            break;
                        }
                    }
                    self.set_channel(None);
                    warn!(%target, state = ?conn.status(), "lost RabbitMQ connection; reconnecting");
                    let _ = conn.close(320, "reconnecting".into()).await;
                }
                Err(error) => {
                    failures += 1;
                    warn!(%target, %error, attempt = failures, retry_in = ?retry,
                        "cannot connect to RabbitMQ; shipments are accepted but not queued");
                }
            }
            tokio::time::sleep(retry).await;
            retry = (retry * 2).min(MAX_RETRY);
        }
    }
}

impl Publisher for RabbitPublisher {
    fn publish<'a>(&'a self, body: &'a [u8]) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let channel = self
                .current_channel()
                .ok_or_else(|| "not connected to RabbitMQ".to_string())?;
            let send = channel.basic_publish(
                PUBLISH_EXCHANGE.into(),
                ROUTING_KEY.into(),
                BasicPublishOptions::default(),
                body,
                message_properties(),
            );
            match tokio::time::timeout(PUBLISH_TIMEOUT, send).await {
                Ok(Ok(_confirm)) => Ok(()),
                Ok(Err(e)) => {
                    self.broken.notify_one();
                    Err(e.to_string())
                }
                Err(_) => Err(format!("publish timed out after {PUBLISH_TIMEOUT:?}")),
            }
        })
    }

    fn is_connected(&self) -> bool {
        self.current_channel()
            .is_some_and(|c| c.status().connected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_match_spring_amqp() {
        let p = message_properties();
        assert_eq!(
            p.content_type().as_ref().map(|s| s.as_str()),
            Some("application/json")
        );
        assert_eq!(
            p.content_encoding().as_ref().map(|s| s.as_str()),
            Some("UTF-8")
        );
        assert_eq!(*p.delivery_mode(), Some(2));
        assert_eq!(*p.priority(), Some(0));
        let headers = p.headers().as_ref().expect("headers set");
        assert_eq!(headers.inner().len(), 1);
        match headers.inner().get(TYPE_ID_HEADER) {
            Some(AMQPValue::LongString(v)) => {
                assert_eq!(
                    v.to_string(),
                    "works.weave.socks.shipping.entities.Shipment"
                )
            }
            other => panic!("unexpected __TypeId__ header {other:?}"),
        }
        assert!(p.message_id().is_none());
        assert!(p.timestamp().is_none());
        assert!(p.correlation_id().is_none());
        assert!(p.reply_to().is_none());
        assert!(p.expiration().is_none());
        assert!(p.kind().is_none());
        assert!(p.app_id().is_none());
        assert!(p.user_id().is_none());
    }

    #[test]
    fn routing_matches_rabbit_template_defaults() {
        assert_eq!(PUBLISH_EXCHANGE, "");
        assert_eq!(ROUTING_KEY, "shipping-task");
        assert_eq!(QUEUE, "shipping-task");
        assert_eq!(EXCHANGE, "shipping-task-exchange");
        assert_eq!(BINDING_KEY, "shipping-task");
    }
}
