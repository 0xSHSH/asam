//! Test harness: a throwaway PostgreSQL database per test + a real local chain (anvil).
//! Nothing here is mocked at the chain/DB layer: the app talks to real JSON-RPC and real SQL.
#![allow(dead_code, clippy::zombie_processes)] // Anvil child is killed and waited in Drop

use alloy::{
    network::{EthereumWallet, TransactionBuilder},
    primitives::{Address, U256},
    providers::{Provider, ProviderBuilder},
    rpc::types::TransactionRequest,
    signers::{local::PrivateKeySigner, SignerSync},
};
use asam_backend::{api, chain::ChainRegistry, config::Config, state::AppState, MIGRATOR};
use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::{postgres::PgPoolOptions, Connection, PgConnection};
use std::{
    process::{Child, Command, Stdio},
    time::Duration,
};
use tower::ServiceExt;

pub const ORIGIN: &str = "http://localhost:3000";

pub struct Anvil {
    child: Child,
    pub url: String,
    pub chain_id: u64,
}
impl Drop for Anvil {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Anvil {
    pub async fn start(chain_id: u64) -> Anvil {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let bin = std::env::var("ANVIL_BIN").unwrap_or_else(|_| "anvil".into());
        let child = Command::new(&bin)
            .args(["--port", &port.to_string(), "--chain-id", &chain_id.to_string(), "--silent"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("cannot start `{bin}` ({e}). Install Foundry (https://getfoundry.sh) or set ANVIL_BIN."));
        let url = format!("http://127.0.0.1:{port}");
        let client = reqwest::Client::new();
        for _ in 0..100 {
            if client.post(&url).json(&serde_json::json!({"jsonrpc":"2.0","id":1,"method":"eth_chainId","params":[]})).send().await.is_ok()
            {
                return Anvil { child, url, chain_id };
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("anvil did not start");
    }
    pub fn provider(&self) -> impl Provider + Clone {
        ProviderBuilder::new().connect_http(self.url.parse().unwrap())
    }
    pub async fn fund(&self, who: Address, wei: U256) {
        let _: () = self.provider().raw_request("anvil_setBalance".into(), (who, wei)).await.unwrap();
    }
}

pub fn db_admin_url() -> String {
    std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://asam:asam@localhost:5432/asam".into())
}

pub async fn fresh_db() -> (String, sqlx::PgPool) {
    let admin = db_admin_url();
    let name = format!("asam_test_{}", uuid::Uuid::new_v4().simple());
    let mut c = PgConnection::connect(&admin).await.expect("PostgreSQL must be running (see README)");
    sqlx::query(&format!("CREATE DATABASE {name}")).execute(&mut c).await.unwrap();
    let url = admin.rsplit_once('/').map(|(base, _)| format!("{base}/{name}")).unwrap();
    let pool = PgPoolOptions::new().max_connections(5).connect(&url).await.unwrap();
    MIGRATOR.run(&pool).await.expect("migrations apply cleanly");
    (url, pool)
}

pub struct TestApp {
    pub router: Router,
    pub state: AppState,
    pub db_url: String,
}

pub async fn app_with(anvil: &Anvil, extra: &[(&str, String)]) -> TestApp {
    let (db_url, pool) = fresh_db().await;
    let mut vars: Vec<(String, String)> = vec![
        ("DATABASE_URL".into(), db_url.clone()),
        ("APP_ENV".into(), "test".into()),
        ("PUBLIC_ORIGIN".into(), ORIGIN.into()),
        (format!("RPC_URL_{}", anvil.chain_id), anvil.url.clone()),
        ("ENABLE_MAINNET".into(), "true".into()),
        ("TX_PREPARE_TTL_SECS".into(), "600".into()),
    ];
    for (k, v) in extra {
        vars.push((k.to_string(), v.clone()));
    }
    let cfg = Config::from_lookup(|k| vars.iter().rev().find(|(a, _)| a == k).map(|(_, v)| v.clone())).unwrap();
    let chains = ChainRegistry::from_config(&cfg);
    let state = AppState::new(cfg, pool, chains);
    TestApp { router: api::build_router(state.clone(), false), state, db_url }
}

/// Minimal cookie-aware client driving the real router.
pub struct Client {
    router: Router,
    cookie: Option<String>,
}
impl Client {
    pub fn new(app: &TestApp) -> Self {
        Self { router: app.router.clone(), cookie: None }
    }
    pub async fn send(&mut self, method: Method, path: &str, body: Option<Value>, origin: Option<&str>) -> (StatusCode, Value) {
        let mut b = Request::builder().method(method).uri(path);
        if let Some(o) = origin {
            b = b.header(header::ORIGIN, o);
        }
        if let Some(c) = &self.cookie {
            b = b.header(header::COOKIE, c);
        }
        let req = match body {
            Some(v) => b.header(header::CONTENT_TYPE, "application/json").body(Body::from(v.to_string())).unwrap(),
            None => b.body(Body::empty()).unwrap(),
        };
        let resp = self.router.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        if let Some(sc) = resp.headers().get(header::SET_COOKIE).and_then(|v| v.to_str().ok()) {
            let pair = sc.split(';').next().unwrap().to_string();
            self.cookie = if sc.contains("Max-Age=0") || pair.ends_with('=') { None } else { Some(pair) };
        }
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
    pub async fn get(&mut self, path: &str) -> (StatusCode, Value) {
        self.send(Method::GET, path, None, None).await
    }
    pub async fn post(&mut self, path: &str, body: Value) -> (StatusCode, Value) {
        self.send(Method::POST, path, Some(body), Some(ORIGIN)).await
    }
    pub async fn put(&mut self, path: &str, body: Value) -> (StatusCode, Value) {
        self.send(Method::PUT, path, Some(body), Some(ORIGIN)).await
    }
    pub fn cookie(&self) -> Option<&String> {
        self.cookie.as_ref()
    }
    pub fn set_cookie(&mut self, c: &str) {
        self.cookie = Some(c.to_string());
    }
}

pub fn siwe_message(address: &Address, nonce: &str, domain: &str, uri: &str, chain_id: u64) -> String {
    format!("{domain} wants you to sign in with your Ethereum account:\n{address}\n\nSign in to ASAM\n\nURI: {uri}\nVersion: 1\nChain ID: {chain_id}\nNonce: {nonce}\nIssued At: {}",
        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

/// Full SIWE login with a fresh wallet; returns the signer.
pub async fn login(c: &mut Client, signer: &PrivateKeySigner, chain_id: u64) -> (StatusCode, Value) {
    let (_, n) = c.get("/api/auth/nonce").await;
    let msg =
        siwe_message(&signer.address(), n["nonce"].as_str().unwrap(), n["domain"].as_str().unwrap(), n["uri"].as_str().unwrap(), chain_id);
    let sig = signer.sign_message_sync(msg.as_bytes()).unwrap();
    c.post("/api/auth/verify", serde_json::json!({ "message": msg, "signature": format!("0x{}", hex::encode(sig.as_bytes())) })).await
}

/// Knobs for building deliberately unusual (hostile or sloppy) wallet transactions in tests.
#[derive(Clone, Copy)]
pub struct Tweaks {
    /// Added to the account's current nonce.
    pub nonce_ahead: u64,
    /// Multiplies the estimated max fee per gas.
    pub fee_multiplier: u128,
    /// Build a legacy (type 0) transaction instead of EIP-1559.
    pub legacy: bool,
}

impl Default for Tweaks {
    fn default() -> Self {
        Tweaks { nonce_ahead: 0, fee_multiplier: 1, legacy: false }
    }
}

/// Build + sign an EIP-1559 transfer exactly like a wallet would.
pub async fn signed_transfer(anvil: &Anvil, signer: &PrivateKeySigner, to: Address, value: U256, data: Vec<u8>, gas: u64) -> String {
    signed_transfer_with(anvil, signer, to, value, data, gas, Tweaks::default()).await
}

pub async fn signed_transfer_with(
    anvil: &Anvil,
    signer: &PrivateKeySigner,
    to: Address,
    value: U256,
    data: Vec<u8>,
    gas: u64,
    t: Tweaks,
) -> String {
    use alloy::eips::Encodable2718;
    let p = anvil.provider();
    let nonce = p.get_transaction_count(signer.address()).await.unwrap() + t.nonce_ahead;
    let fees = p.estimate_eip1559_fees().await.unwrap();
    let mut req = TransactionRequest::default()
        .with_from(signer.address())
        .with_to(to)
        .with_value(value)
        .with_input(data)
        .with_nonce(nonce)
        .with_chain_id(anvil.chain_id)
        .with_gas_limit(gas);
    req = if t.legacy {
        req.with_gas_price(fees.max_fee_per_gas * t.fee_multiplier)
    } else {
        req.with_max_fee_per_gas(fees.max_fee_per_gas * t.fee_multiplier).with_max_priority_fee_per_gas(fees.max_priority_fee_per_gas)
    };
    let env = req.build(&EthereumWallet::from(signer.clone())).await.unwrap();
    format!("0x{}", hex::encode(env.encoded_2718()))
}
