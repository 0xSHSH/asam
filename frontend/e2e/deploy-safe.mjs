import {
  ContractFactory,
  JsonRpcProvider,
  Wallet,
  id,
  parseEther,
  toQuantity,
  ZeroAddress,
} from "ethers";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
const provider = new JsonRpcProvider("http://127.0.0.1:18550");
assert.match(await provider.send("web3_clientVersion", []), /anvil/i);
assert.equal((await provider.getNetwork()).chainId, 31337n);
const sender = await provider.getSigner();
async function deploy(name, ...args) {
  const a = JSON.parse(
    readFileSync(process.env.SAFE_ARTIFACTS + "/" + name + ".json", "utf8"),
  );
  const instance = await new ContractFactory(a.abi, a.bytecode, sender).deploy(
    ...args,
  );
  await instance.waitForDeployment();
  return instance;
}
const singleton = await deploy("Safe");
const proxy = await deploy("SafeProxy", await singleton.getAddress());
const safe = singleton.attach(await proxy.getAddress());
const owners = [1, 2].map(
  (i) => new Wallet(id("ASAM local Safe owner " + i)).address,
);
await (
  await safe.setup(
    owners,
    2,
    ZeroAddress,
    "0x",
    ZeroAddress,
    ZeroAddress,
    0,
    ZeroAddress,
  )
).wait();
for (const address of [...owners, await safe.getAddress()])
  await provider.send("anvil_setBalance", [
    address,
    toQuantity(parseEther("2")),
  ]);
console.log(await safe.getAddress());
provider.destroy();
