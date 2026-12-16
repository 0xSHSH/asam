# Hardening and measurement notes

## Security review

The line inventory in verification/security.tsv covers the requested patterns in source, examples, migrations, test fixtures, scripts, Docker configuration and CI. Entries are grouped by use, with the areas needing human verification listed below. The inventory is a code review aid. It cannot certify the absence of defects.

- SIWE checks domain, URI, message time, signature and claimed address. PostgreSQL atomically consumes the nonce. Successful login issues a fresh random cookie, stores a Keccak-256 digest and checks expiry and revocation. The original 0001 comment naming SHA-256 is inaccurate. Existing sessions on other devices remain valid. Session cookies use HttpOnly and SameSite Strict, with Secure in production. Cross-origin writes and missing Origin are denied. Event delivery rechecks the session, including after logout.
- The peer-IP limiter uses a millisecond refill interval calculated from RATE_LIMIT_PER_SECOND. Untrusted forwarding headers do not supply the key. Multiple replicas have independent buckets. A reverse proxy can become the only peer and cause unfair throttling. Limit streams at the edge. No distributed rate limiter has been tested.
- RPC and feed destinations come from trusted operator settings. User inputs select configured chains and validated addresses. The shared HTTP client refuses redirects. Use an outbound allowlist for RPC transport and DNS. A user-tracked token can still cause costly or malformed responses. Server-side plan registration limits custom calldata. Native transfers may invoke contract fallback code. Bridge calldata remains provider-generated and is not decoded into independently verified swap steps. Keep routing disabled until reviewed.
- Submission locks the owned row, recomputes the intent and rejects trailing bytes. Raw relay checks expiry, nonce, emergency pause and settings version before broadcast. A database transaction cannot make broadcast atomic with persistence. A transport interruption can require manual reconciliation. The browser sends via its wallet before reporting the hash. Inspect the wallet if tracking fails. A receipt with missing block number stays pending. Reverts, drops and expired preparations are distinct.
- Tests cover replay, expired nonce/session, wrong wallet, unauthorized transaction access, substitution and malformed envelopes, stale commitments, approval limits, SSE isolation and revocation. The Safe fixture uses a real local proxy and singleton. A separate bridge test seeds source state in SQL, mocks the provider and mines a real Anvil destination transaction. It checks missing receipt, successful delivery and one destination snapshot. The fixture bypasses the live provider and source bridge contract.
- Production expect calls are at startup for HTTP configuration, validated origin and rate-limit setup. Test unwraps and panic paths fail their harness. No unsafe Rust blocks were found in application source. The old shell smoke test uses a public Anvil key and Compose and CI contain development credentials. Never reuse them. No provider keys or production signing keys were included. This is not a dependency or smart-contract audit.

## Database review

| Migration | Findings and changes |
|---|---|
| 0001 | User-owned records cascade. Audit references survive with a null user. Recommendation and agent-run links use SET NULL. User addresses are lowercase and unique. Foreign keys alone do not enforce shared ownership, so prepare checks user, chain and recommendation age. Tracked-token validation is stricter in Rust than SQL. Settings enforce most ranges in Rust. Wallet totals use NUMERIC(24,2), strategy money NUMERIC(20,2), base-unit values NUMERIC(78,0). Oversized chain values can exceed Rust Decimal, so visible balances retain raw strings. |
| 0002 | Nullable legacy binding fields fail closed during reconstruction. Type 2 and a 32-byte hash are constrained. Nonces and gas limits use signed BIGINT. Sign and supported range checks are also needed during conversion. NUMERIC(78,0) alone permits values above U256 and below zero. |
| 0003 | Adds alerts, short-lived exact call records, bridge quotes and tracked bridges. Foreign keys cascade and user/time indexes cover reads, expiry and latest runs. Bridge ownership follows the transaction insertion trigger. Database writers are trusted. Advisory locks serialize check-and-insert snapshots and alert throttling. Per-kind coalescing can hide additional incidents. Existing deployments should assess DDL lock times. |
| 0004 | Safe approvals are unique per digest and user. User deletion cascades. Owner and expiry indexes support cleanup. Signature and digest lengths are constrained. A nullable 32-byte digest links plans and transactions to Safe event verification. |

The agent status handler now fetches the newest run per agent in one DISTINCT ON query. Token balances and Aave reserves use bounded concurrency of four. RPC costs still grow with tracked assets, reserve tokens and NFTs. Returns can rescan history and expand JSON holdings across five periods. Before high-volume deployment, profile long histories, add retention and consider indexed basket fingerprints. Worker batches, the 200-item receipt scan, LISTEN connections and provider timeouts need load testing. No production throughput benchmark was run.

## Observations from the local run

Five requests per path followed browser warmup. These are direct HTTP calls to a debug Rust binary against local PostgreSQL, three Anvil processes (two metered) and loopback fixture feeds. The fixture proxy counted JSON-RPC methods, excluding HTTP price and yield requests. Values in milliseconds include response parsing. Very small samples and shared CPU make the maxima noisy.

| API | Median ms | Maximum ms | RPCs per request |
|---|---:|---:|---:|
| health | 3.87 | 54.08 | 0 |
| portfolio, native only | 13.13 | 45.03 | 1 |
| analyze, two chains | 20.41 | 113.43 | 4 |
| prepare, native transfer | 21.36 | 29.35 | 5 |

The Next production build contained 22 static JavaScript files totaling 1,083,973 bytes or 330,094 bytes with each file gzip compressed separately. This is the aggregate across routes. Initial per-route transfer depends on caching and navigation. Raw measurements and version strings are under verification/.
