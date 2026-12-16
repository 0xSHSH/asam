"use client";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import {
  Cell,
  Line,
  LineChart,
  Pie,
  PieChart,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import { api } from "@/lib/api";
import { formatUsd, chartCents, centsLabel } from "@/lib/format";
import type { Portfolio, SnapshotPoint } from "@/lib/types";
import { RequireSession } from "@/components/shell";
import { useSession, useToast } from "@/components/providers";
import {
  Button,
  Card,
  Empty,
  EnvBadge,
  ErrorBox,
  Skeleton,
} from "@/components/ui";

const COLORS = [
  "#5eead4",
  "#38bdf8",
  "#a78bfa",
  "#fbbf24",
  "#f472b6",
  "#4ade80",
];

function PortfolioPage() {
  const { chainId, networks } = useSession();
  const toast = useToast();
  const qc = useQueryClient();
  const net = networks.find((n) => n.chain_id === chainId);
  const [token, setToken] = useState("");
  const pf = useQuery({
    queryKey: ["portfolio", chainId],
    queryFn: () => api<Portfolio>(`/portfolio?chain_id=${chainId}`),
    enabled: chainId !== null,
  });
  const returns = useQuery({
    queryKey: ["returns", chainId],
    queryFn: () =>
      api<Record<string, string | null>>("/returns?chain_id=" + chainId),
    enabled: !!pf.data,
  });
  const hist = useQuery({
    queryKey: ["history", chainId],
    queryFn: () =>
      api<SnapshotPoint[]>(`/portfolio/history?chain_id=${chainId}`),
    enabled: chainId !== null,
  });
  const add = useMutation({
    mutationFn: () =>
      api<{ symbol: string }>("/portfolio/tokens", {
        method: "POST",
        body: { chain_id: chainId, address: token.trim() },
      }),
    onSuccess: (r) => {
      toast("ok", `Tracking ${r.symbol}`);
      setToken("");
      qc.invalidateQueries({ queryKey: ["portfolio"] });
    },
    onError: (e) =>
      toast("error", e instanceof Error ? e.message : "Could not add token"),
  });

  const amounts = (pf.data?.holdings ?? []).map((h) => ({
    name: h.symbol,
    value: chartCents(h.value_usd),
  }));
  const priced = amounts.some((h) => h.value === null)
    ? []
    : amounts.filter((h) => h.value);
  const series = (hist.data ?? [])
    .map((p) => ({
      t: new Date(p.taken_at).toLocaleString(),
      v: chartCents(p.total_usd),
    }))
    .reverse();

  return (
    <div className="space-y-4">
      <div className="flex items-center gap-3">
        <h1 className="text-2xl font-semibold">Portfolio</h1>
        {net && <EnvBadge env={net.environment_label} />}
      </div>
      {pf.isLoading && <Skeleton className="h-48" />}
      {pf.error && <ErrorBox error={pf.error} retry={() => pf.refetch()} />}
      {pf.data && (
        <>
          <Card title="Wallet valuation">
            {[
              ...pf.data.explanation.valuation,
              ...pf.data.explanation.limitations,
            ].map((t) => (
              <p key={t}>{t}</p>
            ))}
          </Card>
          <Card title="Estimated price P&L">
            <p className="mb-4 text-xs text-muted">
              Estimated price P&amp;L excludes principal changes. Transfers are valued at the next observed price. Gaps over 30 minutes during periods with changes or a different tracked asset list can prevent an estimate.
              </p>
            {returns.error ? (
              <ErrorBox error={returns.error} />
            ) : (
              <div className="grid gap-3 sm:grid-cols-5">
                {["1D", "7D", "30D", "90D", "ALL"].map((k) => (
                  <div key={k}>
                    <b>{k}</b>
                    <p className="text-sm">
                      {returns.isLoading
                        ? "Loading…"
                        : returns.data?.[k] == null
                          ? "Insufficient historical data"
                          : formatUsd(returns.data[k])}
                    </p>
                  </div>
                ))}
              </div>
            )}
          </Card>
          {pf.data.unpriced_assets.length > 0 && (
            <p
              role="note"
              className="rounded-lg border border-warn/30 bg-warn/10 p-3 text-sm"
            >
              No USD price for {pf.data.unpriced_assets.join(", ")}. ASAM shows
              balances exactly but does not guess a value.
            </p>
          )}
          <div className="grid gap-4 md:grid-cols-2">
            <Card title="Allocation">
              {priced.length === 0 ? (
                <Empty
                  title="Nothing to chart"
                  hint="Allocation needs priced assets."
                />
              ) : (
                <div
                  className="h-56"
                  role="img"
                  aria-label="Allocation pie chart"
                >
                  <ResponsiveContainer>
                    <PieChart>
                      <Pie
                        data={priced}
                        dataKey="value"
                        nameKey="name"
                        innerRadius={50}
                        outerRadius={80}
                      >
                        {priced.map((_, i) => (
                          <Cell key={i} fill={COLORS[i % COLORS.length]} />
                        ))}
                      </Pie>
                      <Tooltip formatter={centsLabel} />
                    </PieChart>
                  </ResponsiveContainer>
                </div>
              )}
            </Card>
            <Card title="Value history">
              {series.filter((p) => p.v !== null).length < 2 ? (
                <Empty
                  title="History builds over time"
                  hint="Priced snapshots accumulate while your session is active."
                />
              ) : (
                <div
                  className="h-56"
                  role="img"
                  aria-label="Portfolio value over time"
                >
                  <ResponsiveContainer>
                    <LineChart data={series}>
                      <XAxis dataKey="t" hide />
                      <YAxis
                        width={95}
                        allowDecimals={false}
                        tickFormatter={centsLabel}
                        domain={["auto", "auto"]}
                      />
                      <Tooltip formatter={centsLabel} />
                      <Line
                        type="monotone"
                        dataKey="v"
                        stroke="#5eead4"
                        dot={false}
                      />
                    </LineChart>
                  </ResponsiveContainer>
                </div>
              )}
            </Card>
          </div>
          <Card title="Holdings">
            <table className="w-full text-sm">
              <thead className="text-left text-muted">
                <tr>
                  <th className="py-1">Asset</th>
                  <th className="text-right">Balance</th>
                  <th className="text-right">Price</th>
                  <th className="text-right">Value</th>
                </tr>
              </thead>
              <tbody>
                {pf.data.holdings.map((h) => (
                  <tr
                    key={h.token_address ?? h.symbol}
                    className="border-t border-line"
                  >
                    <td className="py-2">
                      {h.symbol}
                      {h.token_address && (
                        <span className="ml-2 font-mono text-xs text-muted">
                          {h.token_address.slice(0, 8)}…
                        </span>
                      )}
                    </td>
                    <td className="num text-right">
                      {h.balance ?? h.raw_balance}
                    </td>
                    <td className="num text-right">{formatUsd(h.price_usd)}</td>
                    <td className="num text-right">{formatUsd(h.value_usd)}</td>
                  </tr>
                ))}
              </tbody>
              <tfoot>
                <tr className="border-t border-line font-semibold">
                  <td className="py-2">Total</td>
                  <td />
                  <td />
                  <td className="num text-right">
                    {pf.data.total_usd ? formatUsd(pf.data.total_usd) : "—"}
                  </td>
                </tr>
              </tfoot>
            </table>
          </Card>
        </>
      )}
      <Card title="Track an ERC-20 token">
        <form
          className="flex flex-wrap gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            add.mutate();
          }}
        >
          <label className="flex-1 text-sm">
            <span className="sr-only">Token contract address</span>
            <input
              value={token}
              onChange={(e) => setToken(e.target.value)}
              placeholder="0x… token contract on this network"
              className="w-full rounded-lg border border-line bg-ink px-3 py-2 font-mono text-sm"
            />
          </label>
          <Button type="submit" disabled={add.isPending || !token.trim()}>
            {add.isPending ? "Reading contract…" : "Add"}
          </Button>
        </form>
        <p className="mt-2 text-xs text-muted">
          Symbol and decimals are read from the contract itself. Paste the
          address from the project&apos;s official docs — look-alike tokens
          exist.
        </p>
      </Card>
    </div>
  );
}
export default function Page() {
  return (
    <RequireSession>
      <PortfolioPage />
    </RequireSession>
  );
}
