CREATE TABLE alerts (
 id bigserial PRIMARY KEY, user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
 kind text NOT NULL CHECK(kind IN ('risk_threshold','concentration','failed_tx','delayed_bridge','expired_opportunity','balance_change')),
 subject text NOT NULL, created_at timestamptz NOT NULL DEFAULT now(), read_at timestamptz
);
CREATE INDEX alerts_feed ON alerts(user_id,id DESC);
CREATE INDEX alerts_recent ON alerts(user_id,kind,created_at DESC);
CREATE INDEX active_sessions ON sessions(expires_at,user_id) WHERE revoked_at IS NULL;
CREATE INDEX recommendations_open ON recommendations(created_at) WHERE status='open';
CREATE INDEX transactions_expiry ON transactions(expires_at) WHERE status='prepared';
CREATE INDEX transactions_rec ON transactions(recommendation_id);
CREATE INDEX recommendations_run ON recommendations(agent_run_id);
CREATE TABLE bridges (
 source_id uuid PRIMARY KEY REFERENCES transactions ON DELETE CASCADE,
 user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
 destination bigint NOT NULL CHECK(destination>0), receiving_hash text,
 state text NOT NULL CHECK(state IN ('pending','failed','done')),
 started_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX bridges_user ON bridges(user_id,started_at DESC);
CREATE FUNCTION raise_alert(uid uuid, k text, detail text) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
 PERFORM pg_advisory_xact_lock(hashtext(uid::text||k));
 IF NOT EXISTS(SELECT FROM alerts WHERE user_id=uid AND kind=k AND
 (created_at>now()-interval '5 minutes' OR (subject=detail AND created_at>now()-interval '24 hours'))) THEN
 INSERT INTO alerts(user_id,kind,subject) VALUES(uid,k,detail);
 END IF;
END $$;
CREATE FUNCTION emit_activity() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE previous jsonb;
BEGIN
 IF TG_TABLE_NAME='transactions' THEN
 IF NEW.status IN ('reverted','dropped') THEN PERFORM raise_alert(NEW.user_id,'failed_tx',NEW.id::text); END IF;
 IF NEW.status='prepared' AND (NEW.risk->>'score')::int>=70 THEN PERFORM raise_alert(NEW.user_id,'risk_threshold',NEW.id::text); END IF;
 ELSIF TG_TABLE_NAME='portfolio_snapshots' THEN
 SELECT holdings INTO previous FROM portfolio_snapshots WHERE user_id=NEW.user_id AND chain_id=NEW.chain_id AND id<NEW.id ORDER BY taken_at DESC LIMIT 1;
 IF previous IS NOT NULL AND EXISTS(
 SELECT h->>'token_address',h->>'raw_balance' FROM jsonb_array_elements(NEW.holdings) h
 EXCEPT SELECT h->>'token_address',h->>'raw_balance' FROM jsonb_array_elements(previous) h
 ) THEN PERFORM raise_alert(NEW.user_id,'balance_change','Chain '||NEW.chain_id); END IF;
 IF NEW.total_usd>0 AND EXISTS(SELECT FROM jsonb_array_elements(NEW.holdings) h WHERE (h->>'value_usd')::numeric>NEW.total_usd*0.5)
 THEN PERFORM raise_alert(NEW.user_id,'concentration','Over 50% in one asset on chain '||NEW.chain_id); END IF;
 END IF;
 PERFORM pg_notify('asam_'||replace(NEW.user_id::text,'-',''),TG_ARGV[0]);
 RETURN NEW;
END $$;
CREATE TRIGGER tx_event AFTER INSERT OR UPDATE OF status ON transactions FOR EACH ROW EXECUTE FUNCTION emit_activity('transaction.updated');
CREATE TRIGGER portfolio_event AFTER INSERT ON portfolio_snapshots FOR EACH ROW EXECUTE FUNCTION emit_activity('portfolio.updated');
CREATE TRIGGER alert_event AFTER INSERT ON alerts FOR EACH ROW EXECUTE FUNCTION emit_activity('risk.alert');
CREATE TRIGGER bridge_event AFTER INSERT OR UPDATE OF state,receiving_hash ON bridges FOR EACH ROW EXECUTE FUNCTION emit_activity('bridge.updated');
CREATE TABLE bridge_quotes(
 id bigserial PRIMARY KEY,user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
 source bigint NOT NULL,destination bigint NOT NULL, target text NOT NULL, calldata bytea NOT NULL,
 amount numeric(78,0) NOT NULL CHECK(amount>=0), expires_at timestamptz NOT NULL
);
CREATE INDEX bridge_quotes_match ON bridge_quotes(user_id,source,expires_at DESC);
CREATE FUNCTION attach_bridge() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 INSERT INTO bridges(source_id,user_id,destination,state,started_at)
 SELECT NEW.id,NEW.user_id,q.destination,'pending',NEW.submitted_at FROM bridge_quotes q
 WHERE q.user_id=NEW.user_id AND q.source=NEW.chain_id AND q.target=NEW.to_address
 AND q.calldata=NEW.data AND q.amount=NEW.value_wei AND q.expires_at>=NEW.created_at
 ORDER BY q.expires_at DESC LIMIT 1 ON CONFLICT DO NOTHING;
 RETURN NEW;
END $$;
CREATE TRIGGER track_bridge AFTER UPDATE OF status ON transactions FOR EACH ROW WHEN (NEW.status='confirmed') EXECUTE FUNCTION attach_bridge();
CREATE TABLE planned_calls(
 user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
 chain_id bigint NOT NULL, target text NOT NULL, calldata bytea NOT NULL,
 amount numeric(78,0) NOT NULL CHECK(amount>=0), expires_at timestamptz NOT NULL
);
CREATE INDEX planned_calls_match ON planned_calls(user_id,chain_id,target,expires_at DESC);
CREATE INDEX planned_calls_expiry ON planned_calls(expires_at);
CREATE INDEX bridge_quotes_expiry ON bridge_quotes(expires_at);
CREATE INDEX agent_runs_latest ON agent_runs(user_id,agent,started_at DESC,id DESC);
