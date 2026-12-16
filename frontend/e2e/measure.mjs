import { Wallet, id } from "ethers";
import { performance } from "node:perf_hooks";
import { readFileSync } from "node:fs";
const origin = "http://127.0.0.1:3000";
const wallet = new Wallet(id("ASAM isolated test only"));
const api = "http://127.0.0.1:9090/api/";
let cookie = "";
async function request(path, body) {
  const res = await fetch(api + path, {
    method: body ? "POST" : "GET",
    headers: { origin, cookie, "Content-Type": "application/json" },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!res.ok) throw Error(path + " HTTP " + res.status);
  if (res.headers.get("set-cookie"))
    cookie = res.headers.get("set-cookie").split(";")[0];
  return res.json();
}
const n = await request("auth/nonce");
const message = [
  n.domain + " wants you to sign in with your Ethereum account:",
  wallet.address,
  "",
  "Sign in to ASAM",
  "",
  "URI: " + n.uri,
  "Version: 1",
  "Chain ID: 1",
  "Nonce: " + n.nonce,
  "Issued At: " + new Date().toISOString(),
].join("\n");
await request("auth/verify", {
  message,
  signature: await wallet.signMessage(message),
});
const lines = () =>
  readFileSync(process.env.RPC_LOG, "utf8").trim().split("\n").length;
for (const [path, body] of [
  ["health"],
  ["portfolio?chain_id=1"],
  ["defi/analyze", { chain_id: 1, amount_usd: "50" }],
  [
    "transactions/prepare",
    {
      chain_id: 1,
      to: new Wallet(id("ASAM recipient test only")).address,
      value_wei: "1000000000000000",
      label: "measure",
    },
  ],
]) {
  const values = [];
  for (let i = 0; i < 5; i++) {
    await new Promise((r) => setTimeout(r, 180));
    const count = lines(),
      t = performance.now();
    await request(path, body);
    values.push({
      ms: Math.round((performance.now() - t) * 100) / 100,
      rpc: lines() - count,
    });
  }
  console.log(path, JSON.stringify(values));
}
