# shipping (Rust)

Sock Shop **shipping** microservice — rewritten in Rust as a drop-in API-compatible
replacement for the former Java/Spring Boot service.

Publishes shipment jobs to RabbitMQ queue `shipping-task` for **queue-master**
consumers. Message JSON and Spring AMQP `__TypeId__` headers remain
Jackson-compatible with `works.weave.socks.shipping.entities.Shipment`.

## API

| Method | Path | Behavior |
|--------|------|----------|
| `POST` | `/shipping` | Accept `{id?, name}`, publish to `shipping-task`, return body (`201`). Succeeds even if RabbitMQ is down. Generates a UUID `id` when omitted. |
| `GET` | `/shipping` | Stub string response |
| `GET` | `/shipping/{id}` | Stub string response |
| `GET` | `/health` | App + RabbitMQ health: `{ "health": [ { "serviceName", "status", "time" }, ... ] }` |
| `GET` | `/metrics` | Prometheus text exposition |

## Configuration

| Variable / arg | Default | Notes |
|----------------|---------|-------|
| `--port=N` / `port` / `PORT` | `8080` | Docker image uses `--port=80` |
| `SPRING_RABBITMQ_HOST` / `spring.rabbitmq.host` | `rabbitmq` | Same env as the Java service |
| RabbitMQ credentials | `guest` / `guest` | |
| `JAVA_OPTS` | — | Accepted and ignored (deploy compatibility) |

Queue topology (declared on connect):

- Queue: `shipping-task` (non-durable)
- Exchange: `shipping-task-exchange` (topic)
- Binding routing key: `shipping-task`
- Publish path: **default exchange** + routing key `shipping-task` (matches Spring `convertAndSend("shipping-task", shipment)`)

## Build

```bash
cargo build --release
```

## Test

```bash
cargo test
```

## Run locally

```bash
# optional RabbitMQ
docker run -d --name shipping-rabbitmq -p 5672:5672 -p 15672:15672 rabbitmq:3-management

SPRING_RABBITMQ_HOST=127.0.0.1 cargo run

curl http://localhost:8080/health
curl -X POST http://localhost:8080/shipping \
  -H 'Content-Type: application/json' \
  -d '{"name":"order-1"}'
```

## Docker

```bash
GROUP=weaveworksdemos COMMIT=test ./scripts/build.sh
docker run --rm -p 8080:80 \
  -e SPRING_RABBITMQ_HOST=host.docker.internal \
  weaveworksdemos/shipping:test
```

Image listens on **port 80** inside the container (same as the previous Java image).

## Load test

```bash
./scripts/load_test.sh http://127.0.0.1:8080 200 20
# writes /opt/cursor/artifacts/shipping-load-test.txt by default
```

## RabbitMQ verification

```bash
./scripts/verify_rabbitmq.sh http://127.0.0.1:8080
```
