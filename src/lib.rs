pub mod config;
pub mod handlers;
pub mod metrics;
pub mod models;
pub mod rabbitmq;

use axum::{
    middleware,
    routing::get,
    Router,
};
use std::sync::Arc;

use crate::config::Config;
use crate::handlers::{
    get_health, get_metrics, get_shipping, get_shipping_by_id, post_shipping, AppState,
};
use crate::metrics::{http_metrics_middleware, Metrics};
use crate::rabbitmq::RabbitMq;

pub async fn build_app(config: Config) -> Router {
    let metrics = Metrics::new();
    let rabbit = RabbitMq::connect(&config).await;
    let state = AppState {
        rabbit: Arc::new(rabbit),
        metrics: metrics.clone(),
    };

    Router::new()
        .route("/shipping", get(get_shipping).post(post_shipping))
        .route("/shipping/:id", get(get_shipping_by_id))
        .route("/health", get(get_health))
        .route("/metrics", get(get_metrics))
        .layer(middleware::from_fn_with_state(
            metrics,
            http_metrics_middleware,
        ))
        .with_state(state)
}
