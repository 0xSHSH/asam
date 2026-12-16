#!/usr/bin/env bash
# Full-stack smoke test: anvil (real local chain) + Rust API + Next.js, driven through the
# frontend's /api proxy exactly as a browser would, with a scripted wallet (Foundry `cast`).
# Requires Anvil, Cast, Node, Python, curl, psql, PostgreSQL and both builds.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${ASAM_BIN:=./target/debug/asam}"
[[ -x "$ASAM_BIN" ]] || { echo "Missing API binary at $ASAM_BIN" >&2; exit 1; }
: "${ADMIN_DATABASE_URL:=postgres://asam:asam@localhost:5432/postgres}"
# Fresh database per run: tx hashes are unique, and anvil restarts from block 0 every time.
DB_NAME="asam_e2e_$$_$RANDOM"
psql "$ADMIN_DATABASE_URL" -qc "CREATE DATABASE $DB_NAME"
DATABASE_URL="${ADMIN_DATABASE_URL%/*}/$DB_NAME"
KEY=0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80   # anvil's public dev account #0
ADDR=0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266
RECIPIENT=0x00000000000000000000000000000000000000aa
ORIGIN=http://localhost:3000
PIDS=()
cleanup() {
  for p in "${PIDS[@]:-}"; do kill "$p" 2>/dev/null || true; done
  sleep 1; psql "$ADMIN_DATABASE_URL" -qc "DROP DATABASE IF EXISTS $DB_NAME" 2>/dev/null || true
}
trap cleanup EXIT

anvil --port 8546 --chain-id 31337 --silent & PIDS+=($!)
DATABASE_URL="$DATABASE_URL" APP_ENV=development BIND_ADDR=127.0.0.1:9090 PUBLIC_ORIGIN=$ORIGIN \
  RPC_URL_31337=http://127.0.0.1:8546 MONITOR_INTERVAL_SECS=1 RUST_LOG=warn "$ASAM_BIN" & PIDS+=($!)
node frontend/node_modules/next/dist/bin/next start frontend -p 3000 >"$(mktemp)" 2>&1 & PIDS+=($!)

for i in $(seq 1 60); do curl -fs http://localhost:3000/api/health >/dev/null 2>&1 && break; sleep 1; done
curl -fs http://localhost:3000/api/health >/dev/null || { echo "stack did not come up"; exit 1; }

J() { python3 -c "import sys,json; d=json.load(sys.stdin); print(eval(sys.argv[1]))" "$1"; }
JAR=$(mktemp)
call() { curl -s -b "$JAR" -c "$JAR" -H "Origin: $ORIGIN" -H 'Content-Type: application/json' "$@"; }
step() { echo "✔ $*"; }
# Hard assertion: a false condition FAILS the script (a bare `[ ] && step` would silently pass).
check() { local desc="$1"; shift; if "$@"; then step "$desc"; else echo "✘ FAILED: $desc"; exit 1; fi; }
eq() { [ "$1" = "$2" ]; }

# 1. page renders through Next
check "frontend serves the app shell" bash -c 'curl -fs http://localhost:3000/ | grep -q ASAM'

# 2. fund the wallet and SIWE-login via the proxy
cast rpc --rpc-url http://127.0.0.1:8546 anvil_setBalance $ADDR 0x8ac7230489e80000 >/dev/null   # 10 ETH
N=$(call http://localhost:3000/api/auth/nonce)
NONCE=$(echo "$N" | J "d['nonce']"); DOMAIN=$(echo "$N" | J "d['domain']"); URI=$(echo "$N" | J "d['uri']")
MSG=$(printf '%s wants you to sign in with your Ethereum account:\n%s\n\nSign in to ASAM\n\nURI: %s\nVersion: 1\nChain ID: 31337\nNonce: %s\nIssued At: %s' "$DOMAIN" "$ADDR" "$URI" "$NONCE" "$(date -u +%Y-%m-%dT%H:%M:%S.000Z)")
SIG=$(cast wallet sign --private-key $KEY "$MSG")
BODY=$(python3 -c "import json,sys; print(json.dumps({'message':sys.argv[1],'signature':sys.argv[2]}))" "$MSG" "$SIG")
ME=$(call -X POST http://localhost:3000/api/auth/verify -d "$BODY")
check "SIWE login through the frontend proxy" eq "$(echo "$ME" | J "d['address']")" "$(echo $ADDR | tr 'A-Z' 'a-z')"

# 3. CSRF: a foreign Origin is refused
CODE=$(curl -s -o /dev/null -w '%{http_code}' -b "$JAR" -H 'Origin: https://evil.example' -H 'Content-Type: application/json' -X POST http://localhost:3000/api/strategy/pause -d '{"paused":true}')
check "cross-origin state change rejected (403)" eq "$CODE" 403

# 4. portfolio from the chain
check "portfolio reads 10 ETH from chain" eq "$(call http://localhost:3000/api/portfolio?chain_id=31337 | J "d['holdings'][0]['balance']")" 10

# 5. prepare → (not executed) → wallet signs → submit → monitor → confirmed
P=$(call -X POST http://localhost:3000/api/transactions/prepare -d "{\"chain_id\":31337,\"to\":\"$RECIPIENT\",\"value_wei\":\"100000000000000000\",\"label\":\"smoke test\"}")
ID=$(echo "$P" | J "d['id']"); GAS=$(echo "$P" | J "d['request']['gas_limit']")
check "prepared + simulated, labelled TESTNET" eq "$(echo "$P" | J "d['environment']")" TESTNET
check "prepare moved no funds" eq "$(cast balance $RECIPIENT --rpc-url http://127.0.0.1:8546)" 0
RAW=$(cast mktx --private-key $KEY --rpc-url http://127.0.0.1:8546 --chain 31337 --gas-limit "$GAS" $RECIPIENT --value 0.1ether)
S=$(call -X POST http://localhost:3000/api/transactions/$ID/submit -d "{\"signed_tx\":\"$RAW\"}")
check "submitted (status is 'submitted', not 'confirmed')" eq "$(echo "$S" | J "d['status']")" submitted
for i in $(seq 1 15); do
  ST=$(call http://localhost:3000/api/transactions/$ID | J "d['status']"); [ "$ST" = confirmed ] && break; sleep 1
done
check "monitor confirmed it from the on-chain receipt" eq "$ST" confirmed
check "recipient actually received 0.1 ETH" eq "$(cast balance $RECIPIENT --rpc-url http://127.0.0.1:8546)" 100000000000000000

# 6. unlimited approval is refused
# approve(0x1111…1111, 2^256-1): selector + 32-byte address word + 32-byte amount word
UNL=0x095ea7b3$(printf '0%.0s' $(seq 1 24))$(printf '11%.0s' $(seq 1 20))$(printf 'f%.0s' $(seq 1 64))
CODE=$(curl -s -o /dev/null -w '%{http_code}' -b "$JAR" -H "Origin: $ORIGIN" -H 'Content-Type: application/json' -X POST http://localhost:3000/api/transactions/prepare -d "{\"chain_id\":31337,\"to\":\"$RECIPIENT\",\"data\":\"$UNL\",\"label\":\"x\"}")
check "unlimited approval blocked (422)" eq "$CODE" 422
echo "ALL E2E CHECKS PASSED"
