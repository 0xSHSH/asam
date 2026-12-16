# ASAM

ASAM is a non-custodial Ethereum portfolio and transaction review app. Sign in with an injected wallet, check balances and protocol positions, compare opportunities against your limits, then review a transaction simulation before signing.

**Start on a local chain with a disposable wallet.** A successful simulation does not move funds. ASAM marks a transaction confirmed only after a successful receipt and the network's confirmation threshold. Safe execution also requires a matching success event.

[Build](#build) · [Run locally](#run-locally) · [Run the tests](#run-the-tests) · [Capability matrix](docs/CAPABILITIES.md) · [Latest test output](verification/integration-update.txt)

## Build

Use Bash, Rust 1.91 or later with Cargo, and Node.js 22 with npm. The build needs access to the dependency registries on a fresh machine. You can build before setting up the database or wallet.

```bash
git clone --branch asam/verified-hardening https://github.com/0xSHSH/asam.git
cd asam
./scripts/build.sh
```

On an existing checkout of this branch, run `./scripts/build.sh` at the repository root. The script runs `cargo build --locked --release --workspace`, followed by `npm ci` and `npm run build` in `frontend/`.

| Output | How to use it |
| --- | --- |
| `target/release/asam` | Optimized Rust API with embedded PostgreSQL migrations |
| `frontend/.next/` | Next.js production build. Keep the installed dependencies and run it from `frontend/` with Node.js. |

The browser calls `/api` on its own origin. The build script points that proxy at `http://127.0.0.1:9090`. To change the API address, set `BACKEND_URL` when running the build script. Changing it only at startup leaves the old proxy destination in the build.

## Run locally

Run these commands from the repository root in separate terminals. The example uses ports 5432 for PostgreSQL, 8545 for Anvil, 9090 for the API and 3000 for the UI.

### 1. Start PostgreSQL 16 and Anvil

With Docker Compose, start only the two dependencies. The example environment uses their local credentials.

```bash
docker compose up -d --wait postgres anvil
```

Alternatively, start your own PostgreSQL 16 server and use Foundry's Anvil. Create an empty database once using your local development role. Set `DATABASE_URL` in the next step to match this database and role.

```bash
createdb asam
anvil --host 127.0.0.1 --port 8545 --chain-id 31337
```

### 2. Start the API

```bash
cp -n .env.example .env
# Check DATABASE_URL and remove any unrelated RPC settings before starting.
./target/release/asam
```

The API applies migrations on startup. Use an empty development database or back up any existing data first. Keep `.env` private. The local example enables chain 31337 only and does not need any hosted API keys.

### 3. Start the UI and check readiness

```bash
cd frontend
npm run start -- --hostname 127.0.0.1
```

In another terminal, check the entire path through the frontend proxy.

```bash
curl -fsS http://127.0.0.1:3000/api/ready
```

A healthy local instance reports `"database":true`, `"31337":"ok"` and `"ready":true`. Open [http://127.0.0.1:3000](http://127.0.0.1:3000) using the exact host in `PUBLIC_ORIGIN`. Sign-In with Ethereum checks the origin, so substituting `localhost` can prevent sign-in.

Choose chain **31337** in a test wallet using RPC `http://127.0.0.1:8545`. Click **Connect wallet**, sign the login message and open **Portfolio**. A fresh chain has no live USD prices, yield history or protocol deployments. Use the browser tests below to exercise priced portfolios, opportunities and a deployed Safe without real funds.

For development, replace the server commands in steps 2 and 3 with the following. The frontend reloads edits automatically. Restart Cargo after Rust changes.

```bash
# API terminal, from the repository root
cargo run --locked --bin asam

# UI terminal, from the repository root
cd frontend
BACKEND_URL=http://127.0.0.1:9090 npm run dev -- --hostname 127.0.0.1
```

## Run the tests

Keep PostgreSQL running and stop the API and UI first. Check that your shell and any project `.env` contain only local settings. Use a disposable database role with `CREATEDB`. The commands assume the local Compose credentials. Substitute your own URLs for a native setup.

Install rustfmt, Clippy, Foundry **Anvil** and **Cast**, PostgreSQL client tools, Python 3, curl and a Playwright-compatible Chromium. The Safe scripts fetch Safe 1.4.1 artifacts from npm.

```bash
export ADMIN_DATABASE_URL=postgres://asam:asam@127.0.0.1:5432/postgres
export TEST_DATABASE_URL="$ADMIN_DATABASE_URL"
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
(cd frontend && npm run lint && npm run typecheck && npm test)
./scripts/safe-anvil.sh
```

To exercise the release build, run the following after `./scripts/build.sh`. If Chromium is already installed, set `CHROMIUM_BIN` to its executable path and skip the browser download.

```bash
(cd frontend && npx playwright install chromium)
export ASAM_BIN=./target/release/asam
./scripts/e2e-smoke.sh
db="asam_e2e_$$_$RANDOM"
createdb --maintenance-db="$ADMIN_DATABASE_URL" "$db"
E2E_DATABASE_URL="${ADMIN_DATABASE_URL%/*}/$db" ./scripts/e2e.sh
python3 scripts/bundle.py
```

- **Cast smoke test** signs in, checks cross-origin rejection, submits a local transfer and verifies the receipt and recipient balance. It also checks that unlimited approval is refused.
- **Playwright** uses injected test wallets and three local Anvil instances. One flow reviews a transfer and cancels before broadcast. The other collects two Safe approvals, executes the transfer and checks the recipient's balance. IDs 1 and 8453 exercise mainnet rules against local fixtures.
- **Optional MetaMask check** uses a fresh profile. Set `METAMASK_DIR` to a verified unpacked extension with Playwright Chromium installed. It checks injection and pending connection only. A separate [Rivet extension test](verification/wallet-extension.txt) verified sign-in and logout with an Anvil development account. Consumer wallet signing remains unverified.

The end-to-end scripts default to `target/debug/asam` when `ASAM_BIN` is unset. Rust integration tests and the Playwright fixture leave their databases available for inspection. Use a fresh database for each browser run.

## Free checks

See [wallet, testnet and hosted model checks](docs/TESTNET.md) for a no-spend sign-in test, a read-only Sepolia receipt check and a public model diagnostic using synthetic data. The diagnostic shares the application’s validator and fails if the model returns an unsupported answer. It does not enable hosted explanations for users.

## What to review before live use

- [Configuration and deployment](docs/DEPLOYMENT.md) covers verified contract addresses, mainnet opt-in and Safe approvals. Safe signatures are usable authorizations. Expiry in the local database cannot revoke a copied signature.
- [Architecture and API](docs/ARCHITECTURE.md) explains transaction binding, alert delivery and estimated price P&L. The portfolio covers tracked assets and estimates price changes. It omits realized gains and some protocol balances.
- [Security and performance](docs/HARDENING.md) documents the database review, remaining risks and local measurements.
- [Capability matrix](docs/CAPABILITIES.md) distinguishes local checks from live coverage. Live checks include read-only Ethereum queries, a Sepolia quote and simulation, and receipt checks for a historical bridge transfer. No new public-chain transfer was broadcast. Full-stack Docker and production OpenAI calls remain unverified.

The Rust workspace builds `backend/` and the Next.js app lives in `frontend/`. The original code in `legacy/` is excluded from the workspace and the test results above.
