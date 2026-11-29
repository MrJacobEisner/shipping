//! RabbitMQ publishing, wire-compatible with the Java service.
//!
//! The Java service used Spring AMQP's `RabbitTemplate.convertAndSend("shipping-task", shipment)`
//! with a `Jackson2JsonMessageConverter`. That publishes to the **default exchange** (`""`)
//! with routing key `shipping-task`, and the message carries:
//!
//! * body: `{"id":"…","name":"…"}` (compact Jackson JSON, UTF-8)
//! * `content_type = application/json`, `content_encoding = UTF-8`
//! * `delivery_mode = 2` (persistent), `priority = 0`
//! * header `__TypeId__ = works.weave.socks.shipping.entities.Shipment` (long string)
//!
//! On every (re)connect the topology from the Java `RabbitMqConfiguration` is declared:
//! a non-durable queue `shipping-task`, a durable topic exchange `shipping-task-exchange`,
//! and a binding between them with routing key `shipping-task`.
//!
//! A background supervisor owns the connection. It retries with capped exponential
//! back-off when the broker is not reachable (compose may start us first), and
//! reconnects when the connection drops or a publish fails.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use lapin::options::{
    BasicPublishOptions, ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions,
};
use lapin::types::{AMQPValue, FieldTable};
use lapin::{BasicProperties, Channel, Connection, ConnectionProperties, ExchangeKind};
use tokio::sync::{watch, Notify};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::config::RabbitConfig;
use crate::shipment::{Shipment, JAVA_TYPE_ID};

pub const QUEUE_NAME: &str = "shipping-task";
pub const EXCHANGE_NAME: &str = "shipping-task-exchange";
/// `RabbitTemplate.convertAndSend(routingKey, obj)` uses the default exchange.
pub const PUBLISH_EXCHANGE: &str = "";
pub const ROUTING_KEY: &str = QUEUE_NAME;
pub const TYPE_ID_HEADER: &str = "__TypeId__";
pub const CONTENT_TYPE: &str = "application/json";
pub const CONTENT_ENCODING: &str = "UTF-8";
/// Spring AMQP's `MessageProperties` default delivery mode is PERSISTENT.
pub const DELIVERY_MODE_PERSISTENT: u8 = 2;

/// Java used 5000 ms connection/close timeouts.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const MIN_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(5);
const HEALTH_POLL: Duration = Duration::from_secs(1);
/// How long a publish waits for a (re)connection before giving up.
const PUBLISH_WAIT: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub enum PublishError {
    NotConnected,
    Amqp(lapin::Error),
}

impl std::fmt::Display for PublishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PublishError::NotConnected => f.write_str("not connected to RabbitMQ"),
            PublishError::Amqp(e) => write!(f, "AMQP error: {e}"),
        }
    }
}

impl std::error::Error for PublishError {}

/// Something that can queue shipments. Abstracted so the HTTP layer can be
/// tested without a broker.
#[async_trait]
pub trait ShipmentPublisher: Send + Sync + 'static {
    async fn publish(&self, shipment: &Shipment) -> Result<(), PublishError>;
    /// Whether the broker connection is currently usable (drives `/health`).
    async fn is_healthy(&self) -> bool;
}

/// AMQP properties exactly as Spring's `Jackson2JsonMessageConverter` sets them.
pub fn message_properties() -> BasicProperties {
    let mut headers = FieldTable::default();
    headers.insert(
        TYPE_ID_HEADER.into(),
        AMQPValue::LongString(JAVA_TYPE_ID.into()),
    );
    BasicProperties::default()
        .with_content_type(CONTENT_TYPE.into())
        .with_content_encoding(CONTENT_ENCODING.into())
        .with_headers(headers)
        .with_delivery_mode(DELIVERY_MODE_PERSISTENT)
        .with_priority(0)
}

/// Declare the same exchange/queue/binding as the Java `RabbitMqConfiguration`.
pub async fn declare_topology(channel: &Channel) -> lapin::Result<()> {
    channel
        .exchange_declare(
            EXCHANGE_NAME.into(),
            ExchangeKind::Topic,
            ExchangeDeclareOptions {
                durable: true,
                auto_delete: false,
                ..Default::default()
            },
            FieldTable::default(),
        )
        .await?;
    channel
        .queue_declare(
            QUEUE_NAME.into(),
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
            QUEUE_NAME.into(),
            EXCHANGE_NAME.into(),
            ROUTING_KEY.into(),
            QueueBindOptions::default(),
            FieldTable::default(),
        )
        .await?;
    Ok(())
}

#[derive(Clone)]
struct Link {
    conn: Arc<Connection>,
    channel: Channel,
    /// Set when a publish failed; tells the supervisor to rebuild the link.
    poisoned: Arc<AtomicBool>,
}

impl Link {
    fn is_usable(&self) -> bool {
        !self.poisoned.load(Ordering::Relaxed)
            && self.conn.status().connected()
            && self.channel.status().connected()
    }
}

/// Publisher backed by a supervised lapin connection.
pub struct RabbitPublisher {
    link: watch::Receiver<Option<Link>>,
    wake: Arc<Notify>,
    supervisor: JoinHandle<()>,
}

impl RabbitPublisher {
    /// Start the connection supervisor. Returns immediately; the connection is
    /// established in the background.
    pub fn start(cfg: RabbitConfig) -> Self {
        let (tx, rx) = watch::channel(None);
        let wake = Arc::new(Notify::new());
        let supervisor = tokio::spawn(supervise(cfg, tx, wake.clone()));
        Self {
            link: rx,
            wake,
            supervisor,
        }
    }

    /// Wait until the broker connection is up (useful for tests and startup logs).
    pub async fn wait_connected(&self, timeout: Duration) -> bool {
        self.current_link(timeout).await.is_some()
    }

    async fn current_link(&self, wait: Duration) -> Option<Link> {
        let mut rx = self.link.clone();
        let res = tokio::time::timeout(
            wait,
            rx.wait_for(|l| l.as_ref().is_some_and(Link::is_usable)),
        )
        .await;
        match res {
            Ok(Ok(guard)) => guard.clone(),
            _ => None,
        }
    }

    /// Close the broker connection and stop reconnecting.
    pub async fn shutdown(&self) {
        self.supervisor.abort();
        let link = self.link.borrow().clone();
        if let Some(link) = link {
            let _ = tokio::time::timeout(CONNECT_TIMEOUT, link.conn.close(200, "shutdown".into()))
                .await;
        }
    }

    async fn try_publish(link: &Link, body: &[u8]) -> Result<(), PublishError> {
        let confirm = link
            .channel
            .basic_publish(
                PUBLISH_EXCHANGE.into(),
                ROUTING_KEY.into(),
                BasicPublishOptions::default(),
                body,
                message_properties(),
            )
            .await
            .map_err(PublishError::Amqp)?;
        confirm.await.map_err(PublishError::Amqp)?;
        Ok(())
    }
}

impl Drop for RabbitPublisher {
    fn drop(&mut self) {
        self.supervisor.abort();
    }
}

#[async_trait]
impl ShipmentPublisher for RabbitPublisher {
    async fn publish(&self, shipment: &Shipment) -> Result<(), PublishError> {
        let body = shipment.to_json();
        let mut last_err = PublishError::NotConnected;
        // One retry: if the first attempt fails the supervisor is told to
        // reconnect and we wait briefly for the fresh link (Spring's caching
        // connection factory also reconnected on demand).
        for attempt in 0..2 {
            let Some(link) = self.current_link(PUBLISH_WAIT).await else {
                self.wake.notify_one();
                return Err(last_err);
            };
            match Self::try_publish(&link, &body).await {
                Ok(()) => return Ok(()),
                Err(e) => {
                    warn!(attempt, error = %e, "publish failed; scheduling reconnect");
                    link.poisoned.store(true, Ordering::Relaxed);
                    self.wake.notify_one();
                    last_err = e;
                }
            }
        }
        Err(last_err)
    }

    async fn is_healthy(&self) -> bool {
        self.link.borrow().as_ref().is_some_and(Link::is_usable)
    }
}

async fn connect_once(cfg: &RabbitConfig) -> anyhow::Result<Link> {
    let props = ConnectionProperties::default().with_connection_name("shipping".into());
    let conn = tokio::time::timeout(CONNECT_TIMEOUT, Connection::connect(&cfg.uri(), props))
        .await
        .map_err(|_| anyhow::anyhow!("connection timed out after {CONNECT_TIMEOUT:?}"))??;
    let conn = Arc::new(conn);

    // Declare on a throw-away channel: if the broker rejects a declaration
    // (e.g. a pre-existing queue with other arguments) it closes that channel,
    // but publishing to the default exchange can still work.
    match conn.create_channel().await {
        Ok(ch) => match declare_topology(&ch).await {
            Ok(()) => {
                debug!("declared exchange/queue/binding");
                let _ = ch.close(200, "declared".into()).await;
            }
            Err(e) => warn!(error = %e, "failed to declare RabbitMQ topology; continuing"),
        },
        Err(e) => warn!(error = %e, "could not open channel for declarations"),
    }

    let channel = conn.create_channel().await?;
    Ok(Link {
        conn,
        channel,
        poisoned: Arc::new(AtomicBool::new(false)),
    })
}

async fn supervise(cfg: RabbitConfig, tx: watch::Sender<Option<Link>>, wake: Arc<Notify>) {
    let mut backoff = MIN_BACKOFF;
    loop {
        match connect_once(&cfg).await {
            Ok(link) => {
                info!(uri = %cfg.redacted_uri(), "connected to RabbitMQ");
                backoff = MIN_BACKOFF;
                tx.send_replace(Some(link.clone()));
                while link.is_usable() {
                    tokio::select! {
                        _ = tokio::time::sleep(HEALTH_POLL) => {}
                        _ = wake.notified() => {}
                    }
                }
                warn!("RabbitMQ connection lost; reconnecting");
                tx.send_replace(None);
                let conn = link.conn.clone();
                tokio::spawn(async move {
                    let _ =
                        tokio::time::timeout(CONNECT_TIMEOUT, conn.close(200, "reconnect".into()))
                            .await;
                });
            }
            Err(e) => {
                warn!(uri = %cfg.redacted_uri(), error = %e, retry_in = ?backoff, "RabbitMQ not reachable");
                tokio::select! {
                    _ = tokio::time::sleep(backoff) => {}
                    _ = wake.notified() => {}
                }
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_match_spring_converter() {
        let p = message_properties();
        assert_eq!(
            p.content_type().as_ref().unwrap().as_str(),
            "application/json"
        );
        assert_eq!(p.content_encoding().as_ref().unwrap().as_str(), "UTF-8");
        assert_eq!(*p.delivery_mode(), Some(2));
        assert_eq!(*p.priority(), Some(0));
        let headers = p.headers().as_ref().unwrap();
        assert_eq!(headers.inner().len(), 1);
        match headers
            .inner()
            .get(&lapin::types::ShortString::from(TYPE_ID_HEADER))
        {
            Some(AMQPValue::LongString(s)) => {
                assert_eq!(s.as_bytes(), JAVA_TYPE_ID.as_bytes())
            }
            other => panic!("unexpected __TypeId__ header: {other:?}"),
        }
        assert!(p.message_id().is_none());
        assert!(p.timestamp().is_none());
        assert!(p.correlation_id().is_none());
    }

    #[test]
    fn routing_matches_convert_and_send() {
        assert_eq!(PUBLISH_EXCHANGE, "");
        assert_eq!(ROUTING_KEY, "shipping-task");
        assert_eq!(QUEUE_NAME, "shipping-task");
        assert_eq!(EXCHANGE_NAME, "shipping-task-exchange");
    }

    #[tokio::test]
    async fn unreachable_broker_reports_unhealthy_and_fails_fast() {
        let cfg = RabbitConfig {
            host: "127.0.0.1".into(),
            port: 1, // nothing listens here
            ..RabbitConfig::default()
        };
        let p = RabbitPublisher::start(cfg);
        assert!(!p.is_healthy().await);
        let started = std::time::Instant::now();
        let err = p.publish(&Shipment::new("a", "b")).await.unwrap_err();
        assert!(matches!(err, PublishError::NotConnected), "{err}");
        assert!(started.elapsed() < PUBLISH_WAIT + Duration::from_secs(1));
        p.shutdown().await;
    }
}
