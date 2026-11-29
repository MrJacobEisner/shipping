use lapin::{
    options::{
        BasicPublishOptions, ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions,
    },
    types::{AMQPValue, FieldTable, LongString, ShortString},
    BasicProperties, Channel, Connection, ConnectionProperties, ExchangeKind,
};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{info, warn};

use crate::config::Config;
use crate::models::Shipment;

/// Fully-qualified Java class name expected by Spring AMQP Jackson2JsonMessageConverter.
const SHIPMENT_TYPE_ID: &str = "works.weave.socks.shipping.entities.Shipment";

#[derive(Clone)]
pub struct RabbitMq {
    inner: Arc<RwLock<RabbitInner>>,
    config: Config,
}

struct RabbitInner {
    connection: Option<Connection>,
    channel: Option<Channel>,
}

impl RabbitMq {
    /// Best-effort connect: service starts even when RabbitMQ is unavailable.
    pub async fn connect(config: &Config) -> Self {
        let mq = Self {
            inner: Arc::new(RwLock::new(RabbitInner {
                connection: None,
                channel: None,
            })),
            config: config.clone(),
        };
        if let Err(e) = mq.ensure_connected().await {
            warn!(
                "RabbitMQ unavailable at startup ({}). Continuing without queue.",
                e
            );
        }
        mq
    }

    async fn ensure_connected(&self) -> Result<(), String> {
        {
            let guard = self.inner.read().await;
            if let Some(conn) = &guard.connection {
                if conn.status().connected() {
                    if let Some(ch) = &guard.channel {
                        if ch.status().connected() {
                            return Ok(());
                        }
                    }
                }
            }
        }

        let mut guard = self.inner.write().await;
        // Double-check after acquiring write lock.
        if let Some(conn) = &guard.connection {
            if conn.status().connected() {
                if let Some(ch) = &guard.channel {
                    if ch.status().connected() {
                        return Ok(());
                    }
                }
            }
        }

        let uri = self.config.amqp_uri();
        info!("Connecting to RabbitMQ at {}", self.config.rabbitmq_host);
        let connection = Connection::connect(&uri, ConnectionProperties::default())
            .await
            .map_err(|e| e.to_string())?;
        let channel = connection
            .create_channel()
            .await
            .map_err(|e| e.to_string())?;

        // Match Java RabbitMqConfiguration: non-durable queue + topic exchange + binding.
        channel
            .queue_declare(
                &self.config.queue_name,
                QueueDeclareOptions {
                    durable: false,
                    ..QueueDeclareOptions::default()
                },
                FieldTable::default(),
            )
            .await
            .map_err(|e| e.to_string())?;

        channel
            .exchange_declare(
                &self.config.exchange_name,
                ExchangeKind::Topic,
                ExchangeDeclareOptions {
                    durable: false,
                    ..ExchangeDeclareOptions::default()
                },
                FieldTable::default(),
            )
            .await
            .map_err(|e| e.to_string())?;

        channel
            .queue_bind(
                &self.config.queue_name,
                &self.config.exchange_name,
                &self.config.queue_name,
                QueueBindOptions::default(),
                FieldTable::default(),
            )
            .await
            .map_err(|e| e.to_string())?;

        guard.connection = Some(connection);
        guard.channel = Some(channel);
        info!("RabbitMQ connected; queue `{}` ready", self.config.queue_name);
        Ok(())
    }

    /// Publish shipment JSON with Jackson/Spring-compatible headers.
    ///
    /// Uses the default exchange + routing key `shipping-task`, matching
    /// `rabbitTemplate.convertAndSend("shipping-task", shipment)`.
    pub async fn publish_shipment(&self, shipment: &Shipment) -> Result<(), String> {
        self.ensure_connected().await?;

        let payload =
            serde_json::to_vec(shipment).map_err(|e| format!("serialize shipment: {e}"))?;

        let mut headers = FieldTable::default();
        headers.insert(
            ShortString::from("__TypeId__"),
            AMQPValue::LongString(LongString::from(SHIPMENT_TYPE_ID)),
        );

        let props = BasicProperties::default()
            .with_content_type(ShortString::from("application/json"))
            .with_content_encoding(ShortString::from("UTF-8"))
            .with_delivery_mode(2)
            .with_headers(headers);

        let guard = self.inner.read().await;
        let channel = guard
            .channel
            .as_ref()
            .ok_or_else(|| "no RabbitMQ channel".to_string())?;

        channel
            .basic_publish(
                "", // default exchange — same as Spring convertAndSend(routingKey, body)
                &self.config.queue_name,
                BasicPublishOptions::default(),
                &payload,
                props,
            )
            .await
            .map_err(|e| e.to_string())?
            .await
            .map_err(|e| e.to_string())?;

        Ok(())
    }

    /// Returns true when a live connection to RabbitMQ is available.
    pub async fn is_healthy(&self) -> bool {
        if self.ensure_connected().await.is_err() {
            return false;
        }
        let guard = self.inner.read().await;
        matches!(
            (&guard.connection, &guard.channel),
            (Some(conn), Some(ch)) if conn.status().connected() && ch.status().connected()
        )
    }
}
