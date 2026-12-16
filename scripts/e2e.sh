#!/usr/bin/env bash
# Build the frontend with BACKEND_URL=http://127.0.0.1:9090 first.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${ASAM_BIN:=./target/debug/asam}"
[[ -x "$ASAM_BIN" ]] || { echo "Missing API binary at $ASAM_BIN" >&2; exit 1; }
: "${E2E_DATABASE_URL:?Set a fresh, disposable local Postgres URL}"
export DATABASE_URL="$E2E_DATABASE_URL" APP_ENV=test ENABLE_MAINNET=true
export PUBLIC_ORIGIN=http://127.0.0.1:3000 BIND_ADDR=127.0.0.1:9090
export RPC_URL_1=http://127.0.0.1:18548/1 RPC_URL_8453=http://127.0.0.1:18548/8453
export DEFILLAMA_YIELDS_URL=http://127.0.0.1:18548/ DEFILLAMA_COINS_URL=http://127.0.0.1:18548/
export EXPLANATION_API_KEY=""
logs=$(mktemp -d)
echo "Fixture logs in $logs"
pids=()
trap 'for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done' EXIT
anvil --host 127.0.0.1 --chain-id 1 --port 18546 --silent & pids+=($!)
anvil --host 127.0.0.1 --chain-id 8453 --port 18547 --silent & pids+=($!)
export RPC_URL_31337=http://127.0.0.1:18550 MONITOR_INTERVAL_SECS=1
anvil --host 127.0.0.1 --chain-id 31337 --port 18550 --silent & pids+=($!)
export SAFE_ARTIFACTS="$logs"
(
cd "$SAFE_ARTIFACTS"
archive=$(npm pack @safe-global/safe-contracts@1.4.1 --silent)
for file in Safe proxies/SafeProxy; do
 name=${file##*/}
 tar -xOf "$archive" "package/build/artifacts/contracts/$file.sol/$name.json" > "$name.json"
done
)
SAFE_ADDRESS_31337=$(node frontend/e2e/deploy-safe.mjs)
export SAFE_ADDRESS_31337
node frontend/e2e/feeds.mjs >"$logs/rpc" & pids+=($!)
sleep 1
"$ASAM_BIN" >"$logs/api" 2>&1 & pids+=($!)
cd frontend
node node_modules/next/dist/bin/next start -H 127.0.0.1 -p 3000 >"$logs/web" 2>&1 & pids+=($!)
for i in {1..60}; do
 for pid in "${pids[@]}"; do kill -0 "$pid"; done
 if curl -fs http://127.0.0.1:3000/api/ready -o "$logs/ready.json"; then break; fi
 sleep 1
done
# A different server can answer while the fixture processes are still binding.
for pid in "${pids[@]}"; do kill -0 "$pid"; done
node --input-type=module - "$logs/ready.json" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const status = JSON.parse(readFileSync(process.argv[2], "utf8"));
assert.deepEqual(status, {
  database: true,
  ready: true,
  chains: { 1: "ok", 8453: "ok", 31337: "ok" },
}, "Refusing to run wallet fixtures against an unexpected server");
console.log(JSON.stringify(status));
JS
if [[ -n "${METAMASK_DIR:-}" ]]; then node e2e/metamask.mjs; fi
npm run e2e
RPC_LOG="$logs/rpc" node e2e/measure.mjs
