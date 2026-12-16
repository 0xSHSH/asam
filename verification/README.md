# Verification evidence


[Latest release checks](integration-update.txt) and [Rivet wallet session](wallet-extension.txt) cover the updated SIWE encoding and explanation validation. The previous release log is retained for comparison.
The final Rust command sequence, frontend command sequence and Playwright fixture each exited 0. See rust.txt, frontend.txt, browser-and-latency.txt, versions.txt and bundle.txt. The browser's initial 401 is the unauthenticated session check before login. npm reported an ESLint deprecation and an install-script notice. Vitest reported a future native config-loader compatibility warning. The current lint, typecheck and test commands completed.

The security inventory lists source locations, terms and review areas without duplicating credential strings. Its classification is automated. The substantive findings and limitations are in docs/HARDENING.md. Scope covers application source, tests, examples, migrations, scripts, CI, Docker configuration and the example environment. Dependencies, build artifacts and prose are excluded.

Earlier failure excerpts in initial-failures.txt include intermediate development runs. The Safe event decoder initially looked only in event data. The deployed 1.4.1 ABI indexes the digest. Both layouts are handled. The original single-chain recommendation fixture exceeded the default chain exposure limit. It now asserts that refusal before funding a second chain. Filtering opportunities by chain no longer filters the exposure denominator.

## Scope of additional checks

- ethereum-readonly.txt contains authenticated API results for a fresh empty account. A loopback adapter forwarded read-only JSON-RPC requests to ethereum-rpc.publicnode.com because direct RPC transport from the application was unavailable here. Deployment references were the Aave V3 Ethereum address book, Uniswap V3 Ethereum deployment documentation and Compound Comet mainnet USDC configuration. Nonzero positions and live actions remain untested.
- li-fi.txt records selected fields from a direct LI.FI quote. The router matched lifinance/contracts deployments/mainnet.json and had code on Ethereum. This did not validate the application's full live bridge path. No live transaction was sent.
- The unpacked MetaMask Chrome release 13.61.0 ZIP had SHA256 6d939653b2371a026776d13b7379be56ce989f9f9b958212f3bbc40822bd6ea1. The optional check uses a fresh profile and stops at a pending connection with no selected address. The signed browser journeys use test providers. smoke.txt is a separate Cast run on local Anvil.
- docker.txt records individual dependency runs. docker-build-check.txt records BuildKit static checks. Local Docker storage was insufficient for full stack validation. The hosted explanation service was not exercised because no key was configured.

## Testnet and free hosted checks

[Sepolia results](sepolia.txt) combine two distinct checks. A disposable, empty test address signed into ASAM, then the API fetched an Ethereum Sepolia to Base Sepolia LI.FI Intents quote. The router matched the official Sepolia deployment. A separate read-only eth_call used the returned calldata and overrode only the sender balance for simulation. No testnet transaction was signed or sent. The second check used a pre-existing, unrelated Across transfer from LI.FI's public analytics. The Rust example matched the destination hash and verified both receipts.

Direct RPC readiness from this cloud environment failed. A loopback transport forwarded allowlisted read methods to HTTPS RPCs and GET requests to LI.FI. Ethereum Sepolia PublicNode returned no receipt for the older source transaction, so the historical check used Sepolia dRPC and Base Sepolia PublicNode. No receipt, status or confirmation count was synthesized.

[Hosted demo output](hosted-demo.txt) came from a public Qwen deployment with synthetic data, using the Rust request builder and validator without a fallback. An early request returned an array instead of the required object. The revised prompt explicitly requests a raw JSON object. The production OpenAI endpoint was not called. See [test instructions](../docs/TESTNET.md).
