# Wallet, testnet and hosted model checks

## Wallet sign-in

Use a disposable account. Select an enabled chain in your wallet and open ASAM at the exact configured public origin. Click **Connect wallet**. Check the domain, URI, account, chain ID and “Sign in to ASAM” text in the wallet. This check only needs a message signature. Reject requests to move tokens, grant spending rights or sign transaction data. A successful login shows **Overview**. Sign out after testing.

The app encodes the EIP-4361 message as UTF-8 hex for `personal_sign`. The server verifies the signature over the original message and consumes the nonce. Never paste a recovery phrase, private key, session token or signature into a terminal or chat.

[Rivet evidence](../verification/wallet-extension.txt) covers the real [Rivet developer wallet](https://github.com/paradigmxyz/rivet) connected to a local Anvil account. The test used a fresh, isolated Chrome for Testing profile, opened the extension panel, configured an unforked local chain 31337, connected the app and approved only its login message. Rivet could not load its content module on the newer Chromium build in this environment. The compatible test browser was used only for this local check. Use a current supported browser for personal wallets. MetaMask sign-in and public-chain transaction signing are separate checks.

## Verify a completed bridge without sending anything

Use a known, completed Ethereum Sepolia → Base Sepolia transfer. The example calls ASAM's chain clients and LI.FI adapter. It requires no signing key or database. It checks both chain IDs, both successful receipts, confirmation thresholds, LI.FI's completion substatus and the exact destination transaction hash.

```bash
export RPC_URL_11155111=https://sepolia.drpc.org
export RPC_URL_84532=https://base-sepolia-rpc.publicnode.com
cargo run --locked --release --example sepolia_receipts -- \
  0x12c66aa83cf0237875a1688df2298b9a6b1e0b6d1477c941e4ac43acf908ad09 \
  0x216978a189f2fc7d7deb5d622e1d1ea59649b2961d1fe9f286d2e294215d0c4e
```

These are public historical transactions from LI.FI's transfers API. [Source](https://sepolia.etherscan.io/tx/0x12c66aa83cf0237875a1688df2298b9a6b1e0b6d1477c941e4ac43acf908ad09) · [Destination](https://sepolia.basescan.org/tx/0x216978a189f2fc7d7deb5d622e1d1ea59649b2961d1fe9f286d2e294215d0c4e). If a receipt is missing, use a provider that retains the relevant block history. This checks an existing transfer and does not create a new one or independently prove the bridge's message.

To request a separate test quote, enable those two networks on a test server, keep `ENABLE_MAINNET=false` and configure `LIFI_ROUTER_11155111` after verifying the [Sepolia deployment](https://github.com/lifinance/contracts/blob/main/deployments/sepolia.json) and code on chain. Choose Ethereum Sepolia → Base Sepolia in **Cross-chain**, keep the native asset defaults and request a quote for `1000000000000000` wei. Stop at the quote. Inspect the minimum output carefully. Testnet bridging fees can consume most of a small transfer. Quotes expire and may be unavailable.

## Exercise the hosted validator for free

```bash
cargo run --locked --release --example hosted_demo
```

This opt-in diagnostic sends only two hardcoded synthetic fact packs to a [public Qwen model on Hugging Face Spaces](https://huggingface.co/spaces/Keeby-smilyai/Qwen3.5-0.8B-GGUF-UD-Q5_K_XL). It never reads wallet data or API keys. It uses ASAM's chat request builder and validator, fails on invalid output and has no local fallback. The public demo can be offline, slow or rate limited. Do not add personal information to its fixtures.

The application does not route user data to the public demo. It keeps the local fallback when `EXPLANATION_API_KEY` is unset. The production OpenAI integration has a shorter timeout and needs separate verification with credentials. See [deployment and privacy](DEPLOYMENT.md).
