//! Sock Shop shipping service.
//!
//! Drop-in replacement for the original Spring Boot `weaveworksdemos/shipping`
//! service: same routes, payloads, status codes and RabbitMQ message format.

pub mod config;
pub mod http;
pub mod metrics;
pub mod model;
pub mod queue;

pub use config::Config;
pub use http::{router, AppState};
pub use queue::{AmqpQueue, QueueError, ShipmentQueue};
