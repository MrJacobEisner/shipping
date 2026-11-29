use std::fmt::Write as _;

/// Runtime configuration.
///
/// Environment variables (all optional):
/// `PORT` (default 80), `RABBITMQ_HOST` (default `rabbitmq`), `RABBITMQ_PORT`
/// (5672), `RABBITMQ_USER` / `RABBITMQ_PASSWORD` (guest/guest),
/// `RABBITMQ_VHOST` (`/`), `SERVICE_NAME` (`shipping`, used as the metrics
/// `service` label). For drop-in compatibility with manifests written for the
/// Spring Boot image, `--port=N` and `--spring.rabbitmq.host=H` arguments and
/// the `SPRING_RABBITMQ_HOST` variable are also honoured.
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
    pub user: String,
    pub password: String,
    pub vhost: String,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        Self::load(|k| std::env::var(k).ok().filter(|v| !v.is_empty()), &args)
    }

    pub fn load(env: impl Fn(&str) -> Option<String>, args: &[String]) -> Result<Self, String> {
        let arg = |name: &str| {
            let prefix = format!("--{name}=");
            args.iter()
                .rev()
                .find_map(|a| a.strip_prefix(&prefix).map(str::to_owned))
        };

        let port = arg("port")
            .or_else(|| env("PORT"))
            .map(|p| parse_port(&p, "PORT"))
            .transpose()?
            .unwrap_or(80);
        let rabbit_port = env("RABBITMQ_PORT")
            .map(|p| parse_port(&p, "RABBITMQ_PORT"))
            .transpose()?
            .unwrap_or(5672);

        Ok(Self {
            port,
            service_name: env("SERVICE_NAME").unwrap_or_else(|| "shipping".into()),
            rabbit: RabbitConfig {
                host: arg("spring.rabbitmq.host")
                    .or_else(|| env("RABBITMQ_HOST"))
                    .or_else(|| env("SPRING_RABBITMQ_HOST"))
                    .unwrap_or_else(|| "rabbitmq".into()),
                port: rabbit_port,
                user: env("RABBITMQ_USER").unwrap_or_else(|| "guest".into()),
                password: env("RABBITMQ_PASSWORD").unwrap_or_else(|| "guest".into()),
                vhost: env("RABBITMQ_VHOST").unwrap_or_else(|| "/".into()),
            },
        })
    }
}

fn parse_port(value: &str, name: &str) -> Result<u16, String> {
    value
        .trim()
        .parse()
        .map_err(|_| format!("{name} must be a TCP port number, got {value:?}"))
}

impl RabbitConfig {
    pub fn uri(&self) -> String {
        format!(
            "amqp://{}:{}@{}:{}/{}",
            encode(&self.user),
            encode(&self.password),
            self.host,
            self.port,
            encode(&self.vhost)
        )
    }

    /// URI with the password masked, for logs.
    pub fn display_uri(&self) -> String {
        format!(
            "amqp://{}@{}:{}/{}",
            encode(&self.user),
            self.host,
            self.port,
            encode(&self.vhost)
        )
    }
}

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn load(env: &[(&str, &str)], args: &[&str]) -> Result<Config, String> {
        let env: HashMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        Config::load(|k| env.get(k).cloned(), &args)
    }

    #[test]
    fn defaults_match_java_service() {
        let c = load(&[], &[]).unwrap();
        assert_eq!(c.port, 80);
        assert_eq!(c.service_name, "shipping");
        assert_eq!(c.rabbit.uri(), "amqp://guest:guest@rabbitmq:5672/%2F");
    }

    #[test]
    fn env_and_args_override() {
        let c = load(
            &[
                ("PORT", "8080"),
                ("RABBITMQ_HOST", "mq"),
                ("RABBITMQ_PASSWORD", "p@ss"),
            ],
            &[],
        )
        .unwrap();
        assert_eq!(c.port, 8080);
        assert_eq!(c.rabbit.uri(), "amqp://guest:p%40ss@mq:5672/%2F");
        assert_eq!(c.rabbit.display_uri(), "amqp://guest@mq:5672/%2F");

        let c = load(
            &[("PORT", "8080")],
            &["--port=81", "--spring.rabbitmq.host=other"],
        )
        .unwrap();
        assert_eq!(c.port, 81);
        assert_eq!(c.rabbit.host, "other");
    }

    #[test]
    fn invalid_port_is_an_error() {
        assert!(load(&[("PORT", "eighty")], &[]).is_err());
    }
}
