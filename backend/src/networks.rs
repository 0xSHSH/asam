//! Network registry. Chain IDs and explorers are well-known public facts.
//! RPC URLs always come from configuration (never hardcoded). No contract
//! addresses are baked in: protocol addresses are only ever used when they come
//! from a verified source (data provider response or explicit configuration).

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum NetworkKind {
    Mainnet,
    Testnet,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct NetworkInfo {
    pub chain_id: u64,
    pub key: &'static str,
    pub name: &'static str,
    pub kind: NetworkKind,
    pub native_symbol: &'static str,
    pub explorer_url: &'static str,
    /// Blocks to wait before a transaction is shown as final.
    pub confirmations: u64,
    /// Chain name as used by DefiLlama (None for testnets: no yield data exists).
    #[serde(skip)]
    pub llama_chain: Option<&'static str>,
    /// DefiLlama coin id for native-asset pricing (None for testnets).
    #[serde(skip)]
    pub native_price_id: Option<&'static str>,
}

pub const NETWORKS: &[NetworkInfo] = &[
    NetworkInfo {
        chain_id: 11155111,
        key: "sepolia",
        name: "Ethereum Sepolia",
        kind: NetworkKind::Testnet,
        native_symbol: "ETH",
        explorer_url: "https://sepolia.etherscan.io",
        confirmations: 2,
        llama_chain: None,
        native_price_id: None,
    },
    NetworkInfo {
        chain_id: 84532,
        key: "base-sepolia",
        name: "Base Sepolia",
        kind: NetworkKind::Testnet,
        native_symbol: "ETH",
        explorer_url: "https://sepolia.basescan.org",
        confirmations: 2,
        llama_chain: None,
        native_price_id: None,
    },
    NetworkInfo {
        chain_id: 31337,
        key: "local",
        name: "Local development chain",
        kind: NetworkKind::Testnet,
        native_symbol: "ETH",
        explorer_url: "",
        confirmations: 1,
        llama_chain: None,
        native_price_id: None,
    },
    NetworkInfo {
        chain_id: 1,
        key: "ethereum",
        name: "Ethereum",
        kind: NetworkKind::Mainnet,
        native_symbol: "ETH",
        explorer_url: "https://etherscan.io",
        confirmations: 12,
        llama_chain: Some("Ethereum"),
        native_price_id: Some("coingecko:ethereum"),
    },
    NetworkInfo {
        chain_id: 8453,
        key: "base",
        name: "Base",
        kind: NetworkKind::Mainnet,
        native_symbol: "ETH",
        explorer_url: "https://basescan.org",
        confirmations: 6,
        llama_chain: Some("Base"),
        native_price_id: Some("coingecko:ethereum"),
    },
    NetworkInfo {
        chain_id: 42161,
        key: "arbitrum",
        name: "Arbitrum One",
        kind: NetworkKind::Mainnet,
        native_symbol: "ETH",
        explorer_url: "https://arbiscan.io",
        confirmations: 6,
        llama_chain: Some("Arbitrum"),
        native_price_id: Some("coingecko:ethereum"),
    },
    NetworkInfo {
        chain_id: 10,
        key: "optimism",
        name: "OP Mainnet",
        kind: NetworkKind::Mainnet,
        native_symbol: "ETH",
        explorer_url: "https://optimistic.etherscan.io",
        confirmations: 6,
        llama_chain: Some("Optimism"),
        native_price_id: Some("coingecko:ethereum"),
    },
];

pub fn by_chain_id(id: u64) -> Option<&'static NetworkInfo> {
    NETWORKS.iter().find(|n| n.chain_id == id)
}
pub fn by_key(key: &str) -> Option<&'static NetworkInfo> {
    NETWORKS.iter().find(|n| n.key == key)
}
pub fn by_llama_chain(name: &str) -> Option<&'static NetworkInfo> {
    NETWORKS.iter().find(|n| n.llama_chain.is_some_and(|c| c.eq_ignore_ascii_case(name)))
}

impl NetworkInfo {
    pub fn tx_url(&self, hash: &str) -> Option<String> {
        (!self.explorer_url.is_empty()).then(|| format!("{}/tx/{}", self.explorer_url, hash))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chain_ids_unique() {
        let mut ids: Vec<_> = NETWORKS.iter().map(|n| n.chain_id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), NETWORKS.len());
    }
    #[test]
    fn lookups() {
        assert_eq!(by_chain_id(8453).unwrap().key, "base");
        assert_eq!(by_llama_chain("arbitrum").unwrap().chain_id, 42161);
        assert!(by_llama_chain("Fantom").is_none());
        assert!(by_chain_id(31337).unwrap().tx_url("0x1").is_none());
    }
}
