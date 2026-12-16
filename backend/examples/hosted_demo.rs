//! Opt-in diagnostic only. No API keys, accounts, wallet data or runtime endpoint overrides.
use anyhow::Result;
use asam_backend::explanations::{chat_body, request_verified, OpportunityExplanation, PortfolioExplanation, Verified};
use reqwest::{redirect::Policy, Client};
use std::time::Duration;

const URL: &str = "https://keeby-smilyai-qwen3-5-0-8b-gguf-ud-q5-k-xl.hf.space/v1/chat/completions";
const MODEL: &str = "Qwen3.5-0.8B-Q3_K_M.gguf";

async fn check<T: Verified>(client: &Client, name: &str, pack: T) -> Result<()> {
    let mut body = chat_body(MODEL, &pack)?;
    body["chat_template_kwargs"] = serde_json::json!({"enable_thinking":false});
    body["max_tokens"] = 140.into();
    let verified = request_verified(client.post(URL).json(&body), &pack).await?;
    println!("{name} verified without fallback: {}", serde_json::to_string(&verified)?);
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut builder = Client::builder().timeout(Duration::from_secs(45)).redirect(Policy::none());
    if let Some(path) = std::env::var_os("SSL_CERT_FILE") {
        for cert in reqwest::Certificate::from_pem_bundle(&std::fs::read(path)?)? {
            builder = builder.add_root_certificate(cert);
        }
    }
    let client = builder.build()?;
    println!("Synthetic test only. Hosted model {MODEL}");
    check(
        &client,
        "Portfolio",
        PortfolioExplanation {
            valuation: vec!["Test balance is 5 units.".into()],
            limitations: vec!["Test prices are unavailable.".into()],
        },
    )
    .await?;
    check(
        &client,
        "Opportunity",
        OpportunityExplanation {
            reasons: vec!["Test rate is 3%.".into()],
            risks: vec!["Rates can change.".into()],
            costs: vec!["Test fee is USD 1.".into()],
        },
    )
    .await
}
