use std::sync::Arc;
use std::time::Instant;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{MatchedPath, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{SecondsFormat, Utc};
use serde::Serialize;
use tracing::{info, warn};

use crate::amqp::Publisher;
use crate::metrics::{self, Metrics};
use crate::shipment::{JAVA_TYPE_ID, ParseError, Shipment};

const JSON_UTF8: &str = "application/json;charset=UTF-8";
const HAL_UTF8: &str = "application/hal+json;charset=UTF-8";
const TEXT_UTF8: &str = "text/plain;charset=UTF-8";

#[derive(Clone)]
pub struct AppState {
    pub publisher: Arc<dyn Publisher>,
    pub metrics: Arc<Metrics>,
}

/// Routes mirror the Spring MVC controller, including Spring's implicit
/// trailing-slash matches. `/metrics` is outside the timing middleware, as the
/// Java metrics servlet was outside the MVC interceptor.
pub fn router(state: AppState) -> Router {
    let shipping = get(get_all_shipping).post(post_shipping);
    let by_id = get(get_shipping_by_id);
    Router::new()
        .route("/", get(root))
        .route("/profile", get(profile))
        .route("/shipping", shipping.clone())
        .route("/shipping/", shipping)
        .route("/shipping/{id}", by_id.clone())
        .route("/shipping/{id}/", by_id)
        .route("/health", get(health))
        .route("/health/", get(health))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            track_duration,
        ))
        .route("/metrics", get(render_metrics))
        .method_not_allowed_fallback(method_not_allowed)
        .fallback(not_found)
        .with_state(state)
}

async fn track_duration(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = req.method().clone();
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned());
    let response = next.run(req).await;
    if let Some(route) = route {
        state.metrics.observe(
            method.as_str(),
            &route,
            response.status().as_u16(),
            start.elapsed().as_secs_f64(),
        );
    }
    response
}

fn with_content_type(
    status: StatusCode,
    content_type: &'static str,
    body: impl Into<Body>,
) -> Response {
    let mut response = Response::new(body.into());
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

async fn get_all_shipping() -> Response {
    with_content_type(StatusCode::OK, TEXT_UTF8, "GET ALL Shipping Resource.")
}

async fn get_shipping_by_id(Path(id): Path<String>) -> Response {
    with_content_type(
        StatusCode::OK,
        TEXT_UTF8,
        format!("GET Shipping Resource with id: {id}"),
    )
}

async fn post_shipping(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream");
    if !is_json(content_type) {
        return spring_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Some("org.springframework.web.HttpMediaTypeNotSupportedException"),
            format!("Content type '{content_type}' not supported"),
            uri.path(),
        );
    }

    let shipment = match Shipment::from_json(&body) {
        Ok(s) => s,
        Err(err) => {
            let message = match err {
                ParseError::MissingBody => format!(
                    "Required request body is missing: public {JAVA_TYPE_ID} works.weave.socks.shipping.controllers.ShippingController.postShipping({JAVA_TYPE_ID})"
                ),
                ParseError::Invalid(m) => m,
            };
            return spring_error(
                StatusCode::BAD_REQUEST,
                Some("org.springframework.http.converter.HttpMessageNotReadableException"),
                message,
                uri.path(),
            );
        }
    };

    let json = shipment.to_json();
    info!(id = ?shipment.id, name = ?shipment.name, "Adding shipment to queue...");
    if let Err(error) = state.publisher.publish(&json).await {
        warn!(%error, "Unable to add to queue (the queue is probably down). Accepting anyway. Don't do this for real!");
    }
    with_content_type(StatusCode::CREATED, JSON_UTF8, json)
}

/// Spring's Jackson converter reads `application/json` and `application/*+json`.
fn is_json(content_type: &str) -> bool {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    mime == "application/json" || (mime.starts_with("application/") && mime.ends_with("+json"))
}

#[derive(Serialize)]
struct HealthCheck {
    service: &'static str,
    status: &'static str,
    date: String,
}

#[derive(Serialize)]
struct Health {
    health: [HealthCheck; 2],
}

async fn health(State(state): State<AppState>) -> Response {
    // Java formats with yyyy-MM-dd'T'HH:mm:ss.SSSXXX in UTC, which renders as ...Z.
    let date = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let rabbit_status = if state.publisher.is_connected() {
        "OK"
    } else {
        "err"
    };
    let body = Health {
        health: [
            HealthCheck {
                service: "shipping-rabbitmq",
                status: rabbit_status,
                date: date.clone(),
            },
            HealthCheck {
                service: "shipping",
                status: "OK",
                date,
            },
        ],
    };
    with_content_type(
        StatusCode::OK,
        JSON_UTF8,
        serde_json::to_vec(&body).expect("health document serialises"),
    )
}

async fn render_metrics(State(state): State<AppState>) -> Response {
    with_content_type(
        StatusCode::OK,
        metrics::CONTENT_TYPE,
        state.metrics.render(),
    )
}

/// Base URL as Spring HATEOAS derives it: forwarded headers first, then Host.
fn base_url(headers: &HeaderMap) -> String {
    let get = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let proto = get("x-forwarded-proto").unwrap_or_else(|| "http".into());
    let host = get("x-forwarded-host")
        .or_else(|| get("host"))
        .unwrap_or_else(|| "localhost".into());
    format!("{proto}://{host}")
}

fn hal_content_type(headers: &HeaderMap) -> &'static str {
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if accept.contains("application/json") && !accept.contains("application/hal+json") {
        JSON_UTF8
    } else {
        HAL_UTF8
    }
}

/// Spring Data REST root resource, pretty-printed the way Jackson's
/// `DefaultPrettyPrinter` writes it.
async fn root(headers: HeaderMap) -> Response {
    let href =
        serde_json::to_string(&format!("{}/profile", base_url(&headers))).unwrap_or_default();
    let body = format!(
        "{{\n  \"_links\" : {{\n    \"profile\" : {{\n      \"href\" : {href}\n    }}\n  }}\n}}"
    );
    with_content_type(StatusCode::OK, hal_content_type(&headers), body)
}

async fn profile(headers: HeaderMap) -> Response {
    let href =
        serde_json::to_string(&format!("{}/profile", base_url(&headers))).unwrap_or_default();
    let body = format!(
        "{{\n  \"_links\" : {{\n    \"self\" : {{\n      \"href\" : {href}\n    }}\n  }}\n}}"
    );
    with_content_type(StatusCode::OK, hal_content_type(&headers), body)
}

#[derive(Serialize)]
struct SpringError<'a> {
    timestamp: i64,
    status: u16,
    error: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    exception: Option<&'a str>,
    message: String,
    path: &'a str,
}

/// Body shape of Spring Boot's `BasicErrorController`.
fn spring_error(
    status: StatusCode,
    exception: Option<&str>,
    message: String,
    path: &str,
) -> Response {
    let body = SpringError {
        timestamp: Utc::now().timestamp_millis(),
        status: status.as_u16(),
        error: status.canonical_reason().unwrap_or_default(),
        exception,
        message,
        path,
    };
    with_content_type(
        status,
        JSON_UTF8,
        serde_json::to_vec(&body).expect("error document serialises"),
    )
}

async fn not_found(uri: Uri) -> Response {
    spring_error(
        StatusCode::NOT_FOUND,
        None,
        "No message available".into(),
        uri.path(),
    )
}

async fn method_not_allowed(method: Method, uri: Uri) -> impl IntoResponse {
    spring_error(
        StatusCode::METHOD_NOT_ALLOWED,
        Some("org.springframework.web.HttpRequestMethodNotSupportedException"),
        format!("Request method '{method}' not supported"),
        uri.path(),
    )
}
