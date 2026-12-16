//! Non-custodial transaction lifecycle:
//!   prepare (validate + simulate + risk) → user signs in their wallet → submit/verify → monitor → confirmed.
//! The server never signs. A simulation is never reported as an execution: status only becomes
//! `confirmed` when a successful on-chain receipt with enough confirmations exists.

use crate::{
    auth::AuthUser,
    chain::Simulation,
    defi::risk::{RiskAssessment, RiskLevel, RiskMetric},
    error::{AppError, AppResult},
    networks::{self, NetworkKind},
    state::AppState,
    strategy,
    tx_integrity::{self, Observed, Prepared},
    units::{parse_u256, units_to_decimal},
};
use alloy::{
    consensus::{transaction::SignerRecoverable, Transaction as _, TxEnvelope},
    eips::eip2718::Decodable2718,
    primitives::{Address, Bytes, B256, U256},
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use uuid::Uuid;

const MAX_CALLDATA_BYTES: usize = 24 * 1024;
/// keccak256("approve(address,uint256)")[..4]
const APPROVE_SELECTOR: [u8; 4] = [0x09, 0x5e, 0xa7, 0xb3];

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PrepareRequest {
    pub chain_id: u64,
    pub to: String,
    /// Native value in wei, base-10 string. Default "0".
    pub value_wei: Option<String>,
    /// 0x-prefixed calldata. Default empty.
    pub data: Option<String>,
    /// Human-readable description shown in the UI and audit log.
    pub label: String,
    pub recommendation_id: Option<Uuid>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UnsignedRequest {
    pub chain_id: u64,
    pub from: String,
    pub to: String,
    pub value_wei: String,
    pub data: String,
    pub gas_limit: u64,
    /// Nonce the transaction was simulated at. The signed nonce must be >= this (and at most 8 above).
    pub nonce: u64,
    /// Fee estimate the simulation used (wei). Wallets may adjust fees; ASAM only enforces a ceiling
    /// of 2x this value on max fee per gas.
    pub max_fee_per_gas: Option<String>,
    pub max_priority_fee_per_gas: Option<String>,
    /// Only EIP-1559 (type 2) transactions with an empty access list are accepted.
    pub tx_type: u8,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PrepareResponse {
    pub id: Option<Uuid>,
    /// keccak256 commitment to every bound field of this preparation. Echo it on submit.
    pub intent_hash: Option<String>,
    /// "TESTNET" or "LIVE MAINNET". This is a prepared request, not an executed transaction.
    pub environment: &'static str,
    pub network: &'static str,
    pub blocked: bool,
    pub request: UnsignedRequest,
    pub simulation: Simulation,
    pub risk: RiskAssessment,
    pub expires_at: DateTime<Utc>,
}

fn env_label(k: NetworkKind) -> &'static str {
    match k {
        NetworkKind::Testnet => "TESTNET",
        NetworkKind::Mainnet => "LIVE MAINNET",
    }
}

/// Detects `approve(spender, amount)` calldata and returns the amount.
pub fn approval_amount(data: &[u8]) -> Option<U256> {
    (data.len() == 68 && data[..4] == APPROVE_SELECTOR).then(|| U256::from_be_slice(&data[36..68]))
}

pub struct TxRiskInput<'a> {
    pub kind: NetworkKind,
    pub value_wei: U256,
    pub data: &'a [u8],
    pub to: Address,
    pub from: Address,
    pub sim: &'a Simulation,
    pub native_price_usd: Option<Decimal>,
    pub limits: &'a crate::defi::risk::Limits,
}

/// Transaction-level risk checks (independent of any DeFi recommendation).
pub fn assess_tx(i: &TxRiskInput<'_>) -> RiskAssessment {
    let mut warnings = vec![];
    let mut blocking = vec![];
    let mut metrics = vec![];
    let mut points = 5u32;

    if i.limits.emergency_paused {
        blocking.push("Emergency pause is active: all transactions are blocked.".to_string());
    }
    if !i.sim.success {
        blocking.push(format!("Simulation failed: {}", i.sim.revert_reason.clone().unwrap_or_else(|| "unknown reason".into())));
    }
    if i.to == Address::ZERO {
        blocking.push("Destination is the zero address.".into());
    }
    if i.to == i.from {
        warnings.push("Destination is your own address.".into());
    }

    if let Some(amount) = approval_amount(i.data) {
        if amount >= U256::MAX / U256::from(2u8) {
            blocking.push("Unlimited token approval requested. Approve only the exact amount you need.".into());
        } else if !amount.is_zero() {
            warnings.push("Token approval: the spender can move this amount of your tokens until revoked.".into());
            points += 15;
        }
    }
    if !i.data.is_empty() && approval_amount(i.data).is_none() {
        warnings
            .push("Contract call with custom calldata: only the simulation validated it; verify the destination contract yourself.".into());
        points += 10;
    }

    match i.kind {
        NetworkKind::Mainnet => {
            points += 15;
            warnings.push("LIVE MAINNET: real funds are at stake.".into());
            match (i.native_price_usd, units_to_decimal(i.value_wei, 18)) {
                (Some(p), Some(v)) => {
                    let usd = v.checked_mul(p).unwrap_or(Decimal::MAX);
                    metrics.push(RiskMetric {
                        name: "value_usd".into(),
                        value: usd.to_string(),
                        limit: Some(i.limits.max_tx_value_usd.to_string()),
                    });
                    if usd > i.limits.max_tx_value_usd {
                        blocking.push(format!("Value ${usd} exceeds your max transaction value ${}.", i.limits.max_tx_value_usd));
                    }
                    if let Some(c) =
                        i.sim.max_gas_cost_wei.as_deref().and_then(|s| parse_u256(s).ok()).and_then(|w| units_to_decimal(w, 18))
                    {
                        let g = c.checked_mul(p).unwrap_or(Decimal::MAX);
                        metrics.push(RiskMetric {
                            name: "max_gas_cost_usd".into(),
                            value: g.to_string(),
                            limit: Some(i.limits.max_gas_usd.to_string()),
                        });
                        if g > i.limits.max_gas_usd {
                            blocking.push(format!("Worst-case gas ${g} exceeds your limit ${}.", i.limits.max_gas_usd));
                        }
                    }
                }
                _ => blocking.push("Cannot value this transaction in USD (no current price), so your limits can't be enforced.".into()),
            }
        }
        NetworkKind::Testnet => warnings.push("Testnet: funds have no real value; USD limits are not applied.".into()),
    }

    let score = points.min(100) + if blocking.is_empty() { 0 } else { 30 };
    let level = match score {
        0..=24 => RiskLevel::Low,
        25..=49 => RiskLevel::Medium,
        50..=74 => RiskLevel::High,
        _ => RiskLevel::Critical,
    };
    RiskAssessment {
        level,
        score: score.min(100),
        warnings,
        recommendations: vec!["Check the destination, amount and network in your wallet before signing.".into()],
        blocking,
        metrics,
    }
}

#[utoipa::path(post, path = "/api/transactions/prepare", request_body = PrepareRequest, responses((status = 200, body = PrepareResponse), (status = 422, body = PrepareResponse)))]
pub async fn prepare(
    State(st): State<AppState>,
    user: AuthUser,
    Json(req): Json<PrepareRequest>,
) -> AppResult<(StatusCode, Json<PrepareResponse>)> {
    let (code, resp) = prepare_core(&st, &user, req).await?;
    Ok((code, Json(resp)))
}

/// Only adapters can register exact, short-lived contract calls.
pub(crate) async fn register(
    st: &AppState,
    uid: Uuid,
    chain: u64,
    to: Address,
    data: &[u8],
    value: U256,
    expires: DateTime<Utc>,
) -> AppResult<()> {
    sqlx::query("INSERT INTO planned_calls(user_id,chain_id,target,calldata,amount,expires_at) VALUES($1,$2,$3,$4,$5::text::numeric,$6)")
        .bind(uid)
        .bind(chain as i64)
        .bind(format!("{to:#x}"))
        .bind(data)
        .bind(value.to_string())
        .bind(expires)
        .execute(&st.db)
        .await?;
    Ok(())
}
/// Shared by the HTTP handler and the Execution agent.
pub async fn prepare_core(st: &AppState, user: &AuthUser, req: PrepareRequest) -> AppResult<(StatusCode, PrepareResponse)> {
    let chain = st.chains.get(req.chain_id)?;
    let info = chain.info;
    let to = Address::from_str(&req.to).map_err(|_| AppError::bad_request("invalid destination address"))?;
    let value = parse_u256(req.value_wei.as_deref().unwrap_or("0")).map_err(|e| AppError::bad_request(format!("value_wei {e}")))?;
    let data: Bytes = match req.data.as_deref() {
        None | Some("") | Some("0x") => Bytes::new(),
        Some(h) => Bytes::from(hex::decode(h.strip_prefix("0x").unwrap_or(h)).map_err(|_| AppError::bad_request("data must be hex"))?),
    };
    if data.len() > MAX_CALLDATA_BYTES {
        return Err(AppError::bad_request("calldata too large"));
    }
    if req.label.trim().is_empty() || req.label.len() > 140 {
        return Err(AppError::bad_request("label must be 1-140 chars"));
    }

    if let Some(id) = req.recommendation_id {
        if !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM recommendations WHERE id=$1 AND user_id=$2 AND chain_id=$3 AND status='open' AND created_at>now()-interval '1 hour')").bind(id).bind(user.id).bind(req.chain_id as i64).fetch_one(&st.db).await? {return Err(AppError::bad_request("invalid or stale recommendation"));}
    }
    let settings = strategy::load(st, user.id).await?;
    let limits = settings.limits();
    let from = user.address();
    crate::protocols::aave::guard_borrow(st.cfg.aave_v3_pools.get(&req.chain_id).copied(), chain, to, from, &data).await?;
    let deadline = Utc::now() + Duration::seconds(st.cfg.tx_prepare_ttl_secs);
    let mut safe_digest = None;
    let deadline = if data.is_empty() || approval_amount(&data).is_some_and(|a| a >= U256::MAX / U256::from(2)) {
        deadline
    } else {
        let (expiry,digest):(DateTime<Utc>,Option<Vec<u8>>)=sqlx::query_as("SELECT expires_at,safe_digest FROM planned_calls WHERE user_id=$1 AND chain_id=$2 AND target=$3 AND calldata=$4 AND amount=$5::text::numeric AND expires_at>now() ORDER BY expires_at DESC LIMIT 1")
 .bind(user.id).bind(req.chain_id as i64).bind(format!("{to:#x}")).bind(data.as_ref()).bind(value.to_string()).fetch_optional(&st.db).await?.ok_or_else(||AppError::forbidden("Contract data must match a fresh protocol plan or bridge quote"))?;
        safe_digest = digest;
        deadline.min(expiry)
    };
    let sim = chain.simulate(from, to, value, data.clone()).await?;
    let nonce = chain.nonce(from).await?;

    let native_price = match info.native_price_id {
        Some(id) => st
            .prices
            .current(&[id.to_string()])
            .await
            .ok()
            .and_then(|m| m.get(id).copied())
            .filter(|p| p.age_secs <= crate::defi::llama::MAX_PRICE_AGE_SECS)
            .map(|p| p.usd),
        None => None,
    };
    let risk = assess_tx(&TxRiskInput {
        kind: info.kind,
        value_wei: value,
        data: &data,
        to,
        from,
        sim: &sim,
        native_price_usd: native_price,
        limits: &limits,
    });

    // Whole seconds only, so the value hashed at prepare time equals the value read back from Postgres.
    let expires_raw = deadline;
    let expires_at = DateTime::from_timestamp(expires_raw.timestamp(), 0).unwrap_or(expires_raw);
    let unsigned = UnsignedRequest {
        chain_id: req.chain_id,
        from: format!("{from:#x}"),
        to: format!("{to:#x}"),
        value_wei: value.to_string(),
        data: format!("0x{}", hex::encode(&data)),
        gas_limit: sim.gas_limit.unwrap_or(0),
        nonce,
        max_fee_per_gas: sim.max_fee_per_gas_wei.clone(),
        max_priority_fee_per_gas: sim.max_priority_fee_per_gas_wei.clone(),
        tx_type: tx_integrity::TX_TYPE_EIP1559,
    };
    let mut resp = PrepareResponse {
        id: None,
        intent_hash: None,
        environment: env_label(info.kind),
        network: info.name,
        blocked: risk.is_blocked(),
        request: unsigned,
        simulation: sim,
        risk,
        expires_at,
    };

    if resp.risk.score >= 50 {
        sqlx::query("SELECT raise_alert($1,'risk_threshold',$2)")
            .bind(user.id)
            .bind(format!("Risk score {} for {}", resp.risk.score, resp.request.to))
            .execute(&st.db)
            .await?;
    }
    if resp.blocked {
        st.audit(
            Some(user.id),
            "tx.prepare_blocked",
            serde_json::json!({ "chain_id": req.chain_id, "to": resp.request.to, "blocking": resp.risk.blocking }),
        )
        .await?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, resp));
    }
    if expires_at <= Utc::now() {
        return Err(AppError::conflict("plan expired during simulation"));
    }
    let id = Uuid::new_v4();
    let value_dec = Decimal::from_str(&value.to_string()).map_err(|_| AppError::bad_request("value too large"))?;
    // A successful simulation always carries a fee estimate; refuse to persist a preparation without one.
    let fee = |v: &Option<String>| v.as_deref().and_then(|x| parse_u256(x).ok());
    let max_fee = fee(&resp.request.max_fee_per_gas).ok_or_else(|| AppError::upstream("fee estimate unavailable; try again"))?;
    let max_priority = fee(&resp.request.max_priority_fee_per_gas).unwrap_or(max_fee);
    let bound = Prepared {
        chain_id: req.chain_id,
        from,
        to,
        value,
        data: data.to_vec(),
        gas_limit: resp.request.gas_limit,
        nonce,
        max_fee_per_gas: max_fee,
        max_priority_fee_per_gas: max_priority,
    };
    let intent = tx_integrity::intent_hash(id, &bound, expires_at.timestamp());
    let dec_of = |u: U256| Decimal::from_str(&u.to_string()).map_err(|_| AppError::upstream("fee value out of range"));
    sqlx::query("INSERT INTO transactions (id, user_id, chain_id, from_address, to_address, value_wei, data, gas_limit, label, status, simulation, risk, recommendation_id, expires_at, nonce, max_fee_per_gas, max_priority_fee_per_gas, intent_hash,safe_digest) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,'prepared',$10,$11,$12,$13,$14,$15,$16,$17,$18)")
        .bind(id).bind(user.id).bind(req.chain_id as i64).bind(&resp.request.from).bind(&resp.request.to).bind(value_dec).bind(data.to_vec())
        .bind(resp.request.gas_limit as i64).bind(req.label.trim()).bind(serde_json::to_value(&resp.simulation).map_err(|e| AppError::Internal(e.into()))?)
        .bind(serde_json::to_value(&resp.risk).map_err(|e| AppError::Internal(e.into()))?).bind(req.recommendation_id).bind(expires_at)
        .bind(nonce as i64).bind(dec_of(max_fee)?).bind(dec_of(max_priority)?).bind(intent.as_slice().to_vec()).bind(safe_digest)
        .execute(&st.db).await?;
    st.audit(
        Some(user.id),
        "tx.prepared",
        serde_json::json!({ "id": id, "chain_id": req.chain_id, "to": resp.request.to, "value_wei": resp.request.value_wei, "nonce": nonce, "intent_hash": format!("{intent:#x}") }),
    )
    .await?;
    resp.intent_hash = Some(format!("{intent:#x}"));
    resp.id = Some(id);
    Ok((StatusCode::OK, resp))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct SubmitRequest {
    /// Hash of a transaction your wallet already broadcast (typical browser-wallet flow)…
    pub tx_hash: Option<String>,
    /// …or a raw signed transaction (0x…) for ASAM to relay.
    pub signed_tx: Option<String>,
    /// The `intent_hash` returned by prepare. If provided it must match; the UI always sends it.
    pub intent_hash: Option<String>,
}

#[derive(sqlx::FromRow)]
struct PreparedRow {
    chain_id: i64,
    from_address: String,
    to_address: String,
    value_wei: Decimal,
    data: Vec<u8>,
    gas_limit: i64,
    status: String,
    expires_at: DateTime<Utc>,
    nonce: Option<i64>,
    max_fee_per_gas: Option<Decimal>,
    max_priority_fee_per_gas: Option<Decimal>,
    intent_hash: Option<Vec<u8>>,
}

fn dec_to_u256(d: Decimal) -> Option<U256> {
    if d.is_sign_negative() {
        return None;
    }
    U256::from_str_radix(&d.trunc().to_string(), 10).ok()
}

impl PreparedRow {
    /// Rebuilds the exact preparation. Rows from before the integrity migration are refused.
    fn prepared(&self) -> AppResult<Prepared> {
        let legacy = || AppError::conflict("this preparation predates integrity binding; prepare it again");
        let internal = |what: &str| AppError::Internal(anyhow::anyhow!("corrupt prepared transaction row: {what}"));
        Ok(Prepared {
            chain_id: u64::try_from(self.chain_id).map_err(|_| internal("chain id"))?,
            from: Address::from_str(&self.from_address).map_err(|_| internal("from"))?,
            to: Address::from_str(&self.to_address).map_err(|_| internal("to"))?,
            value: dec_to_u256(self.value_wei).ok_or_else(|| internal("value"))?,
            data: self.data.clone(),
            gas_limit: u64::try_from(self.gas_limit).map_err(|_| internal("gas limit"))?,
            nonce: u64::try_from(self.nonce.ok_or_else(legacy)?).map_err(|_| internal("nonce"))?,
            max_fee_per_gas: dec_to_u256(self.max_fee_per_gas.ok_or_else(legacy)?).ok_or_else(|| internal("max fee"))?,
            max_priority_fee_per_gas: dec_to_u256(self.max_priority_fee_per_gas.ok_or_else(legacy)?)
                .ok_or_else(|| internal("priority fee"))?,
        })
    }
}

#[utoipa::path(post, path = "/api/transactions/{id}/submit", request_body = SubmitRequest, responses((status = 200, body = TxView)))]
pub async fn submit(
    State(st): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<SubmitRequest>,
) -> AppResult<Json<TxView>> {
    let mut lock = st.db.begin().await?;
    let row: PreparedRow = sqlx::query_as(
        "SELECT chain_id, from_address, to_address, value_wei, data, gas_limit, status, expires_at, nonce, max_fee_per_gas, max_priority_fee_per_gas, intent_hash FROM transactions WHERE id=$1 AND user_id=$2 FOR UPDATE",
    )
    .bind(id)
    .bind(user.id)
    .fetch_optional(&mut *lock)
    .await?
    .ok_or_else(|| AppError::not_found("transaction not found"))?;
    if row.status != "prepared" {
        return Err(AppError::conflict(format!("transaction is already {}", row.status)));
    }
    if row.expires_at < Utc::now() {
        return Err(AppError::conflict("prepared transaction expired; prepare it again"));
    }
    // Emergency stop is re-checked at submission time, not just at preparation.
    if sqlx::query_scalar::<_, bool>("SELECT emergency_paused FROM strategy_settings WHERE user_id=$1")
        .bind(user.id)
        .fetch_one(&mut *lock)
        .await?
    {
        return Err(AppError::forbidden("emergency pause is active"));
    }

    let chain = st.chains.get(row.chain_id as u64)?;
    let prepared = row.prepared()?;
    // 1) The stored preparation must still hash to the commitment made at prepare time.
    let intent = tx_integrity::intent_hash(id, &prepared, row.expires_at.timestamp());
    if row.intent_hash.as_deref() != Some(intent.as_slice()) {
        tracing::error!(%id, "prepared transaction failed its integrity check");
        return Err(AppError::conflict("this preparation failed its integrity check; prepare it again"));
    }
    // 2) The client must be submitting the preparation it reviewed.
    if let Some(client) = req.intent_hash.as_deref() {
        if B256::from_str(client).ok() != Some(intent) {
            return Err(AppError::bad_request("intent hash does not match this preparation"));
        }
    }
    let mismatch = |m: tx_integrity::Mismatch| AppError::bad_request(format!("transaction does not match what was prepared ({m})"));

    let hash: B256 = match (req.tx_hash.as_deref(), req.signed_tx.as_deref()) {
        (Some(h), None) => {
            let hash = B256::from_str(h).map_err(|_| AppError::bad_request("invalid transaction hash"))?;
            let seen = chain
                .get_tx(hash)
                .await?
                .ok_or_else(|| AppError::conflict("transaction is not visible on the network yet; retry shortly"))?;
            tx_integrity::verify(
                &prepared,
                &Observed {
                    chain_id: seen.chain_id,
                    from: seen.from,
                    to: seen.to,
                    value: seen.value,
                    input: seen.input.to_vec(),
                    nonce: seen.nonce,
                    gas_limit: seen.gas_limit,
                    tx_type: seen.tx_type,
                    max_fee_per_gas: seen.max_fee_per_gas,
                    access_list_len: seen.access_list_len,
                },
            )
            .map_err(mismatch)?;
            hash
        }
        (None, Some(raw)) => {
            let bytes = hex::decode(raw.strip_prefix("0x").unwrap_or(raw)).map_err(|_| AppError::bad_request("signed_tx must be hex"))?;
            let mut input = bytes.as_slice();
            let env = TxEnvelope::decode_2718(&mut input).map_err(|_| AppError::bad_request("could not decode signed transaction"))?;
            if !input.is_empty() {
                return Err(AppError::bad_request("unexpected trailing transaction bytes"));
            }
            let signer = env.recover_signer().map_err(|_| AppError::bad_request("invalid transaction signature"))?;
            tx_integrity::verify(
                &prepared,
                &Observed {
                    chain_id: env.chain_id(),
                    from: signer,
                    to: env.to(),
                    value: env.value(),
                    input: env.input().to_vec(),
                    nonce: env.nonce(),
                    gas_limit: env.gas_limit(),
                    tx_type: alloy::eips::Typed2718::ty(&env),
                    max_fee_per_gas: env.max_fee_per_gas(),
                    access_list_len: env.access_list().map_or(0, |a| a.0.len()),
                },
            )
            .map_err(mismatch)?;
            if row.expires_at <= Utc::now() || chain.nonce(prepared.from).await? > env.nonce() {
                return Err(AppError::conflict("stale preparation"));
            }
            crate::protocols::aave::guard_borrow(
                st.cfg.aave_v3_pools.get(&prepared.chain_id).copied(),
                chain,
                prepared.to,
                prepared.from,
                &prepared.data,
            )
            .await?;
            let allowed:bool=sqlx::query_scalar("SELECT NOT emergency_paused AND updated_at <= (SELECT created_at FROM transactions WHERE id=$2) FROM strategy_settings WHERE user_id=$1 FOR SHARE").bind(user.id).bind(id).fetch_one(&mut *lock).await?;
            if !allowed || row.expires_at <= Utc::now() {
                return Err(AppError::conflict("settings changed or preparation expired"));
            }
            let sent = chain.send_raw(Bytes::from(bytes)).await?;
            if &sent != env.tx_hash() {
                return Err(AppError::upstream("node returned an unexpected transaction hash"));
            }
            sent
        }
        _ => return Err(AppError::bad_request("provide exactly one of tx_hash or signed_tx")),
    };

    let hash_s = format!("{hash:#x}");
    let updated =
        sqlx::query("UPDATE transactions SET status='submitted', tx_hash=$2, submitted_at=now() WHERE id=$1 AND status='prepared'")
            .bind(id)
            .bind(&hash_s)
            .execute(&mut *lock)
            .await
            .map_err(|e| match e {
                sqlx::Error::Database(ref d) if d.is_unique_violation() => AppError::conflict("this transaction hash is already tracked"),
                o => o.into(),
            })?
            .rows_affected();
    lock.commit().await?;
    if updated != 1 {
        return Err(AppError::conflict("transaction was already submitted"));
    }
    st.audit(Some(user.id), "tx.submitted", serde_json::json!({ "id": id, "tx_hash": hash_s, "chain_id": row.chain_id })).await?;
    Ok(Json(load_one(&st, user.id, id).await?))
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct TxView {
    pub id: Uuid,
    pub chain_id: i64,
    pub from_address: String,
    pub to_address: String,
    pub value_wei: Decimal,
    pub label: String,
    /// prepared | submitted | confirmed | reverted | expired | dropped
    pub status: String,
    pub tx_hash: Option<String>,
    pub gas_used: Option<i64>,
    pub effective_gas_price: Option<Decimal>,
    pub block_number: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
    pub simulation: serde_json::Value,
    pub risk: serde_json::Value,
    #[sqlx(skip)]
    pub environment: Option<&'static str>,
    #[sqlx(skip)]
    pub explorer_url: Option<String>,
}

const TX_COLS: &str = "id, chain_id, from_address, to_address, value_wei, label, status, tx_hash, gas_used, effective_gas_price, block_number, created_at, submitted_at, confirmed_at, expires_at, simulation, risk";

fn decorate(mut t: TxView) -> TxView {
    if let Some(n) = networks::by_chain_id(t.chain_id as u64) {
        t.environment = Some(env_label(n.kind));
        t.explorer_url = t.tx_hash.as_deref().and_then(|h| n.tx_url(h));
    }
    t
}

async fn load_one(st: &AppState, user: Uuid, id: Uuid) -> AppResult<TxView> {
    let t: TxView = sqlx::query_as(&format!("SELECT {TX_COLS} FROM transactions WHERE id=$1 AND user_id=$2"))
        .bind(id)
        .bind(user)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(|| AppError::not_found("transaction not found"))?;
    Ok(decorate(t))
}

#[utoipa::path(get, path = "/api/transactions/{id}", responses((status = 200, body = TxView)))]
pub async fn get_one(State(st): State<AppState>, user: AuthUser, Path(id): Path<Uuid>) -> AppResult<Json<TxView>> {
    Ok(Json(load_one(&st, user.id, id).await?))
}

#[derive(Deserialize)]
pub struct ListQuery {
    limit: Option<i64>,
}

#[utoipa::path(get, path = "/api/transactions", responses((status = 200, body = Vec<TxView>)))]
pub async fn list(State(st): State<AppState>, user: AuthUser, Query(q): Query<ListQuery>) -> AppResult<Json<Vec<TxView>>> {
    let rows: Vec<TxView> =
        sqlx::query_as(&format!("SELECT {TX_COLS} FROM transactions WHERE user_id=$1 ORDER BY created_at DESC LIMIT $2"))
            .bind(user.id)
            .bind(q.limit.unwrap_or(50).clamp(1, 200))
            .fetch_all(&st.db)
            .await?;
    Ok(Json(rows.into_iter().map(decorate).collect()))
}

/// One monitoring pass. Idempotent; safe to run from multiple instances (state transitions are guarded).
pub async fn monitor_once(st: &AppState) -> AppResult<usize> {
    let expired = sqlx::query("UPDATE transactions SET status='expired' WHERE status='prepared' AND expires_at < now()")
        .execute(&st.db)
        .await?
        .rows_affected();
    if expired > 0 {
        tracing::info!(count = expired, "expired stale prepared transactions");
    }

    type Pending = (Uuid, Uuid, i64, String, DateTime<Utc>, Option<Vec<u8>>, String);
    let pending: Vec<Pending> = sqlx::query_as("SELECT id, user_id, chain_id, tx_hash, submitted_at,safe_digest,to_address FROM transactions WHERE status='submitted' AND tx_hash IS NOT NULL AND submitted_at IS NOT NULL LIMIT 200")
        .fetch_all(&st.db).await?;
    let mut changed = 0;
    for (id, user, chain_id, hash, submitted_at, safe_digest, target) in pending {
        let Ok(chain) = st.chains.get(chain_id as u64) else { continue };
        let Ok(h) = B256::from_str(&hash) else { continue };
        match chain.receipt(h).await {
            Ok(Some(r)) => {
                let needed = chain.info.confirmations;
                if r.confirmations < needed && r.success {
                    continue;
                } // keep waiting for finality policy
                let status = if let Some(d) = safe_digest {
                    use crate::execution::{ExecutionProvider, Outcome, Safe};
                    let Ok(addr) = target.parse() else { continue };
                    match Safe(addr).monitor(chain, h, B256::from_slice(&d)).await {
                        Ok(Outcome::Confirmed) => "confirmed",
                        Ok(Outcome::Failed) => "reverted",
                        _ => continue,
                    }
                } else if r.success {
                    "confirmed"
                } else {
                    "reverted"
                };
                let n = sqlx::query("UPDATE transactions SET status=$2, block_number=$3, gas_used=$4, effective_gas_price=$5, confirmed_at=now() WHERE id=$1 AND status='submitted'")
                    .bind(id).bind(status).bind(r.block_number as i64).bind(r.gas_used as i64).bind(Decimal::from(r.effective_gas_price)).execute(&st.db).await?.rows_affected();
                if n == 1 {
                    changed += 1;
                    st.audit(
                        Some(user),
                        &format!("tx.{status}"),
                        serde_json::json!({ "id": id, "tx_hash": hash, "block": r.block_number, "confirmations": r.confirmations }),
                    )
                    .await?;
                }
            }
            Ok(None) => {
                if Utc::now() - submitted_at > Duration::minutes(30) && !chain.tx_known(h).await.unwrap_or(true) {
                    let n = sqlx::query("UPDATE transactions SET status='dropped' WHERE id=$1 AND status='submitted'")
                        .bind(id)
                        .execute(&st.db)
                        .await?
                        .rows_affected();
                    if n == 1 {
                        changed += 1;
                        st.audit(Some(user), "tx.dropped", serde_json::json!({ "id": id, "tx_hash": hash })).await?;
                    }
                }
            }
            Err(e) => tracing::warn!(%id, error = %e, "receipt lookup failed; will retry"),
        }
    }
    Ok(changed)
}

pub fn spawn_monitor(st: AppState, mut shutdown: tokio::sync::watch::Receiver<bool>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(st.cfg.monitor_interval_secs));
        loop {
            tokio::select! {
                _ = tick.tick() => { if let Err(e) = monitor_once(&st).await { tracing::error!(error = %e, "transaction monitor pass failed"); } }
                _ = shutdown.changed() => break,
            }
        }
    })
}

pub fn router() -> Router<AppState> {
    Router::new().route("/", get(list)).route("/prepare", post(prepare)).route("/{id}", get(get_one)).route("/{id}/submit", post(submit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::defi::risk::tests::limits;
    use alloy::primitives::address;
    use rust_decimal_macros::dec;

    fn sim(ok: bool) -> Simulation {
        Simulation {
            success: ok,
            gas_limit: Some(50_000),
            revert_reason: (!ok).then(|| "execution reverted".into()),
            max_fee_per_gas_wei: Some("1000000000".into()),
            max_priority_fee_per_gas_wei: Some("1000000".into()),
            max_gas_cost_wei: Some("50000000000000".into()),
            block_number: 1,
        }
    }
    fn approve_data(amount: U256) -> Vec<u8> {
        let mut d = APPROVE_SELECTOR.to_vec();
        d.extend_from_slice(&[0u8; 12]);
        d.extend_from_slice(address!("1111111111111111111111111111111111111111").as_slice());
        d.extend_from_slice(&amount.to_be_bytes::<32>());
        d
    }
    fn input<'a>(
        kind: NetworkKind,
        data: &'a [u8],
        sim: &'a Simulation,
        lim: &'a crate::defi::risk::Limits,
        price: Option<Decimal>,
        value: U256,
    ) -> TxRiskInput<'a> {
        TxRiskInput {
            kind,
            value_wei: value,
            data,
            to: address!("2222222222222222222222222222222222222222"),
            from: address!("3333333333333333333333333333333333333333"),
            sim,
            native_price_usd: price,
            limits: lim,
        }
    }

    #[test]
    fn detects_unlimited_approval() {
        assert_eq!(approval_amount(&approve_data(U256::MAX)), Some(U256::MAX));
        assert_eq!(approval_amount(&approve_data(U256::from(5u8))), Some(U256::from(5u8)));
        assert_eq!(approval_amount(&[1, 2, 3]), None);
        let (s, l) = (sim(true), limits());
        let r = assess_tx(&input(NetworkKind::Testnet, &approve_data(U256::MAX), &s, &l, None, U256::ZERO));
        assert!(r.is_blocked());
        let r = assess_tx(&input(NetworkKind::Testnet, &approve_data(U256::from(1000u32)), &s, &l, None, U256::ZERO));
        assert!(!r.is_blocked() && !r.warnings.is_empty());
    }
    #[test]
    fn failed_simulation_blocks() {
        let (s, l) = (sim(false), limits());
        assert!(assess_tx(&input(NetworkKind::Testnet, &[], &s, &l, None, U256::ZERO)).is_blocked());
    }
    #[test]
    fn pause_blocks() {
        let (s, mut l) = (sim(true), limits());
        l.emergency_paused = true;
        assert!(assess_tx(&input(NetworkKind::Testnet, &[], &s, &l, None, U256::ZERO)).is_blocked());
    }
    #[test]
    fn mainnet_needs_a_price_and_respects_limit() {
        let (s, l) = (sim(true), limits()); // max tx $500, max gas $10
        let one_eth = U256::from(10u8).pow(U256::from(18u8));
        assert!(assess_tx(&input(NetworkKind::Mainnet, &[], &s, &l, None, U256::ZERO)).is_blocked(), "no price => blocked");
        assert!(assess_tx(&input(NetworkKind::Mainnet, &[], &s, &l, Some(dec!(2500)), one_eth))
            .blocking
            .iter()
            .any(|b| b.contains("max transaction")));
        let small = one_eth / U256::from(100u8); // 0.01 ETH = $25
        let r = assess_tx(&input(NetworkKind::Mainnet, &[], &s, &l, Some(dec!(2500)), small));
        assert!(!r.is_blocked(), "{:?}", r.blocking);
        assert!(r.warnings.iter().any(|w| w.contains("LIVE MAINNET")));
    }
    #[test]
    fn testnet_skips_usd_limits_but_says_so() {
        let (s, l) = (sim(true), limits());
        let r = assess_tx(&input(NetworkKind::Testnet, &[], &s, &l, None, U256::from(10u8).pow(U256::from(20u8))));
        assert!(!r.is_blocked());
        assert!(r.warnings.iter().any(|w| w.contains("Testnet")));
    }
}
