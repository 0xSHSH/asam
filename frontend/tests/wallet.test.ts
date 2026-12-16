import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { buildSiweMessage, ensureChain, personalSign, requestAccount, sendTransaction, WalletError } from "@/lib/wallet";

// A scripted EIP-1193 wallet stands in for the browser extension (the real signing happens in the extension).
function mockWallet(handlers: Record<string, (params?: unknown) => unknown>) {
  const request = vi.fn(async ({ method, params }: { method: string; params?: unknown }) => {
    const h = handlers[method];
    if (!h) throw Object.assign(new Error(`unhandled ${method}`), { code: -32601 });
    return h(params);
  });
  window.ethereum = { request };
  return request;
}
beforeEach(() => { delete window.ethereum; });
afterEach(() => { delete window.ethereum; });

describe("SIWE message", () => {
  it("matches the EIP-4361 layout the server parses", () => {
    const m = buildSiweMessage({ domain: "localhost:3000", address: "0xabc", uri: "http://localhost:3000", chainId: 11155111, nonce: "deadbeefdeadbeef", issuedAt: new Date("2026-10-01T00:00:00.000Z") });
    expect(m.split("\n")).toEqual([
      "localhost:3000 wants you to sign in with your Ethereum account:", "0xabc", "", "Sign in to ASAM", "",
      "URI: http://localhost:3000", "Version: 1", "Chain ID: 11155111", "Nonce: deadbeefdeadbeef", "Issued At: 2026-10-01T00:00:00.000Z",
    ]);
  });
});

describe("wallet helpers", () => {
  it("sends personal_sign as UTF-8 hex with the signer second", async () => {
    const req = mockWallet({ personal_sign: () => "signature" });
    await expect(personalSign("0xabc", "ASAM\n€")).resolves.toBe("signature");
    expect(req).toHaveBeenCalledWith({ method: "personal_sign", params: ["0x4153414d0ae282ac", "0xabc"] });
  });
  it("explains when no wallet is installed", async () => {
    await expect(requestAccount()).rejects.toThrow(/No browser wallet/);
  });
  it("returns the first account", async () => {
    mockWallet({ eth_requestAccounts: () => ["0x1111111111111111111111111111111111111111"] });
    await expect(requestAccount()).resolves.toBe("0x1111111111111111111111111111111111111111");
  });
  it("turns a user rejection into a readable error", async () => {
    mockWallet({ eth_requestAccounts: () => { throw Object.assign(new Error("User denied"), { code: 4001 }); } });
    await expect(requestAccount()).rejects.toMatchObject({ name: "WalletError", code: 4001, message: expect.stringContaining("rejected") });
  });
  it("switches chain only when needed", async () => {
    const req = mockWallet({ eth_chainId: () => "0xaa36a7", wallet_switchEthereumChain: () => null });
    await ensureChain(11155111);
    expect(req).not.toHaveBeenCalledWith(expect.objectContaining({ method: "wallet_switchEthereumChain" }));
    await ensureChain(8453);
    expect(req).toHaveBeenCalledWith({ method: "wallet_switchEthereumChain", params: [{ chainId: "0x2105" }] });
  });
  it("reports an unknown chain clearly", async () => {
    mockWallet({ eth_chainId: () => "0x1", wallet_switchEthereumChain: () => { throw Object.assign(new Error("x"), { code: 4902 }); } });
    await expect(ensureChain(84532)).rejects.toBeInstanceOf(WalletError);
  });
  it("sends exactly what the server prepared, hex-encoded", async () => {
    const req = mockWallet({ eth_chainId: () => "0x7a69", eth_sendTransaction: () => "0xhash" });
    const hash = await sendTransaction({ from: "0xfrom", to: "0xto", value_wei: "100000000000000000", data: "0x", gas_limit: 25200, chain_id: 31337 });
    expect(hash).toBe("0xhash");
    expect(req).toHaveBeenCalledWith({ method: "eth_sendTransaction", params: [{ from: "0xfrom", to: "0xto", value: "0x16345785d8a0000", data: "0x", gas: "0x6270" }] });
  });
});
