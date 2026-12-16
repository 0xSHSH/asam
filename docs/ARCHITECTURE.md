# Architecture and API guide

The Next client uses a same-origin /api rewrite. Axum authenticates a session cookie, checks Origin on unsafe methods and uses SQLx with PostgreSQL. The server has no production wallet key. Rust tests and browser fixtures create disposable signers. JSON amounts are decimal strings or integer base-unit strings. Display rounding is separate from transaction encoding.

## Read and plan

| API under /api | Purpose |
|---|---|
| GET /portfolio?chain_id=N | Native and tracked token balances, total when fully priced, valuation explanation |
| GET /portfolio/history?chain_id=N | Most recent 500 wallet snapshots |
| GET /returns?chain_id=N | 1D, 7D, 30D, 90D and ALL USD price P&L using interval opening quantities |
| GET /protocols/aave/position?chain_id=N | Summary, nonzero reserve balances, combined stable and variable debt, raw unclaimed rewards |
| POST /protocols/aave/plan | Supply, withdraw, repay or variable borrow. Pass chain_id, action, asset and amount as base units. Only withdraw accepts withdraw_all. |
| GET /positions/uniswap/N | First 50 directly held V3 position NFTs, pools, liquidity and recorded tokens owed |
| GET /positions/compound/N | One Compound III market per network, base supplied and borrowed, collateral |
| POST /defi/analyze | Selected candidate chain, exposure across enabled mainnets, risk limits and estimated yearly benefit |
| GET /alerts and POST /alerts/{id}/read | Last 100 alerts for this user and idempotent read acknowledgement |
| GET /events | Cookie-authenticated SSE invalidations with polling fallback |
| POST /cross-chain/quote | Unsigned route with exact approval when needed |
| GET /cross-chain/status?tx_hash=H&from_chain=N&to_chain=M | User-owned source and destination status |

The generated OpenAPI document at /api/openapi.json covers a subset. Agents use deterministic analysis and may prepare an unsigned transaction. They have no submit route in their tool set. Market recommendations use wallet balances and configured Aave collateral for gross exposure. They do not include noncollateral Aave supply, Compound, Uniswap or debt in gross asset totals. Do not infer complete net worth. The dashboard reports wallet value separately.

## History and alerts

A portfolio GET records at most one snapshot per ten minutes, serialized by a per-user/chain transaction lock. A minute worker revisits the oldest due combinations for users with active sessions, up to 100 per tick. Completing a tracked bridge forces a destination snapshot. Returns sum previous quantity times price change per interval. New principal enters at the closing price. Unchanged quantities use endpoint totals. A fixed window requires an observation at or up to 30 minutes before the boundary, and the latest endpoint must be at most 30 minutes old. ALL starts at the first sample. Asset set or decimals changes and missing prices suppress the result. If balances change, any sampling gap over 30 minutes also suppresses it. This cannot see round trips between samples or provide tax-lot or realized P&L.

Database triggers notify a channel derived from the authenticated user ID. Each message or 12-second heartbeat checks session validity. Events carry no balance or signature data. The UI refetches relevant resources for transaction.updated, portfolio.updated, bridge.updated and risk.alert, using a 30-second fallback on stream errors. LISTEN/NOTIFY has no replay log. The alert feed is durable. The database limits each user and kind to one alert per five minutes and each identical subject to one per day. This can coalesce separate incidents.

Triggers and workers cover a transaction score of at least 50, a holding above half of priced wallet value, reverted or dropped transactions, bridges pending over 30 minutes, open recommendations aged 60–70 minutes and changed observed balances. Expiry checks can miss notifications during extended outages. No email, SMS or push service is configured.

## Signing boundaries

The browser reviews the simulation and explicitly checks a confirmation box before requesting wallet signing. Contract calldata requires an unexpired user, network, target, value and calldata match from an adapter. Native transfers can still target contracts with payable fallback functions. The server stores a domain-separated commitment over prepared fields, UUID and expiry. Submission verifies the prepared row and decoded raw envelope or on-chain transaction. The browser echoes the commitment. Other clients can omit it for compatibility. EIP-1559 only, no access list, nonce window 0 to +8, gas limit 60–150% of estimate, maximum fee per gas at most twice the estimate. This permits up to three times the estimated gas cost. See tx_integrity.rs for integer rounding.

Aave borrowing rejects eMode, missing prices, excessive debt and projected health below 1.50. The adapter rounds new USD debt upward and divides liquidation-adjusted collateral by post-borrow debt. The plan and prepare paths simulate, and the raw relay rechecks the projection. The minimum is an application gate. Prices, balances and network state may change before mining. Wallet-broadcast transactions have already left the browser when the server checks them. Server-side refusal cannot reverse or prevent an external transfer.

Safe is a separate Rust execution adapter for a CALL with zero refund fields. It reads owners, threshold and nonce, verifies a locally constructed EIP-712 digest against getTransactionHash, recovers and sorts unique EOA signatures, then builds execTransaction calldata. Its monitor requires a matching Safe event as well as a successful outer receipt. Run scripts/safe-anvil.sh for deployment and execution. The Safe page uses POST /safe/proposal to retrieve the digest and add owner approvals. At threshold the backend binds the exact calldata to a five-minute plan for the requesting owner. Ordinary transaction simulation and explicit wallet confirmation follow.

## Explanation schema

The optional model can select complete verified statements only. Unknown fields or altered statements fail validation. Costs, risks and limitations must remain intact. The fallback is the original fact pack. Only portfolio reads and the first HTTP recommendation can invoke the model. The transaction builder and agents never consume generated content. JSON schemas are in this directory.
