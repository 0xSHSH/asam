#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export SAFE_ARTIFACTS=$(mktemp -d)
anvil --host 127.0.0.1 --port 18545 --chain-id 31337 --silent &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
(
cd "$SAFE_ARTIFACTS"
archive=$(npm pack @safe-global/safe-contracts@1.4.1 --silent)
for file in Safe proxies/SafeProxy; do
 name=${file##*/}
 tar -xOf "$archive" "package/build/artifacts/contracts/$file.sol/$name.json" > "$name.json"
done
)
kill -0 "$pid"
cargo run --example safe_anvil
