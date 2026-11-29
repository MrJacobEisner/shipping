# shipping: Java to Rust migration evidence

Everything here was produced on the shared 4-CPU / 7.8 GB host on 2026-11-29 against a private
RabbitMQ 3.6.8 (`shipping-rs-mq`, network `shipping-rs-net`), never the baseline broker.

| File | Content |
|---|---|
| `WIRE_FORMAT.md` | the AMQP message format (exchange, routing key, properties, headers, body) and the Java vs Rust diff |
| `shipments.jsonl`, `post-shipments.sh` | the request bodies used and the script that posts them |
| `http-java.txt`, `http-rust.txt` | status code and body for each request |
| `wire-java.jsonl`, `wire-rust.jsonl` | dumps of the resulting messages (`cargo run --example dump_queue`) |
| `queue-master-compat.log` | the Java queue-master 0.3.1 consuming the messages published by Rust |
| `outage-recovery.txt` | RabbitMQ stopped and restarted: health switches to `err` and back, POST keeps returning 201, the service reconnects and redeclares the topology |
| `cargo-test.txt` | `cargo test` output |
| `load-test.sh`, `load/` | oha runs and `docker stats` samples |

## Tests

`cargo test`: 24 tests pass (15 unit tests, 9 HTTP tests). They cover Jackson-compatible
parsing and serialisation, the exact AMQP properties and `__TypeId__` header, routing constants,
configuration, the histogram layout, every endpoint, error bodies, health `OK`/`err`, metrics labels,
and accepting a shipment while the broker is down. `cargo clippy --all-targets -- -D warnings` and
`cargo fmt --check` are clean.

## Wire compatibility

The messages published by Java and by Rust for the same seven requests are identical except for the
random UUID assigned to the request that has no `id`. `weaveworksdemos/queue-master:0.3.1` logged
`Received shipment task: <name>` for every Rust message. Details are in `WIRE_FORMAT.md`.

## Load test (oha, 50 connections, 30 s, after a 10 s / 5 s warm-up)

Both containers ran with the same private broker and the same request body. The queue had a
`max-length` policy of 10000 so the broker's memory stayed flat during the runs. The host was shared with
other builds: the load average was 4 to 15 during the runs, so read the numbers as relative, not absolute.

| Endpoint | Impl | Req/s | p50 | p90 | p99 | p99.9 | Max | Success |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| `POST /shipping` | Java 0.4.8 | 1,884 | 17.49 ms | 63.68 ms | 119.17 ms | 185.94 ms | 374.4 ms | 100% |
| `POST /shipping` | Rust | **15,082** | 2.53 ms | 6.42 ms | 12.94 ms | 25.45 ms | 75.7 ms | 100% |
| `GET /health` | Java 0.4.8 | 5,812 | 4.98 ms | 17.48 ms | 65.78 ms | 154.45 ms | 371.0 ms | 100% |
| `GET /health` | Rust | **59,983** | 0.65 ms | 1.52 ms | 4.02 ms | 10.26 ms | 46.5 ms | 100% |

All Rust POSTs reached the broker. Its `publish` counter matched the request counts, and the
service logged no "Unable to add to queue" during the runs.

## Memory (`docker stats --no-stream`)

| Impl | Idle | During POST load | During health load | 5 s after load |
|---|---:|---:|---:|---:|
| Java | 247.3 MiB | 872.1 MiB (103% CPU) | 855.4 MiB (118% CPU) | 876.3 MiB |
| Rust | 2.2 MiB | 8.2 MiB (54% CPU) | 8.3 MiB (59% CPU) | 7.9 MiB |

## Image and startup

| | Java `weaveworksdemos/shipping:0.4.8` | Rust `sockshop-rs/shipping:dev` |
|---|---:|---:|
| `docker images` size | 300 MB | 117 MB (`debian:bookworm-slim` alone is 114 MB; binary 3.8 MB) |
| `docker image inspect .Size` | 99.1 MB | 29.9 MB |
| Start to listening + connected | 6.0 s | about 0.15 s |
| Runs with | | `--read-only --cap-drop all --cap-add NET_BIND_SERVICE`, UID 10001, binds :80 through the file capability |

## Known differences from the Java service

- `GET /` with a browser `Accept` header (`text/html` or `*/*`) returns the HAL JSON instead of a
  302 redirect to the Spring HAL browser, because the HAL browser UI was not ported. `GET /` with
  `Accept: application/json` or `application/hal+json` and `GET /profile` match Java.
- The 400 error text comes from serde_json, not Jackson. The status, the JSON shape and the
  `exception` field are the same.
- Spring suffix patterns (`/shipping.json`) and 406 for `Accept: application/xml` are not reproduced.
- Java recorded unmatched paths under the Spring Data REST pattern `/{repository}`. Rust does not record
  unmatched paths, and it does record 400/415 responses on `/shipping`, which Java skipped.
- Metric label names and values match, but the Rust client prints labels in alphabetical order. JVM,
  Tomcat and Spring Boot actuator metrics are replaced by the standard `process_*` metrics.
- Zipkin/Sleuth tracing (disabled by default in Java) is not ported.
- The response header `X-Application-Context` is not sent.
