# Sock Shop shipping (Rust)

A drop-in HTTP and AMQP replacement for the Java shipping demo. No database is
used: shipments are published to RabbitMQ and echoed with HTTP 201.

## Build and run

```sh
cargo build --locked --release -j2
docker build -t sockshop/shipping:rust .
docker run --rm --name shipping --network sockshop_default \
  --cap-drop ALL --cap-add NET_BIND_SERVICE --read-only \
  --tmpfs /tmp:rw,noexec,nosuid -p 18300:80 sockshop/shipping:rust
```

The image runs as UID/GID 10001. A file capability permits binding port 80 with
the compose capability restrictions. The root Dockerfile replaces the old
`docker/shipping/Dockerfile`; its build context must be the repository root.

| Configuration | Default |
| --- | --- |
| `PORT` or `--port=N` (argument takes precedence) | `80` |
| `RABBITMQ_HOST` or `SPRING_RABBITMQ_HOST` | `rabbitmq` |
| `--spring.rabbitmq.host=HOST` | overrides host environment |
| `RABBITMQ_PORT` | `5672` |
| `RABBITMQ_USER`, `RABBITMQ_PASSWORD` | RabbitMQ's standard guest account |
| `RABBITMQ_VHOST` | `/` |

Credentials are provided separately and encoded into a connection URI only in
memory. Do not expose the service publicly with the demonstration broker
credentials.

## API and wire compatibility

- `GET /shipping`: plain text `GET ALL Shipping Resource.`
- `GET /shipping/{id}`: plain text `GET Shipping Resource with id: {id}`
- `POST /shipping`: JSON `{ "id": "...", "name": "..." }`, HTTP 201.
  Missing IDs get UUIDv4; missing names become empty strings. Explicit nulls
  stay null; unknown fields are ignored; scalar numbers/booleans become strings
  as in Jackson.
- `GET /health`: Java-compatible shipping/rabbitmq checks and UTC timestamps.
  A broker outage is reported as `err`, while HTTP status remains 200.
- `GET /metrics`: Prometheus `request_duration_seconds` histogram with
  `service`, `method`, `route`, and `status_code` labels. JVM-only collectors
  are intentionally not present.

Queue `shipping-task` is non-durable. Topic exchange `shipping-task-exchange`
is durable and bound with routing key `shipping-task`. **Publishing uses the
default exchange**, matching the original `convertAndSend(routingKey, body)`
overload (the topic exchange declaration does not change that default).
Messages contain compact JSON in `id,name` order, `application/json`,
`UTF-8`, persistent delivery mode, priority zero, and the `__TypeId__` header
`works.weave.socks.shipping.entities.Shipment`. No publisher confirms are enabled,
matching the original service.

The Java demo intentionally returns 201 even when RabbitMQ is unavailable.
This behavior is retained and failures are logged explicitly; do not use this
delivery policy for production fulfillment.

Spring error envelopes and common statuses are retained. Detailed Jackson
parser diagnostics (including Java object identity strings) are not reproduced.
Zipkin/Sleuth and JVM/actuator-only endpoints are not implemented.

## Tests

```sh
cargo fmt --check
cargo clippy --locked -j2 --all-targets -- -D warnings
cargo test --locked -j2
```

Broker tests require an **isolated** RabbitMQ instance because they consume
`shipping-task` messages. Never point them at the live Sock Shop broker:

```sh
RABBITMQ_INTEGRATION=1 RABBITMQ_TEST_HOST=127.0.0.1 \
  RABBITMQ_TEST_PORT=5672 cargo test --locked -j2 rabbit_round_trip -- --nocapture
```

The integration test verifies the actual queued JSON, routing, properties and
type header. CI starts a dedicated RabbitMQ service. Migration observations and
validation limitations are recorded under `docs/rust-migration/`.
