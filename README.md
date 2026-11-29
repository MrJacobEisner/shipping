[![ci](https://github.com/MrJacobEisner/shipping/actions/workflows/main.yml/badge.svg)](https://github.com/MrJacobEisner/shipping/actions/workflows/main.yml)

# shipping
A microservices-demo (Sock Shop) service that provides shipping capabilities.

It is written in Rust ([axum](https://github.com/tokio-rs/axum) + [lapin](https://github.com/amqp-rs/lapin))
and is a drop-in replacement for the original Spring Boot `weaveworksdemos/shipping` image:
same port, routes, payloads, status codes and RabbitMQ message format.

## API

| Method | Path             | Response |
|--------|------------------|----------|
| GET    | `/shipping`      | `200` `text/plain` `GET ALL Shipping Resource.` |
| GET    | `/shipping/{id}` | `200` `text/plain` `GET Shipping Resource with id: {id}` |
| POST   | `/shipping`      | `201` echoes the shipment `{"id": "...", "name": "..."}` and queues it |
| GET    | `/health`        | `200` `{"health":[{"service":"shipping-rabbitmq","status":"OK","date":"..."},{"service":"shipping","status":"OK","date":"..."}]}` |
| GET    | `/metrics`       | Prometheus text format, incl. `request_duration_seconds{service,method,route,status_code}` |

`POST /shipping` binds the body like the Java service did: a missing `id` gets a random UUID, a missing `name`
becomes `""`, unknown fields are ignored. Errors use Spring Boot's JSON error body
(`timestamp`, `status`, `error`, `exception`, `message`, `path`).

Accepted shipments are published to the default exchange with routing key `shipping-task`
(`application/json`, persistent, header `__TypeId__: works.weave.socks.shipping.entities.Shipment`),
which is what [queue-master](https://github.com/microservices-demo/queue-master) consumes. On each new
connection the service declares the non-durable `shipping-task` queue, the `shipping-task-exchange` topic
exchange and their binding. If RabbitMQ is down the shipment is still accepted (`201`) and `/health`
reports `shipping-rabbitmq` as `err`.

## Configuration

| Setting | Flag | Environment | Default |
|---------|------|-------------|---------|
| HTTP port | `--port=80` | `PORT` | `8080` (the Docker image runs with `--port=80`) |
| RabbitMQ host | `--rabbitmq-host=...` | `RABBITMQ_HOST` / `SPRING_RABBITMQ_HOST` | `rabbitmq` |
| RabbitMQ port | `--rabbitmq-port=...` | `SPRING_RABBITMQ_PORT` | `5672` |
| RabbitMQ user / password | `--rabbitmq-username=...` / `--rabbitmq-password=...` | `SPRING_RABBITMQ_USERNAME` / `SPRING_RABBITMQ_PASSWORD` | `guest` / `guest` |

## Build

`cargo build --release`

## Docker

`docker build -t weaveworksdemos/shipping .`

or, with build labels, `GROUP=weaveworksdemos COMMIT=test ./scripts/build.sh`

## Test

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The RabbitMQ integration test runs only when a broker is available:

```
docker run -d -p 5672:5672 rabbitmq:3.6.8
SHIPPING_TEST_AMQP_URI=amqp://guest:guest@localhost:5672/%2f cargo test
```

## Run

`cargo run -- --port=8080 --rabbitmq-host=localhost`

## Check

`curl http://localhost:8080/health`

## Use

`curl -X POST -H 'Content-Type: application/json' -d '{"name":"customer-id"}' http://localhost:8080/shipping`

## Push

`GROUP=weaveworksdemos COMMIT=test ./scripts/push.sh`
