use std::{
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::Bytes,
    extract::{Extension, MatchedPath, Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, MethodRouter},
    Router,
};
use serde::Serialize;
use tower::ServiceExt;

use crate::{
    metrics::{self, Metrics},
    model::{format_health_date, Health, HealthCheck, Shipment, ShipmentParseError},
    queue::ShipmentQueue,
};

pub const SERVICE_NAME: &str = "shipping";
const JSON: &str = "application/json;charset=UTF-8";
const HAL_JSON: &str = "application/hal+json;charset=UTF-8";
const TEXT: &str = "text/plain;charset=UTF-8";

#[derive(Clone)]
pub struct AppState {
    pub queue: Arc<dyn ShipmentQueue>,
    pub metrics: Arc<Metrics>,
    /// Value of the `X-Application-Context` header Spring Boot sent.
    pub context: HeaderValue,
}

impl AppState {
    pub fn new(queue: Arc<dyn ShipmentQueue>, port: u16) -> Self {
        Self {
            queue,
            metrics: Arc::new(Metrics::new(SERVICE_NAME)),
            context: HeaderValue::from_str(&format!("{SERVICE_NAME}:{port}"))
                .expect("valid header value"),
        }
    }
}

pub fn router(state: AppState) -> Router {
    let routes = Router::new()
        .route(
            "/shipping",
            with_fallback(
                get(get_shipping).post(post_shipping),
                "GET, POST",
                "GET,HEAD,POST",
            ),
        )
        .route(
            "/shipping/{id}",
            with_fallback(get(get_shipping_by_id), "GET", "GET,HEAD"),
        )
        .route("/health", with_fallback(get(get_health), "GET", "GET,HEAD"))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            record_latency,
        ))
        .route("/metrics", get(get_metrics))
        .fallback(not_found)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            application_context,
        ))
        .with_state(state);
    Router::new().fallback_service(routes.map_request(apply_spring_alias))
}

/// Original request path plus the Spring MVC pattern it matched, for requests
/// rewritten by [`spring_alias`].
#[derive(Clone, Debug)]
struct SpringAlias {
    path: String,
    pattern: Option<&'static str>,
}

/// Spring MVC 4 also matches `/x/` (trailing slash) and `/x.ext` (suffix
/// pattern) for every `/x` mapping, and collapses `//`. Returns the canonical
/// path and the pattern name Spring would report in metrics.
pub fn spring_alias(path: &str) -> Option<(String, Option<&'static str>)> {
    // Spring decodes the path before matching, so an encoded dot still splits
    // off a suffix.
    let decoded = path.replace("%2E", ".").replace("%2e", ".");
    let mut collapsed = String::with_capacity(path.len());
    for c in decoded.chars() {
        if !(c == '/' && collapsed.ends_with('/')) {
            collapsed.push(c);
        }
    }
    let (base, slash) = if collapsed.len() > 1 && collapsed.ends_with('/') {
        (&collapsed[..collapsed.len() - 1], true)
    } else {
        let (head, last) = collapsed.rsplit_once('/')?;
        match last.rfind('.') {
            // `/shipping.*` matches any suffix; `/shipping/{id}.*` binds the id
            // greedily, up to the last dot.
            Some(dot) if dot > 0 => {
                let stem = if head.is_empty() {
                    last.find('.').unwrap_or(dot)
                } else {
                    dot
                };
                (&collapsed[..head.len() + 1 + stem], false)
            }
            _ if collapsed != path => (collapsed.as_str(), false),
            _ => return None,
        }
    };
    let segments: Vec<&str> = base.split('/').collect();
    let (plain, with_slash, with_suffix) = match segments.as_slice() {
        ["", "shipping"] => ("/shipping", "/shipping/", "/shipping.*"),
        ["", "health"] => ("/health", "/health/", "/health.*"),
        ["", "shipping", id] if !id.is_empty() => {
            ("/shipping/{id}", "/shipping/{id}/", "/shipping/{id}.*")
        }
        _ => return None,
    };
    let pattern = if slash {
        with_slash
    } else if base.len() < collapsed.len() {
        with_suffix
    } else {
        plain
    };
    Some((base.to_string(), Some(pattern).filter(|p| *p != plain)))
}

fn apply_spring_alias(mut request: Request) -> Request {
    let Some((path, pattern)) = spring_alias(request.uri().path()) else {
        return request;
    };
    let path_and_query = match request.uri().query() {
        Some(query) => format!("{path}?{query}"),
        None => path,
    };
    let mut parts = request.uri().clone().into_parts();
    let Ok(path_and_query) = path_and_query.parse() else {
        return request;
    };
    parts.path_and_query = Some(path_and_query);
    let Ok(uri) = Uri::from_parts(parts) else {
        return request;
    };
    let original = request.uri().path().to_string();
    *request.uri_mut() = uri;
    request.extensions_mut().insert(SpringAlias {
        path: original,
        pattern,
    });
    request
}

fn request_path(uri: &Uri, alias: Option<Extension<SpringAlias>>) -> String {
    alias.map_or_else(|| uri.path().to_string(), |Extension(a)| a.path)
}

fn with_fallback(
    route: MethodRouter<AppState>,
    allow_405: &'static str,
    allow_options: &'static str,
) -> MethodRouter<AppState> {
    route.fallback(
        move |method: Method, uri: Uri, alias: Option<Extension<SpringAlias>>| async move {
            if method == Method::OPTIONS {
                return (StatusCode::OK, [(header::ALLOW, allow_options)]).into_response();
            }
            let mut response = error_response(
                StatusCode::METHOD_NOT_ALLOWED,
                Some("org.springframework.web.HttpRequestMethodNotSupportedException"),
                format!("Request method '{method}' not supported"),
                &request_path(&uri, alias),
                JSON,
            );
            response
                .headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static(allow_405));
            response
        },
    )
}

async fn get_shipping() -> Response {
    text("GET ALL Shipping Resource.".to_string())
}

async fn get_shipping_by_id(Path(id): Path<String>) -> Response {
    text(format!("GET Shipping Resource with id: {id}"))
}

async fn post_shipping(
    State(state): State<AppState>,
    uri: Uri,
    alias: Option<Extension<SpringAlias>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let shipment = match parse_shipment(&headers, &body) {
        Ok(shipment) => shipment,
        Err(rejection) => return rejection.into_response(&request_path(&uri, alias)),
    };
    println!("Adding shipment to queue...");
    let payload = serde_json::to_vec(&shipment).expect("shipment serialises");
    if let Err(e) = state.queue.publish(payload).await {
        println!(
            "Unable to add to queue (the queue is probably down). Accepting anyway. Don't do this for real! ({e})"
        );
    }
    json(StatusCode::CREATED, &shipment)
}

async fn get_health(State(state): State<AppState>) -> Response {
    let date = format_health_date(chrono::Utc::now());
    let rabbit_status = if state.queue.ping().await {
        "OK"
    } else {
        "err"
    };
    let health = Health {
        health: vec![
            HealthCheck {
                service: "shipping-rabbitmq".to_string(),
                status: rabbit_status.to_string(),
                date: date.clone(),
            },
            HealthCheck {
                service: SERVICE_NAME.to_string(),
                status: "OK".to_string(),
                date,
            },
        ],
    };
    json(StatusCode::OK, &health)
}

async fn get_metrics(State(state): State<AppState>) -> Response {
    (
        [(header::CONTENT_TYPE, metrics::CONTENT_TYPE)],
        state.metrics.render(),
    )
        .into_response()
}

async fn not_found(uri: Uri) -> Response {
    error_response(
        StatusCode::NOT_FOUND,
        None,
        "No message available".to_string(),
        uri.path(),
        HAL_JSON,
    )
}

/// Like the Java `HTTPMonitoringInterceptor`, only requests that reach a
/// handler successfully are recorded; rejected ones (405, 415, 400) are not,
/// which also keeps caller-supplied method names out of the label set.
async fn record_latency(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = request.method().to_string();
    let route = request
        .extensions()
        .get::<SpringAlias>()
        .and_then(|a| a.pattern)
        .map(str::to_string)
        .or_else(|| {
            request
                .extensions()
                .get::<MatchedPath>()
                .map(|p| p.as_str().to_string())
        });
    let response = next.run(request).await;
    if let Some(route) = route {
        if !response.status().is_client_error() && !response.status().is_server_error() {
            state.metrics.observe(
                &method,
                &route,
                response.status().as_u16(),
                start.elapsed().as_secs_f64(),
            );
        }
    }
    response
}

async fn application_context(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("x-application-context", state.context.clone());
    response
}

#[derive(Debug, PartialEq, Eq)]
enum Rejection {
    BodyMissing,
    UnsupportedMediaType(String),
    Unreadable(String),
}

impl Rejection {
    fn into_response(self, path: &str) -> Response {
        let unreadable = "org.springframework.http.converter.HttpMessageNotReadableException";
        match self {
            Rejection::BodyMissing => error_response(
                StatusCode::BAD_REQUEST,
                Some(unreadable),
                "Required request body is missing".to_string(),
                path,
                JSON,
            ),
            Rejection::UnsupportedMediaType(content_type) => error_response(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                Some("org.springframework.web.HttpMediaTypeNotSupportedException"),
                format!("Content type '{content_type}' not supported"),
                path,
                JSON,
            ),
            Rejection::Unreadable(message) => error_response(
                StatusCode::BAD_REQUEST,
                Some(unreadable),
                format!("Could not read document: {message}"),
                path,
                JSON,
            ),
        }
    }
}

/// Body handling equivalent to Spring MVC's `@RequestBody` + Jackson.
fn parse_shipment(headers: &HeaderMap, body: &[u8]) -> Result<Shipment, Rejection> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    match content_type.as_deref() {
        Some(ct) if is_json(ct) => {}
        None if body.is_empty() => return Err(Rejection::BodyMissing),
        Some(ct) => return Err(Rejection::UnsupportedMediaType(ct.to_string())),
        None => {
            return Err(Rejection::UnsupportedMediaType(
                "application/octet-stream".to_string(),
            ))
        }
    }
    if body.iter().all(u8::is_ascii_whitespace) {
        return Err(Rejection::BodyMissing);
    }
    let value: serde_json::Value =
        serde_json::from_slice(body).map_err(|e| Rejection::Unreadable(e.to_string()))?;
    Shipment::from_json(&value).map_err(|e| match e {
        ShipmentParseError::Missing => Rejection::BodyMissing,
        ShipmentParseError::NotAnObject => {
            Rejection::Unreadable("Can not deserialize Shipment from a non-object".to_string())
        }
        ShipmentParseError::InvalidField(field) => Rejection::Unreadable(format!(
            "Can not deserialize String field \"{field}\" from an object or array"
        )),
    })
}

fn is_json(content_type: &str) -> bool {
    let essence = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    essence == "application/json"
        || (essence.starts_with("application/") && essence.ends_with("+json"))
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    timestamp: u128,
    status: u16,
    error: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    exception: Option<&'a str>,
    message: String,
    path: &'a str,
}

/// Spring Boot's default `BasicErrorController` JSON error body.
fn error_response(
    status: StatusCode,
    exception: Option<&str>,
    message: String,
    path: &str,
    content_type: &'static str,
) -> Response {
    let body = ErrorBody {
        timestamp: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or_default(),
        status: status.as_u16(),
        error: status.canonical_reason().unwrap_or_default(),
        exception,
        message,
        path,
    };
    (
        status,
        [(header::CONTENT_TYPE, content_type)],
        serde_json::to_string(&body).expect("error body serialises"),
    )
        .into_response()
}

fn json<T: Serialize>(status: StatusCode, value: &T) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, JSON)],
        serde_json::to_string(value).expect("response serialises"),
    )
        .into_response()
}

fn text(body: String) -> Response {
    ([(header::CONTENT_TYPE, TEXT)], body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(content_type: Option<&'static str>) -> HeaderMap {
        let mut map = HeaderMap::new();
        if let Some(ct) = content_type {
            map.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
        }
        map
    }

    #[test]
    fn json_content_types() {
        assert!(is_json("application/json"));
        assert!(is_json("Application/JSON; charset=UTF-8"));
        assert!(is_json("application/hal+json"));
        assert!(!is_json("text/plain"));
        assert!(!is_json("application/xml"));
    }

    #[test]
    fn body_rejections_follow_spring_precedence() {
        assert_eq!(
            parse_shipment(&headers(None), b""),
            Err(Rejection::BodyMissing)
        );
        assert_eq!(
            parse_shipment(&headers(None), b"{}"),
            Err(Rejection::UnsupportedMediaType(
                "application/octet-stream".into()
            ))
        );
        assert_eq!(
            parse_shipment(&headers(Some("text/plain")), b""),
            Err(Rejection::UnsupportedMediaType("text/plain".into()))
        );
        assert_eq!(
            parse_shipment(&headers(Some("application/json")), b"  "),
            Err(Rejection::BodyMissing)
        );
        assert_eq!(
            parse_shipment(&headers(Some("application/json")), b"null"),
            Err(Rejection::BodyMissing)
        );
        assert!(matches!(
            parse_shipment(&headers(Some("application/json")), b"{bad"),
            Err(Rejection::Unreadable(_))
        ));
        assert!(matches!(
            parse_shipment(&headers(Some("application/json")), b"[1]"),
            Err(Rejection::Unreadable(_))
        ));
    }
}
