//! Read-only adapters. No target address comes from a request.
use crate::{
    auth::AuthUser,
    chain::{rpc, ChainClient},
    error::{AppError, AppResult},
    state::AppState,
};
use alloy::{
    primitives::{Address, U256},
    sol,
};
use axum::{
    extract::{Path, State},
    Json,
};
use serde_json::{json, Value};
sol! {
 #[sol(rpc)]
 interface IManager {
 function factory() external view returns(address);
 function ownerOf(uint256 id) external view returns(address);
 function tokenOfOwnerByIndex(address user,uint256 i) external view returns(uint256);
 function positions(uint256 id) external view returns(uint96 nonce,address operator,address token0,address token1,uint24 fee,int24 lower,int24 upper,uint128 liquidity,uint256 growth0,uint256 growth1,uint128 owed0,uint128 owed1);
 function getPool(address a,address b,uint24 fee) external view returns(address);
 function token0() external view returns(address);
 function token1() external view returns(address);
 }
 #[sol(rpc)]
 interface IComet {
 function baseToken() external view returns(address);
 function baseScale() external view returns(uint64);
 function borrowBalanceOf(address user) external view returns(uint256);
 function numAssets() external view returns(uint8);
 function getAssetInfo(uint8 index) external view returns(uint8 offset,address asset,address priceFeed,uint64 scale,uint64 borrowCollateralFactor,uint64 liquidateCollateralFactor,uint64 liquidationFactor,uint128 supplyCap);
 function collateralBalanceOf(address user,address asset) external view returns(uint128);
 }
}
fn configured(name: &str, id: u64) -> AppResult<Address> {
    std::env::var(format!("{name}_{id}"))
        .ok()
        .and_then(|s| s.parse::<Address>().ok())
        .filter(|a| !a.is_zero())
        .ok_or_else(|| AppError::bad_request(format!("Missing or invalid {name}_{id}")))
}
fn mismatch() -> AppError {
    AppError::upstream("deployment cross-check failed")
}
async fn uniswap(c: &ChainClient, user: Address, id: u64) -> AppResult<Value> {
    let manager = configured("UNISWAP_V3_MANAGER", id)?;
    let factory = configured("UNISWAP_V3_FACTORY", id)?;
    let m = IManager::new(manager, c.provider());
    if rpc("factory", m.factory().call()).await? != factory {
        return Err(mismatch());
    }
    let count = c.erc20_balance(manager, user).await?;
    let mut rows = vec![];
    for i in 0..count.min(U256::from(50)).to::<usize>() {
        let nft = rpc("nft", m.tokenOfOwnerByIndex(user, U256::from(i)).call()).await?;
        if rpc("owner", m.ownerOf(nft).call()).await? != user {
            return Err(mismatch());
        }
        let r = rpc("position", m.positions(nft).call()).await?;
        let addr = rpc("pool", IManager::new(factory, c.provider()).getPool(r.token0, r.token1, r.fee).call()).await?;
        let pool = IManager::new(addr, c.provider());
        if rpc("factory", pool.factory().call()).await? != factory
            || rpc("token0", pool.token0().call()).await? != r.token0
            || rpc("token1", pool.token1().call()).await? != r.token1
        {
            return Err(mismatch());
        }
        rows.push(json!({"id":nft.to_string(),"pool":addr,"token0":r.token0,"token1":r.token1,"liquidity":r.liquidity.to_string(),"owed0":r.owed0.to_string(),"owed1":r.owed1.to_string()}));
    }
    Ok(json!({"count":count.to_string(),"positions":rows}))
}
async fn compound(c: &ChainClient, user: Address, id: u64) -> AppResult<Value> {
    let comet = configured("COMPOUND_COMET", id)?;
    let m = IComet::new(comet, c.provider());
    let base = rpc("base", m.baseToken().call()).await?;
    if base != configured("COMPOUND_BASE", id)?
        || Some(rpc("scale", m.baseScale().call()).await?) != 10u64.checked_pow(c.erc20_meta(base).await?.decimals.into())
    {
        return Err(mismatch());
    }
    let supplied = c.erc20_balance(comet, user).await?;
    let borrowed = rpc("debt", m.borrowBalanceOf(user).call()).await?;
    let mut collateral = vec![];
    for i in 0..rpc("assets", m.numAssets().call()).await? {
        let a = rpc("asset", m.getAssetInfo(i).call()).await?;
        if a.offset != i || a.asset.is_zero() {
            return Err(mismatch());
        }
        let amount = rpc("collateral", m.collateralBalanceOf(user, a.asset).call()).await?;
        if amount > 0 {
            collateral.push(json!({"asset":a.asset,"amount":amount.to_string()}));
        }
    }
    Ok(json!({"base":base,"supplied":supplied.to_string(),"borrowed":borrowed.to_string(),"collateral":collateral}))
}
pub async fn positions(State(st): State<AppState>, u: AuthUser, Path((name, id)): Path<(String, u64)>) -> AppResult<Json<Value>> {
    let c = st.chains.get(id)?;
    c.verify_chain_id().await?;
    match name.as_str() {
        "uniswap" => uniswap(c, u.address(), id).await.map(Json),
        "compound" => compound(c, u.address(), id).await.map(Json),
        _ => Err(AppError::not_found("unknown protocol")),
    }
}
