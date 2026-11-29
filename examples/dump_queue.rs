//! Prints every message currently in `shipping-task` as one JSON line each,
//! with exchange, routing key, all set properties and header value types, then
//! requeues them (pass `--consume` to ack/remove instead).
//!
//! `AMQP_ADDR=amqp://guest:guest@localhost:18103/%2f cargo run --example dump_queue`

use lapin::options::{BasicAckOptions, BasicGetOptions, BasicNackOptions};
use lapin::{Connection, ConnectionProperties};
use serde_json::{Map, Value, json};

#[tokio::main]
async fn main() -> lapin::Result<()> {
    let addr = std::env::var("AMQP_ADDR")
        .unwrap_or_else(|_| "amqp://guest:guest@localhost:5672/%2f".into());
    let queue = std::env::var("QUEUE").unwrap_or_else(|_| shipping::amqp::QUEUE.into());
    let consume = std::env::args().any(|a| a == "--consume");

    let conn = Connection::connect(&addr, ConnectionProperties::default()).await?;
    let channel = conn.create_channel().await?;
    let mut tags = Vec::new();
    while let Some(msg) = channel
        .basic_get(queue.as_str().into(), BasicGetOptions { no_ack: false })
        .await?
    {
        let d = &msg.delivery;
        let p = &d.properties;
        let mut props = Map::new();
        let s = |v: &Option<lapin::types::ShortString>| v.as_ref().map(|x| x.as_str().to_owned());
        props.insert("content_type".into(), json!(s(p.content_type())));
        props.insert("content_encoding".into(), json!(s(p.content_encoding())));
        props.insert("delivery_mode".into(), json!(p.delivery_mode()));
        props.insert("priority".into(), json!(p.priority()));
        props.insert("correlation_id".into(), json!(s(p.correlation_id())));
        props.insert("reply_to".into(), json!(s(p.reply_to())));
        props.insert("expiration".into(), json!(s(p.expiration())));
        props.insert("message_id".into(), json!(s(p.message_id())));
        props.insert("timestamp".into(), json!(p.timestamp()));
        props.insert("type".into(), json!(s(p.kind())));
        props.insert("user_id".into(), json!(s(p.user_id())));
        props.insert("app_id".into(), json!(s(p.app_id())));
        props.insert("cluster_id".into(), json!(s(p.cluster_id())));
        let headers: Map<String, Value> = p
            .headers()
            .as_ref()
            .map(|h| {
                h.inner()
                    .iter()
                    .map(|(k, v)| (k.to_string(), Value::String(format!("{v:?}"))))
                    .collect()
            })
            .unwrap_or_default();
        props.insert("headers".into(), Value::Object(headers));
        let line = json!({
            "exchange": d.exchange.as_str(),
            "routing_key": d.routing_key.as_str(),
            "properties": props,
            "body": String::from_utf8_lossy(&d.data),
        });
        println!("{line}");
        tags.push(d.delivery_tag);
    }
    for tag in tags {
        if consume {
            channel.basic_ack(tag, BasicAckOptions::default()).await?;
        } else {
            channel
                .basic_nack(
                    tag,
                    BasicNackOptions {
                        multiple: false,
                        requeue: true,
                    },
                )
                .await?;
        }
    }
    conn.close(200, "bye".into()).await?;
    Ok(())
}
