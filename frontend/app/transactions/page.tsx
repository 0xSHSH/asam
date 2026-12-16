"use client";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "@/lib/api";
import { decimalToUnits, timeAgo, unitsToDecimal } from "@/lib/format";
import type { Tx } from "@/lib/types";
import { RequireSession } from "@/components/shell";
import { useSession } from "@/components/providers";
import { useTxFlow } from "@/components/tx-flow";
import { Button, Card, Empty, EnvBadge, ErrorBox, RiskBadge, Skeleton, StatusPill } from "@/components/ui";

function Transactions() {
  const { chainId, networks } = useSession();
  const net = networks.find((n) => n.chain_id === chainId);
  const { start, dialog } = useTxFlow();
  const [to, setTo] = useState("");
  const [amt, setAmt] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const q = useQuery({ queryKey: ["transactions"], queryFn: () => api<Tx[]>("/transactions"), refetchInterval: (query) => (query.state.data?.some((t) => t.status === "submitted") ? 4000 : 20000) });

  const submit = (e: React.FormEvent) => {
    e.preventDefault(); setErr(null);
    if (!net || chainId === null) return;
    if (!/^0x[0-9a-fA-F]{40}$/.test(to.trim())) return setErr("Enter a valid 0x address");
    try {
      void start({ chain_id: chainId, to: to.trim(), value_wei: decimalToUnits(amt, 18), label: `Send ${amt} ${net.native_symbol} to ${to.trim().slice(0, 8)}…` });
    } catch (x) { setErr(x instanceof Error ? x.message : "Invalid amount"); }
  };

  return (
    <div className="space-y-4">
      {dialog}
      <div className="flex items-center gap-3"><h1 className="text-2xl font-semibold">Transactions</h1>{net && <EnvBadge env={net.environment_label} />}</div>
      <Card title={`Send ${net?.native_symbol ?? ""}`}>
        <form onSubmit={submit} className="grid gap-3 md:grid-cols-[1fr_160px_auto]">
          <label className="text-sm"><span className="block text-muted">Recipient</span><input value={to} onChange={(e) => setTo(e.target.value)} className="w-full rounded-lg border border-line bg-ink px-3 py-2 font-mono text-sm" placeholder="0x…" /></label>
          <label className="text-sm"><span className="block text-muted">Amount ({net?.native_symbol})</span><input value={amt} onChange={(e) => setAmt(e.target.value)} inputMode="decimal" className="num w-full rounded-lg border border-line bg-ink px-3 py-2" placeholder="0.01" /></label>
          <Button type="submit" className="self-end">Review</Button>
        </form>
        {err && <p role="alert" className="mt-2 text-sm text-bad">{err}</p>}
        <p className="mt-2 text-xs text-muted">Review simulates the transaction and checks your limits. Nothing is sent until you sign in your wallet.</p>
      </Card>
      <Card title="History">
        {q.isLoading ? <Skeleton className="h-24" /> : q.error ? <ErrorBox error={q.error} retry={() => q.refetch()} /> : !q.data?.length ? <Empty title="No transactions yet" /> : (
          <div className="overflow-x-auto"><table className="w-full text-sm"><thead className="text-left text-muted"><tr><th className="py-1">What</th><th>Network</th><th>Status</th><th>Gas used</th><th>When</th><th>Explorer</th></tr></thead>
            <tbody>{q.data.map((t) => (
              <tr key={t.id} className="border-t border-line align-top">
                <td className="py-2 pr-2"><p>{t.label}</p><p className="num text-xs text-muted">{unitsToDecimal(t.value_wei.split(".")[0], 18, 8)} native · <RiskBadge level={t.risk.level} /></p></td>
                <td>{t.environment && <EnvBadge env={t.environment} />}</td>
                <td><StatusPill status={t.status} /></td>
                <td className="num">{t.gas_used ?? "—"}</td>
                <td className="text-muted">{timeAgo(t.created_at)}</td>
                <td>{t.explorer_url ? <a className="underline" href={t.explorer_url} target="_blank" rel="noopener noreferrer">View</a> : t.tx_hash ? <span className="font-mono text-xs">{t.tx_hash.slice(0, 10)}…</span> : "—"}</td>
              </tr>))}</tbody></table></div>
        )}
      </Card>
    </div>
  );
}
export default function Page() { return <RequireSession><Transactions /></RequireSession>; }
