mod rabbit;
mod zipkin;

use axum::{
    extract::{rejection::JsonRejection, MatchedPath, Path, Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{SecondsFormat, Utc};
use prometheus::{Encoder, HistogramOpts, HistogramVec, Registry, TextEncoder};
use rabbit::Broker;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{env, error::Error, sync::Arc, time::Instant};
use tokio::net::TcpListener;
use uuid::Uuid;
use zipkin::Zipkin;

#[derive(Clone)]
struct App {
    broker: Arc<Broker>,
    registry: Registry,
    requests: HistogramVec,
    zipkin: Option<Zipkin>,
}

impl App {
    fn new(broker_uri: String, zipkin: Option<Zipkin>) -> Self {
        let registry = Registry::new();
        let requests = HistogramVec::new(
            HistogramOpts::new("request_duration_seconds", "Request duration in seconds."),
            &["service", "method", "route", "status_code"],
        )
        .expect("static histogram options are valid");
        registry
            .register(Box::new(requests.clone()))
            .expect("new registry has no duplicate collectors");
        #[cfg(target_os = "linux")]
        registry
            .register(Box::new(
                prometheus::process_collector::ProcessCollector::for_self(),
            ))
            .expect("new registry has no process collector");
        Self {
            broker: Arc::new(Broker::new(broker_uri)),
            registry,
            requests,
            zipkin,
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Shipment {
    #[serde(default = "default_id")]
    id: Option<String>,
    #[serde(default = "default_name")]
    name: Option<String>,
}

fn default_id() -> Option<String> {
    Some(Uuid::new_v4().to_string())
}

fn default_name() -> Option<String> {
    Some(String::new())
}

async fn shipping() -> &'static str {
    "GET ALL Shipping Resource."
}

async fn shipment_by_id(Path(id): Path<String>) -> String {
    format!("GET Shipping Resource with id: {id}")
}

async fn create(
    State(app): State<App>,
    shipment: Result<Json<Shipment>, JsonRejection>,
) -> Response {
    match shipment {
        Ok(Json(shipment)) => {
            // Preserve the existing behavior during a broker outage.
            let body = serde_json::to_vec(&shipment).expect("shipment fields are JSON strings");
            app.broker.publish(&body).await;
            (StatusCode::CREATED, Json(shipment)).into_response()
        }
        Err(JsonRejection::MissingJsonContentType(_)) => {
            StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response()
        }
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

async fn health(State(app): State<App>) -> impl IntoResponse {
    let date = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let status = if app.broker.healthy().await {
        "OK"
    } else {
        "err"
    };
    Json(json!({
        "health": [
            {"service": "shipping-rabbitmq", "status": status, "date": date},
            {"service": "shipping", "status": "OK", "date": date}
        ]
    }))
}

async fn metrics(State(app): State<App>) -> Response {
    let encoder = TextEncoder::new();
    match encoder.encode_to_string(&app.registry.gather()) {
        Ok(body) => ([(header::CONTENT_TYPE, encoder.format_type())], body).into_response(),
        Err(error) => {
            tracing::warn!(%error, "encoding metrics failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn monitor(State(app): State<App>, request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());
    let started = Instant::now();
    let span = app
        .zipkin
        .as_ref()
        .map(|_| zipkin::Span::new(request.headers()));
    let mut response = next.run(request).await;
    if let Some(route) = route {
        let status = response.status().as_u16().to_string();
        app.requests
            .with_label_values(&["shipping", method.as_str(), &route, &status])
            .observe(started.elapsed().as_secs_f64());
        if let (Some(zipkin), Some(span)) = (app.zipkin, span) {
            span.add_response_headers(response.headers_mut());
            zipkin.report(span, method.as_str(), &route, &status, started.elapsed());
        }
    }
    response
}

fn router(app: App) -> Router {
    Router::new()
        .route("/shipping", get(shipping).post(create))
        .route("/shipping/{id}", get(shipment_by_id))
        .route("/health", get(health))
        .route("/metrics", get(metrics))
        .layer(middleware::from_fn_with_state(app.clone(), monitor))
        .with_state(app)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt().init();
    let port: u16 = env::var("PORT")
        .or_else(|_| env::var("port"))
        .unwrap_or_else(|_| "8080".into())
        .parse()?;
    let broker_uri = env::var("AMQP_URL").unwrap_or_else(|_| {
        let host = env::var("SPRING_RABBITMQ_HOST").unwrap_or_else(|_| "rabbitmq".into());
        format!("amqp://guest:guest@{host}:5672/%2f")
    });
    let listener = TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(address = %listener.local_addr()?, "shipping listening");
    axum::serve(listener, router(App::new(broker_uri, Zipkin::from_env())))
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    _ = terminate.recv() => {},
                    _ = tokio::signal::ctrl_c() => {},
                }
                return;
            }
            Err(error) => tracing::warn!(%error, "installing SIGTERM handler failed"),
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests;
