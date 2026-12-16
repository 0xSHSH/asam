import { test, expect, type Page } from "@playwright/test";
import {
  Wallet,
  getBytes,
  toUtf8String,
  id,
  JsonRpcProvider,
  parseEther,
  TypedDataEncoder,
} from "ethers";

test("two distinct owners approve and execute a native Safe transfer on local Anvil", async ({
  browser,
}) => {
  const p = new JsonRpcProvider("http://127.0.0.1:18550");
  expect((await p.getNetwork()).chainId).toBe(31337n);
  expect(await p.send("web3_clientVersion", [])).toMatch(/anvil/i);
  const destination = Wallet.createRandom().address;
  const amount = "0.001";
  async function owner(page: Page, i: number) {
    let displayed = "";
    const wallet = new Wallet(id("ASAM local Safe owner " + i), p);
    await page.exposeFunction(
      "testRequest",
      async ({ method, params }: { method: string; params: string[] }) => {
        if (method === "eth_requestAccounts" || method === "eth_accounts")
          return [wallet.address];
        if (method === "eth_chainId") return "0x7a69";
        if (
          method === "personal_sign" &&
          params[1] === wallet.address &&
          toUtf8String(getBytes(params[0])).startsWith("127.0.0.1:3000 wants you to sign in")
        )
          return wallet.signMessage(getBytes(params[0]));
        if (method === "eth_signTypedData_v4") {
          const typed = JSON.parse(params[1]);
          expect(typed.domain.chainId).toBe(31337);
          expect(typed.domain.verifyingContract.toLowerCase()).toBe(
            process.env.SAFE_ADDRESS_31337?.toLowerCase(),
          );
          expect(typed.message.to.toLowerCase()).toBe(
            destination.toLowerCase(),
          );
          expect(typed.message.value).toBe(parseEther(amount).toString());
          const types = { SafeTx: typed.types.SafeTx };
          const hash = TypedDataEncoder.hash(
            typed.domain,
            types,
            typed.message,
          );
          expect(displayed).toBe("Proposal hash " + hash);
          return wallet.signTypedData(typed.domain, types, typed.message);
        }
        if (method === "eth_sendTransaction") {
          const tx = params[0] as unknown as {
            to: string;
            data: string;
            gas: string;
          };
          expect(tx.to.toLowerCase()).toBe(
            process.env.SAFE_ADDRESS_31337?.toLowerCase(),
          );
          return (
            await wallet.sendTransaction({
              chainId: 31337,
              to: tx.to,
              data: tx.data,
              gasLimit: BigInt(tx.gas),
            })
          ).hash;
        }
        throw Error(method);
      },
    );
    await page.addInitScript(() =>
      Object.defineProperty(window, "ethereum", {
        value: { request: Reflect.get(window, "testRequest") },
      }),
    );
    await page.goto("/safe");
    await page.getByRole("button", { name: "Connect wallet" }).first().click();
    await expect(page.getByText("Safe transfers")).toBeVisible();
    await page.getByRole("combobox").selectOption("31337");
    await page.getByLabel("Recipient").fill(destination);
    await page.getByLabel("Amount").fill(amount);
    await page.getByRole("button", { name: "Review proposal" }).click();
    await expect(
      page.getByText("Approvals · " + (i - 1) + " of 2 required"),
    ).toBeVisible();
    displayed = await page.getByText(/^Proposal hash /).innerText();
    await page.getByRole("checkbox").check();
    await page.getByRole("button", { name: "Sign Safe approval" }).click();
    await expect(
      page.getByText("Approvals · " + i + " of 2 required"),
    ).toBeVisible();
  }
  const first = await browser.newPage();
  await owner(first, 1);
  await first.close();
  const second = await browser.newPage();
  await owner(second, 2);
  await second.getByRole("button", { name: "Simulate execution" }).click();
  const dialog = second.getByRole("dialog");
  await expect(dialog.getByText(/Succeeded/)).toBeVisible();
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Sign in wallet" }).click();
  await expect(dialog).toHaveCount(0);
  await second.getByRole("link", { name: "Transactions" }).click();
  await expect(second.getByText("Confirmed", { exact: true })).toBeVisible({
    timeout: 30000,
  });
  expect(await p.getBalance(destination)).toBe(parseEther(amount));
  await second.close();
  p.destroy();
});
