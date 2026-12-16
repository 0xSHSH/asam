//! Opportunity pipeline: normalized data → validation → risk → score → explainable recommendations.

use super::{
    llama::Opportunity,
    risk::{assess, ActionContext, Limits, RiskAssessment},
    scoring::{net_apy, score, ScoreBreakdown},
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::Serialize;

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Recommendation {
    pub explanation: crate::explanations::OpportunityExplanation,
    pub opportunity: Opportunity,
    pub score: ScoreBreakdown,
    pub risk: RiskAssessment,
    /// WHY THIS OPPORTUNITY?
    pub why_this: Vec<String>,
    /// WHY NOT THE OTHER OPTIONS?
    pub why_not_others: Vec<String>,
    /// WHAT ARE THE RISKS?
    pub risks: Vec<String>,
    /// WHAT FEES ARE EXPECTED?
    pub fees: Vec<String>,
    /// WHAT COULD CAUSE LOSS?
    pub loss_scenarios: Vec<String>,
    pub projected_yearly_yield_usd: Decimal,
    pub projection_note: &'static str,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Excluded {
    pub pool_id: String,
    pub protocol: String,
    pub symbol: String,
    pub chain: String,
    pub apy_total: Decimal,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Analysis {
    pub recommendations: Vec<Recommendation>,
    /// High-yield pools that were rejected, with the reasons.
    pub excluded_examples: Vec<Excluded>,
    pub pools_considered: usize,
    pub pools_blocked: usize,
    pub generated_at: DateTime<Utc>,
    pub data_source: &'static str,
}

/// `chain_ctx(chain_id)` returns (existing USD exposure on that chain, estimated entry gas in USD).
pub fn analyze(
    pools: &[Opportunity],
    limits: &Limits,
    base_ctx: &ActionContext,
    chain_ctx: &dyn Fn(u64) -> (Decimal, Option<Decimal>),
    top_n: usize,
) -> Analysis {
    let mut ok: Vec<(Opportunity, RiskAssessment, ScoreBreakdown)> = vec![];
    let mut blocked: Vec<(Opportunity, RiskAssessment)> = vec![];
    let mut considered = 0usize;

    for p in pools {
        if p.apy_total <= Decimal::ZERO {
            continue;
        }
        considered += 1;
        let mut ctx = base_ctx.clone();
        let (exposure, gas) = chain_ctx(p.chain_id);
        ctx.chain_exposure_usd = exposure;
        ctx.gas_cost_usd = gas.or(base_ctx.gas_cost_usd);
        let risk = assess(p, &ctx, limits);
        if risk.is_blocked() {
            blocked.push((p.clone(), risk));
            continue;
        }
        let sc = score(p, &risk, limits.tolerance);
        ok.push((p.clone(), risk, sc));
    }
    ok.sort_by(|a, b| b.2.total.cmp(&a.2.total).then_with(|| b.0.tvl_usd.cmp(&a.0.tvl_usd)));
    blocked.sort_by(|a, b| b.0.apy_total.cmp(&a.0.apy_total));

    let pools_blocked = blocked.len();
    let excluded_examples = blocked
        .into_iter()
        .take(5)
        .map(|(p, r)| Excluded {
            pool_id: p.pool_id,
            protocol: p.protocol,
            symbol: p.symbol,
            chain: p.chain,
            apy_total: p.apy_total,
            reasons: r.blocking,
        })
        .collect();

    let top: Vec<_> = ok.into_iter().take(top_n).collect();
    let recs = top.iter().enumerate().map(|(i, (o, r, s))| build(o, r, s, i, &top, base_ctx, chain_ctx(o.chain_id).1)).collect();

    Analysis {
        recommendations: recs,
        excluded_examples,
        pools_considered: considered,
        pools_blocked,
        generated_at: Utc::now(),
        data_source: "DefiLlama Yields",
    }
}

fn build(
    o: &Opportunity,
    risk: &RiskAssessment,
    sc: &ScoreBreakdown,
    idx: usize,
    all: &[(Opportunity, RiskAssessment, ScoreBreakdown)],
    ctx: &ActionContext,
    gas_usd: Option<Decimal>,
) -> Recommendation {
    let net = net_apy(o);
    let mut why = vec![
        format!("Score {}/100: best balance of yield, liquidity and risk among the pools that passed your limits.", sc.total),
        format!("Counted yield {}% APY (headline {}%), TVL ${}.", net.round_dp(2), o.apy_total.round_dp(2), o.tvl_usd.round_dp(0)),
    ];
    if o.stablecoin {
        why.push("Stablecoin pool: principal is not exposed to price swings of a volatile asset.".into());
    }
    if !o.il_risk {
        why.push("No impermanent-loss exposure reported.".into());
    }

    let mut why_not = vec![];
    for (j, (other, _, os)) in all.iter().enumerate() {
        if j == idx {
            continue;
        }
        let mut s = format!("{} {} on {} (score {}): ", other.protocol, other.symbol, other.chain, os.total);
        if os.total > sc.total {
            s += "scored higher; shown above this one.";
        } else if net_apy(other) > net {
            s += &format!("pays more ({}% counted) but its risk/liquidity/stability components are weaker.", net_apy(other).round_dp(2));
        } else {
            s += "lower score on yield, liquidity or risk.";
        }
        why_not.push(s);
        if why_not.len() == 3 {
            break;
        }
    }
    why_not.push("Pools breaking your limits (allowlists, TVL, size, concentration, gas) were excluded before scoring.".into());

    let mut loss = vec!["Smart-contract exploit or bug in the protocol could lose deposited funds; deposits are not insured.".to_string()];
    if o.il_risk {
        loss.push("Impermanent loss if the pooled assets diverge in price.".into());
    }
    if !o.stablecoin {
        loss.push("Market drop of the deposited asset.".into());
    }
    if o.stablecoin {
        loss.push("Stablecoin depeg.".into());
    }
    if o.apy_reward.is_some_and(|r| r > Decimal::ZERO) {
        loss.push("Incentive rewards ending or the reward token losing value, cutting realised yield.".into());
    }
    loss.push("Oracle manipulation or liquidity withdrawals could trap or devalue the position.".into());

    let fees = vec![
        match gas_usd.or(ctx.gas_cost_usd) { Some(g) => format!("Network gas for entry: about ${} (assumes {} gas at the current gas price; exit costs a similar amount).", g.round_dp(2), super::service::ASSUMED_ENTRY_GAS), None => "Network gas: not estimated.".into() },
        "Protocol deposit/withdraw/performance fees: not provided by the data source — check the protocol before depositing. Reported APY is already net of protocol fees only where the protocol reports it that way.".into(),
    ];

    let yearly = (ctx.amount_usd * net / dec!(100)).round_dp(2);
    Recommendation {
        explanation: crate::explanations::OpportunityExplanation {
            reasons: why.clone(),
            risks: risk.warnings.clone(),
            costs: fees.clone(),
        },
        opportunity: o.clone(),
        score: sc.clone(),
        risk: risk.clone(),
        why_this: why,
        why_not_others: why_not,
        risks: risk.warnings.clone(),
        fees,
        loss_scenarios: loss,
        projected_yearly_yield_usd: yearly,
        projection_note: "Illustrative: assumes today's counted APY stays constant. APYs change daily and are not guaranteed.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::defi::risk::tests::{ctx, limits, safe_pool};

    fn pool(id: &str, apy: Decimal, tvl: Decimal) -> Opportunity {
        let mut p = safe_pool();
        p.pool_id = id.into();
        p.apy_total = apy;
        p.apy_base = Some(apy);
        p.apy_mean_30d = Some(apy);
        p.tvl_usd = tvl;
        p
    }

    #[test]
    fn ranks_by_score_not_apy_and_excludes_blocked() {
        let mut shady = pool("shady", dec!(90), dec!(2_000_000));
        shady.outlier = true; // blocked by min TVL
        let boring = pool("boring", dec!(5), dec!(900_000_000));
        let decent = pool("decent", dec!(7), dec!(300_000_000));
        let a = analyze(&[shady, boring, decent], &limits(), &ctx(), &|_| (Decimal::ZERO, None), 5);
        assert_eq!(a.recommendations[0].opportunity.pool_id, "decent");
        assert_eq!(a.pools_blocked, 1);
        assert_eq!(a.excluded_examples[0].pool_id, "shady");
        assert!(!a.recommendations[0].why_not_others.is_empty());
        assert!(a.recommendations.iter().all(|r| !r.risk.is_blocked()));
    }
    #[test]
    fn empty_input_is_empty_output() {
        let a = analyze(&[], &limits(), &ctx(), &|_| (Decimal::ZERO, None), 5);
        assert!(a.recommendations.is_empty());
    }
    #[test]
    fn yield_projection_is_decimal_exact() {
        let a = analyze(&[pool("p", dec!(5), dec!(900_000_000))], &limits(), &ctx(), &|_| (Decimal::ZERO, None), 1);
        assert_eq!(a.recommendations[0].projected_yearly_yield_usd, dec!(5.00));
        // $100 * 5%
    }
}
