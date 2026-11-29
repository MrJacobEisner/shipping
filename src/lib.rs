//! Sock Shop shipping service.
//!
//! Accepts shipments over HTTP and queues them on the RabbitMQ `shipping-task`
//! queue in the exact wire format the Java (Spring AMQP) service used, so the
//! `queue-master` consumer keeps working unchanged.

pub mod amqp;
pub mod config;
pub mod http;
pub mod metrics;
pub mod shipment;

pub use amqp::{RabbitPublisher, ShipmentPublisher};
pub use config::Config;
pub use shipment::Shipment;
