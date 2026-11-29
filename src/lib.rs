use axum::{
    body::Bytes,
    extract::{MatchedPath, Path, Request, State as ExtractState},
    http::{header, HeaderMap, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use chrono::{SecondsFormat, Utc};
use lapin::{
    options::*,
    types::{AMQPValue, FieldTable, LongString, ShortString},
    BasicProperties, Channel, Connection, ConnectionProperties, ExchangeKind,
};
use prometheus::{Encoder, HistogramOpts, HistogramVec, Registry, TextEncoder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{env, sync::Arc, time::Duration};
use tokio::sync::Mutex;

const QUEUE: &str = "shipping-task";
pub const TYPE_ID: &str = "works.weave.socks.shipping.entities.Shipment";
const JSON_TYPE: &str = "application/json;charset=UTF-8";
const MISSING_BODY: &str = "Required request body is missing: public works.weave.socks.shipping.entities.Shipment works.weave.socks.shipping.controllers.ShippingController.postShipping(works.weave.socks.shipping.entities.Shipment)";

#[derive(Clone)]
pub struct Config {
    pub port: u16,
    pub rabbit_host: String,
    pub rabbit_port: u16,
    pub rabbit_user: String,
    pub rabbit_password: String,
    pub rabbit_vhost: String,
}

impl Config {
    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let mut port = env::var("PORT").unwrap_or_else(|_| "80".into()).parse()?;
        let mut host = env::var("SPRING_RABBITMQ_HOST")
            .or_else(|_| env::var("RABBITMQ_HOST"))
            .unwrap_or_else(|_| "rabbitmq".into());
        for arg in env::args().skip(1) {
            if let Some(value) = arg.strip_prefix("--port=") {
                port = value.parse()?;
            } else if let Some(value) = arg.strip_prefix("--spring.rabbitmq.host=") {
                host = value.into();
            } else {
                return Err(format!("unsupported argument: {arg}").into());
            }
        }
        Ok(Self {
            port,
            rabbit_host: host,
            rabbit_port: env::var("RABBITMQ_PORT")
                .unwrap_or_else(|_| "5672".into())
                .parse()?,
            rabbit_user: env::var("RABBITMQ_USER").unwrap_or_else(|_| "guest".into()),
            rabbit_password: env::var("RABBITMQ_PASSWORD").unwrap_or_else(|_| "guest".into()),
            rabbit_vhost: env::var("RABBITMQ_VHOST").unwrap_or_else(|_| "/".into()),
        })
    }

    fn rabbit_uri(&self) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        let mut url = url::Url::parse("amqp://localhost")?;
        url.set_host(Some(&self.rabbit_host))
            .map_err(|_| "invalid RabbitMQ host")?;
        url.set_port(Some(self.rabbit_port))
            .map_err(|_| "invalid RabbitMQ port")?;
        url.set_username(&self.rabbit_user)
            .map_err(|_| "invalid RabbitMQ username")?;
        url.set_password(Some(&self.rabbit_password))
            .map_err(|_| "invalid RabbitMQ password")?;
        url.path_segments_mut()
            .map_err(|_| "invalid RabbitMQ URL")?
            .clear()
            .push(&self.rabbit_vhost);
        url.set_query(Some("heartbeat=60"));
        Ok(url.into())
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Shipment {
    pub id: Option<String>,
    pub name: Option<String>,
}

impl Shipment {
    /// Jackson's String setters accept scalar numbers/booleans, ignore unknown
    /// fields, preserve explicit null, and use constructor defaults if absent.
    pub fn from_value(value: Value) -> Result<Self, &'static str> {
        let object = value.as_object().ok_or("Shipment must be a JSON object")?;
        let scalar = |key: &str, default: String| match object.get(key) {
            None => Ok(Some(default)),
            Some(Value::Null) => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.clone())),
            Some(value @ (Value::Number(_) | Value::Bool(_))) => Ok(Some(value.to_string())),
            _ => Err("Shipment id and name must be scalar values"),
        };
        Ok(Self {
            id: scalar("id", uuid::Uuid::new_v4().to_string())?,
            name: scalar("name", String::new())?,
        })
    }
}

struct Broker {
    // Retain the connection as well as the channel; lapin closes it on drop.
    connection: Connection,
    channel: Channel,
}

pub struct State {
    config: Config,
    broker: Mutex<Option<Broker>>,
    registry: Registry,
    latency: HistogramVec,
}

impl State {
    pub fn new(config: Config) -> Arc<Self> {
        let registry = Registry::new();
        let latency = HistogramVec::new(
            HistogramOpts::new("request_duration_seconds", "Request duration in seconds."),
            &["service", "method", "route", "status_code"],
        )
        .expect("static metric descriptor");
        registry
            .register(Box::new(latency.clone()))
            .expect("new registry");
        Arc::new(Self {
            config,
            broker: Mutex::new(None),
            registry,
            latency,
        })
    }

    async fn channel(&self) -> Result<Channel, Box<dyn std::error::Error + Send + Sync>> {
        let mut broker = self.broker.lock().await;
        if let Some(existing) = broker.as_ref() {
            if existing.connection.status().connected() && existing.channel.status().connected() {
                return Ok(existing.channel.clone());
            }
        }
        *broker = None;
        let uri = self.config.rabbit_uri()?;
        let connection = Connection::connect(
            &uri,
            ConnectionProperties::default()
                .with_executor(tokio_executor_trait::Tokio::current())
                .with_reactor(tokio_reactor_trait::Tokio),
        )
        .await?;
        let channel = connection.create_channel().await?;
        channel
            .queue_declare(QUEUE, QueueDeclareOptions::default(), FieldTable::default())
            .await?;
        channel
            .exchange_declare(
                "shipping-task-exchange",
                ExchangeKind::Topic,
                ExchangeDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                FieldTable::default(),
            )
            .await?;
        channel
            .queue_bind(
                QUEUE,
                "shipping-task-exchange",
                QUEUE,
                QueueBindOptions::default(),
                FieldTable::default(),
            )
            .await?;
        *broker = Some(Broker {
            connection,
            channel: channel.clone(),
        });
        Ok(channel)
    }

    async fn publish(
        &self,
        shipment: &Shipment,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let channel = self.channel().await?;
        let body = serde_json::to_vec(shipment)?;
        // RabbitTemplate.convertAndSend(routingKey, body) uses the DEFAULT
        // exchange, not the topic exchange also declared by the Java service.
        channel
            .basic_publish(
                "",
                QUEUE,
                BasicPublishOptions::default(),
                &body,
                shipment_properties(),
            )
            .await?
            .await?;
        Ok(())
    }
}

pub fn shipment_properties() -> BasicProperties {
    let mut headers = FieldTable::default();
    headers.insert(
        ShortString::from("__TypeId__"),
        AMQPValue::LongString(LongString::from(TYPE_ID)),
    );
    BasicProperties::default()
        .with_content_type("application/json".into())
        .with_content_encoding("UTF-8".into())
        .with_delivery_mode(2)
        .with_priority(0)
        .with_headers(headers)
}

pub fn app(state: Arc<State>) -> Router {
    Router::new()
        .route("/shipping", get(get_all).post(post_shipment))
        .route("/shipping/", get(get_all).post(post_shipment))
        .route("/shipping/{id}", get(get_one))
        .route("/shipping/{id}/", get(get_one))
        .route("/health", get(health))
        .route("/health/", get(health))
        .route("/metrics", get(metrics))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(middleware::from_fn_with_state(state.clone(), observe))
        .with_state(state)
}

fn response(status: StatusCode, content_type: &'static str, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, content_type)], body).into_response()
}

async fn get_all() -> Response {
    response(
        StatusCode::OK,
        "text/plain;charset=UTF-8",
        "GET ALL Shipping Resource.".into(),
    )
}

async fn get_one(Path(id): Path<String>) -> Response {
    response(
        StatusCode::OK,
        "text/plain;charset=UTF-8",
        format!("GET Shipping Resource with id: {id}"),
    )
}

fn error(status: StatusCode, path: &str, message: &str, exception: Option<&str>) -> Response {
    let mut body = json!({
        "timestamp": Utc::now().timestamp_millis(),
        "status": status.as_u16(),
        "error": status.canonical_reason().unwrap_or("Error"),
    });
    if let Some(exception) = exception {
        body["exception"] = json!(exception);
    }
    body["message"] = json!(message);
    body["path"] = json!(path);
    response(status, JSON_TYPE, body.to_string())
}

async fn post_shipment(
    ExtractState(state): ExtractState<Arc<State>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("application/octet-stream");
    let media_type = content_type.split(';').next().unwrap_or("").trim();
    if !body.is_empty() && media_type != "application/json" && !media_type.ends_with("+json") {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            uri.path(),
            &format!("Content type '{content_type}' not supported"),
            Some("org.springframework.web.HttpMediaTypeNotSupportedException"),
        );
    }
    let parsed = serde_json::from_slice::<Value>(&body);
    let shipment = match parsed {
        Ok(value) if !value.is_null() => Shipment::from_value(value),
        _ if body.is_empty() || body.as_ref() == b"null" => Err(MISSING_BODY),
        _ => Err("Could not read document: invalid JSON"),
    };
    let shipment = match shipment {
        Ok(shipment) => shipment,
        Err(message) => {
            return error(
                StatusCode::BAD_REQUEST,
                uri.path(),
                message,
                Some("org.springframework.http.converter.HttpMessageNotReadableException"),
            )
        }
    };
    // Preserve the Java demo's deliberate accept-even-if-broker-down behavior.
    // Log failures explicitly instead of silently dropping them.
    match tokio::time::timeout(Duration::from_secs(5), state.publish(&shipment)).await {
        Ok(Ok(())) => {}
        Ok(Err(_)) => {
            eprintln!("Unable to add shipment to RabbitMQ; accepting anyway (Java compatibility)")
        }
        Err(_) => eprintln!("RabbitMQ publish timed out; accepting anyway (Java compatibility)"),
    }
    response(
        StatusCode::CREATED,
        JSON_TYPE,
        serde_json::to_string(&shipment).expect("shipment serialization"),
    )
}

async fn health(ExtractState(state): ExtractState<Arc<State>>) -> Response {
    let healthy = matches!(
        tokio::time::timeout(Duration::from_secs(5), state.channel()).await,
        Ok(Ok(_))
    );
    let date = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    response(
        StatusCode::OK,
        JSON_TYPE,
        json!({"health":[
            {"service":"shipping-rabbitmq","status":if healthy {"OK"} else {"err"},"date":date},
            {"service":"shipping","status":"OK","date":date}
        ]})
        .to_string(),
    )
}

async fn metrics(ExtractState(state): ExtractState<Arc<State>>) -> Response {
    let mut body = Vec::new();
    TextEncoder::new()
        .encode(&state.registry.gather(), &mut body)
        .expect("in-memory metrics");
    response(
        StatusCode::OK,
        "text/plain; version=0.0.4; charset=utf-8",
        String::from_utf8(body).expect("metrics are UTF-8"),
    )
}

async fn not_found(uri: Uri) -> Response {
    let mut result = error(
        StatusCode::NOT_FOUND,
        uri.path(),
        "No message available",
        None,
    );
    result.headers_mut().insert(
        header::CONTENT_TYPE,
        "application/hal+json;charset=UTF-8".parse().unwrap(),
    );
    result
}

async fn method_not_allowed(uri: Uri, request: Request) -> Response {
    error(
        StatusCode::METHOD_NOT_ALLOWED,
        uri.path(),
        &format!("Request method '{}' not supported", request.method()),
        Some("org.springframework.web.HttpRequestMethodNotSupportedException"),
    )
}

async fn observe(
    ExtractState(state): ExtractState<Arc<State>>,
    request: Request,
    next: Next,
) -> Response {
    let start = std::time::Instant::now();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned());
    let method = request.method().to_string();
    let mut result = next.run(request).await;
    result.headers_mut().insert(
        "x-application-context",
        format!("shipping:{}", state.config.port).parse().unwrap(),
    );
    if let Some(route) = route {
        // Spring uses {id}, so axum's route label already matches.
        state
            .latency
            .with_label_values(&[
                "shipping",
                &method,
                &route,
                &result.status().as_u16().to_string(),
            ])
            .observe(start.elapsed().as_secs_f64());
    }
    result
}
