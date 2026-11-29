//! Runtime configuration, read from environment variables.
//!
//! | Variable              | Default    | Notes                                              |
//! |-----------------------|------------|----------------------------------------------------|
//! | `PORT`                | `80`       | HTTP listen port (`--port=N` on the CLI also works) |
//! | `RABBITMQ_HOST`       | `rabbitmq` | falls back to `SPRING_RABBITMQ_HOST`               |
//! | `RABBITMQ_PORT`       | `5672`     |                                                    |
//! | `RABBITMQ_USER`       | `guest`    |                                                    |
//! | `RABBITMQ_PASSWORD`   | `guest`    |                                                    |
//! | `RABBITMQ_VHOST`      | `/`        |                                                    |
//! | `SERVICE_NAME`        | `shipping` | value of the `service` metric label                |

use std::collections::HashMap;

use anyhow::{anyhow, Context, Result};

pub const DEFAULT_PORT: u16 = 80;
pub const DEFAULT_RABBIT_HOST: &str = "rabbitmq";
pub const DEFAULT_RABBIT_PORT: u16 = 5672;
pub const DEFAULT_SERVICE_NAME: &str = "shipping";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub port: u16,
    pub service_name: String,
    pub rabbit: RabbitConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RabbitConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub vhost: String,
}

impl Default for RabbitConfig {
    fn default() -> Self {
        Self {
            host: DEFAULT_RABBIT_HOST.to_owned(),
            port: DEFAULT_RABBIT_PORT,
            username: "guest".to_owned(),
            password: "guest".to_owned(),
            vhost: "/".to_owned(),
        }
    }
}

impl RabbitConfig {
    /// AMQP URI for lapin, with user, password and vhost percent-encoded.
    pub fn uri(&self) -> String {
        format!(
            "amqp://{}:{}@{}:{}/{}",
            encode(&self.username),
            encode(&self.password),
            self.host,
            self.port,
            encode(&self.vhost)
        )
    }

    /// The URI with the password masked, for logs.
    pub fn redacted_uri(&self) -> String {
        format!(
            "amqp://{}:***@{}:{}/{}",
            encode(&self.username),
            self.host,
            self.port,
            encode(&self.vhost)
        )
    }
}

impl Config {
    /// Read configuration from the process environment and command line.
    pub fn from_env() -> Result<Self> {
        let vars: HashMap<String, String> = std::env::vars().collect();
        let args: Vec<String> = std::env::args().skip(1).collect();
        Self::from_sources(&vars, &args)
    }

    /// Build configuration from explicit sources (testable).
    pub fn from_sources(vars: &HashMap<String, String>, args: &[String]) -> Result<Self> {
        let get = |k: &str| vars.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());

        // The Java image was started with `--port=80`; keep accepting it.
        let cli_port = args.iter().find_map(|a| a.strip_prefix("--port="));
        let port = match cli_port.or_else(|| get("PORT")) {
            Some(p) => parse_port(p).context("invalid PORT")?,
            None => DEFAULT_PORT,
        };

        let rabbit_port = match get("RABBITMQ_PORT") {
            Some(p) => parse_port(p).context("invalid RABBITMQ_PORT")?,
            None => DEFAULT_RABBIT_PORT,
        };

        let defaults = RabbitConfig::default();
        Ok(Self {
            port,
            service_name: get("SERVICE_NAME")
                .unwrap_or(DEFAULT_SERVICE_NAME)
                .to_owned(),
            rabbit: RabbitConfig {
                host: get("RABBITMQ_HOST")
                    .or_else(|| get("SPRING_RABBITMQ_HOST"))
                    .map(str::to_owned)
                    .unwrap_or(defaults.host),
                port: rabbit_port,
                username: get("RABBITMQ_USER")
                    .map(str::to_owned)
                    .unwrap_or(defaults.username),
                password: vars
                    .get("RABBITMQ_PASSWORD")
                    .filter(|v| !v.is_empty())
                    .cloned()
                    .unwrap_or(defaults.password),
                vhost: get("RABBITMQ_VHOST")
                    .map(str::to_owned)
                    .unwrap_or(defaults.vhost),
            },
        })
    }
}

fn parse_port(s: &str) -> Result<u16> {
    s.parse::<u16>()
        .map_err(|e| anyhow!("{s:?} is not a valid port: {e}"))
}

/// Percent-encode everything outside RFC 3986 "unreserved".
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn defaults() {
        let c = Config::from_sources(&HashMap::new(), &[]).unwrap();
        assert_eq!(c.port, 80);
        assert_eq!(c.service_name, "shipping");
        assert_eq!(c.rabbit, RabbitConfig::default());
        assert_eq!(c.rabbit.uri(), "amqp://guest:guest@rabbitmq:5672/%2F");
    }

    #[test]
    fn env_overrides() {
        let c = Config::from_sources(
            &vars(&[
                ("PORT", "8080"),
                ("RABBITMQ_HOST", "mq.local"),
                ("RABBITMQ_PORT", "5673"),
                ("RABBITMQ_USER", "u@x"),
                ("RABBITMQ_PASSWORD", "p:w/d"),
                ("RABBITMQ_VHOST", "socks"),
                ("SERVICE_NAME", "ship2"),
            ]),
            &[],
        )
        .unwrap();
        assert_eq!(c.port, 8080);
        assert_eq!(c.service_name, "ship2");
        assert_eq!(c.rabbit.uri(), "amqp://u%40x:p%3Aw%2Fd@mq.local:5673/socks");
        assert_eq!(
            c.rabbit.redacted_uri(),
            "amqp://u%40x:***@mq.local:5673/socks"
        );
    }

    #[test]
    fn cli_port_wins_and_spring_host_fallback() {
        let c = Config::from_sources(
            &vars(&[("PORT", "8080"), ("SPRING_RABBITMQ_HOST", "legacy")]),
            &["--port=9090".to_string()],
        )
        .unwrap();
        assert_eq!(c.port, 9090);
        assert_eq!(c.rabbit.host, "legacy");
    }

    #[test]
    fn empty_values_use_defaults() {
        let c = Config::from_sources(&vars(&[("PORT", ""), ("RABBITMQ_HOST", " ")]), &[]).unwrap();
        assert_eq!(c.port, 80);
        assert_eq!(c.rabbit.host, "rabbitmq");
    }

    #[test]
    fn invalid_port_is_an_error() {
        assert!(Config::from_sources(&vars(&[("PORT", "eighty")]), &[]).is_err());
        assert!(Config::from_sources(&vars(&[("RABBITMQ_PORT", "70000")]), &[]).is_err());
    }
}
