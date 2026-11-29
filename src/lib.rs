//! Sock Shop shipping service: accepts shipments over HTTP and forwards them
//! to the `shipping-task` RabbitMQ queue in the wire format produced by the
//! original Spring Boot implementation.

pub mod amqp;
pub mod config;
pub mod http;
pub mod metrics;
pub mod shipment;
