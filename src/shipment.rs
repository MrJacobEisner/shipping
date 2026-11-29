use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

/// Fully-qualified Java class name of the original entity. Spring AMQP's
/// `Jackson2JsonMessageConverter` puts it in the `__TypeId__` header and the
/// Java queue-master uses it to pick the target type when decoding.
pub const JAVA_TYPE_ID: &str = "works.weave.socks.shipping.entities.Shipment";

/// Mirrors `works.weave.socks.shipping.entities.Shipment`. Both fields are
/// nullable in Java and are serialised as `null` (never omitted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Shipment {
    pub id: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// Empty body or a literal JSON `null`; Spring reports both as a missing body.
    MissingBody,
    Invalid(String),
}

impl Shipment {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: Some(id.into()),
            name: Some(name.into()),
        }
    }

    /// Decodes a request body with Jackson-compatible semantics:
    /// unknown properties are ignored, a missing `id` gets a random UUID and a
    /// missing `name` becomes `""` (the Java no-arg constructor defaults),
    /// explicit `null` stays `null`, and scalars are coerced to their textual
    /// form. Content after the first JSON value is ignored, as Jackson does.
    pub fn from_json(body: &[u8]) -> Result<Self, ParseError> {
        if body.iter().all(u8::is_ascii_whitespace) {
            return Err(ParseError::MissingBody);
        }
        let value = serde_json::Deserializer::from_slice(body)
            .into_iter::<Value>()
            .next()
            .ok_or(ParseError::MissingBody)?
            .map_err(|e| ParseError::Invalid(format!("Could not read document: {e}")))?;

        let obj = match value {
            Value::Null => return Err(ParseError::MissingBody),
            Value::Object(obj) => obj,
            other => {
                return Err(ParseError::Invalid(format!(
                    "Could not read document: Can not deserialize instance of {JAVA_TYPE_ID} out of {} token",
                    token_name(&other)
                )));
            }
        };

        let id = match obj.get("id") {
            None => Some(Uuid::new_v4().to_string()),
            Some(v) => coerce_string(v, "id")?,
        };
        let name = match obj.get("name") {
            None => Some(String::new()),
            Some(v) => coerce_string(v, "name")?,
        };
        Ok(Self { id, name })
    }

    /// Compact JSON exactly as Jackson writes it: `{"id":...,"name":...}`.
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("serialising two optional strings cannot fail")
    }
}

fn coerce_string(v: &Value, field: &str) -> Result<Option<String>, ParseError> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        Value::Number(n) => Ok(Some(n.to_string())),
        Value::Bool(b) => Ok(Some(b.to_string())),
        other => Err(ParseError::Invalid(format!(
            "Could not read document: Can not deserialize instance of java.lang.String out of {} token (through reference chain: {JAVA_TYPE_ID}[\"{field}\"])",
            token_name(other)
        ))),
    }
}

fn token_name(v: &Value) -> &'static str {
    match v {
        Value::Array(_) => "START_ARRAY",
        Value::Object(_) => "START_OBJECT",
        Value::String(_) => "VALUE_STRING",
        Value::Number(_) => "VALUE_NUMBER",
        Value::Bool(true) => "VALUE_TRUE",
        Value::Bool(false) => "VALUE_FALSE",
        Value::Null => "VALUE_NULL",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialises_like_jackson() {
        let s = Shipment::new("57a98d98e4b00679b4a830af", "Eve_Berger");
        assert_eq!(
            String::from_utf8(s.to_json()).unwrap(),
            r#"{"id":"57a98d98e4b00679b4a830af","name":"Eve_Berger"}"#
        );
        let s = Shipment {
            id: Some("x".into()),
            name: None,
        };
        assert_eq!(s.to_json(), br#"{"id":"x","name":null}"#);
    }

    #[test]
    fn non_ascii_is_not_escaped() {
        let s = Shipment::new("cs", "ü/\"");
        assert_eq!(
            String::from_utf8(s.to_json()).unwrap(),
            "{\"id\":\"cs\",\"name\":\"ü/\\\"\"}"
        );
    }

    #[test]
    fn parses_full_shipment() {
        let s = Shipment::from_json(br#"{"id":"a","name":"b"}"#).unwrap();
        assert_eq!(s, Shipment::new("a", "b"));
    }

    #[test]
    fn ignores_unknown_fields() {
        let s = Shipment::from_json(br#"{"id":"x1","name":"n","foo":1}"#).unwrap();
        assert_eq!(s, Shipment::new("x1", "n"));
    }

    #[test]
    fn missing_fields_use_java_defaults() {
        let s = Shipment::from_json(br#"{"id":"x2"}"#).unwrap();
        assert_eq!(s, Shipment::new("x2", ""));

        let s = Shipment::from_json(b"{}").unwrap();
        let id = s.id.unwrap();
        assert!(Uuid::parse_str(&id).is_ok(), "{id} is not a uuid");
        assert_eq!(s.name.as_deref(), Some(""));
    }

    #[test]
    fn explicit_null_is_preserved() {
        let s = Shipment::from_json(br#"{"id":null,"name":null}"#).unwrap();
        assert_eq!(
            s,
            Shipment {
                id: None,
                name: None
            }
        );
    }

    #[test]
    fn scalars_are_coerced_verbatim() {
        let s = Shipment::from_json(br#"{"id":5,"name":1.50}"#).unwrap();
        assert_eq!(s, Shipment::new("5", "1.50"));
        let s = Shipment::from_json(br#"{"id":true,"name":false}"#).unwrap();
        assert_eq!(s, Shipment::new("true", "false"));
    }

    #[test]
    fn rejects_invalid_documents() {
        assert_eq!(Shipment::from_json(b""), Err(ParseError::MissingBody));
        assert_eq!(
            Shipment::from_json(b"  null "),
            Err(ParseError::MissingBody)
        );
        assert!(matches!(
            Shipment::from_json(b"{bad"),
            Err(ParseError::Invalid(_))
        ));
        match Shipment::from_json(b"[1]") {
            Err(ParseError::Invalid(m)) => assert!(m.contains("START_ARRAY"), "{m}"),
            other => panic!("unexpected {other:?}"),
        }
        match Shipment::from_json(br#"{"id":{"a":1}}"#) {
            Err(ParseError::Invalid(m)) => {
                assert!(m.contains("START_OBJECT") && m.contains("[\"id\"]"), "{m}")
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn trailing_content_is_ignored() {
        let s = Shipment::from_json(br#"{"id":"a","name":"b"} trailing"#).unwrap();
        assert_eq!(s, Shipment::new("a", "b"));
    }
}
