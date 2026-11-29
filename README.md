# shipping

A [Sock Shop](https://github.com/microservices-demo/microservices-demo) microservice that accepts
shipments and queues them on RabbitMQ for `queue-master`.

This is a Rust rewrite (axum + tokio + lapin) of the original Java/Spring Boot service. It is a
drop-in replacement: same HTTP API, same `/health` and `/metrics` shapes, and the RabbitMQ
message is byte-for-byte what Spring AMQP's `Jackson2JsonMessageConverter` produced, so the
existing Java `queue-master` keeps consuming it. See [docs/verification.md](docs/verification.md)
for a side-by-side comparison with `weaveworksdemos/shipping:0.4.8`.

## API

| Method | Path             | Response                                                               |
|--------|------------------|------------------------------------------------------------------------|
| GET    | `/shipping`      | `200` `text/plain` – `GET ALL Shipping Resource.`                      |
| GET    | `/shipping/{id}` | `200` `text/plain` – `GET Shipping Resource with id: {id}`             |
| POST   | `/shipping`      | `201` JSON – the shipment, after publishing it to `shipping-task`      |
| GET    | `/health`        | `200` JSON – `{"health":[{"service","status","date"}, …]}`             |
| GET    | `/metrics`       | Prometheus text format                                                 |

`POST /shipping` takes `{"id": "...", "name": "..."}` with `Content-Type: application/json`
(anything else is `415`). Parsing follows the old Jackson behaviour: a missing `id` becomes a
random UUID, a missing `name` becomes `""`, numbers/booleans are coerced to strings, unknown
fields are ignored, malformed JSON is `400`. If RabbitMQ is unavailable the shipment is still
accepted (`201`) and a warning is logged, exactly like the Java service.

`/health` always returns `200`; the `shipping-rabbitmq` entry is `OK` while the broker
connection is up and `err` otherwise:

```json
{"health":[{"service":"shipping-rabbitmq","status":"OK","date":"2026-11-29T00:33:54.036Z"},
           {"service":"shipping","status":"OK","date":"2026-11-29T00:33:54.036Z"}]}
```

`/metrics` exposes `request_duration_seconds` (histogram, labels `service`, `method`, `route`,
`status_code`, Java simpleclient default buckets) plus `process_*` metrics.

## RabbitMQ contract

* Published to the default exchange (`""`) with routing key `shipping-task`.
* Body: compact JSON `{"id":"…","name":"…"}` (UTF-8).
* Properties: `content_type=application/json`, `content_encoding=UTF-8`, `delivery_mode=2`,
  `priority=0`, header `__TypeId__=works.weave.socks.shipping.entities.Shipment`.
* Declared on every connect (identical to the Java `RabbitMqConfiguration`): non-durable queue
  `shipping-task`, durable topic exchange `shipping-task-exchange`, binding with key
  `shipping-task`.

The connection is supervised in the background: the service starts and serves HTTP even if
RabbitMQ is not up yet, retries with exponential back-off (0.5 s up to 5 s), and reconnects if
the broker goes away.

## Configuration

| Variable            | Default    | Description                                              |
|---------------------|------------|----------------------------------------------------------|
| `PORT`              | `80`       | HTTP port (`--port=N` on the command line also works)    |
| `RABBITMQ_HOST`     | `rabbitmq` | Broker host (`SPRING_RABBITMQ_HOST` is accepted as well) |
| `RABBITMQ_PORT`     | `5672`     | Broker port                                              |
| `RABBITMQ_USER`     | `guest`    | Broker user                                              |
| `RABBITMQ_PASSWORD` | `guest`    | Broker password                                          |
| `RABBITMQ_VHOST`    | `/`        | Broker virtual host                                      |
| `SERVICE_NAME`      | `shipping` | `service` label on metrics; prefix of health entries     |
| `RUST_LOG`          | `info,lapin=off` | Log filter (`tracing` env-filter syntax)           |

## Build

```sh
cargo build --release
```

### Docker

```sh
GROUP=weaveworksdemos COMMIT=test ./scripts/build.sh
# or directly, from the repository root:
docker build -f docker/shipping/Dockerfile -t weaveworksdemos/shipping .
```

The image is a multi-stage build (Rust → `debian:bookworm-slim`), runs as `10001:10001`
(`myuser`), and the binary carries `cap_net_bind_service` so it can bind port 80 with
`cap_drop: all` + `cap_add: NET_BIND_SERVICE`, as in the Sock Shop compose/Kubernetes manifests.

Behind a TLS-intercepting proxy pass the proxy as build args and the CA as a BuildKit secret
(nothing is baked into the image):

```sh
DOCKER_BUILD_ARGS="--build-arg HTTPS_PROXY=$HTTPS_PROXY --secret id=ca,src=/path/to/ca.crt" \
  GROUP=weaveworksdemos COMMIT=test ./scripts/build.sh
```

## Test

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test                                   # unit + HTTP contract tests

# integration tests against a real broker (skipped unless SHIPPING_IT_RABBITMQ is set)
docker run -d --rm --name shipping-test-rabbit -p 5672:5672 rabbitmq:3.6.8
SHIPPING_IT_RABBITMQ=127.0.0.1:5672 cargo test --test rabbitmq
```

`cargo run --example peek` pops messages off `shipping-task` and prints the body and every AMQP
property (`AMQP_ADDR=amqp://guest:guest@host:5672/%2f`), handy for comparing publishers.

## Run

```sh
RABBITMQ_HOST=localhost PORT=8080 cargo run
curl http://localhost:8080/health
curl -XPOST -H 'Content-Type: application/json' -d '{"id":"1","name":"me"}' http://localhost:8080/shipping
```

## Push

`GROUP=weaveworksdemos COMMIT=test ./scripts/push.sh`
