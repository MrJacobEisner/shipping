# Sock Shop Shipping

The shipping service returns a shipment for each order and publishes it to the
`shipping-task` RabbitMQ queue for queue-master. It does not store shipments in
its own database.

## Run

Use Rust 1.90 or build the container from the repository root.

```sh
cargo run --locked
GROUP=local COMMIT=rust ./scripts/build.sh
```

The process listens on port 8080 by default. The container listens on port 80.
Set `PORT` to override either default. The service connects to the
`rabbitmq` host using the demo broker credentials. Set `AMQP_URL` to configure
the full broker URL, including credentials and virtual host. Existing
`SPRING_RABBITMQ_HOST` configuration also works when `AMQP_URL` is unset.

```sh
curl http://localhost:8080/health
curl -H 'Content-Type: application/json' -d '{"name":"order-91"}' \
  http://localhost:8080/shipping
curl http://localhost:8080/metrics
```

The health response reports the application and RabbitMQ separately. Shipping
continues returning HTTP 201 if RabbitMQ is unavailable, as in the Java service.
Check the RabbitMQ health entry and service logs for publication failures.

Set `ZIPKIN_ENABLED=true` and `ZIPKIN_HOST` to send HTTP server spans to a
Zipkin collector on port 9411.

## Verify

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
TEST_AMQP_URL=amqp://guest:guest@127.0.0.1:5672/%2f \
  cargo test --locked publishes_legacy_shipment_message -- --ignored
```

Use a dedicated broker or virtual host for the delivery test. The test consumes
one message from the `shipping-task` queue and checks the body and headers that
queue-master expects.
