//! DefiLlama yields + price clients. Real HTTP with timeout, retry/backoff, 429 handling,
//! tolerant parsing, and short-lived caching. All money values are normalised to `Decimal`.

use crate::error::{AppError, AppResult};
use rust_decimal::Decimal;
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::RwLock;
use url::Url;

const YIELDS_TTL: Duration = Duration::from_secs(300);
const PRICE_TTL: Duration = Duration::from_secs(60);
/// Prices older than this are considered stale and must not drive decisions.
pub const MAX_PRICE_AGE_SECS: i64 = 900;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct Opportunity {
    pub pool_id: String,
    pub chain_id: u64,
    pub chain: String,
    pub protocol: String,
    pub symbol: String,
    pub pool_meta: Option<String>,
    pub tvl_usd: Decimal,
    /// All APY values are percentages (5.2 means 5.2%).
    pub apy_total: Decimal,
    pub apy_base: Option<Decimal>,
    pub apy_reward: Option<Decimal>,
    pub apy_mean_30d: Option<Decimal>,
    pub apy_change_30d_pct_points: Option<Decimal>,
    /// Standard deviation of APY as reported by the data source (volatility proxy).
    pub apy_sigma: Option<Decimal>,
    pub stablecoin: bool,
    pub il_risk: bool,
    pub multi_asset_exposure: bool,
    pub outlier: bool,
    pub observations: Option<u32>,
    pub underlying_tokens: Vec<String>,
}

#[derive(Deserialize)]
struct YieldsResponse {
    data: Vec<RawPool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPool {
    chain: Option<String>,
    project: Option<String>,
    symbol: Option<String>,
    pool: Option<String>,
    pool_meta: Option<String>,
    tvl_usd: Option<serde_json::Number>,
    apy: Option<serde_json::Number>,
    apy_base: Option<serde_json::Number>,
    apy_reward: Option<serde_json::Number>,
    apy_mean30d: Option<serde_json::Number>,
    apy_pct30d: Option<serde_json::Number>,
    sigma: Option<serde_json::Number>,
    count: Option<u32>,
    stablecoin: Option<bool>,
    il_risk: Option<String>,
    exposure: Option<String>,
    outlier: Option<bool>,
    underlying_tokens: Option<Vec<String>>,
}

/// Converts a JSON number to `Decimal` WITHOUT doing any arithmetic in binary floating point.
/// `serde_json::Number` renders the shortest decimal string that round-trips (or the original
/// text when `arbitrary_precision` is on), so `0.00001234` becomes exactly 0.00001234 rather than
/// the nearest binary fraction. Values `Decimal` cannot represent are rejected, never rounded.
pub(crate) fn number_to_decimal(n: serde_json::Number) -> Option<Decimal> {
    let s = n.to_string();
    Decimal::from_str_exact(&s).or_else(|_| Decimal::from_scientific(&s)).ok()
}

/// Display-grade metrics (APY, TVL, ...) are kept to 6 decimal places.
fn dec(v: Option<serde_json::Number>) -> Option<Decimal> {
    number_to_decimal(v?).map(|d| d.round_dp(6).normalize())
}

/// Normalise + validate one raw record. Returns None for records we must not recommend.
fn normalize(r: RawPool) -> Option<Opportunity> {
    let chain = r.chain?;
    let net = crate::networks::by_llama_chain(&chain)?;
    let tvl = dec(r.tvl_usd)?;
    let apy = dec(r.apy)?;
    if tvl <= Decimal::ZERO || apy < Decimal::ZERO {
        return None;
    }
    Some(Opportunity {
        pool_id: r.pool?,
        chain_id: net.chain_id,
        chain,
        protocol: r.project?,
        symbol: r.symbol.unwrap_or_default(),
        pool_meta: r.pool_meta,
        tvl_usd: tvl,
        apy_total: apy,
        apy_base: dec(r.apy_base),
        apy_reward: dec(r.apy_reward),
        apy_mean_30d: dec(r.apy_mean30d),
        apy_change_30d_pct_points: dec(r.apy_pct30d),
        apy_sigma: dec(r.sigma),
        stablecoin: r.stablecoin.unwrap_or(false),
        il_risk: r.il_risk.as_deref() == Some("yes"),
        multi_asset_exposure: r.exposure.as_deref() == Some("multi"),
        outlier: r.outlier.unwrap_or(false),
        observations: r.count,
        underlying_tokens: r.underlying_tokens.unwrap_or_default(),
    })
}

pub fn parse_yields(body: &[u8]) -> AppResult<Vec<Opportunity>> {
    let parsed: YieldsResponse = serde_json::from_slice(body).map_err(|e| {
        tracing::warn!(error=%e, "yields response parse failure");
        AppError::upstream("yield data provider returned an unexpected format")
    })?;
    Ok(parsed.data.into_iter().filter_map(normalize).collect())
}

async fn get_with_retry(client: &reqwest::Client, url: Url, what: &str) -> AppResult<bytes::Bytes> {
    let mut delay = Duration::from_millis(400);
    for attempt in 1..=3u32 {
        match client.get(url.clone()).send().await {
            Ok(resp) if resp.status().is_success() => {
                return resp.bytes().await.map_err(|e| {
                    tracing::warn!(what, error=%e.without_url(), "body read failed");
                    AppError::upstream(format!("{what}: failed reading response"))
                });
            }
            Ok(resp) if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS || resp.status().is_server_error() => {
                let wait = resp
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .map(|s| Duration::from_secs(s.min(10)))
                    .unwrap_or(delay);
                tracing::warn!(what, status=%resp.status(), attempt, "retryable upstream status");
                if attempt == 3 {
                    return Err(AppError::upstream(format!("{what}: upstream unavailable ({})", resp.status())));
                }
                tokio::time::sleep(wait).await;
            }
            Ok(resp) => {
                tracing::warn!(what, status=%resp.status(), "non-retryable upstream status");
                return Err(AppError::upstream(format!("{what}: upstream returned {}", resp.status())));
            }
            Err(e) => {
                tracing::warn!(what, error=%e.without_url(), attempt, "request failed");
                if attempt == 3 {
                    return Err(AppError::upstream(format!("{what}: upstream unreachable")));
                }
                tokio::time::sleep(delay).await;
            }
        }
        delay *= 2;
    }
    unreachable!("loop returns on final attempt")
}

type CachedPools = (Instant, Arc<Vec<Opportunity>>);

#[derive(Clone)]
pub struct YieldsClient {
    http: reqwest::Client,
    base: Url,
    cache: Arc<RwLock<Option<CachedPools>>>,
}

impl YieldsClient {
    pub fn new(http: reqwest::Client, base: Url) -> Self {
        Self { http, base, cache: Default::default() }
    }

    pub async fn pools(&self) -> AppResult<Arc<Vec<Opportunity>>> {
        if let Some((t, v)) = self.cache.read().await.as_ref() {
            if t.elapsed() < YIELDS_TTL {
                return Ok(v.clone());
            }
        }
        let url = self.base.join("pools").map_err(|e| AppError::Internal(e.into()))?;
        let body = get_with_retry(&self.http, url, "yields").await?;
        let pools = Arc::new(parse_yields(&body)?);
        tracing::info!(count = pools.len(), "refreshed yield data");
        *self.cache.write().await = Some((Instant::now(), pools.clone()));
        Ok(pools)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Price {
    pub usd: Decimal,
    pub age_secs: i64,
}

#[derive(Deserialize)]
struct PricesResponse {
    coins: HashMap<String, CoinPrice>,
}
#[derive(Deserialize)]
struct CoinPrice {
    price: serde_json::Number,
    timestamp: Option<i64>,
}

#[derive(Clone)]
pub struct PriceClient {
    http: reqwest::Client,
    base: Url,
    cache: Arc<RwLock<HashMap<String, (Instant, Price)>>>,
}

impl PriceClient {
    pub fn new(http: reqwest::Client, base: Url) -> Self {
        Self { http, base, cache: Default::default() }
    }

    /// `ids` use DefiLlama coin ids, e.g. `coingecko:ethereum` or `ethereum:0x…`.
    /// Missing coins are simply absent from the result (unknown price != zero price).
    pub async fn current(&self, ids: &[String]) -> AppResult<HashMap<String, Price>> {
        let mut out = HashMap::new();
        let mut missing = Vec::new();
        {
            let c = self.cache.read().await;
            for id in ids {
                match c.get(id) {
                    Some((t, p)) if t.elapsed() < PRICE_TTL => {
                        out.insert(id.clone(), *p);
                    }
                    _ => missing.push(id.clone()),
                }
            }
        }
        if missing.is_empty() {
            return Ok(out);
        }
        let path = format!("prices/current/{}", missing.join(","));
        let url = self.base.join(&path).map_err(|e| AppError::bad_request(format!("bad price id: {e}")))?;
        let body = get_with_retry(&self.http, url, "prices").await?;
        let parsed: PricesResponse =
            serde_json::from_slice(&body).map_err(|_| AppError::upstream("price provider returned an unexpected format"))?;
        let now = chrono::Utc::now().timestamp();
        let mut c = self.cache.write().await;
        for (id, cp) in parsed.coins {
            let Some(usd) = number_to_decimal(cp.price).filter(|d| *d > Decimal::ZERO) else { continue };
            let p =
                Price { usd, age_secs: cp.timestamp.filter(|t| *t <= now + 60).map(|t| now.saturating_sub(t).max(0)).unwrap_or(i64::MAX) };
            c.insert(id.clone(), (Instant::now(), p));
            out.insert(id, p);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{
        matchers::{method, path},
        Mock, MockServer, ResponseTemplate,
    };

    #[test]
    fn json_numbers_become_exact_decimals_not_binary_approximations() {
        let n = |s: &str| serde_json::from_str::<serde_json::Number>(s).unwrap();
        assert_eq!(number_to_decimal(n("0.00001234")).unwrap().to_string(), "0.00001234");
        assert_eq!(number_to_decimal(n("3.1")).unwrap().to_string(), "3.1");
        assert_eq!(number_to_decimal(n("250000000.5")).unwrap().to_string(), "250000000.5");
        assert_eq!(number_to_decimal(n("9007199254740993.123456789")).unwrap().to_string(), "9007199254740993.123456789");
        assert_eq!(number_to_decimal(n("42")).unwrap().to_string(), "42");
        assert_eq!(number_to_decimal(n("1e-7")).unwrap().to_string(), "0.0000001");
        assert!(number_to_decimal(n("1e40")).is_none(), "unrepresentable values are rejected, not rounded");
    }

    const SAMPLE: &str = r#"{"status":"success","data":[
      {"chain":"Ethereum","project":"aave-v3","symbol":"USDC","tvlUsd":250000000.5,"apyBase":3.1,"apyReward":null,"apy":3.1,"pool":"p1","stablecoin":true,"ilRisk":"no","exposure":"single","sigma":0.02,"count":900,"outlier":false,"apyPct30D":-0.4,"apyMean30d":3.3,"underlyingTokens":["0xabc"]},
      {"chain":"Fantom","project":"x","symbol":"Y","tvlUsd":1000000,"apy":9,"pool":"p2"},
      {"chain":"Base","project":"bad","symbol":"Z","tvlUsd":-5,"apy":9,"pool":"p3"},
      {"chain":"Arbitrum","project":"uni","symbol":"WETH-USDC","tvlUsd":5000000,"apy":40.2,"apyBase":10,"apyReward":30.2,"pool":"p4","ilRisk":"yes","exposure":"multi"},
      {"chain":"Base","project":"nopool","symbol":"Z","tvlUsd":5,"apy":1}
    ]}"#;

    #[test]
    fn normalizes_and_drops_invalid() {
        let pools = parse_yields(SAMPLE.as_bytes()).unwrap();
        let ids: Vec<_> = pools.iter().map(|p| p.pool_id.as_str()).collect();
        assert_eq!(ids, ["p1", "p4"]); // unsupported chain, negative tvl, missing pool id dropped
        assert_eq!(pools[0].chain_id, 1);
        assert_eq!(pools[0].tvl_usd.to_string(), "250000000.5");
        assert!(pools[1].il_risk && pools[1].multi_asset_exposure);
        assert_eq!(pools[1].apy_reward.unwrap().to_string(), "30.2");
    }

    #[test]
    fn garbage_is_an_upstream_error() {
        assert!(matches!(parse_yields(b"<html>"), Err(AppError::UpstreamUnavailable(_))));
    }

    #[tokio::test]
    async fn fetches_caches_and_retries() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/pools")).respond_with(ResponseTemplate::new(503)).up_to_n_times(1).mount(&server).await;
        Mock::given(method("GET"))
            .and(path("/pools"))
            .respond_with(ResponseTemplate::new(200).set_body_string(SAMPLE))
            .expect(1)
            .mount(&server)
            .await;
        let c = YieldsClient::new(reqwest::Client::new(), Url::parse(&format!("{}/", server.uri())).unwrap());
        assert_eq!(c.pools().await.unwrap().len(), 2); // retried past the 503
        assert_eq!(c.pools().await.unwrap().len(), 2); // served from cache (expect(1))
    }

    #[tokio::test]
    async fn prices_flag_age_and_skip_unknown() {
        let server = MockServer::start().await;
        let now = chrono::Utc::now().timestamp();
        let body = format!(r#"{{"coins":{{"coingecko:ethereum":{{"price":2500.5,"timestamp":{}}}}}}}"#, now - 30);
        Mock::given(method("GET"))
            .and(path("/prices/current/coingecko:ethereum,coingecko:nope"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;
        let c = PriceClient::new(reqwest::Client::new(), Url::parse(&format!("{}/", server.uri())).unwrap());
        let r = c.current(&["coingecko:ethereum".into(), "coingecko:nope".into()]).await.unwrap();
        assert_eq!(r.len(), 1);
        assert!(r["coingecko:ethereum"].age_secs >= 30 && r["coingecko:ethereum"].age_secs < 60);
    }
}

/// Deserialization target used when re-reading stored recommendation payloads.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(transparent)]
pub struct OpportunityOwned(pub Opportunity);
