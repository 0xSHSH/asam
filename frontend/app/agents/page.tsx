"use client";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "@/lib/api";
import { timeAgo } from "@/lib/format";
import type { AgentOutput, AgentStatus } from "@/lib/types";
import { RequireSession } from "@/components/shell";
import { useSession, useToast } from "@/components/providers";
import { Button, Card, Empty, ErrorBox, RiskBadge, Skeleton } from "@/components/ui";

const RUNNABLE_WITHOUT_INPUT = new Set(["defi-optimizer", "risk-manager"]);

function Agents() {
  const { chainId } = useSession();
  const toast = useToast();
  const qc = useQueryClient();
  const [result, setResult] = useState<{ name: string; out: AgentOutput } | null>(null);
  const q = useQuery({ queryKey: ["agents"], queryFn: () => api<AgentStatus[]>("/agents/status") });
  const run = useMutation({
    mutationFn: async (name: string) => {
      const body = name === "portfolio" ? { chain_id: chainId } : name === "defi-optimizer" ? {} : RUNNABLE_WITHOUT_INPUT.has(name) ? {} : undefined;
      const r = await api<{ run_id: string; output: AgentOutput }>(`/agents/${name}/run`, { method: "POST", body });
      return { name, out: r.output };
    },
    onSuccess: (r) => { setResult(r); qc.invalidateQueries({ queryKey: ["agents"] }); },
    onError: (e) => toast("error", e instanceof Error ? e.message : "Agent failed"),
  });
  // Cross-chain and Execution agents need explicit parameters; they are driven from their own pages.
  const manual = new Set(["cross-chain", "execution"]);

  return (
    <div className="space-y-4">
      <h1 className="text-2xl font-semibold">Agent Center</h1>
      <p className="text-sm text-muted">Agents read verified chain and market data and propose actions. None of them can sign or send a transaction — every proposal waits for your approval.</p>
      {q.isLoading && <Skeleton className="h-40" />}
      {q.error && <ErrorBox error={q.error} retry={() => q.refetch()} />}
      <div className="grid gap-4 md:grid-cols-2">
        {q.data?.map((a) => (
          <Card key={a.name}>
            <div className="flex items-start justify-between gap-2"><h2 className="font-semibold">{a.name}</h2>
              <span className={`text-xs ${a.last_status === "succeeded" ? "text-ok" : a.last_status === "failed" ? "text-bad" : "text-muted"}`}>{a.last_status ?? "never run"}</span></div>
            <p className="mt-1 text-sm text-muted">{a.description}</p>
            <p className="mt-2 text-xs text-muted">Permissions: {a.permissions.join(", ")}</p>
            {a.last_summary && <p className="mt-2 text-sm">{a.last_summary} <span className="text-muted">({a.last_run_at ? timeAgo(a.last_run_at) : ""})</span></p>}
            <div className="mt-3">{manual.has(a.name)
              ? <p className="text-xs text-muted">{a.name === "cross-chain" ? "Used from the Cross-chain page." : "Used when a transaction is reviewed."}</p>
              : <Button variant="ghost" disabled={run.isPending} onClick={() => run.mutate(a.name)}>{run.isPending && run.variables === a.name ? "Running…" : "Run now"}</Button>}</div>
          </Card>
        ))}
      </div>
      {result && (
        <Card title={`Latest result — ${result.name}`}>
          <div className="mb-2 flex flex-wrap items-center gap-2"><RiskBadge level={result.out.risk_level} /><span className="text-sm text-muted">Input completeness: {result.out.confidence}/100 · tools: {result.out.tools_used.join(", ")}</span></div>
          <p className="text-sm">{result.out.summary}</p>
          <h3 className="mt-3 text-xs font-semibold tracking-wide text-muted uppercase">Actions awaiting your approval</h3>
          {result.out.actions.length === 0 ? <Empty title="No actions proposed" /> : <ul className="mt-1 list-disc space-y-1 pl-5 text-sm">{result.out.actions.map((x, i) => <li key={i}>{x.description}</li>)}</ul>}
        </Card>
      )}
    </div>
  );
}
export default function Page() { return <RequireSession><Agents /></RequireSession>; }
