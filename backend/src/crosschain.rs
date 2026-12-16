//! Cross-chain routing behind a provider trait. The only implementation is LI.FI's public
//! REST API (aggregates many bridges/DEXs). A route is a *quote with transaction data*;
//! nothing is "routed" until the user signs and a bridge status endpoint reports DONE.

use crate::{
    auth::AuthUser,
    error::{AppError, AppResult},
    networks,
    state::AppState,
    strategy,
    units::parse_u256,
};
use alloy::{
    primitives::{Address, U256},
    sol,
    sol_types::SolCall,
};
use async_trait::async_trait;
use axum::{
    extract::{Query, State},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use url::Url;

sol! { function approve(address spender, uint256 amount) external returns (bool); }

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
pub struct QuoteRequest {
    pub from_chain: u64,
    pub to_chain: u64,
    pub from_token: String,
    pub to_token: String,
    /// Amount in the input token's base units (decimal string).
    pub amount: String,
    pub slippage_bps: Option<u32>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Fee {
    pub name: String,
    pub amount_usd: Option<String>,
    pub token_symbol: Option<String>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct TxData {
    pub chain_id: u64,
    pub to: String,
    pub data: String,
    pub value_wei: String,
    pub gas_limit: Option<String>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Approval {
    pub token: String,
    pub spender: String,
    pub amount: String,
    /// Ready-to-prepare calldata for an EXACT-amount approve (never unlimited).
    pub approve_calldata: String,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Route {
    pub slippage_bps: u32,
    pub provider: &'static str,
    pub route: String,
    pub source_chain: u64,
    pub destination_chain: u64,
    pub input_token: String,
    pub output_token: String,
    pub amount: String,
    pub expected_output: String,
    pub minimum_output: String,
    pub fees: Vec<Fee>,
    pub estimated_gas_usd: Option<String>,
    pub estimated_duration_secs: Option<u64>,
    pub transaction: TxData,
    pub approval: Option<Approval>,
    pub risk_warnings: Vec<String>,
    /// ASAM treats quotes as stale after this instant, regardless of provider validity.
    pub expires_at: DateTime<Utc>,
    pub status: &'static str,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct BridgeStatus {
    /// pending | done | failed | not_found. Only `done` means funds arrived.
    pub status: &'static str,
    pub substatus: Option<String>,
    pub receiving_tx_hash: Option<String>,
}

#[async_trait]
pub trait RouteProvider: Send + Sync {
    async fn quote(&self, from_address: Address, req: &QuoteRequest, slippage_bps: u32) -> AppResult<Route>;
    async fn status(&self, tx_hash: &str, from_chain: u64, to_chain: u64) -> AppResult<BridgeStatus>;
}

pub struct LiFi {
    http: reqwest::Client,
    base: Url,
    api_key: Option<String>,
}
impl LiFi {
    pub fn new(http: reqwest::Client, base: Url, api_key: Option<String>) -> Self {
        Self { http, base, api_key }
    }
    fn get(&self, path: &str) -> AppResult<reqwest::RequestBuilder> {
        let url = self.base.join(path).map_err(|e| AppError::Internal(e.into()))?;
        let mut rb = self.http.get(url);
        if let Some(k) = &self.api_key {
            rb = rb.header("x-lifi-api-key", k);
        }
        Ok(rb)
    }
}

#[derive(Deserialize)]
struct LQuote {
    tool: Option<String>,
    estimate: LEstimate,
    #[serde(rename = "transactionRequest")]
    tx: Option<LTx>,
}
#[derive(Deserialize)]
struct LEstimate {
    #[serde(rename = "toAmount")]
    to_amount: String,
    #[serde(rename = "toAmountMin")]
    to_amount_min: String,
    #[serde(rename = "approvalAddress")]
    approval: Option<String>,
    #[serde(rename = "executionDuration")]
    duration: Option<serde_json::Number>,
    #[serde(rename = "feeCosts", default)]
    fees: Vec<LCost>,
    #[serde(rename = "gasCosts", default)]
    gas: Vec<LCost>,
}
#[derive(Deserialize)]
struct LCost {
    name: Option<String>,
    #[serde(rename = "amountUSD")]
    usd: Option<String>,
    token: Option<LToken>,
}
#[derive(Deserialize)]
struct LToken {
    symbol: Option<String>,
}
#[derive(Deserialize)]
struct LTx {
    to: String,
    data: String,
    value: Option<String>,
    #[serde(rename = "gasLimit")]
    gas_limit: Option<String>,
    #[serde(rename = "chainId")]
    chain_id: u64,
}
#[derive(Deserialize)]
struct LStatus {
    status: String,
    substatus: Option<String>,
    receiving: Option<LRecv>,
}
#[derive(Deserialize)]
struct LRecv {
    #[serde(rename = "txHash")]
    tx_hash: Option<String>,
}

fn hex_or_dec_to_u256(s: &str) -> Option<U256> {
    match s.strip_prefix("0x") {
        Some(h) => U256::from_str_radix(h, 16).ok(),
        None => U256::from_str_radix(s, 10).ok(),
    }
}

fn map_quote(q: LQuote, req: &QuoteRequest, amount: U256, now: DateTime<Utc>) -> AppResult<Route> {
    let tx = q.tx.ok_or_else(|| AppError::upstream("routing provider returned no transaction data"))?;
    if tx.chain_id != req.from_chain {
        return Err(AppError::upstream("routing provider returned a transaction for the wrong chain"));
    }
    // Never trust the provider blindly: the destination must be a well-formed address and calldata hex.
    Address::from_str(&tx.to).map_err(|_| AppError::upstream("routing provider returned an invalid contract address"))?;
    hex::decode(tx.data.trim_start_matches("0x")).map_err(|_| AppError::upstream("routing provider returned invalid calldata"))?;
    let value = hex_or_dec_to_u256(tx.value.as_deref().unwrap_or("0")).ok_or_else(|| AppError::upstream("invalid route value"))?;
    // Provider-supplied USD strings are summed as exact decimals; overflow means "unknown", never a panic.
    let gas_usd: Option<Decimal> = q.estimate.gas.iter().try_fold(Decimal::ZERO, |sum, g| {
        sum.checked_add(Decimal::from_str_exact(g.usd.as_deref()?).ok().filter(|d| !d.is_sign_negative())?)
    });

    let native = req.from_token.eq_ignore_ascii_case("0x0000000000000000000000000000000000000000");
    let approval = match (&q.estimate.approval, native) {
        (Some(spender), false) => {
            let sp = Address::from_str(spender).map_err(|_| AppError::upstream("invalid approval address"))?;
            let cd = approveCall { spender: sp, amount }.abi_encode();
            Some(Approval {
                token: req.from_token.clone(),
                spender: spender.clone(),
                amount: amount.to_string(),
                approve_calldata: format!("0x{}", hex::encode(cd)),
            })
        }
        _ => None,
    };
    Ok(Route {
 slippage_bps:req.slippage_bps.unwrap_or_default(),
        provider: "LI.FI",
        route: q.tool.unwrap_or_else(|| "unknown".into()),
        source_chain: req.from_chain, destination_chain: req.to_chain,
        input_token: req.from_token.clone(), output_token: req.to_token.clone(), amount: amount.to_string(),
        expected_output: q.estimate.to_amount, minimum_output: q.estimate.to_amount_min,
        fees: q.estimate.fees.into_iter().map(|f| Fee { name: f.name.unwrap_or_else(|| "fee".into()), amount_usd: f.usd, token_symbol: f.token.and_then(|t| t.symbol) }).collect(),
        estimated_gas_usd: gas_usd.filter(|g| *g > Decimal::ZERO).map(|g| format!("{g:.2}")),
        estimated_duration_secs: q.estimate.duration.and_then(crate::defi::llama::number_to_decimal).and_then(|d|u64::try_from(d.trunc()).ok()),
        transaction: TxData { chain_id: tx.chain_id, to: tx.to, data: tx.data, value_wei: value.to_string(), gas_limit: tx.gas_limit },
        approval,
        risk_warnings: vec![
            "Bridges add smart-contract and liquidity risk beyond the destination protocol; funds can be delayed or lost if a bridge is exploited.".into(),
            "Funds have NOT moved. They only move after you sign, and arrival is confirmed only when the bridge status reports done.".into(),
        ],
        expires_at: now + Duration::seconds(60),
        status: "quoted",
    })
}

/// Basis points -> decimal fraction string ("50" bps -> "0.005"), exactly, without floats.
fn slippage_fraction(bps: u32) -> String {
    (Decimal::from(bps) / Decimal::from(10_000u32)).normalize().to_string()
}

#[async_trait]
impl RouteProvider for LiFi {
    async fn quote(&self, from_address: Address, req: &QuoteRequest, slippage_bps: u32) -> AppResult<Route> {
        let amount = parse_u256(&req.amount).map_err(|e| AppError::bad_request(format!("amount {e}")))?;
        if amount.is_zero() {
            return Err(AppError::bad_request("amount must be greater than zero"));
        }
        let slippage = slippage_fraction(slippage_bps); // LI.FI expects a fraction, e.g. 0.005
        let rb = self.get("v1/quote")?.query(&[
            ("fromChain", req.from_chain.to_string()),
            ("toChain", req.to_chain.to_string()),
            ("fromToken", req.from_token.clone()),
            ("toToken", req.to_token.clone()),
            ("fromAmount", amount.to_string()),
            ("fromAddress", format!("{from_address:#x}")),
            ("slippage", slippage),
        ]);
        let resp = rb.send().await.map_err(|e| {
            tracing::warn!(error=%e.without_url(), "lifi quote request failed");
            AppError::upstream("routing provider unreachable")
        })?;
        let status = resp.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(AppError::upstream("routing provider rate limit reached; try again shortly"));
        }
        if status.is_client_error() {
            tracing::info!(%status, "lifi rejected quote");
            return Err(AppError::bad_request("no route found for these parameters"));
        }
        if !status.is_success() {
            return Err(AppError::upstream(format!("routing provider error ({status})")));
        }
        let q: LQuote = resp.json().await.map_err(|_| AppError::upstream("routing provider returned an unexpected format"))?;
        map_quote(q, req, amount, Utc::now())
    }

    async fn status(&self, tx_hash: &str, from_chain: u64, to_chain: u64) -> AppResult<BridgeStatus> {
        let resp = self
            .get("v1/status")?
            .query(&[("txHash", tx_hash.to_string()), ("fromChain", from_chain.to_string()), ("toChain", to_chain.to_string())])
            .send()
            .await
            .map_err(|_| AppError::upstream("routing provider unreachable"))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND || resp.status() == reqwest::StatusCode::BAD_REQUEST {
            return Ok(BridgeStatus { status: "not_found", substatus: None, receiving_tx_hash: None });
        }
        if !resp.status().is_success() {
            return Err(AppError::upstream("routing provider error"));
        }
        let s: LStatus = resp.json().await.map_err(|_| AppError::upstream("routing provider returned an unexpected format"))?;
        Ok(BridgeStatus {
            status: match s.status.as_str() {
                "DONE" => "done",
                "FAILED" | "INVALID" => "failed",
                "NOT_FOUND" => "not_found",
                _ => "pending",
            },
            substatus: s.substatus,
            receiving_tx_hash: s.receiving.and_then(|r| r.tx_hash),
        })
    }
}

#[utoipa::path(post, path = "/api/cross-chain/quote", request_body = QuoteRequest, responses((status = 200, body = Route)))]
pub async fn quote(State(st): State<AppState>, user: AuthUser, Json(req): Json<QuoteRequest>) -> AppResult<Json<Route>> {
    Ok(Json(get_quote(&st, &user, req).await?))
}

/// Shared by the HTTP handler and the Cross-Chain agent.
pub async fn get_quote(st: &AppState, user: &AuthUser, req: QuoteRequest) -> AppResult<Route> {
    let settings = strategy::load(st, user.id).await?;
    if settings.emergency_paused {
        return Err(AppError::forbidden("emergency pause is active"));
    }
    for c in [req.from_chain, req.to_chain] {
        st.chains.get(c).map_err(|_| AppError::bad_request(format!("chain {c} is not enabled on this server")))?;
        networks::by_chain_id(c).ok_or_else(|| AppError::bad_request("unknown chain"))?;
        if !settings.allowed_chains.is_empty() && !settings.allowed_chains.contains(&c) {
            return Err(AppError::forbidden(format!("chain {c} is not in your allowed chains")));
        }
    }
    if req.from_chain == req.to_chain {
        return Err(AppError::bad_request("source and destination chains must differ"));
    }
    let kinds = (networks::by_chain_id(req.from_chain).map(|n| n.kind), networks::by_chain_id(req.to_chain).map(|n| n.kind));
    if kinds.0 != kinds.1 {
        return Err(AppError::bad_request("cannot route between a testnet and a mainnet"));
    }
    for t in [&req.from_token, &req.to_token] {
        Address::from_str(t)
            .map_err(|_| AppError::bad_request("token must be a 0x address (use the zero address for the native asset)"))?;
    }
    let slippage = req.slippage_bps.unwrap_or(settings.max_slippage_bps);
    if slippage > settings.max_slippage_bps {
        return Err(AppError::forbidden(format!(
            "requested slippage {slippage} bps exceeds your limit of {} bps",
            settings.max_slippage_bps
        )));
    }

    let provider = LiFi::new(st.http.clone(), st.cfg.lifi_api_url.clone(), st.cfg.lifi_api_key.clone());
    let mut route = provider.quote(user.address(), &req, slippage).await?;
    route.slippage_bps = slippage;
    let c = st.chains.get(req.from_chain)?;
    let router = std::env::var(format!("LIFI_ROUTER_{}", req.from_chain))
        .ok()
        .and_then(|v| v.parse::<Address>().ok())
        .filter(|a| !a.is_zero())
        .ok_or_else(|| AppError::forbidden("no verified LI.FI router configured"))?;
    use alloy::providers::Provider;
    if route.transaction.to.parse() != Ok(router)
        || route.approval.as_ref().is_some_and(|a| a.spender.parse() != Ok(router))
        || crate::chain::rpc("router code", c.provider().get_code_at(router)).await?.is_empty()
    {
        return Err(AppError::forbidden("unverified bridge contract or spender"));
    }
    let native = req.from_token.parse() == Ok(Address::ZERO);
    let value = parse_u256(&route.transaction.value_wei).map_err(AppError::bad_request)?;
    if value != if native { parse_u256(&req.amount).map_err(AppError::bad_request)? } else { U256::ZERO }
        || parse_u256(&route.minimum_output).is_err()
        || route.minimum_output.parse::<U256>().is_ok_and(|v| v.is_zero())
    {
        return Err(AppError::forbidden("unsafe bridge value or minimum output"));
    }
    let bytes = hex::decode(route.transaction.data.trim_start_matches("0x")).map_err(|_| AppError::upstream("invalid data"))?;
    if bytes.len() < 4 {
        return Err(AppError::upstream("missing bridge function"));
    }
    if let Some(a) = &route.approval {
        let token = Address::from_str(&a.token).map_err(|_| AppError::bad_request("invalid token"))?;
        let approval = hex::decode(a.approve_calldata.trim_start_matches("0x")).map_err(|_| AppError::bad_request("invalid approval"))?;
        if c.erc20_balance(token, user.address()).await? < parse_u256(&a.amount).map_err(AppError::bad_request)? {
            return Err(AppError::bad_request("insufficient balance"));
        }
        crate::transactions::register(st, user.id, req.from_chain, token, &approval, U256::ZERO, route.expires_at).await?;
    }
    crate::transactions::register(st, user.id, req.from_chain, router, &bytes, value, route.expires_at).await?;
    sqlx::query("INSERT INTO bridge_quotes(user_id,source,destination,target,calldata,amount,expires_at) VALUES($1,$2,$3,$4,$5,$6::text::numeric,$7)").bind(user.id).bind(req.from_chain as i64).bind(req.to_chain as i64).bind(format!("{router:#x}")).bind(bytes).bind(value.to_string()).bind(route.expires_at).execute(&st.db).await?;
    if kinds.0 == Some(networks::NetworkKind::Testnet) {
        route.risk_warnings.insert(0, "LI.FI supports few or no testnet routes; this is a testnet quote.".into());
    }
    st.audit(Some(user.id), "crosschain.quote", serde_json::json!({ "from": req.from_chain, "to": req.to_chain, "route": route.route }))
        .await?;
    Ok(route)
}

#[derive(Deserialize)]
pub struct StatusQuery {
    tx_hash: String,
    from_chain: u64,
    to_chain: u64,
}

#[utoipa::path(get, path = "/api/cross-chain/status", responses((status = 200, body = BridgeStatus)))]
pub async fn status(State(st): State<AppState>, user: AuthUser, Query(q): Query<StatusQuery>) -> AppResult<Json<BridgeStatus>> {
    let row:Option<(String,i64,Option<String>)>=sqlx::query_as("SELECT b.state,b.destination,b.receiving_hash FROM transactions t JOIN bridges b ON t.id=b.source_id WHERE t.user_id=$1 AND t.tx_hash=$2 AND t.chain_id=$3").bind(user.id).bind(q.tx_hash.to_lowercase()).bind(q.from_chain as i64).fetch_optional(&st.db).await?;
    let Some((state, dest, receiving_tx_hash)) = row else {
        let status: Option<String> = sqlx::query_scalar("SELECT status FROM transactions WHERE user_id=$1 AND tx_hash=$2 AND chain_id=$3")
            .bind(user.id)
            .bind(q.tx_hash.to_lowercase())
            .bind(q.from_chain as i64)
            .fetch_optional(&st.db)
            .await?;
        let state = match status.as_deref() {
            Some("submitted") => "pending",
            Some("reverted" | "dropped") => "failed",
            _ => return Err(AppError::not_found("no tracked source bridge")),
        };
        return Ok(Json(BridgeStatus { status: state, substatus: status, receiving_tx_hash: None }));
    };
    if dest != q.to_chain as i64 {
        return Err(AppError::bad_request("wrong destination chain"));
    }
    if state != "pending" {
        return Ok(Json(BridgeStatus { status: if state == "done" { "done" } else { "failed" }, substatus: None, receiving_tx_hash }));
    }
    Ok(Json(poll(&st, user.id, user.address(), &q.tx_hash.to_lowercase(), q.from_chain, q.to_chain).await?))
}
pub async fn poll(st: &AppState, uid: uuid::Uuid, owner: Address, hash: &str, source: u64, dest: u64) -> AppResult<BridgeStatus> {
    let provider = LiFi::new(st.http.clone(), st.cfg.lifi_api_url.clone(), st.cfg.lifi_api_key.clone());
    let mut result = provider.status(hash, source, dest).await?;
    if result.status == "done" {
        let chain = st.chains.get(dest)?;
        result.status = match result.receiving_tx_hash.as_deref().and_then(|v| v.parse().ok()) {
            Some(h) if result.substatus.as_deref() == Some("COMPLETED") => match chain.receipt(h).await? {
                Some(r) if !r.success => "failed",
                Some(r) if r.confirmations >= chain.info.confirmations => "done",
                _ => "pending",
            },
            _ if result.substatus.as_deref() == Some("REFUNDED") => "failed",
            _ => "pending",
        };
    }
    if result.status == "not_found" {
        result.status = "pending";
    }
    let mut tx = st.db.begin().await?;
    let changed=sqlx::query("UPDATE bridges b SET state=$1,receiving_hash=$2 FROM transactions t WHERE b.source_id=t.id AND b.user_id=$3 AND t.tx_hash=$4 AND b.state='pending' AND (b.state<>$1 OR b.receiving_hash IS DISTINCT FROM $2)").bind(result.status).bind(&result.receiving_tx_hash).bind(uid).bind(hash).execute(&mut *tx).await?.rows_affected();
    if changed > 0 && result.status == "done" {
        crate::portfolio::refresh(st, uid, owner, dest, true).await?;
    }
    tx.commit().await?;
    Ok(result)
}
pub async fn sweep(st: &AppState) -> AppResult<()> {
    sqlx::query("DELETE FROM planned_calls WHERE expires_at<now()").execute(&st.db).await?;
    sqlx::query("DELETE FROM bridge_quotes WHERE expires_at<now()-interval '7 days'").execute(&st.db).await?;
    let rows:Vec<(uuid::Uuid,String,String,i64,i64)>=sqlx::query_as("SELECT b.user_id,u.address,t.tx_hash,t.chain_id,b.destination FROM bridges b JOIN users u ON b.user_id=u.id JOIN transactions t ON t.id=b.source_id WHERE b.state='pending' ORDER BY random() LIMIT 30").fetch_all(&st.db).await?;
    for (uid, addr, hash, from, to) in rows {
        if let Ok(owner) = addr.parse() {
            if let Err(e) = poll(st, uid, owner, &hash, from as u64, to as u64).await {
                tracing::warn!(%e,"bridge lookup failed");
            }
        }
    }
    Ok(())
}

pub fn router() -> Router<AppState> {
    Router::new().route("/quote", post(quote)).route("/status", get(status))
}

#[cfg(test)]
mod tests {
    #[test]
    fn slippage_fraction_is_exact() {
        assert_eq!(slippage_fraction(50), "0.005");
        assert_eq!(slippage_fraction(100), "0.01");
        assert_eq!(slippage_fraction(1), "0.0001");
        assert_eq!(slippage_fraction(10_000), "1");
    }

    use super::*;
    use wiremock::{
        matchers::{method, path, query_param},
        Mock, MockServer, ResponseTemplate,
    };

    fn req() -> QuoteRequest {
        QuoteRequest {
            from_chain: 8453,
            to_chain: 42161,
            from_token: "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913".into(),
            to_token: "0xaf88d065e77c8cc2239327c5edb3a432268e5831".into(),
            amount: "1000000".into(),
            slippage_bps: Some(50),
        }
    }

    const QUOTE: &str = r#"{"tool":"across","estimate":{"toAmount":"990000","toAmountMin":"985000","approvalAddress":"0x1111111111111111111111111111111111111111","executionDuration":12.5,
      "feeCosts":[{"name":"Bridge fee","amountUSD":"0.42","token":{"symbol":"USDC"}}],"gasCosts":[{"amountUSD":"0.05"},{"amountUSD":"0.10"}]},
      "transactionRequest":{"to":"0x2222222222222222222222222222222222222222","data":"0xdeadbeef","value":"0x0","gasLimit":"0x30d40","chainId":8453}}"#;

    #[tokio::test]
    async fn quote_maps_fields_and_builds_exact_approval() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/quote"))
            .and(query_param("fromChain", "8453"))
            .and(query_param("slippage", "0.005"))
            .respond_with(ResponseTemplate::new(200).set_body_string(QUOTE))
            .mount(&server)
            .await;
        let p = LiFi::new(reqwest::Client::new(), Url::parse(&server.uri()).unwrap(), None);
        let r = p.quote(Address::repeat_byte(7), &req(), 50).await.unwrap();
        assert_eq!((r.route.as_str(), r.status), ("across", "quoted"));
        assert_eq!(r.minimum_output, "985000");
        assert_eq!(r.estimated_gas_usd.as_deref(), Some("0.15"));
        assert_eq!(r.transaction.chain_id, 8453);
        let a = r.approval.unwrap();
        assert_eq!(a.amount, "1000000"); // exact, never unlimited
        assert!(a.approve_calldata.starts_with("0x095ea7b3"));
        assert_eq!(
            super::super::transactions::approval_amount(&hex::decode(&a.approve_calldata[2..]).unwrap()),
            Some(U256::from(1_000_000u32))
        );
    }
    #[tokio::test]
    async fn rejects_wrong_chain_or_garbage_from_provider() {
        let q: LQuote = serde_json::from_str(&QUOTE.replace("\"chainId\":8453", "\"chainId\":1")).unwrap();
        assert!(map_quote(q, &req(), U256::from(1u8), Utc::now()).is_err());
        let q: LQuote = serde_json::from_str(&QUOTE.replace("0x2222222222222222222222222222222222222222", "nope")).unwrap();
        assert!(map_quote(q, &req(), U256::from(1u8), Utc::now()).is_err());
        let q: LQuote = serde_json::from_str(&QUOTE.replace("0xdeadbeef", "0xzz")).unwrap();
        assert!(map_quote(q, &req(), U256::from(1u8), Utc::now()).is_err());
    }
    #[tokio::test]
    async fn status_only_done_means_done() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/status"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"status":"PENDING","substatus":"WAIT_DESTINATION_TRANSACTION"}"#))
            .mount(&server)
            .await;
        let p = LiFi::new(reqwest::Client::new(), Url::parse(&server.uri()).unwrap(), None);
        let s = p.status("0xabc", 8453, 42161).await.unwrap();
        assert_eq!(s.status, "pending");
    }
    #[tokio::test]
    async fn no_route_is_a_clean_client_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/quote"))
            .respond_with(ResponseTemplate::new(404).set_body_string(r#"{"message":"No available quotes"}"#))
            .mount(&server)
            .await;
        let p = LiFi::new(reqwest::Client::new(), Url::parse(&server.uri()).unwrap(), None);
        assert!(matches!(p.quote(Address::ZERO, &req(), 50).await, Err(AppError::BadRequest(_))));
    }
}
