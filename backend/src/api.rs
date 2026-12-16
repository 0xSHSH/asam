//! HTTP surface: router assembly, health/readiness/metrics, networks, DeFi, risk, activity.

use crate::{
    agents,
    auth::{self, AuthUser},
    crosschain,
    defi::{
        llama::Opportunity,
        recommend::Analysis,
        risk::RiskLevel,
        service::{analyze_for_user, AnalyzeInput},
    },
    error::{AppError, AppResult},
    networks::{self, NetworkInfo, NetworkKind},
    portfolio, protocols,
    state::AppState,
    strategy, transactions,
};
use axum::{
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{header, HeaderName, HeaderValue, Method, StatusCode},
    middleware,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tower_http::{
    cors::CorsLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    set_header::SetResponseHeaderLayer,
    timeout::TimeoutLayer,
    trace::TraceLayer,
};
use utoipa::OpenApi;
use uuid::Uuid;

#[derive(Serialize)]
struct Health {
    status: &'static str,
    version: &'static str,
}

#[utoipa::path(get, path = "/api/health", responses((status = 200)))]
async fn health() -> Json<Health> {
    Json(Health { status: "ok", version: env!("CARGO_PKG_VERSION") })
}

#[utoipa::path(get, path = "/api/ready", responses((status = 200), (status = 503)))]
async fn ready(State(st): State<AppState>) -> impl IntoResponse {
    let db_ok = sqlx::query("SELECT 1").execute(&st.db).await.is_ok();
    let mut chains = serde_json::Map::new();
    let mut all_ok = db_ok;
    for (id, r) in st.chains.verify_all().await {
        all_ok &= r.is_ok();
        chains.insert(id.to_string(), serde_json::json!(if r.is_ok() { "ok" } else { "unreachable_or_wrong_chain" }));
    }
    let code = if all_ok { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
    (code, Json(serde_json::json!({ "ready": all_ok, "database": db_ok, "chains": chains })))
}

#[utoipa::path(get, path = "/api/metrics", responses((status = 200)))]
async fn metrics(State(st): State<AppState>) -> AppResult<impl IntoResponse> {
    let rows: Vec<(String, i64)> = sqlx::query_as("SELECT status, count(*) FROM transactions GROUP BY status").fetch_all(&st.db).await?;
    let runs: Vec<(String, i64)> = sqlx::query_as("SELECT status, count(*) FROM agent_runs GROUP BY status").fetch_all(&st.db).await?;
    let mut out = String::from("# TYPE asam_transactions gauge\n");
    for (s, n) in rows {
        out += &format!("asam_transactions{{status=\"{s}\"}} {n}\n");
    }
    out += "# TYPE asam_agent_runs gauge\n";
    for (s, n) in runs {
        out += &format!("asam_agent_runs{{status=\"{s}\"}} {n}\n");
    }
    out += &format!("# TYPE asam_info gauge\nasam_info{{version=\"{}\"}} 1\n", env!("CARGO_PKG_VERSION"));
    Ok(([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], out))
}

#[derive(Serialize, utoipa::ToSchema)]
struct NetworkOut {
    #[serde(flatten)]
    info: NetworkInfo,
    enabled: bool,
    environment_label: &'static str,
}

#[utoipa::path(get, path = "/api/networks", responses((status = 200, body = Vec<NetworkOut>)))]
async fn list_networks(State(st): State<AppState>) -> Json<Vec<NetworkOut>> {
    Json(
        networks::NETWORKS
            .iter()
            .map(|n| NetworkOut {
                info: n.clone(),
                enabled: st.cfg.rpc_urls.contains_key(&n.chain_id),
                environment_label: match n.kind {
                    NetworkKind::Testnet => "TESTNET",
                    NetworkKind::Mainnet => "LIVE MAINNET",
                },
            })
            .collect(),
    )
}

#[derive(Deserialize)]
struct OppQuery {
    chain_id: Option<u64>,
    limit: Option<usize>,
    sort: Option<String>,
}

/// Browse normalized pools (unscored). Use /defi/analyze for ranked, risk-checked recommendations.
#[utoipa::path(get, path = "/api/defi/opportunities", responses((status = 200, body = Vec<Opportunity>)))]
async fn opportunities(State(st): State<AppState>, _user: AuthUser, Query(q): Query<OppQuery>) -> AppResult<Json<Vec<Opportunity>>> {
    let pools = st.yields.pools().await?;
    let mut v: Vec<Opportunity> =
        pools.iter().filter(|p| st.cfg.rpc_urls.contains_key(&p.chain_id) && q.chain_id.is_none_or(|c| c == p.chain_id)).cloned().collect();
    match q.sort.as_deref() {
        Some("apy") => v.sort_by(|a, b| b.apy_total.cmp(&a.apy_total)),
        _ => v.sort_by(|a, b| b.tvl_usd.cmp(&a.tvl_usd)),
    }
    v.truncate(q.limit.unwrap_or(50).clamp(1, 200));
    Ok(Json(v))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AnalyzeRequest {
    amount_usd: Option<Decimal>,
    chain_id: Option<u64>,
}

#[utoipa::path(post, path = "/api/defi/analyze", request_body = AnalyzeRequest, responses((status = 200, body = Analysis)))]
async fn analyze(State(st): State<AppState>, user: AuthUser, Json(req): Json<AnalyzeRequest>) -> AppResult<Json<Analysis>> {
    let mut analysis = analyze_for_user(&st, &user, AnalyzeInput { amount_usd: req.amount_usd, chain_id: req.chain_id, top_n: 10 }).await?;
    if let Some(first) = analysis.recommendations.first_mut() {
        first.explanation = crate::explanations::explain(&st.http, first.explanation.clone()).await;
    }
    Ok(Json(analysis))
}

#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
struct RecRow {
    id: Uuid,
    chain_id: i64,
    pool_id: String,
    score: Decimal,
    risk_level: String,
    status: String,
    created_at: DateTime<Utc>,
    payload: serde_json::Value,
}

#[utoipa::path(get, path = "/api/recommendations", responses((status = 200, body = Vec<RecRow>)))]
async fn recommendations(State(st): State<AppState>, user: AuthUser) -> AppResult<Json<Vec<RecRow>>> {
    Ok(Json(sqlx::query_as("SELECT id, chain_id, pool_id, score, risk_level, status, created_at, payload FROM recommendations WHERE user_id=$1 ORDER BY created_at DESC LIMIT 50").bind(user.id).fetch_all(&st.db).await?))
}

#[utoipa::path(post, path = "/api/recommendations/{id}/dismiss", responses((status = 204)))]
async fn dismiss(State(st): State<AppState>, user: AuthUser, Path(id): Path<Uuid>) -> AppResult<StatusCode> {
    let n = sqlx::query("UPDATE recommendations SET status='dismissed' WHERE id=$1 AND user_id=$2 AND status='open'")
        .bind(id)
        .bind(user.id)
        .execute(&st.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::not_found("open recommendation not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, utoipa::ToSchema)]
struct PortfolioRisk {
    level: RiskLevel,
    emergency_paused: bool,
    largest_holding_pct: Option<Decimal>,
    warnings: Vec<String>,
}

#[derive(Deserialize)]
struct ChainQ {
    chain_id: u64,
}

/// Portfolio-level risk summary for one network, against the user's own limits.
#[utoipa::path(get, path = "/api/risk/assessment", responses((status = 200, body = PortfolioRisk)))]
async fn risk_assessment(State(st): State<AppState>, user: AuthUser, Query(q): Query<ChainQ>) -> AppResult<Json<PortfolioRisk>> {
    let s = strategy::load(&st, user.id).await?;
    let p = portfolio::fetch(&st, user.id, user.address(), q.chain_id).await?;
    let mut warnings = vec![];
    let mut level = RiskLevel::Low;
    if s.emergency_paused {
        warnings.push("Emergency pause is ON: all actions are blocked.".into());
    }
    if p.environment == NetworkKind::Mainnet {
        warnings.push("LIVE MAINNET: real funds.".into());
    }
    let pct = p
        .total_usd
        .filter(|t| *t > Decimal::ZERO)
        .and_then(|t| p.holdings.iter().filter_map(|h| h.value_usd).max().map(|m| (m / t * dec!(100)).round_dp(1)));
    match pct {
        Some(x) if x > s.max_chain_exposure_pct && p.holdings.len() > 1 => {
            level = RiskLevel::Medium;
            warnings.push(format!("Largest holding is {x}% of this network's value (your limit: {}%).", s.max_chain_exposure_pct));
        }
        None if p.total_usd.is_none() => warnings.push("Some assets are unpriced, so concentration cannot be fully measured.".into()),
        _ => {}
    }
    Ok(Json(PortfolioRisk { level, emergency_paused: s.emergency_paused, largest_holding_pct: pct, warnings }))
}

#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
struct Activity {
    id: i64,
    event_type: String,
    details: serde_json::Value,
    created_at: DateTime<Utc>,
}

#[utoipa::path(get, path = "/api/activity", responses((status = 200, body = Vec<Activity>)))]
async fn activity(State(st): State<AppState>, user: AuthUser) -> AppResult<Json<Vec<Activity>>> {
    Ok(Json(
        sqlx::query_as("SELECT id, event_type, details, created_at FROM audit_events WHERE user_id=$1 ORDER BY id DESC LIMIT 100")
            .bind(user.id)
            .fetch_all(&st.db)
            .await?,
    ))
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "ASAM API",
        description = "Autonomous, non-custodial DeFi portfolio assistant. All state-changing calls need a session cookie from SIWE login and a same-origin Origin header."
    ),
    paths(
        health,
        ready,
        metrics,
        list_networks,
        opportunities,
        analyze,
        recommendations,
        dismiss,
        risk_assessment,
        activity,
        auth::nonce,
        auth::verify,
        auth::logout,
        auth::me,
        strategy::get_settings,
        strategy::put_settings,
        strategy::pause,
        portfolio::get_portfolio,
        portfolio::history,
        portfolio::track_token,
        portfolio::untrack_token,
        transactions::prepare,
        transactions::submit,
        transactions::get_one,
        transactions::list,
        crosschain::quote,
        crosschain::status,
        protocols::aave::position,
        protocols::aave::plan_handler,
        agents::status,
        agents::run,
        agents::runs
    )
)]
pub struct ApiDoc;

async fn openapi() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDoc::openapi())
}

pub fn build_router(st: AppState, rate_limit: bool) -> Router {
    let api = Router::new()
        .route("/positions/{name}/{id}", get(protocols::discovery::positions))
        .route("/safe/proposal", post(crate::safe_api::proposal))
        .merge(crate::activity::router())
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/metrics", get(metrics))
        .route("/openapi.json", get(openapi))
        .route("/networks", get(list_networks))
        .route("/defi/opportunities", get(opportunities))
        .route("/defi/analyze", post(analyze))
        .route("/recommendations", get(recommendations))
        .route("/recommendations/{id}/dismiss", post(dismiss))
        .route("/risk/assessment", get(risk_assessment))
        .route("/activity", get(activity))
        .nest("/auth", auth::router())
        .nest("/strategy", strategy::router())
        .nest("/portfolio", portfolio::router())
        .nest("/transactions", transactions::router())
        .nest("/cross-chain", crosschain::router())
        .nest("/protocols/aave", protocols::aave::router())
        .nest("/agents", agents::router());

    let origin =
        HeaderValue::from_str(st.cfg.public_origin.as_str().trim_end_matches('/')).expect("validated origin is a valid header value");
    let cors = CorsLayer::new()
        .allow_origin(origin)
        .allow_credentials(true)
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE])
        .allow_headers([header::CONTENT_TYPE]);
    let request_id = HeaderName::from_static("x-request-id");

    let mut app = Router::new()
        .nest("/api", api.layer(middleware::from_fn_with_state(st.clone(), auth::csrf_guard)))
        .with_state(st.clone())
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, Duration::from_secs(60)))
        .layer(SetResponseHeaderLayer::overriding(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")))
        .layer(SetResponseHeaderLayer::overriding(header::CACHE_CONTROL, HeaderValue::from_static("no-store")))
        .layer(cors)
        .layer(TraceLayer::new_for_http().make_span_with(|req: &axum::http::Request<_>| {
            let rid = req.headers().get("x-request-id").and_then(|v| v.to_str().ok()).unwrap_or("-");
            tracing::info_span!("http", method = %req.method(), path = %req.uri().path(), request_id = %rid)
        }))
        .layer(PropagateRequestIdLayer::new(request_id.clone()))
        .layer(SetRequestIdLayer::new(request_id, MakeRequestUuid));

    if rate_limit {
        use tower_governor::{governor::GovernorConfigBuilder, GovernorLayer};
        let conf = GovernorConfigBuilder::default()
            .per_millisecond(1000u64.div_ceil(st.cfg.rate_limit_per_second))
            .burst_size(st.cfg.rate_limit_burst)
            .finish()
            .expect("rate limit config is valid");
        app = app.layer(GovernorLayer { config: std::sync::Arc::new(conf) });
    }
    app
}
