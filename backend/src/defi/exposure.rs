//! Portfolio exposure engine. Pure and I/O-free: given everything the user holds (wallet balances and
//! protocol positions, in USD) and a proposed deployment, it answers "what will the portfolio look
//! like AFTER the action?" so risk limits apply to the post-action state, not just the new position.
//!
//! Debt is deliberately NOT part of a `Book`: exposure percentages are shares of gross assets, and
//! borrowing is reported separately (health factor / debt) by the protocol adapter.

use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Holding {
    /// `None` = idle in the user's wallet; `Some("aave-v3")` = deployed in that protocol.
    pub protocol: Option<String>,
    pub chain_id: u64,
    pub asset: String,
    pub usd: Decimal,
    /// `None` = not classified (we never guess).
    pub stable: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Deploy {
    pub protocol: String,
    pub chain_id: u64,
    pub asset: String,
    pub amount_usd: Decimal,
    pub stable: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DeployError {
    #[error("amount must be positive")]
    NonPositive,
    #[error("not enough idle wallet balance of that asset on that chain")]
    InsufficientWallet,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Book {
    pub holdings: Vec<Holding>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Shares {
    pub total_usd: Decimal,
    /// Percent of gross assets, keyed by lowercase protocol name; idle wallet funds are under "wallet".
    pub by_protocol_pct: BTreeMap<String, Decimal>,
    pub by_chain_pct: BTreeMap<u64, Decimal>,
    pub by_asset_pct: BTreeMap<String, Decimal>,
    pub stablecoin_pct: Decimal,
    /// Share of assets we could not classify as stable or not; never folded into either side.
    pub unclassified_pct: Decimal,
}

fn pct(part: Decimal, whole: Decimal) -> Decimal {
    if whole.is_zero() {
        Decimal::ZERO
    } else {
        (part * dec!(100) / whole).round_dp(4)
    }
}

impl Book {
    pub fn total(&self) -> Decimal {
        self.holdings.iter().map(|h| h.usd).sum()
    }

    pub fn chain_total(&self, chain_id: u64) -> Decimal {
        self.holdings.iter().filter(|h| h.chain_id == chain_id).map(|h| h.usd).sum()
    }

    pub fn wallet_on_chain(&self, chain_id: u64) -> Decimal {
        self.holdings.iter().filter(|h| h.protocol.is_none() && h.chain_id == chain_id).map(|h| h.usd).sum()
    }

    /// Existing USD per protocol (lowercase keys), wallet funds excluded.
    pub fn protocol_map(&self) -> BTreeMap<String, Decimal> {
        let mut m: BTreeMap<String, Decimal> = BTreeMap::new();
        for h in &self.holdings {
            if let Some(p) = &h.protocol {
                *m.entry(p.to_lowercase()).or_default() += h.usd;
            }
        }
        m
    }

    /// Chain exposure BEFORE deploying `amount`, excluding the funds that are about to be deployed.
    /// Funds assumed to come from the same chain's idle wallet balance (up to what is there); any
    /// remainder is treated as new exposure on that chain (it would have to be bridged in).
    /// Adding `amount` back gives the post-action chain exposure.
    pub fn chain_exposure_before_deploy(&self, chain_id: u64, amount: Decimal) -> Decimal {
        self.chain_total(chain_id) - amount.min(self.wallet_on_chain(chain_id))
    }

    /// The portfolio after moving idle wallet funds into a protocol position.
    pub fn after(&self, d: &Deploy) -> Result<Book, DeployError> {
        if d.amount_usd <= Decimal::ZERO {
            return Err(DeployError::NonPositive);
        }
        let available: Decimal = self
            .holdings
            .iter()
            .filter(|h| h.protocol.is_none() && h.chain_id == d.chain_id && h.asset.eq_ignore_ascii_case(&d.asset))
            .map(|h| h.usd)
            .sum();
        if available < d.amount_usd {
            return Err(DeployError::InsufficientWallet);
        }
        let mut remaining = d.amount_usd;
        let mut out = Vec::with_capacity(self.holdings.len() + 1);
        for h in &self.holdings {
            let mut h = h.clone();
            if remaining > Decimal::ZERO && h.protocol.is_none() && h.chain_id == d.chain_id && h.asset.eq_ignore_ascii_case(&d.asset) {
                let take = remaining.min(h.usd);
                h.usd -= take;
                remaining -= take;
            }
            if h.usd > Decimal::ZERO {
                out.push(h);
            }
        }
        out.push(Holding {
            protocol: Some(d.protocol.clone()),
            chain_id: d.chain_id,
            asset: d.asset.clone(),
            usd: d.amount_usd,
            stable: d.stable,
        });
        Ok(Book { holdings: out })
    }

    pub fn shares(&self) -> Shares {
        let total = self.total();
        let mut by_protocol: BTreeMap<String, Decimal> = BTreeMap::new();
        let mut by_chain: BTreeMap<u64, Decimal> = BTreeMap::new();
        let mut by_asset: BTreeMap<String, Decimal> = BTreeMap::new();
        let (mut stable, mut unclassified) = (Decimal::ZERO, Decimal::ZERO);
        for h in &self.holdings {
            *by_protocol.entry(h.protocol.as_deref().unwrap_or("wallet").to_lowercase()).or_default() += h.usd;
            *by_chain.entry(h.chain_id).or_default() += h.usd;
            *by_asset.entry(h.asset.to_uppercase()).or_default() += h.usd;
            match h.stable {
                Some(true) => stable += h.usd,
                Some(false) => {}
                None => unclassified += h.usd,
            }
        }
        Shares {
            total_usd: total,
            by_protocol_pct: by_protocol.into_iter().map(|(k, v)| (k, pct(v, total))).collect(),
            by_chain_pct: by_chain.into_iter().map(|(k, v)| (k, pct(v, total))).collect(),
            by_asset_pct: by_asset.into_iter().map(|(k, v)| (k, pct(v, total))).collect(),
            stablecoin_pct: pct(stable, total),
            unclassified_pct: pct(unclassified, total),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(protocol: Option<&str>, chain: u64, asset: &str, usd: Decimal, stable: Option<bool>) -> Holding {
        Holding { protocol: protocol.map(str::to_owned), chain_id: chain, asset: asset.into(), usd, stable }
    }

    /// The scenario from the product spec, plus idle USDC in the wallet to fund the deposit.
    fn book() -> Book {
        Book {
            holdings: vec![
                h(Some("aave-v3"), 1, "USDC", dec!(8000), Some(true)),
                h(Some("aave-v3"), 1, "ETH", dec!(4000), Some(false)),
                h(Some("uniswap-v3"), 1, "ETH/USDC", dec!(3000), None),
                h(None, 1, "USDC", dec!(5000), Some(true)),
            ],
        }
    }
    fn deploy(amount: Decimal) -> Deploy {
        Deploy { protocol: "aave-v3".into(), chain_id: 1, asset: "USDC".into(), amount_usd: amount, stable: Some(true) }
    }

    #[test]
    fn current_exposure_counts_existing_positions() {
        let s = book().shares();
        assert_eq!(s.total_usd, dec!(20000));
        assert_eq!(s.by_protocol_pct["aave-v3"], dec!(60));
        assert_eq!(s.by_protocol_pct["uniswap-v3"], dec!(15));
        assert_eq!(s.by_protocol_pct["wallet"], dec!(25));
        assert_eq!(s.by_chain_pct[&1], dec!(100));
    }

    #[test]
    fn post_action_exposure_adds_to_the_existing_protocol_share() {
        let after = book().after(&deploy(dec!(5000))).unwrap();
        let s = after.shares();
        assert_eq!(s.total_usd, dec!(20000), "moving idle funds into a protocol conserves total value");
        assert_eq!(s.by_protocol_pct["aave-v3"], dec!(85), "(8000 + 5000 + 4000) / 20000");
        assert!(!s.by_protocol_pct.contains_key("wallet"), "wallet USDC fully deployed");
    }

    #[test]
    fn stablecoin_and_unclassified_are_reported_separately() {
        let s = book().shares();
        assert_eq!(s.stablecoin_pct, dec!(65), "(8000 + 5000) / 20000");
        assert_eq!(s.unclassified_pct, dec!(15), "the LP position is not guessed to be stable or volatile");
    }

    #[test]
    fn deployment_is_limited_to_idle_balance_of_that_asset_on_that_chain() {
        assert_eq!(book().after(&deploy(dec!(5000.01))), Err(DeployError::InsufficientWallet));
        let mut d = deploy(dec!(100));
        d.chain_id = 8453;
        assert_eq!(book().after(&d), Err(DeployError::InsufficientWallet));
        d = deploy(dec!(100));
        d.asset = "DAI".into();
        assert_eq!(book().after(&d), Err(DeployError::InsufficientWallet));
        assert_eq!(book().after(&deploy(dec!(0))), Err(DeployError::NonPositive));
        assert_eq!(book().after(&deploy(dec!(-1))), Err(DeployError::NonPositive));
    }

    #[test]
    fn partial_deployment_leaves_the_remainder_in_the_wallet() {
        let after = book().after(&deploy(dec!(2000))).unwrap();
        assert_eq!(after.wallet_on_chain(1), dec!(3000));
        assert_eq!(after.protocol_map()["aave-v3"], dec!(14000));
        assert_eq!(after.total(), dec!(20000));
    }

    #[test]
    fn protocol_map_is_case_insensitive_and_excludes_wallet() {
        let b = Book {
            holdings: vec![
                h(Some("Aave-V3"), 1, "USDC", dec!(10), None),
                h(Some("aave-v3"), 1, "ETH", dec!(5), None),
                h(None, 1, "USDC", dec!(99), None),
            ],
        };
        let m = b.protocol_map();
        assert_eq!(m.len(), 1);
        assert_eq!(m["aave-v3"], dec!(15));
    }

    #[test]
    fn chain_exposure_before_deploy_excludes_the_funds_being_moved() {
        // chain total 20000, idle 5000: deploying 5000 from that wallet does not add chain exposure
        assert_eq!(book().chain_exposure_before_deploy(1, dec!(5000)), dec!(15000));
        // deploying more than is idle on the chain (must be bridged in) only excludes the idle part
        assert_eq!(book().chain_exposure_before_deploy(1, dec!(9000)), dec!(15000));
        // an empty chain
        assert_eq!(book().chain_exposure_before_deploy(8453, dec!(100)), Decimal::ZERO);
    }

    #[test]
    fn empty_book_has_zero_shares_not_a_division_error() {
        let s = Book::default().shares();
        assert_eq!(s.total_usd, Decimal::ZERO);
        assert!(s.by_protocol_pct.is_empty());
        assert_eq!(s.stablecoin_pct, Decimal::ZERO);
    }
}
