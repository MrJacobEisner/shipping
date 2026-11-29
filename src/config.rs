use std::env;

/// Runtime configuration for the shipping service.
///
/// Environment / args mirror the former Spring Boot service:
/// - `port` / `PORT` / `--port=N` (default 8080; Docker uses `--port=80`)
/// - `spring.rabbitmq.host` / `SPRING_RABBITMQ_HOST` (default `rabbitmq`)
/// - `JAVA_OPTS` is accepted and ignored for drop-in deploy compatibility
#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub rabbitmq_host: String,
    pub rabbitmq_user: String,
    pub rabbitmq_password: String,
    pub queue_name: String,
    pub exchange_name: String,
}

impl Config {
    pub fn from_env() -> Self {
        // Tolerate JAVA_OPTS without acting on it (Java container parity).
        let _ = env::var("JAVA_OPTS");

        let port = parse_port();
        let rabbitmq_host = env::var("SPRING_RABBITMQ_HOST")
            .or_else(|_| env::var("spring.rabbitmq.host"))
            .unwrap_or_else(|_| "rabbitmq".to_string());

        Self {
            port,
            rabbitmq_host,
            rabbitmq_user: env::var("SPRING_RABBITMQ_USERNAME")
                .or_else(|_| env::var("RABBITMQ_USER"))
                .unwrap_or_else(|_| "guest".to_string()),
            rabbitmq_password: env::var("SPRING_RABBITMQ_PASSWORD")
                .or_else(|_| env::var("RABBITMQ_PASSWORD"))
                .unwrap_or_else(|_| "guest".to_string()),
            queue_name: "shipping-task".to_string(),
            exchange_name: "shipping-task-exchange".to_string(),
        }
    }

    pub fn amqp_uri(&self) -> String {
        format!(
            "amqp://{}:{}@{}/%2f",
            self.rabbitmq_user, self.rabbitmq_password, self.rabbitmq_host
        )
    }
}

fn parse_port() -> u16 {
    // Prefer explicit CLI `--port=80` / `--port 80` (Spring Boot / Docker ENTRYPOINT style).
    let args: Vec<String> = env::args().collect();
    for (i, arg) in args.iter().enumerate() {
        if let Some(value) = arg.strip_prefix("--port=") {
            if let Ok(p) = value.parse() {
                return p;
            }
        }
        if arg == "--port" {
            if let Some(value) = args.get(i + 1) {
                if let Ok(p) = value.parse() {
                    return p;
                }
            }
        }
    }

    env::var("port")
        .or_else(|_| env::var("PORT"))
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8080)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amqp_uri_encodes_vhost() {
        let cfg = Config {
            port: 8080,
            rabbitmq_host: "localhost".into(),
            rabbitmq_user: "guest".into(),
            rabbitmq_password: "guest".into(),
            queue_name: "shipping-task".into(),
            exchange_name: "shipping-task-exchange".into(),
        };
        assert_eq!(cfg.amqp_uri(), "amqp://guest:guest@localhost/%2f");
    }
}
