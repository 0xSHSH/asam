//! Blockchain access: balances, ERC-20 metadata, simulation, gas, receipts, raw tx submission.
//! The server never holds keys; it only reads chain state and relays transactions the
//! user's wallet already signed.

use crate::{
    config::Config,
    error::{AppError, AppResult},
    networks::{self, NetworkInfo},
};
use alloy::{
    consensus::Transaction as _,
    network::TransactionResponse,
    primitives::{Address, Bytes, B256, U256},
    providers::{DynProvider, Provider, ProviderBuilder},
    rpc::types::TransactionRequest,
    sol,
};
use serde::{Deserialize, Serialize};
use std::future::IntoFuture;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::time::timeout;

sol! {
    #[sol(rpc)]
    interface IERC20 {
        function balanceOf(address owner) external view returns (uint256);
        function decimals() external view returns (uint8);
        function symbol() external view returns (string);
        function allowance(address owner, address spender) external view returns (uint256);
        function approve(address spender, uint256 amount) external returns (bool);
        function transfer(address to, uint256 amount) external returns (bool);
    }
}

const RPC_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct ChainClient {
    pub info: &'static NetworkInfo,
    provider: DynProvider,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Simulation {
    pub success: bool,
    /// Gas estimate with a safety margin applied (None if simulation reverted).
    pub gas_limit: Option<u64>,
    pub revert_reason: Option<String>,
    /// Max fee per gas the estimate was based on, in wei (decimal string).
    pub max_fee_per_gas_wei: Option<String>,
    /// Priority fee the estimate was based on, in wei (decimal string). Absent on older stored simulations.
    #[serde(default)]
    pub max_priority_fee_per_gas_wei: Option<String>,
    /// Upper bound on gas cost in wei: gas_limit * max_fee_per_gas (decimal string).
    pub max_gas_cost_wei: Option<String>,
    pub block_number: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReceiptInfo {
    pub success: bool,
    pub block_number: u64,
    pub gas_used: u64,
    pub effective_gas_price: u128,
    /// Current head minus inclusion block plus one.
    pub confirmations: u64,
}

#[derive(Debug, Clone)]
pub struct TxView {
    pub from: Address,
    pub to: Option<Address>,
    pub value: U256,
    pub input: Bytes,
    pub chain_id: Option<u64>,
    pub nonce: u64,
    pub gas_limit: u64,
    /// EIP-2718 transaction type (2 = EIP-1559).
    pub tx_type: u8,
    pub max_fee_per_gas: u128,
    pub access_list_len: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TokenMeta {
    pub symbol: String,
    pub decimals: u8,
}

pub(crate) async fn rpc<T, E: std::fmt::Display, F: IntoFuture<Output = Result<T, E>>>(what: &str, fut: F) -> AppResult<T> {
    match timeout(RPC_TIMEOUT, fut.into_future()).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(_)) => {
            tracing::warn!(op = what, "rpc call failed");
            Err(AppError::upstream(format!("RPC call failed: {what}")))
        }
        Err(_) => {
            tracing::warn!(op = what, "rpc call timed out");
            Err(AppError::upstream(format!("RPC timed out: {what}")))
        }
    }
}

impl ChainClient {
    /// Read-only access for protocol adapters (they build calls; they never get a signer).
    pub(crate) fn provider(&self) -> &DynProvider {
        &self.provider
    }

    pub fn new(info: &'static NetworkInfo, url: url::Url) -> Self {
        let provider = ProviderBuilder::new().connect_http(url).erased();
        Self { info, provider }
    }

    /// Verifies that the endpoint really serves the expected chain (guards against a
    /// misconfigured or malicious RPC pointing at another network).
    pub async fn verify_chain_id(&self) -> AppResult<()> {
        let id = rpc("eth_chainId", self.provider.get_chain_id()).await?;
        if id != self.info.chain_id {
            return Err(AppError::upstream(format!("RPC for {} reports chain id {id}, expected {}", self.info.name, self.info.chain_id)));
        }
        Ok(())
    }

    pub async fn native_balance(&self, who: Address) -> AppResult<U256> {
        rpc("eth_getBalance", self.provider.get_balance(who)).await
    }

    pub async fn block_number(&self) -> AppResult<u64> {
        rpc("eth_blockNumber", self.provider.get_block_number()).await
    }

    pub async fn gas_price_wei(&self) -> AppResult<u128> {
        rpc("eth_gasPrice", self.provider.get_gas_price()).await
    }

    pub async fn nonce(&self, who: Address) -> AppResult<u64> {
        rpc("eth_getTransactionCount", self.provider.get_transaction_count(who).pending()).await
    }

    pub async fn erc20_meta(&self, token: Address) -> AppResult<TokenMeta> {
        let c = IERC20::new(token, &self.provider);
        let decimals = rpc("erc20.decimals", c.decimals().call()).await?;
        let symbol = rpc("erc20.symbol", c.symbol().call()).await?;
        // Defensive: token-controlled strings are untrusted display data.
        let symbol: String = symbol.chars().filter(|c| c.is_ascii_graphic()).take(16).collect();
        if symbol.is_empty() {
            return Err(AppError::bad_request("token has no usable symbol"));
        }
        Ok(TokenMeta { symbol, decimals })
    }

    pub async fn erc20_balance(&self, token: Address, owner: Address) -> AppResult<U256> {
        let c = IERC20::new(token, &self.provider);
        rpc("erc20.balanceOf", c.balanceOf(owner).call()).await
    }

    pub async fn erc20_allowance(&self, token: Address, owner: Address, spender: Address) -> AppResult<U256> {
        let c = IERC20::new(token, &self.provider);
        rpc("erc20.allowance", c.allowance(owner, spender).call()).await
    }

    /// Dry-runs a transaction with `eth_call` and estimates gas. Never broadcasts.
    pub async fn simulate(&self, from: Address, to: Address, value: U256, data: Bytes) -> AppResult<Simulation> {
        let block_number = self.block_number().await?;
        let req = TransactionRequest::default().from(from).to(to).value(value).input(data.into());

        let fees = rpc("eth_feeHistory", self.provider.estimate_eip1559_fees()).await.ok();
        let (max_fee, priority_fee) = match fees {
            Some(f) => (f.max_fee_per_gas, f.max_priority_fee_per_gas),
            None => {
                let g = rpc("eth_gasPrice", self.provider.get_gas_price()).await?;
                (g, g)
            }
        };

        match timeout(RPC_TIMEOUT, self.provider.estimate_gas(req.clone()).into_future()).await {
            Err(_) => Err(AppError::upstream("RPC timed out: eth_estimateGas")),
            Ok(Ok(gas)) => {
                // Estimates sometimes land exactly at the limit; add 20%.
                let gas_limit = gas.saturating_add(gas / 5);
                let cost = U256::from(gas_limit).saturating_mul(U256::from(max_fee));
                // eth_estimateGas does not always enforce the sender's balance, so check it explicitly:
                // the account must cover the value plus the worst-case gas cost.
                let balance = self.native_balance(from).await?;
                let required = value.saturating_add(cost);
                if balance < required {
                    return Ok(Simulation {
                        success: false,
                        gas_limit: None,
                        revert_reason: Some(format!(
                            "insufficient funds: balance {balance} wei, required {required} wei (value + max gas)"
                        )),
                        max_fee_per_gas_wei: Some(max_fee.to_string()),
                        max_priority_fee_per_gas_wei: Some(priority_fee.to_string()),
                        max_gas_cost_wei: Some(cost.to_string()),
                        block_number,
                    });
                }
                Ok(Simulation {
                    success: true,
                    gas_limit: Some(gas_limit),
                    revert_reason: None,
                    max_fee_per_gas_wei: Some(max_fee.to_string()),
                    max_priority_fee_per_gas_wei: Some(priority_fee.to_string()),
                    max_gas_cost_wei: Some(cost.to_string()),
                    block_number,
                })
            }
            Ok(Err(e)) => {
                let msg = e.to_string();
                // JSON-RPC execution errors (revert / insufficient funds) are a valid simulation
                // outcome. Transport errors are not.
                if e.as_error_resp().is_some() {
                    Ok(Simulation {
                        success: false,
                        gas_limit: None,
                        revert_reason: Some(sanitize(&msg)),
                        max_fee_per_gas_wei: Some(max_fee.to_string()),
                        max_priority_fee_per_gas_wei: Some(priority_fee.to_string()),
                        max_gas_cost_wei: None,
                        block_number,
                    })
                } else {
                    tracing::warn!("estimate_gas transport failure");
                    Err(AppError::upstream("RPC call failed: eth_estimateGas"))
                }
            }
        }
    }

    pub async fn receipt(&self, hash: B256) -> AppResult<Option<ReceiptInfo>> {
        let r = rpc("eth_getTransactionReceipt", self.provider.get_transaction_receipt(hash)).await?;
        let Some(r) = r else { return Ok(None) };
        let head = self.block_number().await?;
        let Some(block) = r.block_number else { return Ok(None) };
        if r.transaction_hash != hash || r.block_hash.is_none() || block > head {
            return Err(AppError::upstream("inconsistent receipt"));
        }
        Ok(Some(ReceiptInfo {
            success: r.status(),
            block_number: block,
            gas_used: r.gas_used,
            effective_gas_price: r.effective_gas_price,
            confirmations: head.saturating_sub(block).saturating_add(1),
        }))
    }

    /// Is the transaction known to the node (mempool or mined)?
    pub async fn tx_known(&self, hash: B256) -> AppResult<bool> {
        Ok(rpc("eth_getTransactionByHash", self.provider.get_transaction_by_hash(hash)).await?.is_some())
    }

    pub async fn send_raw(&self, raw: Bytes) -> AppResult<B256> {
        match timeout(RPC_TIMEOUT, self.provider.send_raw_transaction(&raw)).await {
            Err(_) => Err(AppError::upstream("RPC timed out: eth_sendRawTransaction")),
            Ok(Ok(pending)) => Ok(*pending.tx_hash()),
            Ok(Err(e)) if e.as_error_resp().is_some() => {
                Err(AppError::bad_request(format!("node rejected transaction: {}", sanitize(&e.to_string()))))
            }
            Ok(Err(_)) => {
                tracing::warn!("send_raw transport failure");
                Err(AppError::upstream("RPC call failed: eth_sendRawTransaction"))
            }
        }
    }

    /// Fetch a transaction exactly as the node sees it (mempool or mined).
    pub async fn get_tx(&self, hash: B256) -> AppResult<Option<TxView>> {
        let t = rpc("eth_getTransactionByHash", self.provider.get_transaction_by_hash(hash)).await?;
        Ok(t.map(|t| TxView {
            from: t.from(),
            to: t.to(),
            value: t.value(),
            input: t.input().clone(),
            chain_id: t.chain_id(),
            nonce: t.nonce(),
            gas_limit: t.gas_limit(),
            tx_type: alloy::eips::Typed2718::ty(&t),
            max_fee_per_gas: alloy::consensus::Transaction::max_fee_per_gas(&t),
            access_list_len: t.access_list().map_or(0, |a| a.0.len()),
        }))
    }
}

/// Error strings come from a remote node; keep them short and printable.
fn sanitize(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(300).collect()
}

/// All configured, chain-id-verified network clients.
#[derive(Clone, Default)]
pub struct ChainRegistry {
    clients: Arc<BTreeMap<u64, ChainClient>>,
}

impl ChainRegistry {
    pub fn from_config(cfg: &Config) -> Self {
        let clients = cfg
            .rpc_urls
            .iter()
            .filter_map(|(id, url)| networks::by_chain_id(*id).map(|info| (*id, ChainClient::new(info, url.clone()))))
            .collect();
        Self { clients: Arc::new(clients) }
    }

    pub fn get(&self, chain_id: u64) -> AppResult<&ChainClient> {
        self.clients.get(&chain_id).ok_or_else(|| AppError::bad_request(format!("network {chain_id} is not enabled on this server")))
    }

    pub fn all(&self) -> impl Iterator<Item = &ChainClient> {
        self.clients.values()
    }

    pub async fn verify_all(&self) -> Vec<(u64, AppResult<()>)> {
        let mut out = Vec::new();
        for c in self.all() {
            out.push((c.info.chain_id, c.verify_chain_id().await));
        }
        out
    }
}
