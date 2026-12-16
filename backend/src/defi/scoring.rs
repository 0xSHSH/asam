//! Explainable opportunity score (0–100, higher is better). Every point is attributed
//! to a named component with a plain-language reason. APY alone never decides.

use super::{
    llama::Opportunity,
    risk::{RiskAssessment, Tolerance},
};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::Serialize;

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ScoreComponent {
    pub name: &'static str,
    pub points: Decimal,
    pub max_points: u32,
    pub explanation: String,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ScoreBreakdown {
    pub total: Decimal,
    pub components: Vec<ScoreComponent>,
}

/// APY we actually count on: base yield in full, incentive rewards at a 50% haircut.
pub fn net_apy(o: &Opportunity) -> Decimal {
    match (o.apy_base, o.apy_reward) {
        (Some(b), Some(r)) => b + r * dec!(0.5),
        (Some(b), None) => b,
        (None, Some(r)) => (o.apy_total - r).max(Decimal::ZERO) + r * dec!(0.5),
        (None, None) => o.apy_total * dec!(0.75), // composition unknown: assume part may be incentives
    }
}

pub fn score(o: &Opportunity, risk: &RiskAssessment, tol: Tolerance) -> ScoreBreakdown {
    let mut comps = Vec::with_capacity(4);

    let target = match tol {
        Tolerance::Conservative => dec!(8),
        Tolerance::Balanced => dec!(12),
        Tolerance::Aggressive => dec!(20),
    };
    let net = net_apy(o);
    let y = (net / target).min(Decimal::ONE) * dec!(35);
    comps.push(ScoreComponent {
        name: "Net yield",
        points: y.round_dp(1),
        max_points: 35,
        explanation: format!(
            "Counted APY is {}% (rewards at 50% weight) against a {}% target for a {} profile.",
            net.round_dp(2),
            target,
            format!("{tol:?}").to_lowercase()
        ),
    });

    let (l, why) = if o.tvl_usd >= dec!(1_000_000_000) {
        (20, "TVL over $1B")
    } else if o.tvl_usd >= dec!(100_000_000) {
        (16, "TVL over $100M")
    } else if o.tvl_usd >= dec!(10_000_000) {
        (10, "TVL over $10M")
    } else if o.tvl_usd >= dec!(1_000_000) {
        (4, "TVL over $1M")
    } else {
        (0, "TVL under $1M")
    };
    comps.push(ScoreComponent {
        name: "Liquidity depth",
        points: Decimal::from(l),
        max_points: 20,
        explanation: format!("{why}: deeper pools absorb entries and exits with less impact."),
    });

    let mut s = dec!(20);
    let mut notes = vec![];
    match o.apy_sigma {
        Some(x) if x > dec!(0.5) => {
            s -= dec!(10);
            notes.push("APY has been very volatile".to_string());
        }
        Some(x) if x > dec!(0.2) => {
            s -= dec!(5);
            notes.push("APY has been moderately volatile".to_string());
        }
        Some(_) => notes.push("APY has been stable".to_string()),
        None => {
            s -= dec!(5);
            notes.push("no volatility data".to_string());
        }
    }
    if let Some(m) = o.apy_mean_30d {
        if m > Decimal::ZERO && o.apy_total > m * dec!(1.5) {
            s -= dec!(8);
            notes.push("current APY is far above its 30-day mean".into());
        }
    }
    if o.observations.is_some_and(|c| c < 30) {
        s -= dec!(5);
        notes.push("short history".into());
    }
    comps.push(ScoreComponent {
        name: "Yield stability",
        points: s.max(Decimal::ZERO),
        max_points: 20,
        explanation: notes.join("; ") + ".",
    });

    let r = (dec!(25) - Decimal::from(risk.score) / dec!(4)).max(Decimal::ZERO);
    comps.push(ScoreComponent {
        name: "Risk adjustment",
        points: r.round_dp(1),
        max_points: 25,
        explanation: format!("Risk engine score is {}/100 ({:?}); lower risk earns more points.", risk.score, risk.level),
    });

    let total = comps.iter().map(|c| c.points).sum::<Decimal>().round_dp(1);
    ScoreBreakdown { total, components: comps }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::defi::risk::{
        assess,
        tests::{ctx, limits, safe_pool},
    };

    #[test]
    fn rewards_are_haircut() {
        let mut p = safe_pool();
        p.apy_total = dec!(20);
        p.apy_base = Some(dec!(4));
        p.apy_reward = Some(dec!(16));
        assert_eq!(net_apy(&p), dec!(12));
    }
    #[test]
    fn high_apy_risky_pool_loses_to_boring_safe_pool() {
        let l = limits();
        let safe = safe_pool();
        let mut risky = safe_pool();
        risky.apy_total = dec!(60);
        risky.apy_base = Some(dec!(5));
        risky.apy_reward = Some(dec!(55));
        risky.il_risk = true;
        risky.stablecoin = false;
        risky.tvl_usd = dec!(12_000_000);
        risky.apy_sigma = Some(dec!(0.9));
        risky.outlier = true;
        let s1 = score(&safe, &assess(&safe, &ctx(), &l), l.tolerance);
        let s2 = score(&risky, &assess(&risky, &ctx(), &l), l.tolerance);
        assert!(s1.total > s2.total, "{} vs {}", s1.total, s2.total);
        assert_eq!(s1.components.iter().map(|c| c.max_points).sum::<u32>(), 100);
    }
}
