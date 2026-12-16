//! Check a known Ethereum Sepolia → Base Sepolia transfer without keys or database writes.
use alloy::primitives::B256;
use anyhow::{ensure, Context, Result};
use asam_backend::{
    chain::ChainClient,
    crosschain::{LiFi, RouteProvider},
    networks,
};
use std::{env, time::Duration};

async fn check(id: u64, hash: B256) -> Result<()> {
    let info = networks::by_chain_id(id).context("chain missing from registry")?;
    let client = ChainClient::new(info, env::var(format!("RPC_URL_{id}"))?.parse()?);
    client.verify_chain_id().await?;
    let receipt = client.receipt(hash).await?.context("missing receipt")?;
    ensure!(receipt.success, "transaction reverted on {id}");
    ensure!(receipt.confirmations >= info.confirmations, "waiting for confirmations on {id}");
    println!("Chain {id}, transaction {hash}, block {}, successful, {} confirmations", receipt.block_number, receipt.confirmations);
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let source = args.next().context("expected a source transaction hash")?.parse::<B256>()?;
    let destination = args.next().context("expected a destination transaction hash")?.parse::<B256>()?;
    ensure!(args.next().is_none(), "expected only two transaction hashes");
    let http = reqwest::Client::builder().timeout(Duration::from_secs(15)).redirect(reqwest::redirect::Policy::none()).build()?;
    let url = env::var("LIFI_API_URL").unwrap_or_else(|_| "https://li.quest/".into());
    let provider = LiFi::new(http, url.parse()?, None);
    check(11155111, source).await?;
    let status = provider.status(&source.to_string(), 11155111, 84532).await?;
    ensure!(status.status == "done" && status.substatus.as_deref() == Some("COMPLETED"), "LI.FI did not report completion");
    let received = status.receiving_tx_hash.context("missing destination hash")?.parse::<B256>()?;
    ensure!(received == destination, "LI.FI reported a different destination transaction");
    println!("LI.FI DONE / COMPLETED with matching destination hash");
    check(84532, destination).await
}
