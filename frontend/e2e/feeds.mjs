import http from "node:http";
const pool = {
  chain: "Ethereum",
  project: "aave-v3",
  symbol: "USDC",
  tvlUsd: 450000000,
  apyBase: 4.5,
  apy: 4.5,
  pool: "fixture",
  stablecoin: true,
  ilRisk: "no",
  exposure: "single",
  sigma: 0.03,
  count: 1000,
  outlier: false,
  apyMean30d: 4.4,
};
http
  .createServer(async (req, res) => {
    res.setHeader("Content-Type", "application/json");
    if (req.method === "POST" && ["/1", "/8453"].includes(req.url)) {
      let body = "";
      for await (const part of req) body += part;
      for (const call of [JSON.parse(body)].flat())
        console.log(req.url, call.method);
      const rpc = await fetch(
        "http://127.0.0.1:" + (req.url === "/1" ? 18546 : 18547),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body,
        },
      );
      return res.end(await rpc.text());
    }
    if (req.url === "/pools")
      return res.end(JSON.stringify({ status: "success", data: [pool] }));
    if (req.url === "/prices/current/coingecko:ethereum")
      return res.end(
        JSON.stringify({
          coins: {
            "coingecko:ethereum": {
              price: 2500,
              timestamp: Math.floor(Date.now() / 1000),
            },
          },
        }),
      );
    res.writeHead(404);
    res.end();
  })
  .listen(18548, "127.0.0.1");
