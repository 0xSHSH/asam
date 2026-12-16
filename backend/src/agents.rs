//! Agent system. Agents are narrow, permissioned workers over verified data. None of them can
//! sign or submit a transaction: the strongest capability is `PrepareTransaction`, which only
//! produces a simulated, risk-checked request that still needs the user's wallet signature.

use crate::{
    auth::AuthUser,
    crosschain::{self, QuoteRequest},
    defi::{
        risk::{assess, ActionContext, RiskLevel},
        service::{analyze_for_user, AnalyzeInput},
    },
    error::{AppError, AppResult},
    portfolio,
    state::AppState,
    strategy,
    transactions::{self, PrepareRequest},
};
use async_trait::async_trait;
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    ReadChain,
    ReadMarketData,
    WriteRecommendations,
    PrepareTransaction,
}
// Deliberately no `SubmitTransaction` / `SignTransaction` variant: it cannot be granted.

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ProposedAction {
    pub kind: &'static str,
    pub description: String,
    /// Always true. Nothing an agent proposes executes without the user's explicit signature.
    pub requires_user_approval: bool,
    pub payload: Value,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct AgentOutput {
    pub summary: String,
    /// 0–100: how complete/fresh the verified inputs were (NOT a prediction of profit).
    pub confidence: u8,
    pub risk_level: RiskLevel,
    pub actions: Vec<ProposedAction>,
    pub data: Value,
    pub tools_used: Vec<&'static str>,
}

#[async_trait]
pub trait Agent: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn permissions(&self) -> &'static [Permission];
    async fn run(&self, st: &AppState, user: &AuthUser, input: Value) -> AppResult<AgentOutput>;
}

fn parse<T: for<'de> Deserialize<'de>>(v: Value) -> AppResult<T> {
    serde_json::from_value(v).map_err(|e| AppError::bad_request(format!("invalid agent input: {e}")))
}
fn json_of<T: Serialize>(v: &T) -> AppResult<Value> {
    serde_json::to_value(v).map_err(|e| AppError::Internal(e.into()))
}

// ---------------------------------------------------------------------------------------------
pub struct PortfolioAgent;
#[derive(Deserialize)]
struct ChainInput {
    chain_id: u64,
}

#[async_trait]
impl Agent for PortfolioAgent {
    fn name(&self) -> &'static str {
        "portfolio"
    }
    fn description(&self) -> &'static str {
        "Reads on-chain balances and reports allocation and concentration."
    }
    fn permissions(&self) -> &'static [Permission] {
        &[Permission::ReadChain, Permission::ReadMarketData]
    }
    async fn run(&self, st: &AppState, user: &AuthUser, input: Value) -> AppResult<AgentOutput> {
        let ChainInput { chain_id } = parse(input)?;
        let p = portfolio::fetch(st, user.id, user.address(), chain_id).await?;
        let mut actions = vec![];
        let (summary, risk, conf) = match p.total_usd {
            Some(total) if total > Decimal::ZERO => {
                let Some(top) = p.holdings.iter().filter(|h| h.value_usd.is_some()).max_by_key(|h| h.value_usd) else {
                    return Err(AppError::Internal(anyhow::anyhow!("portfolio total is positive but no holding is priced")));
                };
                let share = (top.value_usd.unwrap_or_default() / total * dec!(100)).round_dp(1);
                if share > dec!(80) && p.holdings.len() > 1 {
                    actions.push(ProposedAction {
                        kind: "review_allocation",
                        description: format!("{} is {share}% of the portfolio; consider diversifying.", top.symbol),
                        requires_user_approval: true,
                        payload: json!({}),
                    });
                }
                (
                    format!("Portfolio worth ${} on {}; largest holding {} at {share}%.", total.round_dp(2), p.network, top.symbol),
                    if share > dec!(90) { RiskLevel::Medium } else { RiskLevel::Low },
                    90,
                )
            }
            Some(_) => (format!("No value held on {}.", p.network), RiskLevel::Low, 90),
            None => (
                format!(
                    "Balances read from {}, but {} could not be priced, so no USD total is reported.",
                    p.network,
                    p.unpriced_assets.join(", ")
                ),
                RiskLevel::Low,
                50,
            ),
        };
        Ok(AgentOutput {
            summary,
            confidence: conf,
            risk_level: risk,
            actions,
            data: json_of(&p)?,
            tools_used: vec!["chain.balances", "prices.current"],
        })
    }
}

// ---------------------------------------------------------------------------------------------
pub struct DefiOptimizerAgent;
#[derive(Deserialize, Default)]
struct OptimizeInput {
    amount_usd: Option<Decimal>,
    chain_id: Option<u64>,
}

#[async_trait]
impl Agent for DefiOptimizerAgent {
    fn name(&self) -> &'static str {
        "defi-optimizer"
    }
    fn description(&self) -> &'static str {
        "Ranks yield opportunities by a risk-adjusted, explainable score within your limits and stores recommendations."
    }
    fn permissions(&self) -> &'static [Permission] {
        &[Permission::ReadChain, Permission::ReadMarketData, Permission::WriteRecommendations]
    }
    async fn run(&self, st: &AppState, user: &AuthUser, input: Value) -> AppResult<AgentOutput> {
        let i: OptimizeInput = if input.is_null() { Default::default() } else { parse(input)? };
        let a = analyze_for_user(st, user, AnalyzeInput { amount_usd: i.amount_usd, chain_id: i.chain_id, top_n: 5 }).await?;
        let mut actions = vec![];
        let mut ids = vec![];
        for r in &a.recommendations {
            let id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO recommendations (id, user_id, chain_id, pool_id, score, risk_level, payload) VALUES ($1,$2,$3,$4,$5,$6,$7)",
            )
            .bind(id)
            .bind(user.id)
            .bind(r.opportunity.chain_id as i64)
            .bind(&r.opportunity.pool_id)
            .bind(r.score.total)
            .bind(format!("{:?}", r.risk.level).to_lowercase())
            .bind(json_of(r)?)
            .execute(&st.db)
            .await?;
            ids.push(id);
            actions.push(ProposedAction {
                kind: "review_recommendation",
                description: format!(
                    "{} {} on {}: score {}, risk {:?}",
                    r.opportunity.protocol, r.opportunity.symbol, r.opportunity.chain, r.score.total, r.risk.level
                ),
                requires_user_approval: true,
                payload: json!({ "recommendation_id": id }),
            });
        }
        let worst = a.recommendations.iter().map(|r| r.risk.level).max().unwrap_or(RiskLevel::Low);
        let summary = if a.recommendations.is_empty() {
            format!("No pool passed your limits ({} considered, {} blocked).", a.pools_considered, a.pools_blocked)
        } else {
            format!(
                "{} recommendations from {} pools ({} blocked by your limits).",
                a.recommendations.len(),
                a.pools_considered,
                a.pools_blocked
            )
        };
        let mut data = json_of(&a)?;
        data["recommendation_ids"] = json!(ids);
        Ok(AgentOutput {
            summary,
            confidence: if a.recommendations.is_empty() { 40 } else { 75 },
            risk_level: worst,
            actions,
            data,
            tools_used: vec!["defillama.yields", "chain.balances", "prices.current", "risk-engine"],
        })
    }
}

// ---------------------------------------------------------------------------------------------
pub struct RiskManagerAgent;

#[async_trait]
impl Agent for RiskManagerAgent {
    fn name(&self) -> &'static str {
        "risk-manager"
    }
    fn description(&self) -> &'static str {
        "Re-checks open recommendations against your current limits and flags those that no longer pass."
    }
    fn permissions(&self) -> &'static [Permission] {
        &[Permission::ReadChain, Permission::ReadMarketData]
    }
    async fn run(&self, st: &AppState, user: &AuthUser, _input: Value) -> AppResult<AgentOutput> {
        let settings = strategy::load(st, user.id).await?;
        let limits = settings.limits();
        let rows: Vec<(Uuid, Value)> =
            sqlx::query_as("SELECT id, payload FROM recommendations WHERE user_id=$1 AND status='open' ORDER BY created_at DESC LIMIT 20")
                .bind(user.id)
                .fetch_all(&st.db)
                .await?;
        let mut flagged = vec![];
        let mut worst = RiskLevel::Low;
        for (id, payload) in &rows {
            let Ok(opp) = serde_json::from_value::<crate::defi::llama::OpportunityOwned>(payload["opportunity"].clone()) else { continue };
            let amount = settings.max_tx_value_usd.min(settings.max_position_usd);
            let ctx = ActionContext { amount_usd: amount, portfolio_usd: None, ..Default::default() };
            let r = assess(
                &opp.0,
                &ActionContext { portfolio_usd: Some(amount * dec!(100)), gas_cost_usd: None, price_age_secs: Some(0), ..ctx },
                &limits,
            );
            worst = worst.max(r.level);
            if r.is_blocked() {
                flagged.push(json!({ "recommendation_id": id, "blocking": r.blocking }));
            }
        }
        let actions = flagged
            .iter()
            .map(|f| ProposedAction {
                kind: "dismiss_recommendation",
                description: "Recommendation no longer satisfies your limits.".into(),
                requires_user_approval: true,
                payload: f.clone(),
            })
            .collect();
        Ok(AgentOutput {
            summary: format!(
                "Checked {} open recommendations; {} no longer pass your limits{}.",
                rows.len(),
                flagged.len(),
                if settings.emergency_paused { " (emergency pause is ON)" } else { "" }
            ),
            confidence: 70,
            risk_level: worst,
            actions,
            data: json!({ "flagged": flagged, "emergency_paused": settings.emergency_paused }),
            tools_used: vec!["risk-engine"],
        })
    }
}

// ---------------------------------------------------------------------------------------------
pub struct CrossChainAgent;

#[async_trait]
impl Agent for CrossChainAgent {
    fn name(&self) -> &'static str {
        "cross-chain"
    }
    fn description(&self) -> &'static str {
        "Finds a bridge/swap route (quote only). Funds never move without your signature."
    }
    fn permissions(&self) -> &'static [Permission] {
        &[Permission::ReadChain, Permission::ReadMarketData]
    }
    async fn run(&self, st: &AppState, user: &AuthUser, input: Value) -> AppResult<AgentOutput> {
        let req: QuoteRequest = parse(input)?;
        let route = crosschain::get_quote(st, user, req).await?;
        let actions = vec![ProposedAction {
            kind: "prepare_bridge_transaction",
            description: format!("Bridge via {} (min output {}).", route.route, route.minimum_output),
            requires_user_approval: true,
            payload: json!({ "transaction": route.transaction, "approval": route.approval }),
        }];
        Ok(AgentOutput {
            summary: format!("Route found via {} (quoted, not executed).", route.route),
            confidence: 70,
            risk_level: RiskLevel::Medium,
            actions,
            data: json_of(&route)?,
            tools_used: vec!["lifi.quote"],
        })
    }
}

// ---------------------------------------------------------------------------------------------
pub struct ExecutionAgent;

#[async_trait]
impl Agent for ExecutionAgent {
    fn name(&self) -> &'static str {
        "execution"
    }
    fn description(&self) -> &'static str {
        "Prepares a simulated, limit-checked transaction. It cannot sign or broadcast."
    }
    fn permissions(&self) -> &'static [Permission] {
        &[Permission::ReadChain, Permission::PrepareTransaction]
    }
    async fn run(&self, st: &AppState, user: &AuthUser, input: Value) -> AppResult<AgentOutput> {
        let req: PrepareRequest = parse(input)?;
        let (code, resp) = transactions::prepare_core(st, user, req).await?;
        let blocked = resp.blocked;
        let actions = if blocked {
            vec![]
        } else {
            vec![ProposedAction {
                kind: "sign_transaction",
                description: format!("Review and sign in your wallet ({}).", resp.environment),
                requires_user_approval: true,
                payload: json!({ "transaction_id": resp.id }),
            }]
        };
        Ok(AgentOutput {
            summary: if blocked {
                format!("Blocked by risk checks: {}", resp.risk.blocking.join(" "))
            } else {
                format!("Prepared (not sent) on {} [{}]. Awaiting your signature.", resp.network, resp.environment)
            },
            confidence: if blocked { 90 } else { 80 },
            risk_level: resp.risk.level,
            actions,
            data: json!({ "http_status": code.as_u16(), "prepared": resp }),
            tools_used: vec!["chain.simulate", "risk-engine"],
        })
    }
}

pub fn all() -> Vec<Box<dyn Agent>> {
    vec![
        Box::new(PortfolioAgent),
        Box::new(DefiOptimizerAgent),
        Box::new(RiskManagerAgent),
        Box::new(CrossChainAgent),
        Box::new(ExecutionAgent),
    ]
}

/// Runs an agent with a timeout and records the run (input, output, errors) for auditability.
pub async fn run_agent(st: &AppState, user: &AuthUser, name: &str, input: Value) -> AppResult<(Uuid, AgentOutput)> {
    let agents = all();
    let agent = agents.iter().find(|a| a.name() == name).ok_or_else(|| AppError::not_found("unknown agent"))?;
    let run_id = Uuid::new_v4();
    sqlx::query("INSERT INTO agent_runs (id, user_id, agent, status, input) VALUES ($1,$2,$3,'running',$4)")
        .bind(run_id)
        .bind(user.id)
        .bind(name)
        .bind(&input)
        .execute(&st.db)
        .await?;
    tracing::info!(agent = name, %run_id, user = %user.address, "agent run started");
    let outcome = tokio::time::timeout(Duration::from_secs(90), agent.run(st, user, input)).await;
    match outcome {
        Ok(Ok(out)) => {
            sqlx::query("UPDATE agent_runs SET status='succeeded', output=$2, finished_at=now() WHERE id=$1")
                .bind(run_id)
                .bind(json_of(&out)?)
                .execute(&st.db)
                .await?;
            st.audit(Some(user.id), "agent.run", json!({ "agent": name, "run_id": run_id, "summary": out.summary })).await?;
            Ok((run_id, out))
        }
        Ok(Err(e)) => {
            fail(st, run_id, &e.to_string()).await?;
            Err(e)
        }
        Err(_) => {
            fail(st, run_id, "timed out").await?;
            Err(AppError::upstream("agent run timed out"))
        }
    }
}
async fn fail(st: &AppState, id: Uuid, msg: &str) -> AppResult<()> {
    sqlx::query("UPDATE agent_runs SET status='failed', error=$2, finished_at=now() WHERE id=$1")
        .bind(id)
        .bind(msg)
        .execute(&st.db)
        .await?;
    Ok(())
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AgentStatus {
    name: &'static str,
    description: &'static str,
    permissions: &'static [Permission],
    last_status: Option<String>,
    last_run_at: Option<DateTime<Utc>>,
    last_summary: Option<String>,
}

#[utoipa::path(get, path = "/api/agents/status", responses((status = 200, body = Vec<AgentStatus>)))]
pub async fn status(State(st): State<AppState>, user: AuthUser) -> AppResult<Json<Vec<AgentStatus>>> {
    let runs:Vec<(String,String,DateTime<Utc>,Option<String>)>=sqlx::query_as("SELECT DISTINCT ON(agent) agent,status,started_at,output->>'summary' FROM agent_runs WHERE user_id=$1 ORDER BY agent,started_at DESC,id DESC").bind(user.id).fetch_all(&st.db).await?;
    let mut out = vec![];
    for a in all() {
        let last = runs.iter().find(|row| row.0 == a.name());
        out.push(AgentStatus {
            name: a.name(),
            description: a.description(),
            permissions: a.permissions(),
            last_status: last.map(|l| l.1.clone()),
            last_run_at: last.map(|l| l.2),
            last_summary: last.and_then(|l| l.3.clone()),
        });
    }
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/agents/{name}/run", responses((status = 200, body = AgentOutput)))]
pub async fn run(
    State(st): State<AppState>,
    user: AuthUser,
    Path(name): Path<String>,
    body: Option<Json<Value>>,
) -> AppResult<Json<Value>> {
    let (run_id, out) = run_agent(&st, &user, &name, body.map(|b| b.0).unwrap_or(Value::Null)).await?;
    Ok(Json(json!({ "run_id": run_id, "output": out })))
}

#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct RunRow {
    id: Uuid,
    agent: String,
    status: String,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    error: Option<String>,
    output: Option<Value>,
}

#[utoipa::path(get, path = "/api/agents/runs", responses((status = 200, body = Vec<RunRow>)))]
pub async fn runs(State(st): State<AppState>, user: AuthUser) -> AppResult<Json<Vec<RunRow>>> {
    Ok(Json(sqlx::query_as("SELECT id, agent, status, started_at, finished_at, error, output FROM agent_runs WHERE user_id=$1 ORDER BY started_at DESC LIMIT 30").bind(user.id).fetch_all(&st.db).await?))
}

/// Opt-in automation: periodically runs the optimizer for users who enabled it and are not paused.
/// It only produces recommendations. Executing anything still requires a wallet signature.
pub fn spawn_automation(st: AppState, mut shutdown: tokio::sync::watch::Receiver<bool>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(15 * 60));
        tick.tick().await; // skip the immediate first tick
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    let users: Vec<(Uuid, String)> = sqlx::query_as("SELECT u.id, u.address FROM users u JOIN strategy_settings s ON s.user_id=u.id WHERE s.automation_enabled AND NOT s.emergency_paused")
                        .fetch_all(&st.db).await.unwrap_or_default();
                    for (id, address) in users {
                        let Ok(user) = AuthUser::new(id, address, Utc::now()) else {
                            tracing::error!(%id, "skipping automation: stored address is invalid");
                            continue;
                        };
                        if let Err(e) = run_agent(&st, &user, "defi-optimizer", Value::Null).await { tracing::warn!(%id, error = %e, "automated optimizer run failed"); }
                    }
                }
                _ = shutdown.changed() => break,
            }
        }
    })
}

pub fn router() -> Router<AppState> {
    Router::new().route("/status", get(status)).route("/runs", get(runs)).route("/{name}/run", post(run))
}
