# shipping -> queue-master wire format

Observed on RabbitMQ 3.6.8 (`shipping-rs-mq`) from the original Java image
`weaveworksdemos/shipping:0.4.8` (Spring AMQP 1.6, `RabbitTemplate.convertAndSend("shipping-task", shipment)`
with `Jackson2JsonMessageConverter`), using the RabbitMQ management API and
`cargo run --example dump_queue` (a lapin `basic.get` dump of every property and header type).
The Rust service reproduces it exactly; see "Diff" below.

## Publish

| Field | Value |
|---|---|
| Exchange | `""` (the default exchange). The topic exchange is **not** used for publishing. |
| Routing key | `shipping-task` |
| Mandatory / immediate | false / false |
| Publisher confirms / transactions | none |

## Message properties

| Property | Value |
|---|---|
| `content_type` | `application/json` |
| `content_encoding` | `UTF-8` |
| `delivery_mode` | `2` (persistent) |
| `priority` | `0` |
| `headers` | exactly one entry: `__TypeId__` = `works.weave.socks.shipping.entities.Shipment` (AMQP long string, field type `S`) |
| `message_id`, `timestamp`, `correlation_id`, `reply_to`, `expiration`, `type`, `user_id`, `app_id`, `cluster_id` | not set |

## Body

Compact UTF-8 JSON with the keys in this order, no whitespace, non-ASCII characters not escaped, `/` not escaped:

```json
{"id":"6b0b7425166c11000708ebb9","name":"57a98d98e4b00679b4a830b2"}
```

- Both fields are always present. `null` is written as `null`, never omitted (`{"id":"n1","name":null}`).
- The body is the shipment as received on `POST /shipping` after Jackson binding: unknown request
  fields are dropped, a missing `id` becomes a random UUID v4, a missing `name` becomes `""`, and
  numbers or booleans are turned into strings using their literal text (`{"id":5,"name":1.50}` gives `{"id":"5","name":"1.50"}`).
- The orders service sends `{"id":"<random uuid>","name":"<customerId>"}`; queue-master logs `name`.

## Topology declared on every (re)connect

Both implementations declare all three; the declarations are idempotent and compatible with queue-master's own.

| Object | Declaration |
|---|---|
| Queue `shipping-task` | durable=false, exclusive=false, auto_delete=false, no arguments |
| Exchange `shipping-task-exchange` | type `topic`, durable=true, auto_delete=false, internal=false, no arguments |
| Binding | `shipping-task-exchange` -> `shipping-task`, routing key `shipping-task` |

## Diff: Java vs Rust

`wire-java.jsonl` and `wire-rust.jsonl` hold the dump of the same seven `POST /shipping` requests
(`shipments.jsonl`: real order ids and customer ids from the baseline databases, plus edge cases)
sent to each implementation in turn:

```
$ diff wire-java.jsonl wire-rust.jsonl
7c7   (only the random UUID generated for the request without "id" differs)
$ diff <(sed -E 's/<uuid4 regex>/<uuid4>/g' wire-java.jsonl) <(sed ... wire-rust.jsonl)
(no output, exit 0)
```

The HTTP responses (`http-java.txt` and `http-rust.txt`) differ in the same way and nowhere else.

The original consumer `weaveworksdemos/queue-master:0.3.1` decoded every Rust-published message,
including `null`, numeric, and non-ASCII names (`queue-master-compat.log`).
