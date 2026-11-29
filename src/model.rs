use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

/// A shipment, serialised exactly like the Java `Shipment` POJO:
/// `{"id": "...", "name": "..."}` with explicit `null`s preserved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Shipment {
    pub id: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShipmentParseError {
    /// The body was empty or the JSON literal `null`.
    Missing,
    /// The body was valid JSON but not an object.
    NotAnObject,
    /// A field held an object or array instead of a scalar.
    InvalidField(&'static str),
}

impl Shipment {
    /// New shipment with a random id, like `new Shipment(name)` in Java.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Some(Uuid::new_v4().to_string()),
            name: Some(name.into()),
        }
    }

    /// Mirrors Jackson binding onto the Java POJO: missing `id` gets a random
    /// UUID, missing `name` becomes `""`, explicit `null`s are kept, scalar
    /// numbers/booleans are coerced to strings and unknown fields are ignored.
    pub fn from_json(value: &Value) -> Result<Self, ShipmentParseError> {
        let object = match value {
            Value::Null => return Err(ShipmentParseError::Missing),
            Value::Object(object) => object,
            // Jackson binds a bare JSON string via the `Shipment(String name)` constructor.
            Value::String(name) => return Ok(Shipment::new(name.clone())),
            _ => return Err(ShipmentParseError::NotAnObject),
        };
        let mut shipment = Shipment::new("");
        if let Some(id) = object.get("id") {
            shipment.id = scalar_to_string(id).ok_or(ShipmentParseError::InvalidField("id"))?;
        }
        if let Some(name) = object.get("name") {
            shipment.name =
                scalar_to_string(name).ok_or(ShipmentParseError::InvalidField("name"))?;
        }
        Ok(shipment)
    }
}

fn scalar_to_string(value: &Value) -> Option<Option<String>> {
    match value {
        Value::Null => Some(None),
        Value::String(s) => Some(Some(s.clone())),
        Value::Number(n) => Some(Some(n.to_string())),
        Value::Bool(b) => Some(Some(b.to_string())),
        Value::Array(_) | Value::Object(_) => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HealthCheck {
    pub service: String,
    pub status: String,
    pub date: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Health {
    pub health: Vec<HealthCheck>,
}

/// Formats like Jackson's `yyyy-MM-dd'T'HH:mm:ss.SSSXXX` in UTC.
pub fn format_health_date(date: chrono::DateTime<chrono::Utc>) -> String {
    date.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    #[test]
    fn full_shipment_round_trips() {
        let s = Shipment::from_json(&json!({"id": "x1", "name": "cust1", "extra": 1})).unwrap();
        assert_eq!(
            serde_json::to_string(&s).unwrap(),
            r#"{"id":"x1","name":"cust1"}"#
        );
    }

    #[test]
    fn missing_fields_get_java_defaults() {
        let s = Shipment::from_json(&json!({})).unwrap();
        assert_eq!(s.name.as_deref(), Some(""));
        let id = s.id.unwrap();
        assert!(Uuid::parse_str(&id).is_ok(), "{id} should be a UUID");
    }

    #[test]
    fn nulls_kept_and_scalars_coerced() {
        let s = Shipment::from_json(&json!({"id": 5, "name": null})).unwrap();
        assert_eq!(
            serde_json::to_string(&s).unwrap(),
            r#"{"id":"5","name":null}"#
        );
        let s = Shipment::from_json(&json!({"id": true, "name": 1.5})).unwrap();
        assert_eq!(
            serde_json::to_string(&s).unwrap(),
            r#"{"id":"true","name":"1.5"}"#
        );
    }

    #[test]
    fn invalid_bodies_rejected() {
        assert_eq!(
            Shipment::from_json(&Value::Null),
            Err(ShipmentParseError::Missing)
        );
        assert_eq!(
            Shipment::from_json(&json!([1])),
            Err(ShipmentParseError::NotAnObject)
        );
        assert_eq!(
            Shipment::from_json(&json!(42)),
            Err(ShipmentParseError::NotAnObject)
        );
        assert_eq!(
            Shipment::from_json(&json!("cust-1"))
                .unwrap()
                .name
                .as_deref(),
            Some("cust-1")
        );
        assert_eq!(
            Shipment::from_json(&json!({"id": {"a": 1}})),
            Err(ShipmentParseError::InvalidField("id"))
        );
        assert_eq!(
            Shipment::from_json(&json!({"name": []})),
            Err(ShipmentParseError::InvalidField("name"))
        );
    }

    #[test]
    fn new_shipments_have_unique_ids() {
        assert_ne!(Shipment::new("a").id, Shipment::new("a").id);
    }

    #[test]
    fn health_date_format() {
        let date = chrono::Utc
            .with_ymd_and_hms(2026, 11, 29, 0, 34, 16)
            .unwrap()
            + chrono::Duration::milliseconds(919);
        assert_eq!(format_health_date(date), "2026-11-29T00:34:16.919Z");
    }
}
