# shipping

Sock Shop shipping service, ported from Java/Spring Boot to Rust
(axum + lapin + prometheus). It accepts shipments over HTTP and puts them on
the `shipping-task` RabbitMQ queue for queue-master, using exactly the message
format the Spring Boot version produced, so the Java and Rust queue-masters can
both consume it. See `docs/migration/` for the wire format and the evidence
collected during the migration.

## API

| Method | Path | Response |
|---|---|---|
| GET | `/shipping` | `200 text/plain` `GET ALL Shipping Resource.` |
| GET | `/shipping/{id}` | `200 text/plain` `GET Shipping Resource with id: {id}` |
| POST | `/shipping` | body `{"id":"...","name":"..."}` (`application/json`); `201` echoes the shipment and publishes it. Missing `id` becomes a random UUID, missing `name` becomes `""`. If RabbitMQ is unavailable the shipment is still accepted (as in Java). Malformed JSON gives `400`, a non-JSON content type gives `415`, both with a Spring-style error body. |
| GET | `/health` | `{"health":[{"service":"shipping-rabbitmq","status":"OK"\|"err","date":"..."},{"service":"shipping","status":"OK","date":"..."}]}` |
| GET | `/metrics` | Prometheus text: `request_duration_seconds` histogram (labels `service`, `method`, `route`, `status_code`) and `process_*` metrics |
| GET | `/`, `/profile` | Spring Data REST style HAL links |

Trailing-slash variants (`/shipping/`, `/shipping/{id}/`, `/health/`) are accepted, as in Spring MVC.

## Configuration

| Variable | Default | Notes |
|---|---|---|
| `PORT` | `80` | also `--port=N` |
| `RABBITMQ_HOST` | `rabbitmq` | also `SPRING_RABBITMQ_HOST` or `--spring.rabbitmq.host=H` |
| `RABBITMQ_PORT` | `5672` | |
| `RABBITMQ_USER` / `RABBITMQ_PASSWORD` | `guest` / `guest` | |
| `RABBITMQ_VHOST` | `/` | |
| `SERVICE_NAME` | `shipping` | `service` label on metrics |
| `RUST_LOG` | `info` | tracing filter |

The service starts even when RabbitMQ is down. A background task reconnects
with exponential backoff (1 s up to 10 s), logs every failed attempt, and
redeclares the queue, exchange and binding on each connection. `/health` reports
`shipping-rabbitmq: err` while disconnected.

## Build, test, run

```sh
cargo test
cargo clippy --all-targets
cargo run                                   # needs PORT=8080 or CAP_NET_BIND_SERVICE for :80

docker build -t sockshop-rs/shipping:dev .
docker run --read-only --cap-drop all --cap-add NET_BIND_SERVICE \
  -e RABBITMQ_HOST=rabbitmq -p 8080:80 sockshop-rs/shipping:dev
docker compose up                            # service + rabbitmq
curl http://localhost:8080/health
```

The image is `debian:bookworm-slim`, runs as UID 10001, and the binary carries
`cap_net_bind_service=+ep`, so it binds port 80 with `cap_drop: all` plus
`cap_add: NET_BIND_SERVICE` and a read-only root filesystem.

`cargo run --example dump_queue` prints the messages in `shipping-task` with all
AMQP properties (`AMQP_ADDR`, `--consume` to remove them); it was used to compare
the Java and Rust output.
