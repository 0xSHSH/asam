-- Transaction integrity binding. A prepared transaction now records the exact envelope parameters
-- it was simulated with, plus an intent hash over all of them. Rows prepared before this migration
-- have NULLs here and cannot be submitted (they must be prepared again; they only live minutes).
ALTER TABLE transactions
    ADD COLUMN nonce                    BIGINT,
    ADD COLUMN max_fee_per_gas          NUMERIC(78,0),
    ADD COLUMN max_priority_fee_per_gas NUMERIC(78,0),
    ADD COLUMN tx_type                  SMALLINT NOT NULL DEFAULT 2 CHECK (tx_type = 2),
    ADD COLUMN intent_hash              BYTEA CHECK (intent_hash IS NULL OR octet_length(intent_hash) = 32);
