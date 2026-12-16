"use client";
import { useQuery } from "@tanstack/react-query";
import { api } from "@/lib/api";
import { formatUsd, shortAddr, timeAgo } from "@/lib/format";
import type { Activity, Portfolio, Strategy, Tx } from "@/lib/types";
import { RequireSession } from "@/components/shell";
import { useSession } from "@/components/providers";
import { Card, Empty, EnvBadge, ErrorBox, Skeleton, Stat, StatusPill } from "@/components/ui";

function Overview() {
  const { chainId, networks } = useSession();
  const net = networks.find((n) => n.chain_id === chainId);
  const pf = useQuery({ queryKey: ["portfolio", chainId], queryFn: () => api<Portfolio>(`/portfolio?chain_id=${chainId}`), enabled: chainId !== null });
  const tx = useQuery({ queryKey: ["transactions"], queryFn: () => api<Tx[]>("/transactions?limit=5"), refetchInterval: 8000 });
  const act = useQuery({ queryKey: ["activity"], queryFn: () => api<Activity[]>("/activity") });
  const strat = useQuery({ queryKey: ["strategy"], queryFn: () => api<Strategy>("/strategy") });

  return (
    <div className="space-y-4">
      <div className="flex items-center gap-3"><h1 className="text-2xl font-semibold">Overview</h1>{net && <EnvBadge env={net.environment_label} />}</div>
      <div className="grid gap-4 md:grid-cols-3">
        <Card>{pf.isLoading ? <Skeleton className="h-16" /> : pf.error ? <ErrorBox error={pf.error} retry={() => pf.refetch()} /> : pf.data && (
          <Stat label="Portfolio value" value={pf.data.total_usd ? formatUsd(pf.data.total_usd) : "Unpriced"}
            sub={pf.data.total_usd ? `${pf.data.network} · as of ${timeAgo(pf.data.as_of)}` : pf.data.environment === "testnet" ? "Testnet assets have no USD price" : `No price for ${pf.data.unpriced_assets.join(", ")}`} />
        )}</Card>
        <Card>{pf.data ? <Stat label="Wallet" value={<span className="font-mono text-lg">{shortAddr(pf.data.address)}</span>} sub={`${pf.data.holdings.length} asset(s) tracked`} /> : <Skeleton className="h-16" />}</Card>
        <Card>{strat.data ? (
          <Stat label="Safety limits" value={strat.data.emergency_paused ? <span className="text-bad">Paused</span> : <span className="capitalize">{strat.data.risk_tolerance}</span>}
            sub={`Max ${formatUsd(strat.data.max_tx_value_usd)} per transaction`} />
        ) : <Skeleton className="h-16" />}</Card>
      </div>
      <Card title="Assets">
        {pf.isLoading ? <Skeleton className="h-20" /> : !pf.data?.holdings.length ? <Empty title="No assets found" /> : (
          <table className="w-full text-sm"><thead className="text-left text-muted"><tr><th className="py-1">Asset</th><th className="text-right">Balance</th><th className="text-right">Value</th></tr></thead>
            <tbody>{pf.data.holdings.map((h) => (
              <tr key={h.token_address ?? h.symbol} className="border-t border-line"><td className="py-2">{h.symbol}</td><td className="num text-right">{h.balance ?? h.raw_balance}</td><td className="num text-right">{formatUsd(h.value_usd)}</td></tr>
            ))}</tbody></table>
        )}
      </Card>
      <div className="grid gap-4 md:grid-cols-2">
        <Card title="Recent transactions">
          {tx.isLoading ? <Skeleton className="h-16" /> : !tx.data?.length ? <Empty title="No transactions yet" hint="Prepare one from the Transactions page." /> : (
            <ul className="space-y-2 text-sm">{tx.data.map((t) => <li key={t.id} className="flex justify-between gap-2"><span className="truncate">{t.label}</span><StatusPill status={t.status} /></li>)}</ul>
          )}
        </Card>
        <Card title="Audit trail">
          {act.isLoading ? <Skeleton className="h-16" /> : !act.data?.length ? <Empty title="No activity yet" /> : (
            <ul className="space-y-1 text-sm">{act.data.slice(0, 6).map((a) => <li key={a.id} className="flex justify-between"><span className="font-mono">{a.event_type}</span><span className="text-muted">{timeAgo(a.created_at)}</span></li>)}</ul>
          )}
        </Card>
      </div>
    </div>
  );
}
export default function Page() { return <RequireSession><Overview /></RequireSession>; }
