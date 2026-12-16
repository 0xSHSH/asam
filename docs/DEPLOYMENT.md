# Configuration and deployment boundaries

Start from .env.example and remove unused placeholders. The API applies embedded SQLx migrations at startup. Back up existing databases first. A preparation created before integrity binding has to be prepared again. Keep the API behind a same-origin proxy. Set BACKEND_URL at Next build time. The API uses PUBLIC_ORIGIN for both SIWE and Origin checks. Enable APP_ENV=production with HTTPS and secure cookies outside local development.

RPC_URL_<chain id> enables a network. Ethereum, Base, Arbitrum and Optimism mainnets require ENABLE_MAINNET=true. Chain IDs 31337, 11155111 and 84532 are development or test networks. Use a trusted endpoint and confirm each ID through /api/ready. Check DNS and restrict outbound traffic. Treat the configured RPC, market data and routing providers as trust boundaries. No end user should be able to edit their URLs.

## Protocol addresses

Substitute the numeric chain ID for N. Leave these variables unset until a deployment has been independently verified for that chain. No mainnet addresses ship as defaults. The on-chain checks below establish consistency. They cannot authenticate a malicious set of mutually consistent contracts.

| Configuration | Official source to check | Reads |
|---|---|---|
| AAVE_V3_POOL_N | [Aave addresses](https://aave.com/docs/resources/addresses) | Pool to provider and back, USD oracle with 8 decimals, reserve list, data provider, debt and receipt tokens, reward controllers |
| UNISWAP_V3_MANAGER_N and UNISWAP_V3_FACTORY_N | [Uniswap V3 deployments](https://docs.uniswap.org/contracts/v3/reference/deployments) | Manager factory, NFT ownership, factory pool and pool tokens |
| COMPOUND_COMET_N and COMPOUND_BASE_N | [Compound III deployments](https://docs.compound.finance/#networks) | Base asset, scale, collateral offsets and balances |
| LIFI_ROUTER_N | [LI.FI contracts](https://docs.li.fi/) | Source router code, quote target and allowance spender must agree |

Set LIFI_API_KEY only if required by the routing service. A route with extra native fees or a separate spender is conservatively rejected. Review encoded recipient, fees and minimum output on the provider and in the wallet. Destination processing depends on LI.FI reporting DONE with substatus COMPLETED and a successful destination receipt. A refund is a failure. Partial or ambiguous delivery needs manual reconciliation.

With EXPLANATION_API_KEY set, the backend sends selected portfolio or recommendation statements to OpenAI for selection. These may disclose balances and strategy facts. Obtain consent before enabling this server-wide feature. Unset it to keep explanations local. No model key belongs in a frontend variable.

## Operational checks before use

- Confirm the deployment source, chain, bytecode and proxy implementation. Test one small transaction per supported action with a separate test wallet. Validate oracle units and receipts independently.
- Configure proxy buffering off and long read timeouts for /api/events. Budget one dedicated PostgreSQL connection per open stream plus the regular pool. Enforce connection limits and rate limiting at the edge. The backend groups traffic by immediate peer, so a shared proxy may share a bucket.
- Restrict metrics and readiness endpoints. Monitor database growth, stalled receipts and bridge pending times. Set retention for sessions, audit logs and snapshots. The application does not reconcile deep chain reorganizations.
- Run migrations and rehearse restore in a staging environment. Full-stack containers, production reverse proxies, live signatures and deployment pipelines require separate verification.

## Safe transfers

Set SAFE_ADDRESS_N to a verified Safe proxy for chain N. Verify the singleton, modules, guards, owners and threshold independently. Only native payments to addresses without code are offered. Each EOA owner signs in and enters the same network, recipient and amount. Compare the hash against the Safe before approving. The last owner can simulate and execute after reaching the threshold.

Treat the service and database as trusted custodians of approvals. Signatures are stored in cleartext and authorize the transfer even without a further UI confirmation once enough are collected. Restrict database, backup and log access. ASAM stops counting approvals after 24 hours. Deleting them cannot revoke copies. To invalidate an outstanding approval, consume the corresponding Safe nonce on chain.
