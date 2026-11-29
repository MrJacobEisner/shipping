use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Jackson-compatible Shipment payload shared with queue-master consumers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Shipment {
    pub id: String,
    pub name: String,
}

impl Shipment {
    /// Ensure a UUID `id` when the client omitted it (or sent empty/null).
    pub fn ensure_id(mut self) -> Self {
        if self.id.trim().is_empty() {
            self.id = Uuid::new_v4().to_string();
        }
        self
    }
}

impl Default for Shipment {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: String::new(),
        }
    }
}

/// Custom deserializer entry so missing `id` still yields a usable Shipment.
#[derive(Debug, Deserialize)]
pub struct ShipmentRequest {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

impl From<ShipmentRequest> for Shipment {
    fn from(req: ShipmentRequest) -> Self {
        let id = req
            .id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        Self {
            id,
            name: req.name.unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HealthCheck {
    pub service_name: String,
    pub status: String,
    pub time: DateTime<Utc>,
}

impl HealthCheck {
    pub fn new(service_name: impl Into<String>, status: impl Into<String>) -> Self {
        Self {
            service_name: service_name.into(),
            status: status.into(),
            time: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub health: Vec<HealthCheck>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipment_generates_id_when_omitted() {
        let req = ShipmentRequest {
            id: None,
            name: Some("orders".into()),
        };
        let shipment: Shipment = req.into();
        assert!(!shipment.id.is_empty());
        assert_eq!(shipment.name, "orders");
        assert!(Uuid::parse_str(&shipment.id).is_ok());
    }

    #[test]
    fn shipment_keeps_provided_id() {
        let req = ShipmentRequest {
            id: Some("custom-id".into()),
            name: Some("orders".into()),
        };
        let shipment: Shipment = req.into();
        assert_eq!(shipment.id, "custom-id");
    }

    #[test]
    fn shipment_json_is_jackson_compatible() {
        let s = Shipment {
            id: "abc".into(),
            name: "orders".into(),
        };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(json, r#"{"id":"abc","name":"orders"}"#);
    }

    #[test]
    fn health_json_uses_service_name_and_time() {
        let h = HealthCheck::new("shipping", "OK");
        let json = serde_json::to_value(&h).unwrap();
        assert!(json.get("serviceName").is_some());
        assert!(json.get("status").is_some());
        assert!(json.get("time").is_some());
        assert!(json.get("service").is_none());
        assert!(json.get("date").is_none());
    }
}
