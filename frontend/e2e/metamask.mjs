// Optional real-extension check. Never use an existing profile or a funded wallet.
import { chromium, expect } from "@playwright/test";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";

if (!process.env.METAMASK_DIR) throw Error("Set METAMASK_DIR to the verified unpacked extension");
const ext = resolve(process.env.METAMASK_DIR);
const manifest = JSON.parse(await readFile(resolve(ext, "manifest.json"), "utf8"));
const context = await chromium.launchPersistentContext("", {
  channel: "chromium",
  headless: true,
  ignoreDefaultArgs: ["--disable-extensions"],
  args: ["--disable-extensions-except=" + ext, "--load-extension=" + ext],
});
try {
  const page = context.pages()[0];
  const worker = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
  const origin = worker.url().split("/service-worker.js")[0];
  await expect.poll(() => context.pages().some(p => p.url().startsWith(origin + "/home.html")), { timeout: 30000 }).toBe(true);
  await page.goto("http://127.0.0.1:3000/");
  await page.waitForFunction(() => window.ethereum?.isMetaMask === true);
  console.log("MetaMask", manifest.version, "injected into local ASAM");
  await page.getByRole("button", { name: "Connect wallet" }).first().click();
  await expect(page.getByText("Check your wallet…").first()).toBeVisible();
  await expect.poll(() => page.evaluate(() => window.ethereum.selectedAddress)).toBeNull();
  console.log("Connect pending with uninitialized wallet. No account created or signature requested.");
} finally {
  await context.close();
}
