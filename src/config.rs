use std::env;

pub const DEFAULT_PORT: u16 = 8080;
pub const DEFAULT_RABBITMQ_HOST: &str = "rabbitmq";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub port: u16,
    pub rabbitmq_host: String,
    pub rabbitmq_port: u16,
    pub rabbitmq_user: String,
    pub rabbitmq_password: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            rabbitmq_host: DEFAULT_RABBITMQ_HOST.to_string(),
            rabbitmq_port: 5672,
            rabbitmq_user: "guest".to_string(),
            rabbitmq_password: "guest".to_string(),
        }
    }
}

impl Config {
    /// Builds the configuration from environment variables, then command line
    /// flags (`--port=80`, `--rabbitmq-host=rabbitmq`), mirroring the Spring
    /// Boot properties the Java service accepted.
    pub fn load() -> Result<Self, String> {
        let vars: Vec<(String, String)> = env::vars().collect();
        let args: Vec<String> = env::args().skip(1).collect();
        Self::from_sources(&vars, &args)
    }

    pub fn from_sources(vars: &[(String, String)], args: &[String]) -> Result<Self, String> {
        let mut config = Self::default();
        for (name, value) in vars {
            // Explicit allow-list: Kubernetes service links inject variables
            // such as RABBITMQ_PORT=tcp://10.0.0.1:5672 that must be ignored.
            let key = match name.as_str() {
                "PORT" | "SERVER_PORT" => "port",
                "RABBITMQ_HOST" | "SPRING_RABBITMQ_HOST" => "rabbitmq.host",
                "SPRING_RABBITMQ_PORT" => "rabbitmq.port",
                "SPRING_RABBITMQ_USERNAME" => "rabbitmq.username",
                "SPRING_RABBITMQ_PASSWORD" => "rabbitmq.password",
                _ => continue,
            };
            config.apply(key, value)?;
        }
        for arg in args {
            let flag = arg
                .strip_prefix("--")
                .ok_or_else(|| format!("unexpected argument: {arg}"))?;
            let (key, value) = flag
                .split_once('=')
                .ok_or_else(|| format!("expected --key=value, got: {arg}"))?;
            config.apply(&key.to_ascii_lowercase().replace(['_', '-'], "."), value)?;
        }
        Ok(config)
    }

    fn apply(&mut self, key: &str, value: &str) -> Result<(), String> {
        let parse_port = |v: &str| {
            v.parse::<u16>()
                .map_err(|_| format!("invalid port for {key}: {v}"))
        };
        match key {
            "port" | "server.port" => self.port = parse_port(value)?,
            "rabbitmq.host" | "spring.rabbitmq.host" => self.rabbitmq_host = value.to_string(),
            "rabbitmq.port" | "spring.rabbitmq.port" => self.rabbitmq_port = parse_port(value)?,
            "rabbitmq.username" | "spring.rabbitmq.username" => {
                self.rabbitmq_user = value.to_string()
            }
            "rabbitmq.password" | "spring.rabbitmq.password" => {
                self.rabbitmq_password = value.to_string()
            }
            _ => {}
        }
        Ok(())
    }

    /// AMQP URI for Lapin. Credentials are percent-encoded, and the TCP connect
    /// timeout is shorter than the queue's overall timeout so Lapin can clean up
    /// a failed attempt itself instead of being cancelled mid-connect.
    pub fn amqp_uri(&self) -> String {
        format!(
            "amqp://{}:{}@{}:{}/%2f?connection_timeout={}",
            encode_userinfo(&self.rabbitmq_user),
            encode_userinfo(&self.rabbitmq_password),
            self.rabbitmq_host,
            self.rabbitmq_port,
            CONNECT_TIMEOUT_MS
        )
    }
}

const CONNECT_TIMEOUT_MS: u64 = 3000;

fn encode_userinfo(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> String {
        v.to_string()
    }

    #[test]
    fn defaults_match_java_service() {
        let config = Config::from_sources(&[], &[]).unwrap();
        assert_eq!(config.port, 8080);
        assert_eq!(config.rabbitmq_host, "rabbitmq");
        assert_eq!(
            config.amqp_uri(),
            "amqp://guest:guest@rabbitmq:5672/%2f?connection_timeout=3000"
        );
    }

    #[test]
    fn credentials_are_percent_encoded() {
        let vars = [
            (s("SPRING_RABBITMQ_USERNAME"), s("ship@ops")),
            (s("SPRING_RABBITMQ_PASSWORD"), s("ship/2026:#?%")),
        ];
        let uri: lapin::uri::AMQPUri = Config::from_sources(&vars, &[])
            .unwrap()
            .amqp_uri()
            .parse()
            .unwrap();
        assert_eq!(uri.authority.userinfo.username, "ship@ops");
        assert_eq!(uri.authority.userinfo.password, "ship/2026:#?%");
        assert_eq!(uri.authority.host, "rabbitmq");
        assert_eq!(uri.query.connection_timeout, Some(3000));
    }

    #[test]
    fn docker_entrypoint_port_flag() {
        let config = Config::from_sources(&[], &[s("--port=80")]).unwrap();
        assert_eq!(config.port, 80);
    }

    #[test]
    fn env_vars_and_flags_with_flags_winning() {
        let vars = vec![
            (s("PORT"), s("9000")),
            (s("SPRING_RABBITMQ_HOST"), s("mq")),
            (s("RABBITMQ_PORT"), s("tcp://10.0.0.1:5672")),
        ];
        let config =
            Config::from_sources(&vars, &[s("--port=81"), s("--rabbitmq-host=broker")]).unwrap();
        assert_eq!(config.port, 81);
        assert_eq!(config.rabbitmq_host, "broker");
    }

    #[test]
    fn rejects_bad_input() {
        assert!(Config::from_sources(&[], &[s("--port=http")]).is_err());
        assert!(Config::from_sources(&[], &[s("port")]).is_err());
        assert!(Config::from_sources(&[], &[s("--port")]).is_err());
    }
}
