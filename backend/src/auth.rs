//! Sign-In With Ethereum (EIP-4361) + server-side sessions.
//!
//! Security properties:
//! * nonces are random, single-use, expire in 5 minutes (replay protection);
//! * the signed message must name our exact domain and origin (phishing protection);
//! * the signature is EIP-191 recovered and must match the address in the message;
//! * sessions are random 256-bit tokens, only a hash is stored, cookie is HttpOnly + SameSite=Strict;
//! * state-changing requests must carry an `Origin` equal to the configured frontend origin (CSRF).

use crate::{
    error::{AppError, AppResult},
    state::AppState,
};
use alloy::primitives::{keccak256, Address, Signature};
use axum::{
    extract::{FromRequestParts, Request, State},
    http::{request::Parts, Method},
    middleware::Next,
    response::Response,
    routing::{get, post},
    Json, Router,
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use uuid::Uuid;

pub const SESSION_COOKIE: &str = "asam_session";
const NONCE_TTL_MINUTES: i64 = 5;
const MAX_MESSAGE_AGE_MINUTES: i64 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiweMessage {
    pub domain: String,
    pub address: Address,
    pub statement: Option<String>,
    pub uri: String,
    pub chain_id: u64,
    pub nonce: String,
    pub issued_at: DateTime<Utc>,
    pub expiration_time: Option<DateTime<Utc>>,
}

impl SiweMessage {
    /// Strict parser for the EIP-4361 text format.
    pub fn parse(msg: &str) -> Result<Self, String> {
        if msg.len() > 2048 {
            return Err("message too long".into());
        }
        let mut lines = msg.split('\n');
        let first = lines.next().ok_or("empty message")?;
        let domain = first.strip_suffix(" wants you to sign in with your Ethereum account:").ok_or("bad header line")?.to_string();
        if domain.is_empty() || domain.contains(char::is_whitespace) {
            return Err("bad domain".into());
        }
        let address = Address::from_str(lines.next().ok_or("missing address")?).map_err(|_| "bad address")?;
        if lines.next() != Some("") {
            return Err("malformed message".into());
        }

        // Optional statement block then blank line, then fields.
        let mut statement = None;
        let mut next = lines.next().ok_or("truncated message")?;
        if !next.starts_with("URI: ") {
            statement = Some(next.to_string());
            if lines.next() != Some("") {
                return Err("malformed statement".into());
            }
            next = lines.next().ok_or("truncated message")?;
        } else if next.is_empty() {
            next = lines.next().ok_or("truncated message")?;
        }

        let field = |expected: &str, line: &str| -> Result<String, String> {
            line.strip_prefix(expected).map(str::to_string).ok_or_else(|| format!("expected '{expected}'"))
        };
        let uri = field("URI: ", next)?;
        let version = field("Version: ", lines.next().ok_or("truncated")?)?;
        if version != "1" {
            return Err("unsupported version".into());
        }
        let chain_id = field("Chain ID: ", lines.next().ok_or("truncated")?)?.parse().map_err(|_| "bad chain id")?;
        let nonce = field("Nonce: ", lines.next().ok_or("truncated")?)?;
        if nonce.len() < 8 || !nonce.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err("bad nonce".into());
        }
        let issued_at = DateTime::parse_from_rfc3339(&field("Issued At: ", lines.next().ok_or("truncated")?)?)
            .map_err(|_| "bad issued at")?
            .with_timezone(&Utc);
        let mut expiration_time = None;
        if let Some(l) = lines.next() {
            let v = field("Expiration Time: ", l)?;
            expiration_time = Some(DateTime::parse_from_rfc3339(&v).map_err(|_| "bad expiration")?.with_timezone(&Utc));
            if lines.next().is_some() {
                return Err("unsupported trailing fields".into());
            }
        }
        Ok(Self { domain, address, statement, uri, chain_id, nonce, issued_at, expiration_time })
    }
}

/// Recover the EIP-191 signer of `message`.
pub fn recover_signer(message: &str, signature_hex: &str) -> Result<Address, String> {
    let sig = Signature::from_str(signature_hex.trim()).map_err(|_| "invalid signature encoding")?;
    sig.recover_address_from_msg(message).map_err(|_| "signature recovery failed".to_string())
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct NonceResponse {
    nonce: String,
    expires_at: DateTime<Utc>,
    domain: String,
    uri: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct VerifyRequest {
    message: String,
    signature: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct MeResponse {
    user_id: Uuid,
    address: String,
    session_expires_at: DateTime<Utc>,
}

fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut b);
    hex::encode(b)
}

#[utoipa::path(get, path = "/api/auth/nonce", responses((status = 200, body = NonceResponse)))]
pub async fn nonce(State(st): State<AppState>) -> AppResult<Json<NonceResponse>> {
    let nonce = random_hex(16);
    let expires_at = Utc::now() + Duration::minutes(NONCE_TTL_MINUTES);
    sqlx::query("DELETE FROM siwe_nonces WHERE expires_at < now() - interval '1 hour'").execute(&st.db).await?;
    sqlx::query("INSERT INTO siwe_nonces (nonce, expires_at) VALUES ($1, $2)").bind(&nonce).bind(expires_at).execute(&st.db).await?;
    Ok(Json(NonceResponse {
        nonce,
        expires_at,
        domain: st.cfg.siwe_domain(),
        uri: st.cfg.public_origin.as_str().trim_end_matches('/').to_string(),
    }))
}

#[utoipa::path(post, path = "/api/auth/verify", request_body = VerifyRequest, responses((status = 200, body = MeResponse)))]
pub async fn verify(
    State(st): State<AppState>,
    jar: CookieJar,
    headers: axum::http::HeaderMap,
    Json(req): Json<VerifyRequest>,
) -> AppResult<(CookieJar, Json<MeResponse>)> {
    let bad = |m: &str| AppError::bad_request(format!("invalid SIWE message: {m}"));
    let msg = SiweMessage::parse(&req.message).map_err(|e| bad(&e))?;

    if msg.domain != st.cfg.siwe_domain() {
        return Err(bad("domain mismatch"));
    }
    if msg.uri.trim_end_matches('/') != st.cfg.public_origin.as_str().trim_end_matches('/') {
        return Err(bad("uri mismatch"));
    }
    if crate::networks::by_chain_id(msg.chain_id).is_none() {
        return Err(bad("unsupported chain id"));
    }
    let now = Utc::now();
    if msg.issued_at > now + Duration::minutes(1) || now - msg.issued_at > Duration::minutes(MAX_MESSAGE_AGE_MINUTES) {
        return Err(bad("issued-at outside allowed window"));
    }
    if msg.expiration_time.is_some_and(|e| e < now) {
        return Err(bad("message expired"));
    }

    let signer = recover_signer(&req.message, &req.signature).map_err(AppError::bad_request)?;
    if signer != msg.address {
        return Err(AppError::Unauthorized);
    }

    // Atomically consume the nonce: replay or unknown nonce => no row.
    let consumed = sqlx::query("UPDATE siwe_nonces SET used_at = now() WHERE nonce = $1 AND used_at IS NULL AND expires_at > now()")
        .bind(&msg.nonce)
        .execute(&st.db)
        .await?
        .rows_affected();
    if consumed != 1 {
        return Err(AppError::Unauthorized);
    }

    let address = format!("{:#x}", signer); // lowercase 0x…
    let mut tx = st.db.begin().await?;
    let user_id: Uuid = match sqlx::query_scalar("SELECT id FROM users WHERE address = $1").bind(&address).fetch_optional(&mut *tx).await? {
        Some(id) => id,
        None => {
            let id = Uuid::new_v4();
            sqlx::query("INSERT INTO users (id, address) VALUES ($1, $2) ON CONFLICT (address) DO NOTHING")
                .bind(id)
                .bind(&address)
                .execute(&mut *tx)
                .await?;
            let id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE address = $1").bind(&address).fetch_one(&mut *tx).await?;
            sqlx::query("INSERT INTO strategy_settings (user_id) VALUES ($1) ON CONFLICT DO NOTHING").bind(id).execute(&mut *tx).await?;
            id
        }
    };
    let token = random_hex(32);
    let expires_at = now + Duration::hours(st.cfg.session_ttl_hours);
    let ua = headers.get(axum::http::header::USER_AGENT).and_then(|v| v.to_str().ok()).map(|s| s.chars().take(200).collect::<String>());
    sqlx::query("INSERT INTO sessions (id, user_id, token_hash, expires_at, user_agent) VALUES ($1,$2,$3,$4,$5)")
        .bind(Uuid::new_v4())
        .bind(user_id)
        .bind(keccak256(token.as_bytes()).to_vec())
        .bind(expires_at)
        .bind(ua)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    st.audit(Some(user_id), "auth.login", serde_json::json!({ "address": address })).await?;

    let cookie = Cookie::build((SESSION_COOKIE, token))
        .http_only(true)
        .secure(st.cfg.cookie_secure())
        .same_site(SameSite::Strict)
        .path("/")
        .max_age(time_dur(st.cfg.session_ttl_hours))
        .build();
    Ok((jar.add(cookie), Json(MeResponse { user_id, address, session_expires_at: expires_at })))
}

fn time_dur(hours: i64) -> time::Duration {
    time::Duration::hours(hours)
}

#[utoipa::path(post, path = "/api/auth/logout", responses((status = 204)))]
pub async fn logout(State(st): State<AppState>, jar: CookieJar) -> AppResult<(CookieJar, axum::http::StatusCode)> {
    if let Some(c) = jar.get(SESSION_COOKIE) {
        sqlx::query("UPDATE sessions SET revoked_at = now() WHERE token_hash = $1 AND revoked_at IS NULL")
            .bind(keccak256(c.value().as_bytes()).to_vec())
            .execute(&st.db)
            .await?;
    }
    Ok((jar.remove(Cookie::build(SESSION_COOKIE).path("/").build()), axum::http::StatusCode::NO_CONTENT))
}

#[utoipa::path(get, path = "/api/auth/me", responses((status = 200, body = MeResponse), (status = 401)))]
pub async fn me(user: AuthUser) -> Json<MeResponse> {
    Json(MeResponse { user_id: user.id, address: user.address, session_expires_at: user.session_expires_at })
}

/// Authenticated user, extracted from the session cookie.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: Uuid,
    pub address: String,
    wallet: Address,
    pub session_expires_at: DateTime<Utc>,
}

impl AuthUser {
    /// Parses the stored address once; a malformed row is an internal error, never a panic.
    pub fn new(id: Uuid, address: String, session_expires_at: DateTime<Utc>) -> AppResult<Self> {
        let wallet = Address::from_str(&address).map_err(|e| AppError::Internal(anyhow::anyhow!("corrupt stored address: {e}")))?;
        Ok(Self { id, address, wallet, session_expires_at })
    }
    pub fn address(&self) -> Address {
        self.wallet
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        let jar = CookieJar::from_headers(&parts.headers);
        let token = jar.get(SESSION_COOKIE).ok_or(AppError::Unauthorized)?.value().to_string();
        let row: Option<(Uuid, String, DateTime<Utc>)> = sqlx::query_as(
            "SELECT u.id, u.address, s.expires_at FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = $1 AND s.revoked_at IS NULL AND s.expires_at > now()",
        )
        .bind(keccak256(token.as_bytes()).to_vec())
        .fetch_optional(&st.db)
        .await?;
        let (id, address, session_expires_at) = row.ok_or(AppError::Unauthorized)?;
        AuthUser::new(id, address, session_expires_at)
    }
}

/// CSRF defence for cookie auth: unsafe methods must come from our frontend origin.
pub async fn csrf_guard(State(st): State<AppState>, req: Request, next: Next) -> Result<Response, AppError> {
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        let expected = st.cfg.public_origin.as_str().trim_end_matches('/');
        let origin = req.headers().get(axum::http::header::ORIGIN).and_then(|v| v.to_str().ok());
        if origin != Some(expected) {
            return Err(AppError::forbidden("cross-origin request rejected"));
        }
    }
    Ok(next.run(req).await)
}

pub fn router() -> Router<AppState> {
    Router::new().route("/nonce", get(nonce)).route("/verify", post(verify)).route("/logout", post(logout)).route("/me", get(me))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::signers::{local::PrivateKeySigner, SignerSync};

    pub fn make_message(addr: &Address, nonce: &str, domain: &str, uri: &str, issued: DateTime<Utc>) -> String {
        format!(
            "{domain} wants you to sign in with your Ethereum account:\n{addr}\n\nSign in to ASAM\n\nURI: {uri}\nVersion: 1\nChain ID: 11155111\nNonce: {nonce}\nIssued At: {}",
            issued.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        )
    }

    #[test]
    fn parse_and_recover_roundtrip() {
        let signer = PrivateKeySigner::random();
        let msg = make_message(&signer.address(), "abcdef0123456789", "localhost:3000", "http://localhost:3000", Utc::now());
        let parsed = SiweMessage::parse(&msg).unwrap();
        assert_eq!(parsed.address, signer.address());
        assert_eq!(parsed.chain_id, 11155111);
        let sig = signer.sign_message_sync(msg.as_bytes()).unwrap();
        let recovered = recover_signer(&msg, &format!("0x{}", hex::encode(sig.as_bytes()))).unwrap();
        assert_eq!(recovered, signer.address());
    }

    #[test]
    fn tampered_message_recovers_other_address() {
        let signer = PrivateKeySigner::random();
        let msg = make_message(&signer.address(), "abcdef0123456789", "localhost:3000", "http://localhost:3000", Utc::now());
        let sig = signer.sign_message_sync(msg.as_bytes()).unwrap();
        let tampered = msg.replace("Sign in to ASAM", "Send me everything");
        let rec = recover_signer(&tampered, &format!("0x{}", hex::encode(sig.as_bytes())));
        assert!(rec.map(|a| a != signer.address()).unwrap_or(true));
    }

    #[test]
    fn rejects_malformed() {
        assert!(SiweMessage::parse("hello").is_err());
        assert!(SiweMessage::parse("").is_err());
        let signer = PrivateKeySigner::random();
        let msg = make_message(&signer.address(), "short", "d", "http://d", Utc::now());
        assert!(SiweMessage::parse(&msg).is_err()); // nonce too short
        assert!(recover_signer("x", "0xdeadbeef").is_err());
    }
}
