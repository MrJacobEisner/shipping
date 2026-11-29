//! HTTP API, matching the Java `ShippingController`.
//!
//! | Method | Path             | Response                                                  |
//! |--------|------------------|-----------------------------------------------------------|
//! | GET    | `/shipping`      | 200 `text/plain` `GET ALL Shipping Resource.`             |
//! | GET    | `/shipping/{id}` | 200 `text/plain` `GET Shipping Resource with id: {id}`    |
//! | POST   | `/shipping`      | 201 JSON shipment, after queueing it on `shipping-task`   |
//! | GET    | `/health`        | 200 `{"health":[{service,status,date}, …]}`               |
//! | GET    | `/metrics`       | Prometheus text format                                    |

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde::Serialize;
use tracing::{info, warn};

use crate::amqp::ShipmentPublisher;
use crate::metrics::{self, Metrics};
use crate::shipment::{ParseError, Shipment};

const TEXT_UTF8: &str = "text/plain;charset=UTF-8";
const JSON_UTF8: &str = "application/json;charset=UTF-8";

#[derive(Clone)]
pub struct AppState {
    pub publisher: Arc<dyn ShipmentPublisher>,
    pub metrics: Metrics,
    pub service_name: String,
}

pub fn router(state: AppState) -> Router {
    let metrics = state.metrics.clone();
    Router::new()
        .route("/shipping", get(get_all).post(post_shipping))
        .route("/shipping/{id}", get(get_by_id))
        .route("/health", get(health))
        .route("/metrics", get(render_metrics))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(axum::middleware::from_fn_with_state(
            metrics,
            metrics::track,
        ))
        .with_state(state)
}

fn text(body: String) -> Response {
    ([(header::CONTENT_TYPE, TEXT_UTF8)], body).into_response()
}

fn json<T: Serialize>(status: StatusCode, value: &T) -> Response {
    let body = serde_json::to_vec(value).expect("serialisable response");
    (status, [(header::CONTENT_TYPE, JSON_UTF8)], body).into_response()
}

async fn get_all() -> Response {
    text("GET ALL Shipping Resource.".to_owned())
}

async fn get_by_id(Path(id): Path<String>) -> Response {
    text(format!("GET Shipping Resource with id: {id}"))
}

async fn post_shipping(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if !is_json(headers.get(header::CONTENT_TYPE)) {
        let ct = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream");
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            format!("Content type '{ct}' not supported"),
            "/shipping",
        );
    }
    let shipment = match Shipment::from_json(&body) {
        Ok(s) => s,
        Err(e @ (ParseError::MissingBody | ParseError::Invalid(_))) => {
            return error(StatusCode::BAD_REQUEST, e.to_string(), "/shipping")
        }
    };

    info!(%shipment, "Adding shipment to queue...");
    if let Err(e) = state.publisher.publish(&shipment).await {
        // Same policy as the Java service: accept the shipment anyway.
        warn!(%shipment, error = %e, "Unable to add to queue (the queue is probably down). Accepting anyway.");
    }
    json(StatusCode::CREATED, &shipment)
}

fn is_json(ct: Option<&HeaderValue>) -> bool {
    let Some(ct) = ct.and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let mime = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    mime == "application/json" || (mime.starts_with("application/") && mime.ends_with("+json"))
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct HealthCheck {
    pub service: String,
    pub status: String,
    /// `yyyy-MM-dd'T'HH:mm:ss.SSSXXX` in UTC, as in the Java entity.
    pub date: String,
}

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub health: Vec<HealthCheck>,
}

pub fn health_date(now: chrono::DateTime<chrono::Utc>) -> String {
    now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub fn health_body(
    service: &str,
    rabbit_ok: bool,
    now: chrono::DateTime<chrono::Utc>,
) -> HealthResponse {
    let date = health_date(now);
    HealthResponse {
        health: vec![
            HealthCheck {
                service: format!("{service}-rabbitmq"),
                status: if rabbit_ok { "OK" } else { "err" }.to_owned(),
                date: date.clone(),
            },
            HealthCheck {
                service: service.to_owned(),
                status: "OK".to_owned(),
                date,
            },
        ],
    }
}

/// Always 200, like Java; the rabbitmq entry reports `err` when the broker is down.
async fn health(State(state): State<AppState>) -> Response {
    let ok = state.publisher.is_healthy().await;
    json(
        StatusCode::OK,
        &health_body(&state.service_name, ok, chrono::Utc::now()),
    )
}

async fn render_metrics(State(state): State<AppState>) -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        state.metrics.render(),
    )
        .into_response()
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    timestamp: i64,
    status: u16,
    error: &'a str,
    message: String,
    path: &'a str,
}

/// Error body in the shape Spring Boot's `BasicErrorController` produced.
fn error(status: StatusCode, message: String, path: &str) -> Response {
    json(
        status,
        &ErrorBody {
            timestamp: chrono::Utc::now().timestamp_millis(),
            status: status.as_u16(),
            error: status.canonical_reason().unwrap_or(""),
            message,
            path,
        },
    )
}

async fn not_found(uri: Uri) -> Response {
    error(
        StatusCode::NOT_FOUND,
        "No message available".to_owned(),
        uri.path(),
    )
}

async fn method_not_allowed(method: Method, uri: Uri) -> Response {
    error(
        StatusCode::METHOD_NOT_ALLOWED,
        format!("Request method '{method}' not supported"),
        uri.path(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn health_json_shape() {
        let now = chrono::Utc
            .with_ymd_and_hms(2026, 11, 29, 0, 33, 54)
            .unwrap()
            + chrono::Duration::milliseconds(36);
        let body = serde_json::to_string(&health_body("shipping", true, now)).unwrap();
        assert_eq!(
            body,
            r#"{"health":[{"service":"shipping-rabbitmq","status":"OK","date":"2026-11-29T00:33:54.036Z"},{"service":"shipping","status":"OK","date":"2026-11-29T00:33:54.036Z"}]}"#
        );
        let down = health_body("shipping", false, now);
        assert_eq!(down.health[0].status, "err");
        assert_eq!(down.health[1].status, "OK");
    }

    #[test]
    fn json_content_type_detection() {
        let hv = |s: &'static str| HeaderValue::from_static(s);
        assert!(is_json(Some(&hv("application/json"))));
        assert!(is_json(Some(&hv("application/json;charset=UTF-8"))));
        assert!(is_json(Some(&hv("Application/JSON; charset=utf-8"))));
        assert!(is_json(Some(&hv("application/hal+json"))));
        assert!(!is_json(Some(&hv("text/plain"))));
        assert!(!is_json(Some(&hv("application/x-www-form-urlencoded"))));
        assert!(!is_json(None));
    }
}
