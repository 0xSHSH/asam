-- A signature authorizes the exact EIP-712 message until its Safe nonce changes.
-- Expiring the local copy cannot cancel a signature already shared elsewhere.
CREATE TABLE safe_approvals (
 digest bytea NOT NULL CHECK(octet_length(digest)=32),
 owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 signature bytea NOT NULL CHECK(octet_length(signature)=65),
 expires_at timestamptz NOT NULL,
 PRIMARY KEY(digest,owner_id)
);
CREATE INDEX safe_owner ON safe_approvals(owner_id);
CREATE INDEX safe_cleanup ON safe_approvals(expires_at);
ALTER TABLE planned_calls ADD COLUMN safe_digest bytea CHECK(octet_length(safe_digest)=32);
ALTER TABLE transactions ADD COLUMN safe_digest bytea CHECK(octet_length(safe_digest)=32);
