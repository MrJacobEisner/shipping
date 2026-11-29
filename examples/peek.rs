//! Debug helper: pop messages from the `shipping-task` queue and print the body
//! and every AMQP property, so the wire format can be compared between the
//! Java and Rust publishers.
//!
//! ```text
//! AMQP_ADDR=amqp://guest:guest@localhost:5672/%2f cargo run --example peek -- [max]
//! ```

use lapin::options::{BasicAckOptions, BasicGetOptions};
use lapin::{Connection, ConnectionProperties};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let addr = std::env::var("AMQP_ADDR")
        .unwrap_or_else(|_| "amqp://guest:guest@127.0.0.1:5672/%2f".to_owned());
    let max: usize = std::env::args()
        .nth(1)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(usize::MAX);
    let conn = Connection::connect(&addr, ConnectionProperties::default()).await?;
    let ch = conn.create_channel().await?;
    let mut n = 0;
    while n < max {
        let Some(msg) = ch
            .basic_get("shipping-task".into(), BasicGetOptions::default())
            .await?
        else {
            break;
        };
        let d = &msg.delivery;
        println!("--- message {n}");
        println!("exchange     : {:?}", d.exchange.as_str());
        println!("routing_key  : {:?}", d.routing_key.as_str());
        println!("redelivered  : {}", d.redelivered);
        println!("body         : {}", String::from_utf8_lossy(&d.data));
        println!("body_len     : {}", d.data.len());
        println!("properties   : {:?}", d.properties);
        d.ack(BasicAckOptions::default()).await?;
        n += 1;
    }
    println!("({n} message(s))");
    conn.close(200, "bye".into()).await?;
    Ok(())
}
