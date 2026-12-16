//! Typed configuration, validated once at startup. Missing/invalid values fail fast.

use crate::networks::{self, NetworkKind};
use anyhow::{bail, Context, Result};
use std::{collections::BTreeMap, net::SocketAddr};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEnv {
    Development,
    Test,
    Production,
}

#[derive(Clone)]
pub struct Config {
    pub env: AppEnv,
    pub bind_addr: SocketAddr,
    pub database_url: String,
    /// Exact origin of the web frontend, e.g. `https://app.example.com`.
    pub public_origin: Url,
    /// RPC endpoints, keyed by chain id. Networks without an RPC are disabled.
    pub rpc_urls: BTreeMap<u64, Url>,
    /// Aave V3 `Pool` proxy per chain, from `AAVE_V3_POOL_<chain id>`. Never defaulted: the operator
    /// must copy it from Aave's official address book, and ASAM cross-checks it on-chain before use.
    pub aave_v3_pools: BTreeMap<u64, alloy::primitives::Address>,
    pub enable_mainnet: bool,
    pub session_ttl_hours: i64,
    pub defillama_yields_url: Url,
    pub defillama_coins_url: Url,
    pub lifi_api_url: Url,
    pub lifi_api_key: Option<String>,
    pub rate_limit_per_second: u64,
    pub rate_limit_burst: u32,
    pub tx_prepare_ttl_secs: i64,
    pub monitor_interval_secs: u64,
}

// Never print secrets (RPC URLs often embed API keys).
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("env", &self.env)
            .field("bind_addr", &self.bind_addr)
            .field("public_origin", &self.public_origin.as_str())
            .field("rpc_chain_ids", &self.rpc_urls.keys().collect::<Vec<_>>())
            .field("enable_mainnet", &self.enable_mainnet)
            .finish_non_exhaustive()
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let req = |k: &str| get(k).filter(|v| !v.trim().is_empty()).with_context(|| format!("{k} must be set"));
        let url = |k: &str, default: &str| -> Result<Url> {
            let raw = get(k).filter(|v| !v.trim().is_empty()).unwrap_or_else(|| default.to_string());
            let u = Url::parse(&raw).with_context(|| format!("{k} is not a valid URL"))?;
            if !matches!(u.scheme(), "http" | "https")
                || u.host_str().is_none()
                || u.password().is_some()
                || !u.username().is_empty()
                || u.fragment().is_some()
                || u.query().is_some()
            {
                bail!("invalid HTTP base URL for {k}")
            }
            if get("APP_ENV").as_deref() == Some("production") && u.scheme() != "https" {
                bail!("{k} must be https in production")
            }
            Ok(u)
        };
        let num = |k: &str, default: u64| -> Result<u64> {
            match get(k).filter(|v| !v.trim().is_empty()) {
                Some(v) => v.parse().with_context(|| format!("{k} must be a non-negative integer")),
                None => Ok(default),
            }
        };

        let env = match get("APP_ENV").as_deref().unwrap_or("development") {
            "development" => AppEnv::Development,
            "test" => AppEnv::Test,
            "production" => AppEnv::Production,
            other => bail!("APP_ENV must be development|test|production, got '{other}'"),
        };

        let bind_addr = get("BIND_ADDR").unwrap_or_else(|| "127.0.0.1:8080".into()).parse().context("BIND_ADDR must be host:port")?;
        let database_url = req("DATABASE_URL")?;
        let public_origin = url("PUBLIC_ORIGIN", "http://localhost:3000")?;
        if public_origin.path() != "/" || public_origin.host_str().is_none() {
            bail!("PUBLIC_ORIGIN must be an origin like https://app.example.com (no path)");
        }
        let enable_mainnet = matches!(get("ENABLE_MAINNET").as_deref(), Some("true" | "1"));

        // RPC_URL_<chain id>
        let mut rpc_urls = BTreeMap::new();
        for net in networks::NETWORKS {
            let key = format!("RPC_URL_{}", net.chain_id);
            if let Some(raw) = get(&key).filter(|v| !v.trim().is_empty()) {
                let u = Url::parse(&raw).with_context(|| format!("{key} is not a valid URL"))?;
                if !matches!(u.scheme(), "http" | "https") {
                    bail!("{key} must be http(s)");
                }
                if env == AppEnv::Production && u.scheme() != "https" {
                    bail!("{key} must use https in production");
                }
                if net.kind == NetworkKind::Mainnet && !enable_mainnet {
                    bail!("{key} is a mainnet RPC but ENABLE_MAINNET is not true; refusing to start");
                }
                rpc_urls.insert(net.chain_id, u);
            }
        }
        let mut aave_v3_pools = BTreeMap::new();
        for chain_id in rpc_urls.keys() {
            let key = format!("AAVE_V3_POOL_{chain_id}");
            if let Some(raw) = get(&key).filter(|v| !v.trim().is_empty()) {
                let addr: alloy::primitives::Address = raw.trim().parse().with_context(|| format!("{key} is not a valid address"))?;
                if addr == alloy::primitives::Address::ZERO {
                    bail!("{key} must not be the zero address");
                }
                aave_v3_pools.insert(*chain_id, addr);
            }
        }
        if rpc_urls.is_empty() {
            bail!("at least one RPC_URL_<chain id> must be set (e.g. RPC_URL_11155111 for Sepolia)");
        }
        if env == AppEnv::Production && public_origin.scheme() != "https" {
            bail!("PUBLIC_ORIGIN must be https in production");
        }

        let session_ttl_hours = num("SESSION_TTL_HOURS", 24)? as i64;
        if !(1..=24 * 30).contains(&session_ttl_hours) {
            bail!("SESSION_TTL_HOURS must be 1..=720");
        }

        Ok(Self {
            env,
            bind_addr,
            database_url,
            public_origin,
            rpc_urls,
            aave_v3_pools,
            enable_mainnet,
            session_ttl_hours,
            defillama_yields_url: url("DEFILLAMA_YIELDS_URL", "https://yields.llama.fi")?,
            defillama_coins_url: url("DEFILLAMA_COINS_URL", "https://coins.llama.fi")?,
            lifi_api_url: url("LIFI_API_URL", "https://li.quest")?,
            lifi_api_key: get("LIFI_API_KEY").filter(|v| !v.is_empty()),
            rate_limit_per_second: num("RATE_LIMIT_PER_SECOND", 10)?.max(1),
            rate_limit_burst: u32::try_from(num("RATE_LIMIT_BURST", 30)?.max(1))?,
            tx_prepare_ttl_secs: match num("TX_PREPARE_TTL_SECS", 600)? {
                v @ 1..=3600 => v as i64,
                _ => bail!("preparation TTL outside 1..3600"),
            },
            monitor_interval_secs: num("MONITOR_INTERVAL_SECS", 6)?.max(1),
        })
    }

    pub fn cookie_secure(&self) -> bool {
        self.env == AppEnv::Production
    }
    pub fn siwe_domain(&self) -> String {
        let host = self.public_origin.host_str().unwrap_or("localhost");
        match self.public_origin.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lookup(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| pairs.iter().find(|(a, _)| *a == k).map(|(_, v)| v.to_string())
    }
    #[test]
    fn requires_database_url() {
        let e = Config::from_lookup(lookup(&[("RPC_URL_31337", "http://localhost:8545")])).unwrap_err();
        assert!(e.to_string().contains("DATABASE_URL"));
    }
    #[test]
    fn requires_an_rpc() {
        let e = Config::from_lookup(lookup(&[("DATABASE_URL", "postgres://x")])).unwrap_err();
        assert!(e.to_string().contains("RPC_URL_"));
    }
    #[test]
    fn mainnet_rpc_needs_opt_in() {
        let e = Config::from_lookup(lookup(&[("DATABASE_URL", "postgres://x"), ("RPC_URL_1", "https://rpc.example")])).unwrap_err();
        assert!(e.to_string().contains("ENABLE_MAINNET"));
        let ok = Config::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://x"),
            ("RPC_URL_1", "https://rpc.example"),
            ("ENABLE_MAINNET", "true"),
        ]));
        assert!(ok.is_ok());
    }
    #[test]
    fn production_requires_https() {
        let e = Config::from_lookup(lookup(&[
            ("APP_ENV", "production"),
            ("DATABASE_URL", "postgres://x"),
            ("RPC_URL_31337", "http://localhost:8545"),
        ]))
        .unwrap_err();
        assert!(e.to_string().contains("https"));
    }
    #[test]
    fn debug_does_not_leak_rpc_url() {
        let c =
            Config::from_lookup(lookup(&[("DATABASE_URL", "postgres://u:secret@h/db"), ("RPC_URL_31337", "http://localhost:8545/KEY123")]))
                .unwrap();
        let s = format!("{c:?}");
        assert!(!s.contains("secret") && !s.contains("KEY123"));
        assert_eq!(c.siwe_domain(), "localhost:3000");
    }
}
