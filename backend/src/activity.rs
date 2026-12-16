use crate::{
    auth::{AuthUser, SESSION_COOKIE},
    error::{AppError, AppResult},
    portfolio,
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    response::sse::{Event, Sse},
    routing::{get, post},
    Json, Router,
};
use axum_extra::extract::CookieJar;
use serde_json::Value;
use sqlx::postgres::PgListener;
use std::time::Duration;
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/events", get(events))
        .route("/alerts", get(alerts))
        .route("/alerts/{id}/read", post(read))
        .route("/returns", get(returns))
}
async fn alerts(State(st): State<AppState>, user: AuthUser) -> AppResult<Json<Vec<Value>>> {
    Ok(Json(sqlx::query_scalar("SELECT jsonb_build_object('id',id::text,'kind',kind,'subject',subject,'created_at',created_at,'read',read_at IS NOT NULL) FROM alerts WHERE user_id=$1 ORDER BY id DESC LIMIT 100").bind(user.id).fetch_all(&st.db).await?))
}
async fn read(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>) -> AppResult<axum::http::StatusCode> {
    sqlx::query("UPDATE alerts SET read_at=now() WHERE id=$1 AND user_id=$2").bind(id).bind(user.id).execute(&st.db).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
async fn events(State(st): State<AppState>, user: AuthUser, jar: CookieJar) -> AppResult<impl axum::response::IntoResponse> {
    let token = alloy::primitives::keccak256(jar.get(SESSION_COOKIE).ok_or(AppError::Unauthorized)?.value().as_bytes()).to_vec();
    let mut listener = PgListener::connect(&st.cfg.database_url).await?;
    listener.listen(&format!("asam_{}", user.id.simple())).await?;
    let stream = futures_util::stream::unfold((listener, st.db, token), |(mut listener, db, token)| async move {
        let name = match tokio::time::timeout(Duration::from_secs(12), listener.recv()).await {
            Ok(Ok(n)) => n.payload().to_owned(),
            Ok(Err(_)) => return None,
            Err(_) => "heartbeat".into(),
        };
        if !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM sessions WHERE token_hash=$1 AND revoked_at IS NULL AND expires_at>now())",
        )
        .bind(&token)
        .fetch_one(&db)
        .await
        .ok()?
        {
            return None;
        }
        Some((Ok::<_, std::convert::Infallible>(Event::default().event(name).data("{}")), (listener, db, token)))
    });
    Ok(Sse::new(stream))
}
#[derive(serde::Deserialize)]
struct Window {
    chain_id: i64,
}
async fn returns(State(st): State<AppState>, user: AuthUser, Query(q): Query<Window>) -> AppResult<Json<Value>> {
    let result = sqlx::query_scalar(include_str!("returns.sql")).bind(user.id).bind(q.chain_id).fetch_one(&st.db).await?;
    Ok(Json(result))
}

async fn tick(st: &AppState) -> AppResult<()> {
    sqlx::query("DELETE FROM safe_approvals WHERE expires_at<now()").execute(&st.db).await?;
    crate::crosschain::sweep(st).await?;
    sqlx::query("SELECT raise_alert(user_id,'expired_opportunity',pool_id) FROM recommendations WHERE status='open' AND created_at BETWEEN now()-interval '70 minutes' AND now()-interval '1 hour' ORDER BY user_id").execute(&st.db).await?;
    sqlx::query("SELECT raise_alert(user_id,'delayed_bridge',source_id::text) FROM bridges WHERE state='pending' AND started_at<now()-interval '30 minutes' ORDER BY user_id").execute(&st.db).await?;
    let rows:Vec<(Uuid,String,i64)>=sqlx::query_as("SELECT u.id,u.address,p.chain_id FROM users u JOIN portfolio_snapshots p ON p.user_id=u.id WHERE EXISTS(SELECT FROM sessions s WHERE s.user_id=u.id AND s.revoked_at IS NULL AND s.expires_at>now()) GROUP BY u.id,p.chain_id HAVING max(p.taken_at)<=now()-interval '10 minutes' ORDER BY max(p.taken_at) LIMIT 100").fetch_all(&st.db).await?;
    for (uid, addr, chain) in rows {
        if let Ok(addr) = addr.parse() {
            if let Err(e) = portfolio::refresh(st, uid, addr, chain as u64, false).await {
                tracing::warn!(%e,"portfolio refresh failed");
            }
        }
    }
    Ok(())
}
pub async fn portfolio_refresh(st: AppState, mut stop: tokio::sync::watch::Receiver<bool>) {
    let mut timer = tokio::time::interval(Duration::from_secs(60));
    loop {
        tokio::select! {_=stop.changed()=>break,_=timer.tick()=>if let Err(e)=tick(&st).await{tracing::warn!(%e,"refresh tick failed");}}
    }
}
