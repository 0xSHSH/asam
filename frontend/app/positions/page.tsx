"use client";
import { useState } from "react";
import { useQuery, useMutation } from "@tanstack/react-query";
import { RequireSession } from "@/components/shell";
import { Card, Button, ErrorBox, Skeleton } from "@/components/ui";
import { useSession } from "@/components/providers";
import { useTxFlow } from "@/components/tx-flow";
import { unitsToDecimal } from "@/lib/format";
import { api } from "@/lib/api";

interface Position {
  summary?: {
    health_factor: string | null;
    total_collateral_usd: string;
    total_debt_usd: string;
  };
  reserves?: {
    asset: string;
    symbol: string;
    decimals: number;
    supplied: string;
    borrowed: string;
  }[];
  rewards?: { token: string; raw: string }[];
  base?: string;
  supplied?: string;
  borrowed?: string;
  collateral?: { asset: string; amount: string }[];
  count?: string;
  positions?: {
    id: string;
    pool: string;
    token0: string;
    token1: string;
    liquidity: string;
    owed0: string;
    owed1: string;
  }[];
}
function Market({ id, name }: { id: number; name: string }) {
  const { start, dialog } = useTxFlow();
  const [asset, setAsset] = useState(""),
    [amount, setAmount] = useState("");
  const q = useQuery({
    queryKey: ["positions", id, name],
    queryFn: () =>
      api<Position>(
        name === "aave"
          ? "/protocols/aave/position?chain_id=" + id
          : "/positions/" + name + "/" + id,
      ),
  });
  const borrow = useMutation({
    mutationFn: () =>
      api<{
        notes: string[];
        steps: { to: string; data: string; label: string }[];
      }>("/protocols/aave/plan", {
        method: "POST",
        body: { chain_id: id, action: "borrow", asset, amount },
      }),
  });
  const p = q.data;
  return (
    <div className="space-y-4 break-all">
      {dialog}
      {q.error && <ErrorBox error={q.error} retry={() => q.refetch()} />}
      {q.isLoading && <Skeleton className="h-40" />}
      {p?.summary && (
        <>
          <Card title="Aave V3">
            <p>
              Health factor <b>{p.summary.health_factor ?? "No debt"}</b> ·
              Collateral ${p.summary.total_collateral_usd} · Debt $
              {p.summary.total_debt_usd}
            </p>
            {p.reserves?.length === 0 && <p>No active reserves</p>}
            {p.reserves?.map((r) => (
              <div className="mt-3 border-t border-line pt-3" key={r.asset}>
                <b>{r.symbol}</b> · {r.asset}
                <p>
                  Supplied {unitsToDecimal(r.supplied, r.decimals, r.decimals)}{" "}
                  · Borrowed{" "}
                  {unitsToDecimal(r.borrowed, r.decimals, r.decimals)}
                </p>
              </div>
            ))}
            <h2 className="mt-4 font-semibold">
              Unclaimed rewards in base units
            </h2>
            {p.rewards?.length === 0
              ? "None"
              : p.rewards?.map((r) => (
                  <p key={r.token}>
                    {r.raw} · {r.token}
                  </p>
                ))}
          </Card>
          <Card title="Variable-rate borrow">
            <p>
              Minimum projected health factor 1.50. Your collateral can be
              liquidated if prices change.
            </p>
            <form
              className="my-3 flex flex-wrap gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                borrow.mutate();
              }}
            >
              <input
                className="rounded border border-line p-2"
                disabled={borrow.isPending}
                aria-label="Reserve"
                placeholder="Reserve address"
                required
                value={asset}
                onChange={(e) => {
                  borrow.reset();
                  setAsset(e.target.value);
                }}
              />
              <input
                className="rounded border border-line p-2"
                disabled={borrow.isPending}
                aria-label="Borrow amount"
                placeholder="Amount in base units"
                pattern="[0-9]+"
                required
                value={amount}
                onChange={(e) => {
                  borrow.reset();
                  setAmount(e.target.value);
                }}
              />
              <Button type="submit" disabled={borrow.isPending}>
                Simulate borrow
              </Button>
            </form>
            {borrow.error && <ErrorBox error={borrow.error} />}
            {borrow.data?.notes.map((n) => (
              <p key={n}>{n}</p>
            ))}
            {borrow.data?.steps.map((s) => (
              <Button
                key={s.to}
                onClick={() =>
                  start({
                    ...s,
                    chain_id: id,
                    review: {
                      token: asset,
                      amount,
                      method: "borrow",
                      result:
                        "Receive variable-rate debt and underlying tokens",
                    },
                  })
                }
              >
                Review {s.label}
              </Button>
            ))}
          </Card>
        </>
      )}
      {p?.base && (
        <Card title="Compound III · base units">
          <p>{p.base}</p>
          <p>
            Supplied {p.supplied} · Borrowed {p.borrowed}
          </p>
          {p.collateral?.map((c) => (
            <p key={c.asset}>
              Collateral {c.amount} · {c.asset}
            </p>
          ))}
        </Card>
      )}
      {p?.positions && (
        <Card title={"Uniswap V3 · " + p.count + " NFTs (first 50)"}>
          {p.positions.map((n) => (
            <div className="border-t border-line py-3" key={n.id}>
              <b>
                #{n.id} · {n.pool}
              </b>
              <p>Liquidity {n.liquidity}</p>
              <p>
                {n.token0} · Owed {n.owed0} base units
              </p>
              <p>
                {n.token1} · Owed {n.owed1} base units
              </p>
            </div>
          ))}
        </Card>
      )}
    </div>
  );
}
function Positions() {
  const { chainId } = useSession();
  const [name, setName] = useState("aave");
  return (
    <div className="space-y-4">
      <h1 className="text-2xl font-semibold">Positions</h1>
      <div className="flex gap-2">
        {["aave", "uniswap", "compound"].map((n) => (
          <Button
            key={n}
            variant={name === n ? "primary" : "ghost"}
            onClick={() => setName(n)}
          >
            {n.toUpperCase()}
          </Button>
        ))}
      </div>
      {chainId && <Market key={name + chainId} name={name} id={chainId} />}
    </div>
  );
}
export default function Page() {
  return (
    <RequireSession>
      <Positions />
    </RequireSession>
  );
}
