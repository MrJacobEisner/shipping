use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use std::sync::Arc;
use tracing::{info, warn};

use crate::metrics::{metrics_response, Metrics};
use crate::models::{HealthCheck, HealthResponse, Shipment, ShipmentRequest};
use crate::rabbitmq::RabbitMq;

#[derive(Clone)]
pub struct AppState {
    pub rabbit: Arc<RabbitMq>,
    pub metrics: Metrics,
}

pub async fn get_shipping() -> impl IntoResponse {
    "GET ALL Shipping Resource."
}

pub async fn get_shipping_by_id(Path(id): Path<String>) -> impl IntoResponse {
    format!("GET Shipping Resource with id: {id}")
}

pub async fn post_shipping(
    State(state): State<AppState>,
    Json(req): Json<ShipmentRequest>,
) -> Result<(StatusCode, Json<Shipment>), StatusCode> {
    let shipment: Shipment = req.into();
    info!("Adding shipment to queue...");
    match state.rabbit.publish_shipment(&shipment).await {
        Ok(()) => info!("Shipment {} queued", shipment.id),
        Err(e) => {
            warn!(
                "Unable to add to queue (the queue is probably down). Accepting anyway. Don't do this for real! ({e})"
            );
        }
    }
    Ok((StatusCode::CREATED, Json(shipment)))
}

pub async fn get_health(State(state): State<AppState>) -> Json<HealthResponse> {
    let rabbit_status = if state.rabbit.is_healthy().await {
        "OK"
    } else {
        "err"
    };

    Json(HealthResponse {
        health: vec![
            HealthCheck::new("shipping-rabbitmq", rabbit_status),
            HealthCheck::new("shipping", "OK"),
        ],
    })
}

pub async fn get_metrics(State(state): State<AppState>) -> Response {
    metrics_response(state.metrics.encode())
}
