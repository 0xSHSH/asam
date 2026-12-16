"use client";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "@/lib/api";
import type { Strategy } from "@/lib/types";
import { RequireSession } from "@/components/shell";
import { useSession, useToast } from "@/components/providers";
import { Button, Card, ErrorBox, Skeleton } from "@/components/ui";

function Field({ label, value, onChange, suffix }: { label: string; value: string; onChange: (v: string) => void; suffix?: string }) {
  return (
    <label className="text-sm"><span className="block text-muted">{label}</span>
      <span className="flex items-center gap-2"><input value={value} onChange={(e) => onChange(e.target.value)} inputMode="decimal" className="num w-full rounded-lg border border-line bg-ink px-3 py-2" />{suffix && <span className="text-muted">{suffix}</span>}</span></label>
  );
}

function StrategyPage() {
  const q = useQuery({ queryKey: ["strategy"], queryFn: () => api<Strategy>("/strategy") });
  if (q.error) return <ErrorBox error={q.error} retry={() => q.refetch()} />;
  if (!q.data) return <Skeleton className="h-64" />;
  return <StrategyForm initial={q.data} />;
}

function StrategyForm({ initial }: { initial: Strategy }) {
  const { networks } = useSession();
  const toast = useToast();
  const qc = useQueryClient();
  const [s, setS] = useState<Strategy>(initial);
  const [protocols, setProtocols] = useState(initial.allowed_protocols.join(", "));
  const save = useMutation({
    mutationFn: (v: Strategy) => api<Strategy>("/strategy", { method: "PUT", body: v }),
    onSuccess: (d) => { qc.setQueryData(["strategy"], d); toast("ok", "Limits saved"); },
    onError: (e) => toast("error", e instanceof Error ? e.message : "Could not save"),
  });
  const set = <K extends keyof Strategy>(k: K, v: Strategy[K]) => setS({ ...s, [k]: v });
  const toggleChain = (id: number) => set("allowed_chains", s.allowed_chains.includes(id) ? s.allowed_chains.filter((c) => c !== id) : [...s.allowed_chains, id]);

  return (
    <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); save.mutate({ ...s, allowed_protocols: protocols.split(",").map((p) => p.trim().toLowerCase()).filter(Boolean) }); }}>
      <h1 className="text-2xl font-semibold">Strategy &amp; limits</h1>
      <p className="text-sm text-muted">Every recommendation and transaction is checked against these limits on the server. Limits can block an action; they can never authorise one.</p>
      <Card title="Risk tolerance">
        <div role="radiogroup" aria-label="Risk tolerance" className="flex gap-2">
          {(["conservative", "balanced", "aggressive"] as const).map((t) => (
            <label key={t} className={`cursor-pointer rounded-lg border px-4 py-2 text-sm capitalize ${s.risk_tolerance === t ? "border-brand bg-brand/10" : "border-line"}`}>
              <input type="radio" name="tol" className="sr-only" checked={s.risk_tolerance === t} onChange={() => set("risk_tolerance", t)} />{t}</label>))}
        </div>
      </Card>
      <Card title="Size & exposure">
        <div className="grid gap-3 md:grid-cols-3">
          <Field label="Max per transaction" suffix="USD" value={s.max_tx_value_usd} onChange={(v) => set("max_tx_value_usd", v)} />
          <Field label="Max position size" suffix="USD" value={s.max_position_usd} onChange={(v) => set("max_position_usd", v)} />
          <Field label="Max gas per transaction" suffix="USD" value={s.max_gas_usd} onChange={(v) => set("max_gas_usd", v)} />
          <Field label="Max share in one protocol" suffix="%" value={s.max_protocol_exposure_pct} onChange={(v) => set("max_protocol_exposure_pct", v)} />
          <Field label="Max share on one chain" suffix="%" value={s.max_chain_exposure_pct} onChange={(v) => set("max_chain_exposure_pct", v)} />
          <Field label="Min pool TVL" suffix="USD" value={s.min_tvl_usd} onChange={(v) => set("min_tvl_usd", v)} />
          <Field label="Max slippage" suffix="bps" value={String(s.max_slippage_bps)} onChange={(v) => set("max_slippage_bps", Number(v.replace(/\D/g, "")) || 0)} />
        </div>
      </Card>
      <Card title="Allowlists">
        <p className="mb-2 text-sm text-muted">Leave empty to allow all.</p>
        <fieldset className="mb-3 flex flex-wrap gap-3"><legend className="mb-1 text-sm text-muted">Chains</legend>
          {networks.map((n) => <label key={n.chain_id} className="flex items-center gap-2 text-sm"><input type="checkbox" checked={s.allowed_chains.includes(n.chain_id)} onChange={() => toggleChain(n.chain_id)} />{n.name}</label>)}</fieldset>
        <label className="text-sm"><span className="block text-muted">Protocols (DefiLlama slugs, comma-separated, e.g. aave-v3, compound-v3)</span>
          <input value={protocols} onChange={(e) => setProtocols(e.target.value)} className="w-full rounded-lg border border-line bg-ink px-3 py-2 font-mono text-sm" /></label>
      </Card>
      <Card title="Automation">
        <label className="flex items-start gap-2 text-sm"><input type="checkbox" className="mt-1" checked={s.automation_enabled} onChange={(e) => set("automation_enabled", e.target.checked)} />
          <span>Run the DeFi optimizer every 15 minutes in the background. This only creates recommendations for you to review — it never signs or sends transactions.</span></label>
      </Card>
      <Button type="submit" disabled={save.isPending}>{save.isPending ? "Saving…" : "Save limits"}</Button>
    </form>
  );
}
export default function Page() { return <RequireSession><StrategyPage /></RequireSession>; }
