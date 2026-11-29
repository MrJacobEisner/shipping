# Shipping migration evidence

## Completed validation

| Check | Result |
| --- | --- |
| `cargo fmt --check` | Pass |
| `cargo clippy --locked -j2 --all-targets -- -D warnings` | Pass, no warnings |
| `cargo test --locked -j2` | 8 tests passed; broker test is gated/no-op in this invocation |
| Isolated RabbitMQ 3.6.8 integration | 1 real broker round-trip passed, 0 failed, 0.12 s |
| Root Dockerfile release build | Pass; `rc-shipping:rust`, 34,468,985 bytes |
| JVM/Spring scaffolding removal | Complete; Rust GitHub Actions replaces Maven/Travis |
| Live Java HTTP observations vs Rust router tests | Matching successful response bodies/types, defaults, nulls and scalar coercion |
| Image-vs-image HTTP comparison | Pass: identical `/health` shape, POST 201 body, GET `/shipping/{id}` body, 400 on malformed JSON |
| Runtime read-only/capability smoke test | Pass: both images ran with `--cap-drop ALL --cap-add NET_BIND_SERVICE --read-only --tmpfs /tmp` on port 80 |

## Load test (image vs image)

Both containers: 1 CPU, 512 MiB, compose security settings, same dedicated
RabbitMQ 3.6.8 on `sockshop_default`. `ab -t 30 -c 20`, queue purged between
runs. POST payload uses a real customer id from the running user service.
Raw output in `load/`.

| Path | Java req/s | Rust req/s | Java p50/p95/p99 ms | Rust p50/p95/p99 ms | Errors (J/R) |
| --- | --- | --- | --- | --- | --- |
| `GET /health` | 1,245 | 15,712 | 5/79/93 | 1/2/5 | 0/0 |
| `POST /shipping` | 1,519 | 5,027 | 6/57/82 | 2/4/6 | 0/0 |

| Memory | Java | Rust |
| --- | --- | --- |
| Idle | 281 MiB | 9.3 MiB |
| Under load | 297 MiB | 11.7 MiB |

Raw cargo output is in `cargo-test.txt`; original Java HTTP observations are
in `java-http-observations.txt`. Release image ID:
`sha256:4c062dc97ed44652e4d6723b2ff279d64ec7a6cb761447836a88979589ee6c94`.

## Compatibility decisions

- Original Java source and live responses were inspected before removal.
- Successful POST replies and queued messages serialize fields in `id,name`
  order, including explicit nulls. Missing `id` produces UUIDv4; missing
  `name` produces `""`; unknown properties are ignored.
- Java declares a durable topic exchange `shipping-task-exchange` and a
  non-durable queue `shipping-task`, bound with routing key `shipping-task`.
  Its actual publish overload uses the **default exchange**, not the declared
  topic exchange. Rust preserves that routing behavior.
- AMQP properties: `content_type=application/json`,
  `content_encoding=UTF-8`, delivery mode 2, priority 0 and
  `__TypeId__=works.weave.socks.shipping.entities.Shipment`.
  The isolated broker test reads the actual message and verifies its entire
  property table, body, exchange and routing key.
- Java's intentionally unsafe accept-during-broker-outage behavior remains:
  POST returns 201; `/health` returns 200 with RabbitMQ status `err`.
- Common Spring error envelope keys/statuses are retained. Rust does not
  reproduce Jackson's detailed parser messages and Java stream identity
  strings. JVM/actuator collectors and Zipkin/Sleuth are not carried over.
- Prometheus retains the request latency histogram name and labels, rather
  than exposing fictitious JVM metrics.

## Coordinator validation commands

The existing stack must not be restarted for these checks. Use a dedicated
RabbitMQ broker and the existing network. No MongoDB is required:

```sh
docker run -d --name rc-shipping-rabbit --network sockshop_default \
  --memory 512m --cpus 0.5 rabbitmq:3.6.8

docker run -d --name rc-shipping-java --network sockshop_default \
  --memory 256m --cpus 0.5 --cap-drop ALL --cap-add NET_BIND_SERVICE \
  --read-only --tmpfs /tmp:rw,noexec,nosuid -p 18300:80 \
  -e JAVA_OPTS='-Xms64m -Xmx128m -XX:+UseG1GC -Dspring.zipkin.enabled=false' \
  weaveworksdemos/shipping:0.4.8 \
  --spring.rabbitmq.host=rc-shipping-rabbit

docker run -d --name rc-shipping-rust --network sockshop_default \
  --memory 256m --cpus 0.5 --cap-drop ALL --cap-add NET_BIND_SERVICE \
  --read-only --tmpfs /tmp:rw,noexec,nosuid -p 18301:80 \
  -e RABBITMQ_HOST=rc-shipping-rabbit rc-shipping:rust
```

Verify the Java image entrypoint preserves the default `--port=80` when
appending arguments. Wait until both health endpoints report RabbitMQ `OK`.
Use the same real customer and catalogue/order identifiers in both POST
payloads; shipping itself has only `id` and `name`, not item/price fields.
Normalize generated IDs and health timestamps when comparing responses.

Run `ab -t 30 -n 10000000 -c 20` for GET `/health` and add
`-p payload.json -T application/json` for POST `/shipping`, once per image.
Record complete/failed/non-2xx requests, requests/sec and p50/p95/p99.
Sample `docker stats --no-stream` before and during each run.
Purge/drain the dedicated `shipping-task` queue between runs and avoid broker
memory alarms (unconsumed benchmark messages otherwise introduce backpressure).
The original Java service does not wait for publisher confirms; neither does
Rust, so HTTP 201 alone is not proof of queue delivery.

Cleanup:

```sh
docker rm -f rc-shipping-java rc-shipping-rust rc-shipping-rabbit
```

## Compose integration

Build from `/shipping` with `docker build -t sockshop/shipping:rust .`.
Use that image, no command override, `PORT=80` (optional), default
`rabbitmq:5672`, UID/GID 10001, `cap_drop: [ALL]`,
`cap_add: [NET_BIND_SERVICE]`, `read_only: true` and `/tmp` tmpfs.
The binary has the network-bind file capability. The runtime configuration
still needs the explicit smoke test above before deployment.
