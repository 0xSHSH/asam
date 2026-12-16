//! Multi-owner native transfers. Keys and typed signing stay in the owner's wallet.
use crate::{
    auth::AuthUser,
    chain::rpc,
    error::{AppError, AppResult},
    execution::{Call, ExecutionProvider, Safe},
    state::AppState,
    strategy,
    units::{parse_u256, units_to_decimal},
};
use alloy::{
    primitives::{Address, Bytes, Signature, B256},
    providers::Provider,
};
use axum::{extract::State, Json};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    chain_id: u64,
    recipient: Address,
    amount_wei: String,
    digest: Option<B256>,
    signature: Option<String>,
}
pub async fn proposal(State(st): State<AppState>, user: AuthUser, Json(req): Json<Request>) -> AppResult<Json<Value>> {
    let c = st.chains.get(req.chain_id)?;
    let safe = Safe(
        std::env::var(format!("SAFE_ADDRESS_{}", req.chain_id))
            .ok()
            .and_then(|s| s.parse::<Address>().ok())
            .filter(|a| !a.is_zero())
            .ok_or_else(|| AppError::bad_request("No operator-verified Safe configured on this chain"))?,
    );
    let value = parse_u256(&req.amount_wei).map_err(AppError::bad_request)?;
    if value.is_zero() || req.recipient.is_zero() || req.recipient == safe.0 {
        return Err(AppError::bad_request("Invalid recipient or amount"));
    }
    let limits = strategy::load(&st, user.id).await?;
    if limits.emergency_paused || (!limits.allowed_chains.is_empty() && !limits.allowed_chains.contains(&req.chain_id)) {
        return Err(AppError::forbidden("Paused or disallowed chain"));
    }
    let call = Call { to: req.recipient, value, data: Bytes::new() };
    let p = safe.proposal(c, &call).await?;
    if !p.owners.contains(&user.address()) {
        return Err(AppError::forbidden("Only a current Safe owner can access this proposal"));
    }
    if req.digest.is_some_and(|h| h != p.digest) {
        return Err(AppError::conflict("Safe nonce or proposal changed"));
    }
    if c.native_balance(safe.0).await? < value || !rpc("recipient code", c.provider().get_code_at(req.recipient)).await?.is_empty() {
        return Err(AppError::bad_request("Insufficient Safe funds or recipient has contract code"));
    }
    if c.info.kind == crate::networks::NetworkKind::Mainnet {
        let id = c.info.native_price_id.ok_or_else(|| AppError::forbidden("Missing price ID"))?;
        let prices = st.prices.current(&[id.into()]).await?;
        let usd = prices
            .get(id)
            .filter(|v| v.age_secs <= crate::defi::llama::MAX_PRICE_AGE_SECS)
            .and_then(|price| units_to_decimal(value, 18)?.checked_mul(price.usd));
        if usd.is_none_or(|v| v > limits.max_tx_value_usd) {
            return Err(AppError::forbidden("Missing fresh price or transfer above strategy limit"));
        }
    }
    if let Some(s) = req.signature {
        let sig = s.parse::<Signature>().map_err(|_| AppError::bad_request("Invalid signature"))?;
        if req.digest != Some(p.digest) || sig.recover_address_from_prehash(&p.digest).ok() != Some(user.address()) {
            return Err(AppError::forbidden("Signature must match this proposal and session"));
        }
        sqlx::query("INSERT INTO safe_approvals(digest,owner_id,signature,expires_at) VALUES($1,$2,$3,now()+interval '24 hours') ON CONFLICT(digest,owner_id) DO UPDATE SET signature=excluded.signature,expires_at=excluded.expires_at").bind(p.digest.as_slice()).bind(user.id).bind(sig.as_bytes().to_vec()).execute(&st.db).await?;
    }
    let rows: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT signature FROM safe_approvals WHERE digest=$1 AND expires_at>now() ORDER BY owner_id")
            .bind(p.digest.as_slice())
            .fetch_all(&st.db)
            .await?;
    let mut owners = vec![];
    let mut sigs = vec![];
    for row in rows {
        let Ok(sig) = Signature::try_from(row.as_slice()) else { continue };
        let Ok(addr) = sig.recover_address_from_prehash(&p.digest) else { continue };
        if p.owners.contains(&addr) && !owners.contains(&addr) {
            owners.push(addr);
            sigs.push(sig)
        }
    }
    let mut data = None;
    if alloy::primitives::U256::from(sigs.len()) >= p.threshold {
        let outer = safe.envelope(c, call, &sigs).await?;
        sqlx::query("INSERT INTO planned_calls(user_id,chain_id,target,calldata,amount,expires_at,safe_digest) VALUES($1,$2,$3,$4,0,now()+interval '5 minutes',$5)").bind(user.id).bind(req.chain_id as i64).bind(format!("{:#x}",safe.0)).bind(outer.data.as_ref()).bind(p.digest.as_slice()).execute(&st.db).await?;
        data = Some(outer.data);
    }
    Ok(Json(
        json!({"safe":safe.0,"chain_id":req.chain_id,"recipient":req.recipient,"amount_wei":value.to_string(),"nonce":p.nonce.to_string(),"owners":p.owners,"approved":owners,"threshold":p.threshold.to_string(),"digest":p.digest,"data":data}),
    ))
}
