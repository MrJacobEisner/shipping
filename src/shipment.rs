//! The `Shipment` entity and its JSON mapping.
//!
//! Parsing mirrors what Jackson did for the Java entity
//! (`works.weave.socks.shipping.entities.Shipment`), because callers such as
//! `orders` were written against that behaviour:
//!
//! * a missing `id` becomes a fresh random UUID and a missing `name` becomes
//!   `""` (the Java no-arg constructor ran before the setters);
//! * an explicit `null` stays `null`;
//! * JSON numbers and booleans are coerced to their literal text
//!   (`{"id": 1.50}` gives `"1.50"`);
//! * objects or arrays as field values are rejected;
//! * unknown fields are ignored and, for duplicated keys, the last one wins;
//! * a bare JSON string body is treated as `new Shipment(name)`.
//!
//! Serialisation is always `{"id":…,"name":…}` in that order, with `null`s
//! kept, which is byte-for-byte what Jackson produced.

use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

/// Fully-qualified Java class name that Spring's `Jackson2JsonMessageConverter`
/// writes into the `__TypeId__` AMQP header.
pub const JAVA_TYPE_ID: &str = "works.weave.socks.shipping.entities.Shipment";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shipment {
    pub id: Option<String>,
    pub name: Option<String>,
}

impl Shipment {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: Some(id.into()),
            name: Some(name.into()),
        }
    }

    /// `new Shipment(name)` in Java: random UUID id.
    pub fn with_name(name: impl Into<String>) -> Self {
        Self::new(uuid::Uuid::new_v4().to_string(), name)
    }

    /// Compact JSON, identical to Jackson's output for the Java entity.
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("serialising two optional strings cannot fail")
    }

    /// Parse a request body with Jackson-compatible leniency (see module docs).
    pub fn from_json(body: &[u8]) -> Result<Self, ParseError> {
        let text = std::str::from_utf8(body).map_err(|e| ParseError::Invalid(e.to_string()))?;
        if text.trim().is_empty() {
            return Err(ParseError::MissingBody);
        }
        let raw: Box<RawValue> =
            serde_json::from_str(text).map_err(|e| ParseError::Invalid(e.to_string()))?;
        let raw = raw.get();
        match raw.as_bytes()[0] {
            b'n' => Err(ParseError::MissingBody),
            b'"' => {
                let name: String =
                    serde_json::from_str(raw).map_err(|e| ParseError::Invalid(e.to_string()))?;
                Ok(Self::with_name(name))
            }
            b'{' => {
                let fields: HashMap<String, Box<RawValue>> =
                    serde_json::from_str(raw).map_err(|e| ParseError::Invalid(e.to_string()))?;
                let id = match fields.get("id") {
                    Some(v) => scalar_as_string("id", v)?,
                    None => Some(uuid::Uuid::new_v4().to_string()),
                };
                let name = match fields.get("name") {
                    Some(v) => scalar_as_string("name", v)?,
                    None => Some(String::new()),
                };
                Ok(Self { id, name })
            }
            _ => Err(ParseError::Invalid(format!(
                "cannot construct a Shipment from JSON value {}",
                truncate(raw)
            ))),
        }
    }
}

impl fmt::Display for Shipment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Shipment{{id='{}', name='{}'}}",
            self.id.as_deref().unwrap_or("null"),
            self.name.as_deref().unwrap_or("null")
        )
    }
}

fn scalar_as_string(field: &str, v: &RawValue) -> Result<Option<String>, ParseError> {
    let raw = v.get();
    match raw.as_bytes()[0] {
        b'n' => Ok(None),
        b'"' => serde_json::from_str(raw)
            .map(Some)
            .map_err(|e| ParseError::Invalid(e.to_string())),
        // numbers and booleans: Jackson keeps the literal token text
        b't' | b'f' | b'-' | b'0'..=b'9' => Ok(Some(raw.to_owned())),
        _ => Err(ParseError::Invalid(format!(
            "field `{field}` must be a string, got {}",
            truncate(raw)
        ))),
    }
}

fn truncate(s: &str) -> String {
    let mut out: String = s.chars().take(40).collect();
    if out.len() < s.len() {
        out.push('…');
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    MissingBody,
    Invalid(String),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::MissingBody => f.write_str("Required request body is missing"),
            ParseError::Invalid(m) => write!(f, "Could not read document: {m}"),
        }
    }
}

impl std::error::Error for ParseError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Shipment, ParseError> {
        Shipment::from_json(s.as_bytes())
    }

    fn is_uuid(s: &Option<String>) -> bool {
        s.as_deref()
            .map(|s| uuid::Uuid::parse_str(s).is_ok())
            .unwrap_or(false)
    }

    #[test]
    fn full_object() {
        let s = parse(r#"{"id":"57a98d98e4b00679b4a830af","name":"order-1"}"#).unwrap();
        assert_eq!(s, Shipment::new("57a98d98e4b00679b4a830af", "order-1"));
    }

    #[test]
    fn serialises_like_jackson() {
        let s = Shipment::new("57a98d98e4b00679b4a830af", "order-1");
        assert_eq!(
            s.to_json(),
            br#"{"id":"57a98d98e4b00679b4a830af","name":"order-1"}"#.to_vec()
        );
        let n = Shipment {
            id: None,
            name: Some("x".into()),
        };
        assert_eq!(n.to_json(), br#"{"id":null,"name":"x"}"#.to_vec());
        let u = Shipment::new("i", "caf\u{e9} \"q\" \n");
        assert_eq!(
            String::from_utf8(u.to_json()).unwrap(),
            "{\"id\":\"i\",\"name\":\"caf\u{e9} \\\"q\\\" \\n\"}"
        );
    }

    #[test]
    fn missing_fields_get_java_defaults() {
        let s = parse("{}").unwrap();
        assert!(is_uuid(&s.id), "{s:?}");
        assert_eq!(s.name.as_deref(), Some(""));

        let s = parse(r#"{"id":"a"}"#).unwrap();
        assert_eq!(s, Shipment::new("a", ""));
    }

    #[test]
    fn explicit_nulls_and_unknown_fields() {
        let s = parse(r#"{"id":null,"name":"x","foo":1,"bar":{"z":[]}}"#).unwrap();
        assert_eq!(
            s,
            Shipment {
                id: None,
                name: Some("x".into())
            }
        );
    }

    #[test]
    fn scalars_are_coerced_to_text() {
        let s = parse(r#"{"id":5,"name":true}"#).unwrap();
        assert_eq!(s, Shipment::new("5", "true"));
        let s = parse(r#"{"id":1.50,"name":-1e3}"#).unwrap();
        assert_eq!(s, Shipment::new("1.50", "-1e3"));
    }

    #[test]
    fn duplicate_keys_last_wins() {
        let s = parse(r#"{"name":"a","name":"b","id":"i"}"#).unwrap();
        assert_eq!(s, Shipment::new("i", "b"));
    }

    #[test]
    fn bare_string_is_name() {
        let s = parse(r#""foo""#).unwrap();
        assert!(is_uuid(&s.id));
        assert_eq!(s.name.as_deref(), Some("foo"));
    }

    #[test]
    fn rejected_inputs() {
        assert_eq!(parse(""), Err(ParseError::MissingBody));
        assert_eq!(parse("  \n"), Err(ParseError::MissingBody));
        assert_eq!(parse("null"), Err(ParseError::MissingBody));
        for bad in [
            "{bad",
            "[]",
            "42",
            "true",
            r#"{"id":{"a":1}}"#,
            r#"{"id":[1]}"#,
            r#"{"name":"x"} trailing"#,
        ] {
            assert!(
                matches!(parse(bad), Err(ParseError::Invalid(_))),
                "{bad} should be rejected"
            );
        }
        assert!(matches!(
            Shipment::from_json(&[0xff, 0xfe]),
            Err(ParseError::Invalid(_))
        ));
    }

    #[test]
    fn display_matches_java_to_string() {
        assert_eq!(
            Shipment::new("a", "b").to_string(),
            "Shipment{id='a', name='b'}"
        );
    }
}
