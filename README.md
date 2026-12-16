# ASAM

ASAM is a non-custodial Ethereum portfolio and transaction review app. Connect an injected wallet, sign a SIWE message, choose a network, set limits and review a simulation. Only a successful mined receipt with sufficient confirmations can move an ordinary transaction into the confirmed state.

**Use disposable accounts and local chains for evaluation.** Live checks were limited to read-only Ethereum queries and a LI.FI quote. All executions used local chains. Review [coverage and limitations](docs/CAPABILITIES.md), [security and performance](docs/HARDENING.md) and the raw logs under `verification/` before considering deployment.

## Run against a local chain

Use Rust 1.91+ as required by Cargo.toml, Node 22, PostgreSQL 16 and Foundry Anvil. Install rustfmt and Clippy. Start PostgreSQL and create a local database owned by your development account. The examples assume local PostgreSQL authentication is already configured. The integration suite needs a disposable PostgreSQL role with CREATEDB.

```bash
createdb asam
anvil --host 127.0.0.1 --chain-id 31337
```

In a second terminal at the repository root, adjust the database URL for your local role.

```bash
export DATABASE_URL=postgresql://localhost/asam
export PUBLIC_ORIGIN=http://127.0.0.1:3000 BIND_ADDR=127.0.0.1:9090
export RPC_URL_31337=http://127.0.0.1:8545
cargo run --bin asam
```

Start the UI from a third terminal.

```bash
cd frontend
npm ci
BACKEND_URL=http://127.0.0.1:9090 npm run dev
```

Open http://127.0.0.1:3000 using exactly the configured origin. Select the local network in a test wallet. A fresh Anvil instance has no yield feed, priced portfolio history or deployed lending protocols. The browser fixture below supplies deterministic market data. Never use public Anvil accounts on a real network.

## Reproduce the checks

```bash
export TEST_DATABASE_URL=postgresql://localhost/asam
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace
scripts/safe-anvil.sh
(cd frontend && npm ci && npm run lint && npm run typecheck && npm test && BACKEND_URL=http://127.0.0.1:9090 npm run build)
ADMIN_DATABASE_URL=postgresql://localhost/postgres scripts/e2e-smoke.sh  # requires Foundry Cast
createdb asam_e2e
E2E_DATABASE_URL=postgresql://localhost/asam_e2e CHROMIUM_BIN=/usr/bin/chromium scripts/e2e.sh
python3 scripts/bundle.py
```

Use a fresh E2E database each run. Use a clean shell without extra RPC settings or a project .env. Stop local servers occupying the test ports first. If Chromium isn't installed at that path, install Playwright Chromium from frontend with `npx playwright install chromium` and omit CHROMIUM_BIN. Integration tests retain their temporary databases for inspection.

The browser test starts three local chains reporting IDs 1, 8453 and 31337 and mock price and yield feeds. This intentionally exercises the mainnet rules, including the mainnet banner, without live funds. The test signs SIWE using an isolated test key, visits the dashboard, portfolio, opportunity detail and strategy, then prepares a separate native transfer and checks the confirmation control. It cancels before broadcast. A second test deploys Safe 1.4.1 on port 18550 and checks two signatures, execution and the recipient balance. Both use injected test providers. The Rust tests separately exercise broadcast and receipt monitoring.

See [architecture](docs/ARCHITECTURE.md) and [configuration](docs/DEPLOYMENT.md). Compose dependencies were tested individually. The full container stack remains unverified.

For an optional MetaMask smoke test, install Playwright Chromium and set METAMASK_DIR to a verified unpacked extension before running scripts/e2e.sh. A temporary Chromium profile checks injection and pending connection without creating a wallet. A real extension has not signed a message or transaction in these tests.

The original repository sources are archived in legacy/ and excluded from the active Cargo workspace. Verification covers only the active application.
