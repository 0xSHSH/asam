import { test, expect } from "@playwright/test";
import { Wallet, getBytes, toUtf8String, id, JsonRpcProvider, parseEther, toQuantity } from "ethers";

test("SIWE to explicit confirmation with an injected test wallet", async ({
  page,
}) => {
  const wallet = new Wallet(id("ASAM isolated test only"));
  for (const port of [18546, 18547]) {
    const provider = new JsonRpcProvider("http://127.0.0.1:" + port);
    expect(
      (await provider.send("web3_clientVersion", [])).toLowerCase(),
    ).toContain("anvil");
    await provider.send("anvil_setBalance", [
      wallet.address,
      toQuantity(parseEther("2")),
    ]);
    provider.destroy();
  }
  let sent = false;
  await page.exposeFunction(
    "testRequest",
    async ({ method, params }: { method: string; params: string[] }) => {
      if (method === "eth_requestAccounts" || method === "eth_accounts")
        return [wallet.address];
      if (method === "eth_chainId") return "0x1";
      if (
        method === "personal_sign" &&
        params[1] === wallet.address &&
        toUtf8String(getBytes(params[0])).startsWith("127.0.0.1:3000 wants you to sign in")
      )
        return wallet.signMessage(getBytes(params[0]));
      if (method === "eth_sendTransaction") sent = true;
      throw Error("Unexpected wallet request " + method);
    },
  );
  await page.addInitScript(() =>
    Object.defineProperty(window, "ethereum", {
      value: { request: Reflect.get(window, "testRequest") },
    }),
  );
  page.on("pageerror", (e) => console.error(e.message));
  page.on("response", (r) => {
    if (r.status() >= 400) console.log(r.status(), r.url());
  });
  await page.goto("/");
  await page.getByRole("button", { name: "Connect wallet" }).first().click();
  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
  await page.getByRole("combobox").selectOption("1");
  const nav = async (name: string) =>
    page
      .getByRole("navigation")
      .getByRole("link", { name, exact: true })
      .click();
  await nav("Portfolio");
  await expect(page.getByText("Estimated price P&L", { exact: true })).toBeVisible();
  await expect(
    page.getByText("Insufficient historical data").first(),
  ).toBeVisible();
  await nav("Opportunities");
  await page.getByRole("button", { name: "Analyse" }).click();
  await page
    .getByRole("button", { name: /Why this/ })
    .first()
    .click();
  await expect(page.getByText("Risk factors")).toBeVisible();
  await nav("Strategy");
  await expect(
    page.getByRole("heading", { name: "Strategy & limits" }),
  ).toBeVisible();
  await nav("Transactions");
  await page
    .getByLabel("Recipient")
    .fill(new Wallet(id("ASAM recipient test only")).address);
  await page.getByPlaceholder("0.01").fill("0.001");
  await page.getByRole("button", { name: "Review" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByText(/Succeeded/)).toBeVisible();
  const sign = dialog.getByRole("button", { name: "Sign in wallet" });
  await expect(sign).toBeDisabled();
  await dialog.getByRole("checkbox").check();
  await expect(sign).toBeEnabled();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  expect(sent).toBe(false);
});
