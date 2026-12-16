"use client";
import { useMutation, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "@/lib/api";
import type { BridgeStatus, Route } from "@/lib/types";
import { RequireSession } from "@/components/shell";
import { useSession, useToast } from "@/components/providers";
import { useTxFlow } from "@/components/tx-flow";
import { Button, Card, EnvBadge, ErrorBox } from "@/components/ui";

function CrossChain() {
  const { networks, chainId } = useSession();
  const toast = useToast();
  const { start, dialog } = useTxFlow();
  const [to, setTo] = useState<number | "">("");
  const [fromToken, setFromToken] = useState(
    "0x0000000000000000000000000000000000000000",
  );
  const [toToken, setToToken] = useState(
    "0x0000000000000000000000000000000000000000",
  );
  const [amount, setAmount] = useState("");
  const [watch, setWatch] = useState<{
    hash: string;
    from: number;
    to: number;
  } | null>(null);
  const net = networks.find((n) => n.chain_id === chainId);
  const quote = useMutation({
    mutationFn: () =>
      api<Route>("/cross-chain/quote", {
        method: "POST",
        body: {
          from_chain: chainId,
          to_chain: to,
          from_token: fromToken.trim(),
          to_token: toToken.trim(),
          amount: amount.trim(),
        },
      }),
    onError: (e) => toast("error", e instanceof Error ? e.message : "No route"),
  });
  const status = useQuery({
    queryKey: ["bridge", watch?.hash],
    enabled: !!watch,
    queryFn: () =>
      api<BridgeStatus>(
        `/cross-chain/status?tx_hash=${watch!.hash}&from_chain=${watch!.from}&to_chain=${watch!.to}`,
      ),
    refetchInterval: (q) =>
      q.state.data?.status === "done" || q.state.data?.status === "failed"
        ? false
        : 8000,
  });
  const r =
    quote.data?.source_chain === chainId && quote.data?.destination_chain === to
      ? quote.data
      : null;
  const others = networks.filter(
    (n) => n.chain_id !== chainId && n.kind === net?.kind,
  );

  return (
    <div className="space-y-4">
      {dialog}
      <div className="flex items-center gap-3">
        <h1 className="text-2xl font-semibold">Cross-chain</h1>
        {net && <EnvBadge env={net.environment_label} />}
      </div>
      <Card title="Find a route (LI.FI)">
        <form
          className="grid gap-3 md:grid-cols-2"
          onSubmit={(e) => {
            e.preventDefault();
            quote.mutate();
          }}
        >
          <label className="text-sm">
            <span className="block text-muted">From</span>
            <input
              disabled
              value={net?.name ?? ""}
              className="w-full rounded-lg border border-line bg-ink px-3 py-2"
            />
          </label>
          <label className="text-sm">
            <span className="block text-muted">To network</span>
            <select
              value={to}
              onChange={(e) => setTo(Number(e.target.value))}
              className="w-full rounded-lg border border-line bg-ink px-3 py-2"
            >
              <option value="">Select…</option>
              {others.map((n) => (
                <option key={n.chain_id} value={n.chain_id}>
                  {n.name}
                </option>
              ))}
            </select>
          </label>
          <label className="text-sm">
            <span className="block text-muted">
              Input token address (zero address = native)
            </span>
            <input
              value={fromToken}
              onChange={(e) => setFromToken(e.target.value)}
              className="w-full rounded-lg border border-line bg-ink px-3 py-2 font-mono text-xs"
            />
          </label>
          <label className="text-sm">
            <span className="block text-muted">Output token address</span>
            <input
              value={toToken}
              onChange={(e) => setToToken(e.target.value)}
              className="w-full rounded-lg border border-line bg-ink px-3 py-2 font-mono text-xs"
            />
          </label>
          <label className="text-sm md:col-span-2">
            <span className="block text-muted">
              Amount in base units (e.g. 1000000 = 1 USDC; 18 decimals for ETH)
            </span>
            <input
              value={amount}
              onChange={(e) => setAmount(e.target.value)}
              inputMode="numeric"
              className="num w-full rounded-lg border border-line bg-ink px-3 py-2"
            />
          </label>
          <Button type="submit" disabled={quote.isPending || !to || !amount}>
            {quote.isPending ? "Searching…" : "Get quote"}
          </Button>
        </form>
        {others.length === 0 && (
          <p className="mt-2 text-sm text-muted">
            Enable at least two networks of the same kind on the server to route
            between them.
          </p>
        )}
      </Card>
      {quote.error && <ErrorBox error={quote.error} />}
      {r && (
        <Card title={`Quote via ${r.route} — not executed`}>
          <dl className="num grid grid-cols-2 gap-3 text-sm md:grid-cols-4">
            <div>
              <dt className="text-muted">Expected out</dt>
              <dd className="font-semibold">{r.expected_output}</dd>
            </div>
            <div>
              <dt className="text-muted">Minimum out</dt>
              <dd className="font-semibold">{r.minimum_output}</dd>
            </div>
            <div>
              <dt className="text-muted">Est. gas</dt>
              <dd className="font-semibold">
                {r.estimated_gas_usd ? `$${r.estimated_gas_usd}` : "—"}
              </dd>
            </div>
            <div>
              <dt className="text-muted">ETA</dt>
              <dd className="font-semibold">
                {r.estimated_duration_secs
                  ? `~${r.estimated_duration_secs}s`
                  : "—"}
              </dd>
            </div>
          </dl>
          {r.fees.length > 0 && (
            <ul className="mt-3 text-sm">
              {r.fees.map((f, i) => (
                <li key={i}>
                  {f.name}: {f.amount_usd ? `$${f.amount_usd}` : "n/a"}
                </li>
              ))}
            </ul>
          )}
          <ul className="mt-3 list-disc space-y-1 pl-5 text-sm text-warn">
            {r.risk_warnings.map((w) => (
              <li key={w}>{w}</li>
            ))}
          </ul>
          <div className="mt-4 flex flex-wrap gap-2">
            {r.approval && (
              <Button
                variant="ghost"
                onClick={() =>
                  start({
                    chain_id: r.source_chain,
                    to: r.approval!.token,
                    data: r.approval!.approve_calldata,
                    review: {
                      method: "approve",
                      recipient: r.approval!.spender,
                      token: r.input_token,
                      amount: r.amount,
                      expires: r.expires_at,
                      result: "Set the bridge spending allowance only",
                    },
                    label: `Approve exactly ${r.approval!.amount} units for the bridge`,
                  })
                }
              >
                1. Approve exact amount
              </Button>
            )}
            <Button
              onClick={() =>
                start({
                  chain_id: r.transaction.chain_id,
                  to: r.transaction.to,
                  data: r.transaction.data,
                  value_wei: r.transaction.value_wei,
                  review: {
                    method: "Bridge route",
                    token: r.input_token,
                    amount: r.amount,
                    slippage: r.slippage_bps,
                    expires: r.expires_at,
                    result:
                      "Minimum " +
                      r.minimum_output +
                      " units of " +
                      r.output_token +
                      " on chain " +
                      r.destination_chain,
                    onSent: (hash) =>
                      setWatch({
                        hash,
                        from: r.source_chain,
                        to: r.destination_chain,
                      }),
                  },
                  label: `Bridge via ${r.route}`,
                })
              }
            >
              {r.approval ? "2. " : ""}Review bridge transaction
            </Button>
          </div>
          <p className="mt-2 text-xs text-muted">
            Quotes expire quickly. Re-quote if you wait. Funds only count as
            arrived when the status below says done.
          </p>
        </Card>
      )}
      <Card title="Track a bridge transaction">
        <form
          className="flex flex-wrap gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            const h = (
              e.currentTarget.elements.namedItem("h") as HTMLInputElement
            ).value.trim();
            if (to && chainId)
              setWatch({ hash: h, from: chainId, to: Number(to) });
          }}
        >
          <input
            name="h"
            placeholder="Source-chain tx hash 0x…"
            className="flex-1 rounded-lg border border-line bg-ink px-3 py-2 font-mono text-xs"
          />
          <Button type="submit" variant="ghost" disabled={!to}>
            Check status
          </Button>
        </form>
        {status.data && (
          <p className="mt-3 text-sm">
            Status:{" "}
            <b
              className={
                status.data.status === "done"
                  ? "text-ok"
                  : status.data.status === "failed"
                    ? "text-bad"
                    : "text-warn"
              }
            >
              {status.data.status}
            </b>
            {status.data.substatus ? ` (${status.data.substatus})` : ""}
            {status.data.receiving_tx_hash
              ? ` · destination tx ${status.data.receiving_tx_hash.slice(0, 12)}…`
              : ""}
          </p>
        )}
        {status.error && <ErrorBox error={status.error} />}
      </Card>
    </div>
  );
}
export default function Page() {
  return (
    <RequireSession>
      <CrossChain />
    </RequireSession>
  );
}
