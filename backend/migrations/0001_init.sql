-- ASAM initial schema. Only tables that back real application features.

CREATE TABLE users (
    id          UUID PRIMARY KEY,
    address     TEXT NOT NULL UNIQUE CHECK (address = lower(address) AND address ~ '^0x[0-9a-f]{40}$'),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- SIWE nonces: single use, short lived (replay protection).
CREATE TABLE siwe_nonces (
    nonce       TEXT PRIMARY KEY,
    expires_at  TIMESTAMPTZ NOT NULL,
    used_at     TIMESTAMPTZ
);
CREATE INDEX siwe_nonces_expires_idx ON siwe_nonces (expires_at);

-- Only a SHA-256 of the session token is stored.
CREATE TABLE sessions (
    id          UUID PRIMARY KEY,
    user_id     UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash  BYTEA NOT NULL UNIQUE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at  TIMESTAMPTZ NOT NULL,
    revoked_at  TIMESTAMPTZ,
    user_agent  TEXT
);
CREATE INDEX sessions_user_idx ON sessions (user_id);

CREATE TABLE strategy_settings (
    user_id                    UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    risk_tolerance             TEXT NOT NULL DEFAULT 'conservative' CHECK (risk_tolerance IN ('conservative','balanced','aggressive')),
    max_tx_value_usd           NUMERIC(20,2) NOT NULL DEFAULT 100,
    max_position_usd           NUMERIC(20,2) NOT NULL DEFAULT 1000,
    max_protocol_exposure_pct  NUMERIC(5,2)  NOT NULL DEFAULT 25,
    max_chain_exposure_pct     NUMERIC(5,2)  NOT NULL DEFAULT 50,
    max_slippage_bps           INTEGER       NOT NULL DEFAULT 50 CHECK (max_slippage_bps BETWEEN 1 AND 1000),
    max_gas_usd                NUMERIC(20,2) NOT NULL DEFAULT 10,
    min_tvl_usd                NUMERIC(20,2) NOT NULL DEFAULT 10000000,
    allowed_chains             BIGINT[]      NOT NULL DEFAULT '{}',
    allowed_protocols          TEXT[]        NOT NULL DEFAULT '{}',
    automation_enabled         BOOLEAN       NOT NULL DEFAULT FALSE,
    emergency_paused           BOOLEAN       NOT NULL DEFAULT FALSE,
    updated_at                 TIMESTAMPTZ   NOT NULL DEFAULT now()
);

CREATE TABLE tracked_tokens (
    user_id   UUID   NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    chain_id  BIGINT NOT NULL,
    address   TEXT   NOT NULL CHECK (address = lower(address)),
    symbol    TEXT   NOT NULL,
    decimals  SMALLINT NOT NULL CHECK (decimals BETWEEN 0 AND 36),
    PRIMARY KEY (user_id, chain_id, address)
);

CREATE TABLE agent_runs (
    id           UUID PRIMARY KEY,
    user_id      UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    agent        TEXT NOT NULL,
    status       TEXT NOT NULL CHECK (status IN ('running','succeeded','failed')),
    input        JSONB NOT NULL,
    output       JSONB,
    error        TEXT,
    started_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at  TIMESTAMPTZ
);
CREATE INDEX agent_runs_user_started_idx ON agent_runs (user_id, started_at DESC);

CREATE TABLE recommendations (
    id            UUID PRIMARY KEY,
    user_id       UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    agent_run_id  UUID REFERENCES agent_runs(id) ON DELETE SET NULL,
    chain_id      BIGINT NOT NULL,
    pool_id       TEXT NOT NULL,
    score         NUMERIC(6,2) NOT NULL,
    risk_level    TEXT NOT NULL,
    payload       JSONB NOT NULL,
    status        TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open','dismissed','acted')),
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX recommendations_user_created_idx ON recommendations (user_id, created_at DESC);

-- Non-custodial: the server stores the unsigned request and later the hash of
-- the transaction the user signed. It never holds a signing key.
CREATE TABLE transactions (
    id                 UUID PRIMARY KEY,
    user_id            UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    chain_id           BIGINT NOT NULL,
    from_address       TEXT NOT NULL,
    to_address         TEXT NOT NULL,
    value_wei          NUMERIC(78,0) NOT NULL,
    data               BYTEA NOT NULL,
    gas_limit          BIGINT NOT NULL,
    label              TEXT NOT NULL,
    status             TEXT NOT NULL CHECK (status IN ('prepared','submitted','confirmed','reverted','expired','dropped')),
    tx_hash            TEXT UNIQUE,
    simulation         JSONB NOT NULL,
    risk               JSONB NOT NULL,
    recommendation_id  UUID REFERENCES recommendations(id) ON DELETE SET NULL,
    expires_at         TIMESTAMPTZ NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    submitted_at       TIMESTAMPTZ,
    confirmed_at       TIMESTAMPTZ,
    block_number       BIGINT,
    gas_used           BIGINT,
    effective_gas_price NUMERIC(78,0)
);
CREATE INDEX transactions_user_created_idx ON transactions (user_id, created_at DESC);
CREATE INDEX transactions_pending_idx ON transactions (status) WHERE status = 'submitted';

CREATE TABLE portfolio_snapshots (
    id          BIGSERIAL PRIMARY KEY,
    user_id     UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    chain_id    BIGINT NOT NULL,
    total_usd   NUMERIC(24,2),
    holdings    JSONB NOT NULL,
    taken_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX portfolio_snapshots_user_time_idx ON portfolio_snapshots (user_id, chain_id, taken_at DESC);

CREATE TABLE audit_events (
    id          BIGSERIAL PRIMARY KEY,
    user_id     UUID REFERENCES users(id) ON DELETE SET NULL,
    event_type  TEXT NOT NULL,
    details     JSONB NOT NULL DEFAULT '{}',
    request_id  TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX audit_events_user_time_idx ON audit_events (user_id, created_at DESC);
