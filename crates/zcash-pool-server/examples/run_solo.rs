//! Run the pool server in solo-mining mode.
//!
//! Usage:
//!   SOLO_PAYOUT_ADDRESS=<transparent address> \
//!     cargo run --example run_solo -p zcash-pool-server
//!
//! The address must be a transparent t1/t3 (or testnet tm/t2) address from a
//! wallet the operator controls. Do not commit a real address.

use std::env;

use zcash_pool_server::{PoolConfig, PoolServer};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let payout = env::var("SOLO_PAYOUT_ADDRESS")
        .map_err(|_| "set SOLO_PAYOUT_ADDRESS to a transparent payout address you control")?;

    let listen = env::var("SOLO_LISTEN").unwrap_or_else(|_| "0.0.0.0:3333".to_string());
    let zebra_url =
        env::var("SOLO_ZEBRA_URL").unwrap_or_else(|_| "http://127.0.0.1:8232".to_string());
    let stats = env::var("SOLO_STATS_ADDR").unwrap_or_else(|_| "127.0.0.1:9100".to_string());
    // s-nomp difficulty 64 is this pool's difficulty 8. See docs/integration/solo-mining.md.
    let initial_difficulty = env::var("SOLO_DIFFICULTY")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(8.0);

    let config = PoolConfig {
        listen_addr: listen.parse()?,
        zebra_url,
        solo_mode: true,
        solo_payout_address: Some(payout),
        stats_addr: Some(stats.parse()?),
        vardiff_enabled: false,
        initial_difficulty,
        payout_state_path: None,
        noise_enabled: false,
        warn_plain_mode: false,
        metrics_addr: Some("127.0.0.1:9090".parse()?),
        ..Default::default()
    };

    println!("Solo mining pool");
    println!("Listening on: {}", config.listen_addr);
    println!("Node RPC: {}", config.zebra_url);
    println!("Stats: http://{}/stats", config.stats_addr.unwrap());
    println!("Share difficulty: {}", config.initial_difficulty);

    let server = PoolServer::new(config)?;
    server.run().await?;
    Ok(())
}
