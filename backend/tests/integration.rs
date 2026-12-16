mod common;
use alloy::{
    primitives::{address, Address, U256},
    providers::Provider,
    signers::local::PrivateKeySigner,
};
use axum::http::{Method, StatusCode};
use common::*;
use serde_json::json;

fn eth(n: u64) -> U256 {
    U256::from(n) * U256::from(10u8).pow(U256::from(18u8))
}

#[tokio::test]
async fn siwe_login_session_replay_and_csrf() {
    let anvil = Anvil::start(31337).await;
    let app = app_with(&anvil, &[]).await;
    let mut c = Client::new(&app);
    let wallet = PrivateKeySigner::random();

    // unauthenticated access is rejected
    assert_eq!(c.get("/api/auth/me").await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(c.get("/api/portfolio?chain_id=31337").await.0, StatusCode::UNAUTHORIZED);

    // happy path
    let (st, body) = login(&mut c, &wallet, 31337).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["address"], format!("{:#x}", wallet.address()));
    let cookie = c.cookie().unwrap().clone();
    assert!(cookie.starts_with("asam_session="));
    let (st, me) = c.get("/api/auth/me").await;
    assert_eq!((st, me["address"].as_str().unwrap()), (StatusCode::OK, format!("{:#x}", wallet.address()).as_str()));

    // session token is not stored in plaintext
    let token = cookie.trim_start_matches("asam_session=");
    // Neither the raw token nor its hex form may appear in the table: only a hash is stored.
    let leaked: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE token_hash = $1 OR encode(token_hash, 'hex') = $2")
        .bind(token.as_bytes().to_vec())
        .bind(token)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(stored, 1, "the login created exactly one session row");
    assert_eq!(leaked, 0);

    // replay: same signed message a second time must fail (nonce is single use)
    let mut c2 = Client::new(&app);
    let (_, n) = c2.get("/api/auth/nonce").await;
    let msg =
        siwe_message(&wallet.address(), n["nonce"].as_str().unwrap(), n["domain"].as_str().unwrap(), n["uri"].as_str().unwrap(), 31337);
    let sig = format!("0x{}", hex::encode(alloy::signers::SignerSync::sign_message_sync(&wallet, msg.as_bytes()).unwrap().as_bytes()));
    assert_eq!(c2.post("/api/auth/verify", json!({"message": msg, "signature": sig})).await.0, StatusCode::OK);
    let mut c3 = Client::new(&app);
    assert_eq!(c3.post("/api/auth/verify", json!({"message": msg, "signature": sig})).await.0, StatusCode::UNAUTHORIZED);

    // signature by a different wallet than the one named in the message
    let attacker = PrivateKeySigner::random();
    let (_, n) = c3.get("/api/auth/nonce").await;
    let msg =
        siwe_message(&wallet.address(), n["nonce"].as_str().unwrap(), n["domain"].as_str().unwrap(), n["uri"].as_str().unwrap(), 31337);
    let forged = format!("0x{}", hex::encode(alloy::signers::SignerSync::sign_message_sync(&attacker, msg.as_bytes()).unwrap().as_bytes()));
    assert_eq!(c3.post("/api/auth/verify", json!({"message": msg, "signature": forged})).await.0, StatusCode::UNAUTHORIZED);

    // phishing: message for another domain
    let (_, n) = c3.get("/api/auth/nonce").await;
    let msg = siwe_message(&wallet.address(), n["nonce"].as_str().unwrap(), "evil.example", "https://evil.example", 31337);
    let sig = format!("0x{}", hex::encode(alloy::signers::SignerSync::sign_message_sync(&wallet, msg.as_bytes()).unwrap().as_bytes()));
    assert_eq!(c3.post("/api/auth/verify", json!({"message": msg, "signature": sig})).await.0, StatusCode::BAD_REQUEST);

    // CSRF: state-changing request without / with a foreign Origin is rejected even with a valid cookie
    let (st, _) = c.send(Method::PUT, "/api/strategy", Some(json!({})), None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = c.send(Method::POST, "/api/strategy/pause", Some(json!({"paused": true})), Some("https://evil.example")).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // logout revokes the session server-side
    assert_eq!(c.post("/api/auth/logout", json!({})).await.0, StatusCode::NO_CONTENT);
    let mut stale = Client::new(&app);
    stale.set_cookie(&cookie);
    assert_eq!(stale.get("/api/auth/me").await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn full_transaction_journey_on_a_real_chain() {
    let anvil = Anvil::start(31337).await;
    let app = app_with(&anvil, &[]).await;
    let mut c = Client::new(&app);
    let wallet = PrivateKeySigner::random();
    anvil.fund(wallet.address(), eth(10)).await;
    assert_eq!(login(&mut c, &wallet, 31337).await.0, StatusCode::OK);

    // networks are labelled
    let (_, nets) = c.get("/api/networks").await;
    let local = nets.as_array().unwrap().iter().find(|n| n["chain_id"] == 31337).unwrap();
    assert_eq!((local["enabled"].as_bool(), local["environment_label"].as_str()), (Some(true), Some("TESTNET")));

    // portfolio reads the real balance, and refuses to invent a USD value on a chain with no prices
    let (st, p) = c.get(&format!("/api/portfolio?chain_id={}", anvil.chain_id)).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["holdings"][0]["raw_balance"], eth(10).to_string());
    assert_eq!(p["holdings"][0]["balance"], "10");
    assert!(p["total_usd"].is_null());
    assert_eq!(p["environment"], "testnet");

    // prepare: simulated, risk-checked, labelled; NOT executed
    let recipient: Address = address!("00000000000000000000000000000000000000aa");
    let value = eth(1) / U256::from(10u8);
    let (st, prep) = c
        .post(
            "/api/transactions/prepare",
            json!({ "chain_id": 31337, "to": format!("{recipient:#x}"), "value_wei": value.to_string(), "label": "Send 0.1 ETH" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{prep}");
    assert_eq!(prep["environment"], "TESTNET");
    assert_eq!(prep["simulation"]["success"], true);
    assert_eq!(prep["blocked"], false);
    let id = prep["id"].as_str().unwrap().to_string();
    let gas = prep["request"]["gas_limit"].as_u64().unwrap();
    assert!(gas >= 21_000);
    assert_eq!(anvil.provider().get_balance(recipient).await.unwrap(), U256::ZERO, "prepare must not move funds");

    // submitting a transaction that differs from what was prepared is rejected (manipulation protection)
    let tampered = signed_transfer(&anvil, &wallet, recipient, value * U256::from(5u8), vec![], gas).await;
    let (st, body) = c.post(&format!("/api/transactions/{id}/submit"), json!({ "signed_tx": tampered })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(anvil.provider().get_balance(recipient).await.unwrap(), U256::ZERO, "tampered tx must not be relayed");

    // someone else's signature is rejected too
    let other = PrivateKeySigner::random();
    anvil.fund(other.address(), eth(1)).await;
    let wrong_signer = signed_transfer(&anvil, &other, recipient, value, vec![], gas).await;
    assert_eq!(c.post(&format!("/api/transactions/{id}/submit"), json!({ "signed_tx": wrong_signer })).await.0, StatusCode::BAD_REQUEST);

    // the real one
    let good = signed_transfer(&anvil, &wallet, recipient, value, vec![], gas).await;
    let (st, sub) = c.post(&format!("/api/transactions/{id}/submit"), json!({ "signed_tx": good })).await;
    assert_eq!(st, StatusCode::OK, "{sub}");
    assert_eq!(sub["status"], "submitted"); // submitted, not confirmed, until a receipt exists
    let hash = sub["tx_hash"].as_str().unwrap().to_string();

    // double submit is a conflict
    assert_eq!(c.post(&format!("/api/transactions/{id}/submit"), json!({ "tx_hash": hash })).await.0, StatusCode::CONFLICT);

    // monitor sees the receipt and only then marks it confirmed
    let changed = asam_backend::transactions::monitor_once(&app.state).await.unwrap();
    assert_eq!(changed, 1);
    let (_, t) = c.get(&format!("/api/transactions/{id}")).await;
    assert_eq!(t["status"], "confirmed");
    assert_eq!(t["tx_hash"], hash);
    assert!(t["gas_used"].as_i64().unwrap() >= 21_000);
    assert_eq!(anvil.provider().get_balance(recipient).await.unwrap(), value);

    // list + audit trail reflect every step
    let (_, list) = c.get("/api/transactions").await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let (_, act) = c.get("/api/activity").await;
    let kinds: Vec<_> = act.as_array().unwrap().iter().map(|a| a["event_type"].as_str().unwrap().to_string()).collect();
    for k in ["auth.login", "tx.prepared", "tx.submitted", "tx.confirmed"] {
        assert!(kinds.contains(&k.to_string()), "missing {k} in {kinds:?}");
    }

    // portfolio snapshot recorded for history
    let (_, hist) = c.get(&format!("/api/portfolio/history?chain_id={}", anvil.chain_id)).await;
    assert_eq!(hist.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn wallet_reported_hash_flow_and_revert_detection() {
    let anvil = Anvil::start(31337).await;
    let app = app_with(&anvil, &[]).await;
    let mut c = Client::new(&app);
    let wallet = PrivateKeySigner::random();
    anvil.fund(wallet.address(), eth(5)).await;
    login(&mut c, &wallet, 31337).await;
    let to = address!("00000000000000000000000000000000000000bb");

    let (_, prep) = c
        .post("/api/transactions/prepare", json!({ "chain_id": 31337, "to": format!("{to:#x}"), "value_wei": "1000", "label": "dust" }))
        .await;
    let id = prep["id"].as_str().unwrap();
    // unknown hash → not visible yet (409), nothing recorded
    let (st, _) = c.post(&format!("/api/transactions/{id}/submit"), json!({ "tx_hash": format!("0x{}", "ab".repeat(32)) })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    // exactly one of the two fields is required
    assert_eq!(c.post(&format!("/api/transactions/{id}/submit"), json!({})).await.0, StatusCode::BAD_REQUEST);

    // the browser-wallet path: wallet broadcasts itself, ASAM verifies the hash on-chain
    let raw = signed_transfer(&anvil, &wallet, to, U256::from(1000u32), vec![], prep["request"]["gas_limit"].as_u64().unwrap()).await;
    let h: String = anvil.provider().raw_request("eth_sendRawTransaction".into(), (raw,)).await.unwrap();
    let (st, sub) = c.post(&format!("/api/transactions/{id}/submit"), json!({ "tx_hash": h })).await;
    assert_eq!(st, StatusCode::OK, "{sub}");
    asam_backend::transactions::monitor_once(&app.state).await.unwrap();
    assert_eq!(c.get(&format!("/api/transactions/{id}")).await.1["status"], "confirmed");

    // a hash that belongs to a different transaction than prepared is rejected
    let (_, prep2) = c
        .post("/api/transactions/prepare", json!({ "chain_id": 31337, "to": format!("{to:#x}"), "value_wei": "2000", "label": "dust2" }))
        .await;
    let id2 = prep2["id"].as_str().unwrap();
    let (st, _) = c.post(&format!("/api/transactions/{id2}/submit"), json!({ "tx_hash": h })).await;
    assert!(st == StatusCode::BAD_REQUEST || st == StatusCode::CONFLICT, "{st}");
}

#[tokio::test]
async fn blocking_rules_stop_unsafe_transactions() {
    let anvil = Anvil::start(31337).await;
    let app = app_with(&anvil, &[]).await;
    let mut c = Client::new(&app);
    let wallet = PrivateKeySigner::random();
    anvil.fund(wallet.address(), eth(5)).await;
    login(&mut c, &wallet, 31337).await;
    let to = "0x00000000000000000000000000000000000000cc";

    // unlimited ERC-20 approval is refused (calldata: approve(spender, uint256::MAX))
    let data = format!("0x095ea7b3{}{}", "0".repeat(24).to_string() + &"11".repeat(20), "ff".repeat(32));
    let (st, r) = c.post("/api/transactions/prepare", json!({ "chain_id": 31337, "to": to, "data": data, "label": "approve" })).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{r}");
    assert_eq!(r["blocked"], true);
    assert!(r["risk"]["blocking"].as_array().unwrap().iter().any(|b| b.as_str().unwrap().contains("Unlimited")));
    assert!(r["id"].is_null());

    // sending more than the wallet holds fails simulation → blocked, not "prepared"
    let (st, r) = c
        .post("/api/transactions/prepare", json!({ "chain_id": 31337, "to": to, "value_wei": eth(1000).to_string(), "label": "too much" }))
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{r}");
    assert_eq!(r["simulation"]["success"], false);

    // input validation
    assert_eq!(
        c.post("/api/transactions/prepare", json!({ "chain_id": 31337, "to": "nope", "label": "x" })).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.post("/api/transactions/prepare", json!({ "chain_id": 31337, "to": to, "value_wei": "1e18", "label": "x" })).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(c.post("/api/transactions/prepare", json!({ "chain_id": 1, "to": to, "label": "x" })).await.0, StatusCode::BAD_REQUEST); // network not enabled

    // emergency pause blocks even a valid transaction, and can be lifted
    let (st, s) = c.post("/api/strategy/pause", json!({ "paused": true })).await;
    assert_eq!((st, s["emergency_paused"].as_bool()), (StatusCode::OK, Some(true)));
    let (st, r) = c.post("/api/transactions/prepare", json!({ "chain_id": 31337, "to": to, "value_wei": "1", "label": "paused" })).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{r}");
    c.post("/api/strategy/pause", json!({ "paused": false })).await;
    assert_eq!(
        c.post("/api/transactions/prepare", json!({ "chain_id": 31337, "to": to, "value_wei": "1", "label": "ok" })).await.0,
        StatusCode::OK
    );

    // users cannot see each other's transactions
    let (_, mine) = c.get("/api/transactions").await;
    let id = mine[0]["id"].as_str().unwrap();
    let mut other = Client::new(&app);
    login(&mut other, &PrivateKeySigner::random(), 31337).await;
    assert_eq!(other.get(&format!("/api/transactions/{id}")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(other.get("/api/transactions").await.1.as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn strategy_settings_roundtrip_and_validation() {
    let anvil = Anvil::start(31337).await;
    let app = app_with(&anvil, &[]).await;
    let mut c = Client::new(&app);
    login(&mut c, &PrivateKeySigner::random(), 31337).await;
    let (st, s) = c.get("/api/strategy").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s["risk_tolerance"], "conservative");
    assert_eq!(s["automation_enabled"], false); // safe defaults
    let mut s2 = s.clone();
    s2["risk_tolerance"] = json!("balanced");
    s2["max_tx_value_usd"] = json!("250.50");
    s2["allowed_protocols"] = json!(["Aave-V3"]);
    s2["allowed_chains"] = json!([1, 8453]);
    let (st, out) = c.put("/api/strategy", s2.clone()).await;
    assert_eq!(st, StatusCode::OK, "{out}");
    let (_, again) = c.get("/api/strategy").await;
    assert_eq!(again["risk_tolerance"], "balanced");
    assert_eq!(again["max_tx_value_usd"], "250.50");
    assert_eq!(again["allowed_protocols"], json!(["aave-v3"]));
    s2["max_slippage_bps"] = json!(0);
    assert_eq!(c.put("/api/strategy", s2).await.0, StatusCode::BAD_REQUEST);
}

mod defi_and_agents {
    use super::*;
    use wiremock::{
        matchers::{method, path},
        Mock, MockServer, ResponseTemplate,
    };

    const POOLS: &str = r#"{"status":"success","data":[
      {"chain":"Ethereum","project":"aave-v3","symbol":"USDC","tvlUsd":450000000,"apyBase":4.5,"apy":4.5,"pool":"safe-pool","stablecoin":true,"ilRisk":"no","exposure":"single","sigma":0.03,"count":1000,"outlier":false,"apyMean30d":4.4},
      {"chain":"Ethereum","project":"sketchy-farm","symbol":"MOON","tvlUsd":900000,"apyBase":1,"apyReward":300,"apy":301,"pool":"scam-pool","stablecoin":false,"ilRisk":"yes","exposure":"multi","outlier":true,"count":4},
      {"chain":"Ethereum","project":"compound-v3","symbol":"USDT","tvlUsd":200000000,"apyBase":3.9,"apy":3.9,"pool":"ok-pool","stablecoin":true,"ilRisk":"no","exposure":"single","sigma":0.02,"count":800,"apyMean30d":3.9},
      {"chain":"Fantom","project":"unsupported","symbol":"X","tvlUsd":900000000,"apy":50,"pool":"ftm-pool"}
    ]}"#;

    async fn llama(prices_ok: bool) -> MockServer {
        let s = MockServer::start().await;
        Mock::given(method("GET")).and(path("/pools")).respond_with(ResponseTemplate::new(200).set_body_string(POOLS)).mount(&s).await;
        let now = chrono::Utc::now().timestamp();
        if prices_ok {
            Mock::given(method("GET"))
                .and(path("/prices/current/coingecko:ethereum"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_string(format!(r#"{{"coins":{{"coingecko:ethereum":{{"price":2500,"timestamp":{now}}}}}}}"#)),
                )
                .mount(&s)
                .await;
        } else {
            Mock::given(method("GET"))
                .and(path("/prices/current/coingecko:ethereum"))
                .respond_with(ResponseTemplate::new(500))
                .mount(&s)
                .await;
        }
        s
    }

    #[tokio::test]
    async fn analysis_recommendations_and_agents() {
        let anvil = Anvil::start(1).await; // a local chain presenting as chain id 1 so the mainnet code path runs without real funds
        let base = Anvil::start(8453).await;
        let ll = llama(true).await;
        let app = app_with(
            &anvil,
            &[
                ("RPC_URL_8453", base.url.clone()),
                ("DEFILLAMA_YIELDS_URL", format!("{}/", ll.uri())),
                ("DEFILLAMA_COINS_URL", format!("{}/", ll.uri())),
            ],
        )
        .await;
        let mut c = Client::new(&app);
        let wallet = PrivateKeySigner::random();
        anvil.fund(wallet.address(), eth(2)).await; // 2 ETH * $2500 = $5000
        assert_eq!(login(&mut c, &wallet, 1).await.0, StatusCode::OK);

        // priced portfolio with exact decimal math
        let (st, p) = c.get("/api/portfolio?chain_id=1").await;
        assert_eq!(st, StatusCode::OK, "{p}");
        assert_eq!((p["total_usd"].as_str(), p["environment"].as_str()), (Some("5000"), Some("mainnet")));

        // opportunity browsing only returns pools on enabled chains
        let (_, opps) = c.get("/api/defi/opportunities").await;
        assert!(opps.as_array().unwrap().iter().all(|o| o["chain_id"] == 1));
        assert_eq!(opps.as_array().unwrap().len(), 3);

        // First show the one-chain portfolio fails the default concentration limit.
        let (_, blocked) = c.post("/api/defi/analyze", json!({"chain_id":1,"amount_usd":"50"})).await;
        assert_eq!(blocked["recommendations"], json!([]));
        assert!(blocked["excluded_examples"].to_string().contains("chain limit"));
        base.fund(wallet.address(), eth(2)).await;
        // risk-aware ranking: the 301% APY scam pool must not be recommended
        let (st, a) = c.post("/api/defi/analyze", json!({ "amount_usd": "50","chain_id":1 })).await;
        assert_eq!(st, StatusCode::OK, "{a}");
        let recs = a["recommendations"].as_array().unwrap();
        assert!(!recs.is_empty());
        assert!(recs.iter().all(|r| r["opportunity"]["pool_id"] != "scam-pool"));
        assert_eq!(recs[0]["opportunity"]["pool_id"], "safe-pool");
        for key in ["why_this", "why_not_others", "risks", "fees", "loss_scenarios"] {
            assert!(!recs[0][key].as_array().unwrap().is_empty(), "{key}");
        }
        assert_eq!(recs[0]["projected_yearly_yield_usd"], "2.25"); // $50 * 4.5%, exact
        let ex = a["excluded_examples"].as_array().unwrap();
        assert_eq!(ex[0]["pool_id"], "scam-pool");
        assert!(!ex[0]["reasons"].as_array().unwrap().is_empty());

        // amount above the user's per-transaction limit blocks everything (default limit $100)
        let (_, big) = c.post("/api/defi/analyze", json!({ "amount_usd": "4000" })).await;
        assert!(big["recommendations"].as_array().unwrap().is_empty());
        assert!(big["pools_blocked"].as_u64().unwrap() >= 2);

        // allowlist: only compound-v3
        let (_, mut s) = c.get("/api/strategy").await;
        s["allowed_protocols"] = json!(["compound-v3"]);
        assert_eq!(c.put("/api/strategy", s).await.0, StatusCode::OK);
        let (_, a2) = c.post("/api/defi/analyze", json!({ "amount_usd": "50" })).await;
        let recs2 = a2["recommendations"].as_array().unwrap();
        assert_eq!(recs2.len(), 1);
        assert_eq!(recs2[0]["opportunity"]["protocol"], "compound-v3");

        // agents: run, persist, status, audit
        let (st, run) = c.post("/api/agents/defi-optimizer/run", json!({ "amount_usd": "50" })).await;
        assert_eq!(st, StatusCode::OK, "{run}");
        assert_eq!(run["output"]["actions"][0]["requires_user_approval"], true);
        let (_, recs_db) = c.get("/api/recommendations").await;
        assert_eq!(recs_db.as_array().unwrap().len(), 1);
        let rid = recs_db[0]["id"].as_str().unwrap().to_string();
        let (_, status) = c.get("/api/agents/status").await;
        let opt = status.as_array().unwrap().iter().find(|a| a["name"] == "defi-optimizer").unwrap();
        assert_eq!(opt["last_status"], "succeeded");
        // no agent holds a signing/submitting permission
        for a in status.as_array().unwrap() {
            assert!(!a["permissions"].to_string().contains("submit") && !a["permissions"].to_string().contains("sign"));
        }
        let (st, rm) = c.post("/api/agents/risk-manager/run", json!({})).await;
        assert_eq!(st, StatusCode::OK, "{rm}");
        let (st, pf) = c.post("/api/agents/portfolio/run", json!({ "chain_id": 1 })).await;
        assert_eq!(st, StatusCode::OK, "{pf}");
        assert!(pf["output"]["summary"].as_str().unwrap().contains("$5000"));
        assert_eq!(c.post("/api/agents/not-an-agent/run", json!({})).await.0, StatusCode::NOT_FOUND);
        assert_eq!(c.post("/api/agents/portfolio/run", json!({ "wrong": 1 })).await.0, StatusCode::BAD_REQUEST);
        let (_, runs) = c.get("/api/agents/runs").await;
        assert!(runs.as_array().unwrap().iter().any(|r| r["status"] == "failed"), "failed runs are recorded too");

        // dismissing a recommendation
        assert_eq!(c.post(&format!("/api/recommendations/{rid}/dismiss"), json!({})).await.0, StatusCode::NO_CONTENT);
        assert_eq!(c.post(&format!("/api/recommendations/{rid}/dismiss"), json!({})).await.0, StatusCode::NOT_FOUND);

        // execution agent can only PREPARE
        let (st, ex) = c.post("/api/agents/execution/run", json!({ "chain_id": 1, "to": "0x00000000000000000000000000000000000000dd", "value_wei": "1000", "label": "agent prepared" })).await;
        assert_eq!(st, StatusCode::OK, "{ex}");
        assert_eq!(ex["output"]["actions"][0]["kind"], "sign_transaction");
        let (_, txs) = c.get("/api/transactions").await;
        assert_eq!(txs[0]["status"], "prepared");
        assert_eq!(txs[0]["environment"], "LIVE MAINNET");
    }

    #[tokio::test]
    async fn no_price_data_means_no_recommendations_not_made_up_ones() {
        let anvil = Anvil::start(1).await;
        let ll = llama(false).await;
        let app =
            app_with(&anvil, &[("DEFILLAMA_YIELDS_URL", format!("{}/", ll.uri())), ("DEFILLAMA_COINS_URL", format!("{}/", ll.uri()))])
                .await;
        let mut c = Client::new(&app);
        let wallet = PrivateKeySigner::random();
        anvil.fund(wallet.address(), eth(2)).await;
        login(&mut c, &wallet, 1).await;
        let (_, p) = c.get("/api/portfolio?chain_id=1").await;
        assert!(p["total_usd"].is_null() && p["unpriced_assets"][0] == "ETH");
        let (st, a) = c.post("/api/defi/analyze", json!({ "amount_usd": "50" })).await;
        assert_eq!(st, StatusCode::OK);
        assert!(a["recommendations"].as_array().unwrap().is_empty(), "must refuse to recommend without a valuation");
        // mainnet tx can't be USD-checked without a price → blocked
        let (st, r) = c
            .post(
                "/api/transactions/prepare",
                json!({ "chain_id": 1, "to": "0x00000000000000000000000000000000000000dd", "value_wei": "1", "label": "x" }),
            )
            .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{r}");
    }

    #[tokio::test]
    async fn upstream_outage_is_reported_not_papered_over() {
        let anvil = Anvil::start(1).await;
        let down = MockServer::start().await;
        Mock::given(method("GET")).respond_with(ResponseTemplate::new(503)).mount(&down).await;
        let app =
            app_with(&anvil, &[("DEFILLAMA_YIELDS_URL", format!("{}/", down.uri())), ("DEFILLAMA_COINS_URL", format!("{}/", down.uri()))])
                .await;
        let mut c = Client::new(&app);
        login(&mut c, &PrivateKeySigner::random(), 1).await;
        let (st, body) = c.post("/api/defi/analyze", json!({ "amount_usd": "50" })).await;
        assert_eq!(st, StatusCode::BAD_GATEWAY, "{body}");
        assert_eq!(body["error"]["code"], "upstream_unavailable");
    }
}

#[tokio::test]
async fn transaction_integrity_binding_rejects_substitution_and_unsafe_envelopes() {
    let anvil = Anvil::start(31337).await;
    let app = app_with(&anvil, &[]).await;
    let mut c = Client::new(&app);
    let wallet = PrivateKeySigner::random();
    anvil.fund(wallet.address(), eth(10)).await;
    assert_eq!(login(&mut c, &wallet, 31337).await.0, StatusCode::OK);

    let to: Address = address!("00000000000000000000000000000000000000bb");
    let value = U256::from(1_000u32);
    let (st, prep) = c
        .post(
            "/api/transactions/prepare",
            json!({ "chain_id": 31337, "to": format!("{to:#x}"), "value_wei": value.to_string(), "label": "integrity" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{prep}");
    let id = prep["id"].as_str().unwrap().to_string();
    let gas = prep["request"]["gas_limit"].as_u64().unwrap();
    let intent = prep["intent_hash"].as_str().unwrap().to_string();
    assert_eq!(intent.len(), 66, "0x + 32 bytes");
    assert_eq!(prep["request"]["tx_type"], 2);
    assert!(prep["request"]["nonce"].is_u64());
    let url = format!("/api/transactions/{id}/submit");
    let uid = uuid::Uuid::parse_str(&id).unwrap();

    // wrong intent hash: a client that did not review THIS preparation is refused
    let good = signed_transfer(&anvil, &wallet, to, value, vec![], gas).await;
    assert_eq!(c.post(&url, json!({"signed_tx":format!("{good}00")})).await.0, StatusCode::BAD_REQUEST);
    let wrong_hash = format!("0x{}", "00".repeat(32));
    assert_eq!(c.post(&url, json!({ "signed_tx": good, "intent_hash": wrong_hash })).await.0, StatusCode::BAD_REQUEST);

    // legacy (type 0) transactions are refused
    let legacy = signed_transfer_with(&anvil, &wallet, to, value, vec![], gas, Tweaks { legacy: true, ..Default::default() }).await;
    assert_eq!(c.post(&url, json!({ "signed_tx": legacy })).await.0, StatusCode::BAD_REQUEST);

    // a fee 100x the estimate is refused (fee ceiling)
    let pricey = signed_transfer_with(&anvil, &wallet, to, value, vec![], gas, Tweaks { fee_multiplier: 100, ..Default::default() }).await;
    assert_eq!(c.post(&url, json!({ "signed_tx": pricey })).await.0, StatusCode::BAD_REQUEST);

    // a nonce far ahead of the prepared one is refused
    let far = signed_transfer_with(&anvil, &wallet, to, value, vec![], gas, Tweaks { nonce_ahead: 20, ..Default::default() }).await;
    assert_eq!(c.post(&url, json!({ "signed_tx": far })).await.0, StatusCode::BAD_REQUEST);

    // a gas limit double the simulated one is refused
    let greedy = signed_transfer(&anvil, &wallet, to, value, vec![], gas * 2).await;
    assert_eq!(c.post(&url, json!({ "signed_tx": greedy })).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(anvil.provider().get_balance(to).await.unwrap(), U256::ZERO, "no rejected transaction may reach the chain");

    // a tampered preparation row (e.g. via the database) fails the stored intent-hash check
    sqlx::query("UPDATE transactions SET to_address = $2 WHERE id = $1")
        .bind(uid)
        .bind(format!("{:#x}", Address::repeat_byte(0xee)))
        .execute(&app.state.db)
        .await
        .unwrap();
    assert_eq!(c.post(&url, json!({ "signed_tx": good })).await.0, StatusCode::CONFLICT);
    // restore it and the honest, matching transaction goes through with the echoed intent hash
    sqlx::query("UPDATE transactions SET to_address = $2 WHERE id = $1")
        .bind(uid)
        .bind(format!("{to:#x}"))
        .execute(&app.state.db)
        .await
        .unwrap();
    let (st, sub) = c.post(&url, json!({ "signed_tx": good, "intent_hash": intent })).await;
    assert_eq!(st, StatusCode::OK, "{sub}");
    assert_eq!(sub["status"], "submitted");
}

#[tokio::test]
async fn expired_credentials_and_private_activity() {
    let anvil = Anvil::start(31337).await;
    let app = app_with(&anvil, &[]).await;
    let mut c = Client::new(&app);
    let w = PrivateKeySigner::random();
    let (_, n) = c.get("/api/auth/nonce").await;
    let msg = siwe_message(&w.address(), n["nonce"].as_str().unwrap(), n["domain"].as_str().unwrap(), n["uri"].as_str().unwrap(), 31337);
    let sig = format!("0x{}", hex::encode(alloy::signers::SignerSync::sign_message_sync(&w, msg.as_bytes()).unwrap().as_bytes()));
    sqlx::query("UPDATE siwe_nonces SET expires_at=now()").execute(&app.state.db).await.unwrap();
    assert_eq!(c.post("/api/auth/verify", json!({"message":msg,"signature":sig})).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(c.get("/api/events").await.0, StatusCode::UNAUTHORIZED);
    let (_, me) = login(&mut c, &w, 31337).await;
    let uid = uuid::Uuid::parse_str(me["user_id"].as_str().unwrap()).unwrap();
    for _ in 0..2 {
        sqlx::query("SELECT raise_alert($1,'failed_tx','id')").bind(uid).execute(&app.state.db).await.unwrap();
    }
    assert_eq!(c.get("/api/alerts").await.1.as_array().unwrap().len(), 1);
    let mut other = Client::new(&app);
    login(&mut other, &PrivateKeySigner::random(), 31337).await;
    assert_eq!(other.get("/api/alerts").await.1, json!([]));
    sqlx::query("INSERT INTO portfolio_snapshots(user_id,chain_id,total_usd,holdings,taken_at) VALUES($1,31337,12.23,'[]',now()-interval '1 day'),($1,31337,14.65,'[]',now())").bind(uid).execute(&app.state.db).await.unwrap();
    let (_, v) = c.get("/api/returns?chain_id=31337").await;
    assert_eq!(v["1D"], "2.42", "{v}");
    assert!(v["7D"].is_null());
    sqlx::query("UPDATE sessions SET expires_at=now() WHERE user_id=$1").bind(uid).execute(&app.state.db).await.unwrap();
    assert_eq!(c.get("/api/alerts").await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn event_isolation_revocation_and_plan_scope() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let anvil = Anvil::start(31337).await;
    let app = app_with(&anvil, &[]).await;
    let mut c = Client::new(&app);
    let mut other = Client::new(&app);
    let wallet = PrivateKeySigner::random();
    anvil.fund(wallet.address(), eth(2)).await;
    let (_, me) = login(&mut c, &wallet, 31337).await;
    let (_, them) = login(&mut other, &PrivateKeySigner::random(), 31337).await;
    let uid = uuid::Uuid::parse_str(me["user_id"].as_str().unwrap()).unwrap();
    let other_id = uuid::Uuid::parse_str(them["user_id"].as_str().unwrap()).unwrap();
    let req = Request::builder().uri("/api/events").header("cookie", c.cookie().unwrap()).body(Body::empty()).unwrap();
    let mut stream = app.router.clone().oneshot(req).await.unwrap().into_body();
    sqlx::query("SELECT raise_alert($1,'risk_threshold','foreign')").bind(other_id).execute(&app.state.db).await.unwrap();
    let target = PrivateKeySigner::random().address();
    let input = json!({"chain_id":31337,"to":target,"data":"0x01020304","label":"test"});
    let path = "/api/transactions/prepare";
    assert_eq!(c.post(path, input.clone()).await.0, StatusCode::FORBIDDEN);
    sqlx::query("INSERT INTO planned_calls(user_id,chain_id,target,calldata,amount,expires_at) VALUES($1,31337,$2,decode('01020304','hex'),0,now()+interval '1 minute')")
        .bind(uid)
        .bind(format!("{target:#x}"))
        .execute(&app.state.db)
        .await
        .unwrap();
    assert_eq!(other.post(path, input.clone()).await.0, StatusCode::FORBIDDEN);
    let (code, prepared) = c.post(path, input).await;
    assert_eq!(code, StatusCode::OK, "{prepared}");
    let frame =
        tokio::time::timeout(std::time::Duration::from_secs(5), stream.frame()).await.unwrap().unwrap().unwrap().into_data().unwrap();
    assert!(std::str::from_utf8(&frame).unwrap().contains("transaction.updated"));
    assert_eq!(c.post("/api/auth/logout", json!({})).await.0, StatusCode::NO_CONTENT);
    sqlx::query("SELECT raise_alert($1,'risk_threshold','revoked')").bind(uid).execute(&app.state.db).await.unwrap();
    assert!(tokio::time::timeout(std::time::Duration::from_secs(5), stream.frame()).await.unwrap().is_none());
}

#[tokio::test]
async fn bridge_done_requires_destination_receipt_and_refreshes_once() {
    use alloy::{network::TransactionBuilder, rpc::types::TransactionRequest};
    use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};
    let source = Anvil::start(1).await;
    let dest = Anvil::start(31337).await;
    let server = MockServer::start().await;
    let app = app_with(&source, &[("RPC_URL_31337", dest.url.clone()), ("LIFI_API_URL", server.uri())]).await;
    let mut client = Client::new(&app);
    let w = PrivateKeySigner::random();
    let (_, me) = login(&mut client, &w, 1).await;
    let uid = uuid::Uuid::parse_str(me["user_id"].as_str().unwrap()).unwrap();
    let id = uuid::Uuid::new_v4();
    let hash = format!("{:#x}", alloy::primitives::keccak256("fixture-source"));
    let url = format!("/api/cross-chain/status?tx_hash={hash}&from_chain=1&to_chain=31337");
    // Seed the source side in SQL to isolate the bridge from EOA receipt monitoring.
    sqlx::query("INSERT INTO transactions(id,user_id,chain_id,from_address,to_address,value_wei,data,gas_limit,label,status,simulation,risk,tx_hash,submitted_at,expires_at) VALUES($1,$2,1,'fixture','fixture',1,'',21000,'fixture','submitted','{}','{}',$3,now(),now())").bind(id).bind(uid).bind(&hash).execute(&app.state.db).await.unwrap();
    assert_eq!(client.get(&url).await.1["status"], "pending");
    sqlx::query("UPDATE transactions SET status='confirmed' WHERE id=$1").bind(id).execute(&app.state.db).await.unwrap();
    sqlx::query("INSERT INTO bridges(source_id,user_id,destination,state) VALUES($1,$2,31337,'pending')")
        .bind(id)
        .bind(uid)
        .execute(&app.state.db)
        .await
        .unwrap();
    for delivered in [false, true] {
        server.reset().await;
        let p = dest.provider();
        let h = if delivered {
            p.send_transaction(
                TransactionRequest::default().with_from(p.get_accounts().await.unwrap()[0]).with_to(w.address()).with_value(U256::from(1)),
            )
            .await
            .unwrap()
            .get_receipt()
            .await
            .unwrap()
            .transaction_hash
        } else {
            alloy::primitives::keccak256("missing")
        };
        Mock::given(path("/v1/status"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"status":"DONE","substatus":"COMPLETED","receiving":{"txHash":h}})),
            )
            .mount(&server)
            .await;
        let (_, body) = client.get(&url).await;
        assert_eq!(body["status"], if delivered { "done" } else { "pending" }, "{body}");
    }
    assert_eq!(client.get(&url).await.1["status"], "done");
    assert_eq!(client.get("/api/portfolio/history?chain_id=31337").await.1.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn returns_exclude_principal_and_require_coverage() {
    let anvil = Anvil::start(31337).await;
    let app = app_with(&anvil, &[]).await;
    let mut client = Client::new(&app);
    let (_, me) = login(&mut client, &PrivateKeySigner::random(), 31337).await;
    let uid = uuid::Uuid::parse_str(me["user_id"].as_str().unwrap()).unwrap();
    for (minutes, balance, price) in [(20, 2, 100), (10, 4, 110), (0, 3, 105)] {
        let h = json!([{"token_address":null,"decimals":18,"raw_balance":eth(balance).to_string(),"balance":balance.to_string(),"price_usd":price.to_string()}]);
        sqlx::query("INSERT INTO portfolio_snapshots(user_id,chain_id,total_usd,holdings,taken_at) VALUES($1,31337,$2,$3,now()-make_interval(mins=>$4))").bind(uid).bind((balance*price) as i64).bind(h).bind(minutes).execute(&app.state.db).await.unwrap();
    }
    let url = "/api/returns?chain_id=31337";
    let (status, body) = client.get(url).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // +2*10 then -4*5. The observed value rose by $115 due to flows.
    assert_eq!(body["ALL"], "0.00");
    sqlx::query("UPDATE portfolio_snapshots SET taken_at=taken_at-interval '1 hour' WHERE total_usd=200")
        .execute(&app.state.db)
        .await
        .unwrap();
    assert!(client.get(url).await.1["ALL"].is_null());
}
