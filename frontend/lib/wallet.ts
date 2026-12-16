/** Browser-wallet (EIP-1193) helpers + SIWE (EIP-4361) message construction. Keys never leave the wallet. */

export interface Eip1193 { request(args: { method: string; params?: unknown[] | object }): Promise<unknown> }
declare global { interface Window { ethereum?: Eip1193 } }

export class WalletError extends Error {
  constructor(message: string, public code?: number) { super(message); this.name = "WalletError"; }
}

export function getProvider(): Eip1193 {
  if (typeof window === "undefined" || !window.ethereum) throw new WalletError("No browser wallet found. Install MetaMask, Rabby or another EIP-1193 wallet.");
  return window.ethereum;
}

function wrap(e: unknown): never {
  const err = e as { code?: number; message?: string };
  if (err?.code === 4001) throw new WalletError("You rejected the request in your wallet.", 4001);
  throw new WalletError(err?.message ?? "Wallet request failed", err?.code);
}

export async function requestAccount(): Promise<string> {
  try {
    const accts = (await getProvider().request({ method: "eth_requestAccounts" })) as string[];
    if (!accts?.length) throw new WalletError("Wallet returned no accounts");
    return accts[0];
  } catch (e) { return e instanceof WalletError ? Promise.reject(e) : wrap(e); }
}

export async function currentChainId(): Promise<number> {
  try { return parseInt((await getProvider().request({ method: "eth_chainId" })) as string, 16); } catch (e) { return wrap(e); }
}

export async function ensureChain(chainId: number): Promise<void> {
  if ((await currentChainId()) === chainId) return;
  try {
    await getProvider().request({ method: "wallet_switchEthereumChain", params: [{ chainId: `0x${chainId.toString(16)}` }] });
  } catch (e) {
    if ((e as { code?: number })?.code === 4902) throw new WalletError(`Your wallet doesn't know chain ${chainId}. Add the network in your wallet first.`, 4902);
    return wrap(e);
  }
}

/** EIP-4361 message. Must match what the server parses byte-for-byte. */
export function buildSiweMessage(p: { domain: string; address: string; uri: string; chainId: number; nonce: string; issuedAt?: Date; statement?: string }): string {
  const issued = (p.issuedAt ?? new Date()).toISOString();
  return [
    `${p.domain} wants you to sign in with your Ethereum account:`, p.address, "", p.statement ?? "Sign in to ASAM", "",
    `URI: ${p.uri}`, "Version: 1", `Chain ID: ${p.chainId}`, `Nonce: ${p.nonce}`, `Issued At: ${issued}`,
  ].join("\n");
}

export async function personalSign(address: string, message: string): Promise<string> {
  // Pass the exact EIP-4361 UTF-8 bytes as JSON-RPC DATA, including line breaks.
  const data = "0x" + Array.from(new TextEncoder().encode(message), (b) => b.toString(16).padStart(2, "0")).join("");
  try { return (await getProvider().request({ method: "personal_sign", params: [data, address] })) as string; } catch (e) { return wrap(e); }
}

/** Ask the wallet to sign AND broadcast. Returns the tx hash. */
export async function sendTransaction(tx: { from: string; to: string; value_wei: string; data: string; gas_limit: number; chain_id: number }): Promise<string> {
  await ensureChain(tx.chain_id);
  try {
    return (await getProvider().request({
      method: "eth_sendTransaction",
      params: [{ from: tx.from, to: tx.to, value: `0x${BigInt(tx.value_wei).toString(16)}`, data: tx.data, gas: `0x${tx.gas_limit.toString(16)}` }],
    })) as string;
  } catch (e) { return wrap(e); }
}
