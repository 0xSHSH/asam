# Capability matrix

Local coverage means only the named test scope. Blockchain checks on public networks were read-only. The hosted demo used synthetic data only. “Configuration” includes operator-verified public addresses. A hosted RPC may require its own key.

| Capability | IMPLEMENTED | LOCALLY TESTED | LIVE TESTED | REQUIRES CREDENTIALS | NOT IMPLEMENTED |
|---|---|---|---|---|---|
| Decimal parsing and exposure | Yes | Rust unit tests and two-chain analysis | No | No for fixtures | Complete protocol-wide net worth |
| SIWE, review and EOA | Yes | PostgreSQL, Cast, Anvil, browser review, Rivet extension login and logout, MetaMask injection | No public-chain submission | Wallet for live use | Consumer wallet signing unverified |
| Aave V3 | Reserve supply, debt, rewards, health and variable borrow | ABI builders, conversions and health floor | Ethereum empty-account read | RPC and pool configuration | eMode borrow, flash loans, reward claiming |
| Uniswap V3 | Direct NFT discovery | Build | Ethereum empty-account read | Manager, factory and RPC | Staked NFTs, pages after first 50, fee accrual math |
| Compound III | Base and collateral discovery | Build | Ethereum USDC market empty-account read | Comet, base and RPC | Automatic multi-market enumeration |
| Snapshots and returns | Five windows and refresh worker | SQL endpoints, insufficient history and forced refresh, balance changes and long gaps | No | Price feed and RPC for USD | Realized or exact cash-flow P&L |
| Alerts | Six rules, feed and read state | Deduplication and user isolation, partial rule coverage | No | Session | External delivery and configurable thresholds |
| SSE | Four event kinds and polling fallback | Transaction delivery, isolation and revocation | No | Session | Guaranteed event replay |
| Safe | Native transfer UI, owner queue, Rust EOA/Safe adapters, digest, signature aggregation, execution and monitoring | **LOCALLY TESTED** on Anvil with deployed Safe 1.4.1, two owners, duplicate and replay rejection, browser execution | No | Owner wallets in live use | Contract signatures, delegatecall |
| Explanations | Fact selection, validation, fallback and schemas | Rejection tests and fallback UI | Free hosted Qwen demo, both synthetic schemas | None for demo, EXPLANATION_API_KEY for production OpenAI | Free-form generated advice |
| Bridge | Matched source, status, destination receipt and refresh | Mock provider, seeded source, Anvil destination | LI.FI quote, Sepolia source simulation and both historical receipts. No new transfer | Verified router, RPCs, optional API key | Independent bridge message proof and partial-fill reconciliation |
| Product UI | Onboarding, positions, portfolio, risk, strategy, alerts and review | Chromium mock journey and Vitest | No | Injected wallet for normal operation | Independent exit liquidity feed and guaranteed net benefit |
| Docker and deployment | Compose and Dockerfiles | Config, BuildKit checks, individual PostgreSQL and Anvil containers | No | Environment-specific | Full container stack and production validation |
