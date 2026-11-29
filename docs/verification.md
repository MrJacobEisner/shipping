# Verification: Rust shipping vs Java `weaveworksdemos/shipping:0.4.8`

All evidence below was captured on 2026-11-29 against throw-away containers
(`shipping-test-*`, own `rabbitmq:3.6.8` brokers, host ports 18372-18382). The baseline
compose stack was not touched.

| Container            | Image                                 | Host port |
|----------------------|---------------------------------------|-----------|
| shipping-test-rabbit | rabbitmq:3.6.8 (alias `rabbitmq`)     | 18372     |
| shipping-test-java   | weaveworksdemos/shipping:0.4.8        | 18380     |
| shipping-test-rust   | sockshop/shipping:rust (`--cap-drop all --cap-add NET_BIND_SERVICE --read-only --tmpfs /tmp`, like compose) | 18381 |
| shipping-test-qm     | weaveworksdemos/queue-master:0.3.1    | –         |
| shipping-test-rabbit2 / shipping-test-rust2 | second broker + service for start-order / reconnect tests | 18373 / 18382 |

## 1. Build, lint and tests

```
$ cargo fmt --check            # clean
$ cargo clippy --all-targets --locked -- -D warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s)
$ SHIPPING_IT_RABBITMQ=127.0.0.1:18373 cargo test --locked
     Running unittests src/lib.rs (target/debug/deps/shipping-20ef6f7df029f958)
test amqp::tests::properties_match_spring_converter ... ok
test config::tests::defaults ... ok
test config::tests::empty_values_use_defaults ... ok
test amqp::tests::routing_matches_convert_and_send ... ok
test config::tests::cli_port_wins_and_spring_host_fallback ... ok
test config::tests::env_overrides ... ok
test config::tests::invalid_port_is_an_error ... ok
test http::tests::health_json_shape ... ok
test http::tests::json_content_type_detection ... ok
test shipment::tests::bare_string_is_name ... ok
test shipment::tests::display_matches_java_to_string ... ok
test shipment::tests::duplicate_keys_last_wins ... ok
test shipment::tests::explicit_nulls_and_unknown_fields ... ok
test shipment::tests::full_object ... ok
test shipment::tests::missing_fields_get_java_defaults ... ok
test shipment::tests::rejected_inputs ... ok
test shipment::tests::scalars_are_coerced_to_text ... ok
test shipment::tests::serialises_like_jackson ... ok
test metrics::tests::renders_histogram_with_java_labels_and_buckets ... ok
test amqp::tests::unreachable_broker_reports_unhealthy_and_fails_fast ... ok
test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s
     Running unittests src/main.rs (target/debug/deps/shipping-a4fde423a63b8819)
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running tests/http_api.rs (target/debug/deps/http_api-85f2f62659b44c60)
test get_by_id_decodes_path ... ok
test get_all ... ok
test post_is_accepted_when_queue_is_down ... ok
test metrics_record_route_templates ... ok
test post_publishes_and_echoes ... ok
test post_rejects_bad_input ... ok
test health_reports_rabbit_state ... ok
test unknown_route_and_wrong_method ... ok
test post_with_charset_and_defaults ... ok
test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
     Running tests/rabbitmq.rs (target/debug/deps/rabbitmq-fef4d0bdf6041062)
test declares_java_topology ... ok
test publishes_java_compatible_message_via_http ... ok
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

31 tests: 20 unit (JSON mapping, config, AMQP properties, metrics, health format, broker-down
behaviour), 9 HTTP contract tests (in-process router with a fake publisher), 2 RabbitMQ
integration tests (real broker; skipped when `SHIPPING_IT_RABBITMQ` is unset). The integration
test asserts the received message body is byte-identical and the AMQP properties are *equal*
to the ones captured from the Java publisher (section 3).

## 2. Image

```
$ GROUP=sockshop COMMIT=rust DOCKER_CMD=docker DOCKER_BUILD_ARGS="--network host --build-arg HTTPS_PROXY=… --secret id=ca,src=…" ./scripts/build.sh
...
#18 naming to docker.io/sockshop/shipping:rust done
$ docker image inspect sockshop/shipping:rust
size=119789935 user=10001:10001 exposed={"80/tcp":{}} entrypoint=["/usr/local/bin/shipping"] env=[PATH…, "PORT=80"]
$ docker run --rm --entrypoint id sockshop/shipping:rust
uid=10001(myuser) gid=10001(mygroup) groups=10001(mygroup)
```

Java image for comparison: 301 MB. Idle memory in this run: Rust 1.7 MiB vs Java 1.07 GiB
(Java started without the `-Xmx` limits compose normally passes, so only indicative).

Binding port 80 as non-root relies on the file capability, exactly like the Java image's
`java` binary (`cap_net_bind_service+ep`). Proven with Docker's unprivileged-port sysctl
switched back to the kernel default so the capability is the only thing allowing it:

```
$ docker run -d --name shipping-test-capcheck --sysctl net.ipv4.ip_unprivileged_port_start=1024 --cap-drop all --cap-add NET_BIND_SERVICE --read-only sockshop/shipping:rust
2026-11-29T00:52:23.955302Z  INFO listening addr=0.0.0.0:80
$ docker exec shipping-test-capcheck grep -E "^(Uid|CapEff)" /proc/1/status
Uid:	10001	10001	10001	10001
CapEff:	0000000000000400
```

## 3. RabbitMQ message: Java vs Rust

Both services were pointed at the same broker; the same request was sent to Java then Rust,
and the queue was drained with `cargo run --example peek` (prints every AMQP property):

```
$ curl -XPOST -H 'Content-Type: application/json' -d '{"id":"57a98d98e4b00679b4a830af","name":"order-1"}' localhost:18380/shipping   # Java
$ curl -XPOST -H 'Content-Type: application/json' -d '{"id":"57a98d98e4b00679b4a830af","name":"order-1"}' localhost:18381/shipping   # Rust
$ curl -XPOST -H 'Content-Type: application/json' -d '{"id":null,"name":"caf\u00e9 \"q\""}' localhost:18380/shipping              # Java
$ curl -XPOST -H 'Content-Type: application/json' -d '{"id":null,"name":"caf\u00e9 \"q\""}' localhost:18381/shipping              # Rust
$ AMQP_ADDR=amqp://guest:guest@127.0.0.1:18372/%2f cargo run -q --example peek
--- message 0  (published by Java weaveworksdemos/shipping:0.4.8)
exchange     : ""
routing_key  : "shipping-task"
redelivered  : false
body         : {"id":"57a98d98e4b00679b4a830af","name":"order-1"}
body_len     : 50
properties   : AMQPProperties { content_type: Some(ShortString("application/json")), content_encoding: Some(ShortString("UTF-8")), headers: Some(FieldTable({ShortString("__TypeId__"): LongString(LongString("works.weave.socks.shipping.entities.Shipment"))})), delivery_mode: Some(2), priority: Some(0), correlation_id: None, reply_to: None, expiration: None, message_id: None, timestamp: None, kind: None, user_id: None, app_id: None, cluster_id: None }
--- message 1  (published by Rust sockshop/shipping:rust)
exchange     : ""
routing_key  : "shipping-task"
redelivered  : false
body         : {"id":"57a98d98e4b00679b4a830af","name":"order-1"}
body_len     : 50
properties   : AMQPProperties { content_type: Some(ShortString("application/json")), content_encoding: Some(ShortString("UTF-8")), headers: Some(FieldTable({ShortString("__TypeId__"): LongString(LongString("works.weave.socks.shipping.entities.Shipment"))})), delivery_mode: Some(2), priority: Some(0), correlation_id: None, reply_to: None, expiration: None, message_id: None, timestamp: None, kind: None, user_id: None, app_id: None, cluster_id: None }
--- message 2  (Java)
exchange     : ""
routing_key  : "shipping-task"
redelivered  : false
body         : {"id":null,"name":"café \"q\""}
body_len     : 32
properties   : AMQPProperties { content_type: Some(ShortString("application/json")), content_encoding: Some(ShortString("UTF-8")), headers: Some(FieldTable({ShortString("__TypeId__"): LongString(LongString("works.weave.socks.shipping.entities.Shipment"))})), delivery_mode: Some(2), priority: Some(0), correlation_id: None, reply_to: None, expiration: None, message_id: None, timestamp: None, kind: None, user_id: None, app_id: None, cluster_id: None }
--- message 3  (Rust)
exchange     : ""
routing_key  : "shipping-task"
redelivered  : false
body         : {"id":null,"name":"café \"q\""}
body_len     : 32
properties   : AMQPProperties { content_type: Some(ShortString("application/json")), content_encoding: Some(ShortString("UTF-8")), headers: Some(FieldTable({ShortString("__TypeId__"): LongString(LongString("works.weave.socks.shipping.entities.Shipment"))})), delivery_mode: Some(2), priority: Some(0), correlation_id: None, reply_to: None, expiration: None, message_id: None, timestamp: None, kind: None, user_id: None, app_id: None, cluster_id: None }
(4 message(s))
```

Identical: exchange `""`, routing key `shipping-task`, body bytes (incl. UTF-8 and escaping),
`content_type`, `content_encoding`, `delivery_mode=2`, `priority=0`, and the single header
`__TypeId__` as an AMQP long string. No other properties are set by either.

### Topology

Declared by the Rust service alone on a fresh broker (`shipping-test-rabbit2`), compared with
what the Java service declared on `shipping-test-rabbit`:

```
$ docker exec shipping-test-rabbit2 rabbitmqctl list_queues name durable auto_delete exclusive arguments
Listing queues ...
shipping-task	false	false	false	[]
$ docker exec shipping-test-rabbit2 rabbitmqctl list_exchanges name type durable auto_delete internal arguments | grep shipping
shipping-task-exchange	topic	true	false	false	[]
$ docker exec shipping-test-rabbit2 rabbitmqctl list_bindings source_name destination_name routing_key
Listing bindings ...
	shipping-task	shipping-task
shipping-task-exchange	shipping-task	shipping-task
$ docker exec shipping-test-rabbit rabbitmqctl list_queues name durable auto_delete exclusive arguments  # broker the Java service declared on
Listing queues ...
shipping-task	false	false	false	[]
shipping-task-exchange	topic	true	false	false	[]
```

## 4. Java queue-master consumes Rust messages

`weaveworksdemos/queue-master:0.3.1` was run against `shipping-test-rabbit` (no docker socket
mounted), then shipments were posted to the **Rust** service:

```
$ curl -s -XPOST -H "Content-Type: application/json" -d '{"id":"rust-0001","name":"order-from-rust"}' localhost:18381/shipping
{"id":"rust-0001","name":"order-from-rust"}  [HTTP 201]
$ curl -s -XPOST -H "Content-Type: application/json" -d '{"id":"rust-0002","name":"second-rust-order"}' localhost:18381/shipping
{"id":"rust-0002","name":"second-rust-order"}  [HTTP 201]
$ curl -s -XPOST -H "Content-Type: application/json" -d '{"id":"rust-0003","name":"final-image-order"}' localhost:18381/shipping
{"id":"rust-0003","name":"final-image-order"}  [HTTP 201]
$ docker logs shipping-test-qm | grep 'Received shipment task'
Received shipment task: order-from-rust
Received shipment task: order-from-rust
Received shipment task: second-rust-order
Received shipment task: order-1
Received shipment task: order-1
Received shipment task: 
Received shipment task: 
Received shipment task: x
Received shipment task: x
Received shipment task: true
Received shipment task: true
Received shipment task: foo
Received shipment task: foo
Received shipment task: order-1
Received shipment task: order-1
Received shipment task: 
Received shipment task: 
Received shipment task: x
Received shipment task: x
Received shipment task: true
Received shipment task: true
Received shipment task: foo
Received shipment task: foo
Received shipment task: final-image-order
$ docker exec shipping-test-rabbit rabbitmqctl list_queues name messages consumers
shipping-task	0	1
```

Every message (from both publishers, including the side-by-side requests in section 5) was
deserialised by Spring's `Jackson2JsonMessageConverter` into
`works.weave.socks.shipping.entities.Shipment` and handed to `ShippingTaskHandler`. There were
no `MessageConversionException`s. The single `ListenerExecutionFailedException` in its log
comes *after* `Received shipment task: order-from-rust`: queue-master 0.3.1 then calls
`DockerSpawner.init()`, which fails because `/var/run/docker.sock` was deliberately not mounted.
The message was requeued and redelivered once; it is not a format problem.

## 5. HTTP side by side

`Date`, `X-Application-Context`, `Transfer-Encoding` and `Connection` headers removed; dates and
timestamps elided; long Java error messages cut at 260 characters.

#### GET /shipping — java
```
HTTP/1.1 200 
Content-Type: text/plain;charset=UTF-8
Content-Length: 26

GET ALL Shipping Resource.
```
#### GET /shipping — rust
```
HTTP/1.1 200 OK
content-type: text/plain;charset=UTF-8
content-length: 26

GET ALL Shipping Resource.
```
#### GET /shipping/{id} — java
```
HTTP/1.1 200 
Content-Type: text/plain;charset=UTF-8
Content-Length: 55

GET Shipping Resource with id: 57a98d98e4b00679b4a830af
```
#### GET /shipping/{id} — rust
```
HTTP/1.1 200 OK
content-type: text/plain;charset=UTF-8
content-length: 55

GET Shipping Resource with id: 57a98d98e4b00679b4a830af
```
#### GET /health — java
```
HTTP/1.1 200 
Content-Type: application/json;charset=UTF-8

{"health":[{"service":"shipping-rabbitmq","status":"OK","date":"…"},{"service":"shipping","status":"OK","date":"…"}]}
```
#### GET /health — rust
```
HTTP/1.1 200 OK
content-type: application/json;charset=UTF-8
content-length: 163

{"health":[{"service":"shipping-rabbitmq","status":"OK","date":"…"},{"service":"shipping","status":"OK","date":"…"}]}
```
#### POST /shipping {"id":"57a98d98e4b00679b4a830af","name":"order-1"} — java
```
HTTP/1.1 201 
Content-Type: application/json;charset=UTF-8

{"id":"57a98d98e4b00679b4a830af","name":"order-1"}
```
#### POST /shipping {"id":"57a98d98e4b00679b4a830af","name":"order-1"} — rust
```
HTTP/1.1 201 Created
content-type: application/json;charset=UTF-8
content-length: 50

{"id":"57a98d98e4b00679b4a830af","name":"order-1"}
```
#### POST /shipping {} (defaults) — java
```
HTTP/1.1 201 
Content-Type: application/json;charset=UTF-8

{"id":"7fc1ad1e-dd43-41f3-8b58-0c165025e14e","name":""}
```
#### POST /shipping {} (defaults) — rust
```
HTTP/1.1 201 Created
content-type: application/json;charset=UTF-8
content-length: 55

{"id":"2ca1d71a-f8a6-4ceb-a566-dfa29641aa37","name":""}
```
#### POST /shipping {"id":null,"name":"x","foo":1} — java
```
HTTP/1.1 201 
Content-Type: application/json;charset=UTF-8

{"id":null,"name":"x"}
```
#### POST /shipping {"id":null,"name":"x","foo":1} — rust
```
HTTP/1.1 201 Created
content-type: application/json;charset=UTF-8
content-length: 22

{"id":null,"name":"x"}
```
#### POST /shipping {"id":1.50,"name":true} (coercion) — java
```
HTTP/1.1 201 
Content-Type: application/json;charset=UTF-8

{"id":"1.50","name":"true"}
```
#### POST /shipping {"id":1.50,"name":true} (coercion) — rust
```
HTTP/1.1 201 Created
content-type: application/json;charset=UTF-8
content-length: 27

{"id":"1.50","name":"true"}
```
#### POST /shipping "foo" (bare string) — java
```
HTTP/1.1 201 
Content-Type: application/json;charset=UTF-8

{"id":"36861860-9133-43be-ba97-8031348888a7","name":"foo"}
```
#### POST /shipping "foo" (bare string) — rust
```
HTTP/1.1 201 Created
content-type: application/json;charset=UTF-8
content-length: 58

{"id":"6a4fca81-fb0c-4cfc-b464-0f3f2b51a2c2","name":"foo"}
```
#### POST /shipping {bad (malformed) — java
```
HTTP/1.1 400 
Content-Type: application/json;charset=UTF-8

{"timestamp":…,"status":400,"error":"Bad Request","exception":"org.springframework.http.converter.HttpMessageNotReadableException","message":"Could not read document: Unexpected character ('b' (code 98)): was expecting double-quote to start field name\n at [
```
#### POST /shipping {bad (malformed) — rust
```
HTTP/1.1 400 Bad Request
content-type: application/json;charset=UTF-8
content-length: 158

{"timestamp":…,"status":400,"error":"Bad Request","message":"Could not read document: key must be a string at line 1 column 2","path":"/shipping"}
```
#### POST /shipping without JSON content type — java
```
HTTP/1.1 415 
Content-Type: application/json;charset=UTF-8

{"timestamp":…,"status":415,"error":"Unsupported Media Type","exception":"org.springframework.web.HttpMediaTypeNotSupportedException","message":"Content type 'application/x-www-form-urlencoded;charset=UTF-8' not supported","path":"/shipping"}
```
#### POST /shipping without JSON content type — rust
```
HTTP/1.1 415 Unsupported Media Type
content-type: application/json;charset=UTF-8
content-length: 167

{"timestamp":…,"status":415,"error":"Unsupported Media Type","message":"Content type 'application/x-www-form-urlencoded' not supported","path":"/shipping"}
```
#### GET /nope — java
```
HTTP/1.1 404 
Content-Type: application/hal+json;charset=UTF-8

{"timestamp":…,"status":404,"error":"Not Found","message":"No message available","path":"/nope"}
```
#### GET /nope — rust
```
HTTP/1.1 404 Not Found
content-type: application/json;charset=UTF-8
content-length: 108

{"timestamp":…,"status":404,"error":"Not Found","message":"No message available","path":"/nope"}
```
#### DELETE /shipping — java
```
HTTP/1.1 405 
Allow: POST, GET
Content-Type: application/json;charset=UTF-8

{"timestamp":…,"status":405,"error":"Method Not Allowed","exception":"org.springframework.web.HttpRequestMethodNotSupportedException","message":"Request method 'DELETE' not supported","path":"/shipping"}
```
#### DELETE /shipping — rust
```
HTTP/1.1 405 Method Not Allowed
content-type: application/json;charset=UTF-8
allow: GET,HEAD,POST
content-length: 138

{"timestamp":…,"status":405,"error":"Method Not Allowed","message":"Request method 'DELETE' not supported","path":"/shipping"}
```

Status codes, content types and bodies match for every success path. Error bodies keep Spring's
shape (`timestamp,status,error,message,path`) but leave out the Java-only `exception` class
name and use serde's parse message instead of Jackson's.

## 6. Metrics

```
# Java (after the requests above)
# HELP request_duration_seconds Request duration in seconds.
# TYPE request_duration_seconds histogram
request_duration_seconds_count{service="shipping",method="GET",route="/shipping",status_code="200",} 3.0
request_duration_seconds_sum{service="shipping",method="GET",route="/shipping",status_code="200",} 0.030679335
request_duration_seconds_count{service="shipping",method="GET",route="/shipping/{id}",status_code="200",} 3.0
request_duration_seconds_sum{service="shipping",method="GET",route="/shipping/{id}",status_code="200",} 0.026539029000000002
request_duration_seconds_count{service="shipping",method="POST",route="/shipping",status_code="201",} 20.0
request_duration_seconds_sum{service="shipping",method="POST",route="/shipping",status_code="201",} 0.090533934
request_duration_seconds_count{service="shipping",method="GET",route="/health",status_code="200",} 3.0
request_duration_seconds_sum{service="shipping",method="GET",route="/health",status_code="200",} 0.136815917
request_duration_seconds_count{service="shipping",method="GET",route="/{repository}",status_code="404",} 3.0
request_duration_seconds_sum{service="shipping",method="GET",route="/{repository}",status_code="404",} 0.00206047

# Rust
# HELP request_duration_seconds Request duration in seconds.
# TYPE request_duration_seconds histogram
request_duration_seconds_sum{method="DELETE",route="/shipping",service="shipping",status_code="405"} 0.00002535
request_duration_seconds_count{method="DELETE",route="/shipping",service="shipping",status_code="405"} 1
request_duration_seconds_sum{method="GET",route="/health",service="shipping",status_code="200"} 0.000023533
request_duration_seconds_count{method="GET",route="/health",service="shipping",status_code="200"} 1
request_duration_seconds_sum{method="GET",route="/shipping",service="shipping",status_code="200"} 0.000012453
request_duration_seconds_count{method="GET",route="/shipping",service="shipping",status_code="200"} 1
request_duration_seconds_sum{method="GET",route="/shipping/{id}",service="shipping",status_code="200"} 0.000012906
request_duration_seconds_count{method="GET",route="/shipping/{id}",service="shipping",status_code="200"} 1
request_duration_seconds_sum{method="POST",route="/shipping",service="shipping",status_code="201"} 0.001576695
request_duration_seconds_count{method="POST",route="/shipping",service="shipping",status_code="201"} 5
request_duration_seconds_sum{method="POST",route="/shipping",service="shipping",status_code="400"} 0.00002579
request_duration_seconds_count{method="POST",route="/shipping",service="shipping",status_code="400"} 1
request_duration_seconds_sum{method="POST",route="/shipping",service="shipping",status_code="415"} 0.000023407
request_duration_seconds_count{method="POST",route="/shipping",service="shipping",status_code="415"} 1
```

Same metric name, help text, label names (`service`, `method`, `route`, `status_code`), route
templates (`/shipping/{id}`) and buckets (simpleclient defaults:
`.005 .01 .025 .05 .075 .1 .25 .5 .75 1 2.5 5 7.5 10 +Inf`). Label order in the exposition
text differs (the Rust client sorts labels), which Prometheus does not care about. Two
differences: Java records unmatched paths as `route="/{repository}"` (a Spring Data REST
artefact) while Rust does not record unmatched paths; Rust records 400/405/415 on matched routes,
which Java's interceptor skipped because the handler never ran. JVM/Spring metrics are replaced
by `process_*` metrics.

## 7. Start order and broker restarts

The service starts and serves HTTP without a broker, keeps retrying (0.5 s doubling to 5 s),
reports `err` in `/health` meanwhile, accepts shipments anyway (like Java), connects as soon as
the broker appears, and reconnects after a broker restart:

```
$ docker run -d --name shipping-test-rust2 --network shipping-test-net2 -p 18382:80 sockshop/shipping:rust   # no broker yet
$ curl -s localhost:18382/health
{"health":[{"service":"shipping-rabbitmq","status":"err","date":"…"},{"service":"shipping","status":"OK","date":"…"}]}
$ curl -s -w "  [HTTP %{http_code} in %{time_total}s]" -XPOST -H "Content-Type: application/json" -d '{"id":"early","name":"before-broker"}' localhost:18382/shipping
{"id":"early","name":"before-broker"}  [HTTP 201 in 1.002240s]
$ docker run -d --name shipping-test-rabbit2 --network shipping-test-net2 --network-alias rabbitmq -p 18373:5672 rabbitmq:3.6.8
# health turned OK 5s after the broker container was started (broker boot ~3-4s)
$ curl -s localhost:18382/health
{"health":[{"service":"shipping-rabbitmq","status":"OK","date":"…"},{"service":"shipping","status":"OK","date":"…"}]}
$ curl -s -XPOST ... {"id":"after-1","name":"after-broker"}
{"id":"after-1","name":"after-broker"}  [HTTP 201]
$ docker exec shipping-test-rabbit2 rabbitmqctl list_queues name durable messages
Listing queues ...
shipping-task	false	1
$ docker restart shipping-test-rabbit2   # broker bounce (non-durable queue and its messages are dropped by the broker, as with Java)
# health OK again 4s after docker restart returned
$ curl -s -XPOST ... {"id":"after-2","name":"after-restart"}
{"id":"after-2","name":"after-restart"}  [HTTP 201]
$ docker exec shipping-test-rabbit2 rabbitmqctl list_queues name durable messages
Listing queues ...
shipping-task	false	1
$ AMQP_ADDR=amqp://guest:guest@127.0.0.1:18373/%2f cargo run -q --example peek
--- message 0
exchange     : ""
routing_key  : "shipping-task"
redelivered  : false
body         : {"id":"after-2","name":"after-restart"}
body_len     : 39
properties   : AMQPProperties { content_type: Some(ShortString("application/json")), content_encoding: Some(ShortString("UTF-8")), headers: Some(FieldTable({ShortString("__TypeId__"): LongString(LongString("works.weave.socks.shipping.entities.Shipment"))})), delivery_mode: Some(2), priority: Some(0), correlation_id: None, reply_to: None, expiration: None, message_id: None, timestamp: None, kind: None, user_id: None, app_id: None, cluster_id: None }
(1 message(s))
$ docker logs shipping-test-rust2
2026-11-29T00:51:21.064790Z  INFO starting shipping service port=80 rabbitmq=amqp://guest:***@rabbitmq:5672/%2F version="0.5.0"
2026-11-29T00:51:21.065298Z  INFO listening addr=0.0.0.0:80
2026-11-29T00:51:21.067463Z  WARN RabbitMQ not reachable uri=amqp://guest:***@rabbitmq:5672/%2F error=IO error: failed to lookup address information: Name or service not known retry_in=500ms
2026-11-29T00:51:21.571647Z  WARN RabbitMQ not reachable uri=amqp://guest:***@rabbitmq:5672/%2F error=IO error: failed to lookup address information: Name or service not known retry_in=1s
2026-11-29T00:51:22.575338Z  WARN RabbitMQ not reachable uri=amqp://guest:***@rabbitmq:5672/%2F error=IO error: failed to lookup address information: Name or service not known retry_in=2s
2026-11-29T00:51:24.085726Z  INFO Adding shipment to queue... shipment=Shipment{id='early', name='before-broker'}
2026-11-29T00:51:24.579161Z  WARN RabbitMQ not reachable uri=amqp://guest:***@rabbitmq:5672/%2F error=IO error: failed to lookup address information: Name or service not known retry_in=4s
2026-11-29T00:51:25.086955Z  WARN Unable to add to queue (the queue is probably down). Accepting anyway. shipment=Shipment{id='early', name='before-broker'} error=not connected to RabbitMQ
2026-11-29T00:51:25.090491Z  WARN RabbitMQ not reachable uri=amqp://guest:***@rabbitmq:5672/%2F error=IO error: failed to lookup address information: Name or service not known retry_in=5s
2026-11-29T00:51:30.144093Z  INFO connected to RabbitMQ uri=amqp://guest:***@rabbitmq:5672/%2F
2026-11-29T00:51:30.432050Z  INFO Adding shipment to queue... shipment=Shipment{id='after-1', name='after-broker'}
2026-11-29T00:51:32.146092Z  WARN RabbitMQ connection lost; reconnecting
2026-11-29T00:51:32.152489Z  WARN RabbitMQ not reachable uri=amqp://guest:***@rabbitmq:5672/%2F error=IO error: failed to lookup address information: Name or service not known retry_in=500ms
2026-11-29T00:51:32.661090Z  WARN RabbitMQ not reachable uri=amqp://guest:***@rabbitmq:5672/%2F error=IO error: Connection refused (os error 111) retry_in=1s
2026-11-29T00:51:33.664298Z  WARN RabbitMQ not reachable uri=amqp://guest:***@rabbitmq:5672/%2F error=IO error: Connection refused (os error 111) retry_in=2s
2026-11-29T00:51:35.675443Z  INFO connected to RabbitMQ uri=amqp://guest:***@rabbitmq:5672/%2F
2026-11-29T00:51:36.538140Z  INFO Adding shipment to queue... shipment=Shipment{id='after-2', name='after-restart'}
```

`after-1` is missing after the restart because `shipping-task` is a non-durable queue (same
declaration as Java), so RabbitMQ drops it and its messages on restart. This is unchanged
behaviour. When the broker is down a POST waits at most 1 s for a connection before answering
`201`.

## 8. Cleanup

```
$ docker rm -f shipping-test-java shipping-test-rust shipping-test-rust2 shipping-test-qm shipping-test-rabbit shipping-test-rabbit2
$ docker network rm shipping-test-net shipping-test-net2
```
