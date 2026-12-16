"use client";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "@/lib/api";
import { formatCompactUsd, formatPct, formatUsd, timeAgo } from "@/lib/format";
import type { Analysis, Recommendation } from "@/lib/types";
import { RequireSession } from "@/components/shell";
import { useSession, useToast } from "@/components/providers";
import {
  Button,
  Card,
  Empty,
  EnvBadge,
  ErrorBox,
  RiskBadge,
  Skeleton,
} from "@/components/ui";

function Explain({ r }: { r: Recommendation }) {
  const sec = (t: string, items: string[]) => (
    <div>
      <h4 className="mb-1 text-xs font-semibold tracking-wide text-muted uppercase">
        {t}
      </h4>
      <ul className="list-disc space-y-1 pl-5 text-sm">
        {items.map((i) => (
          <li key={i}>{i}</li>
        ))}
      </ul>
    </div>
  );
  return (
    <div className="mt-3 space-y-3 border-t border-line pt-3">
      <div>
        <h4 className="mb-1 text-xs font-semibold tracking-wide text-muted uppercase">
          Score breakdown
        </h4>
        <ul className="space-y-1 text-sm">
          {r.score.components.map((c) => (
            <li key={c.name}>
              <b className="num">
                {c.points}/{c.max_points}
              </b>{" "}
              {c.name} — <span className="text-muted">{c.explanation}</span>
            </li>
          ))}
        </ul>
      </div>
      <p className="text-sm">
        Available exit liquidity is unavailable from this feed. TVL includes all
        deposited capital.
      </p>
      {sec(
        "Risk factors",
        r.risk.metrics.map(
          (m) =>
            m.name.replaceAll("_", " ") +
            " · " +
            m.value +
            (m.limit ? " / limit " + m.limit : ""),
        ),
      )}
      {sec("Why this opportunity?", r.explanation.reasons)}
      {sec("Why not the others?", r.why_not_others)}
      {sec("Risks", r.explanation.risks)}
      {sec("Expected fees", r.explanation.costs)}
      {sec("What could cause loss?", r.loss_scenarios)}
      <p className="text-xs text-muted">{r.projection_note}</p>
    </div>
  );
}

function Opportunities() {
  const { chainId, networks } = useSession();
  const toast = useToast();
  const qc = useQueryClient();
  const net = networks.find((n) => n.chain_id === chainId);
  const [amount, setAmount] = useState("50");
  const [open, setOpen] = useState<string | null>(null);

  const last = useQuery({
    queryKey: ["analysis", chainId],
    queryFn: async () => null as Analysis | null,
    enabled: false,
    initialData: null as Analysis | null,
  });
  const run = useMutation({
    mutationFn: () =>
      api<Analysis>("/defi/analyze", {
        method: "POST",
        body: { amount_usd: amount, chain_id: chainId },
      }),
    onSuccess: (d) => qc.setQueryData(["analysis", chainId], d),
    onError: (e) =>
      toast("error", e instanceof Error ? e.message : "Analysis failed"),
  });
  const a = run.data ?? last.data;

  if (net?.kind === "testnet")
    return (
      <Empty
        title="No yield data on testnets"
        hint="Switch to a mainnet network (if enabled on this server) to analyse real opportunities. ASAM will not invent testnet yields."
      />
    );

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div className="flex items-center gap-3">
          <h1 className="text-2xl font-semibold">Opportunities</h1>
          {net && <EnvBadge env={net.environment_label} />}
        </div>
        <form
          className="flex items-end gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            run.mutate();
          }}
        >
          <label className="text-sm">
            <span className="block text-muted">Amount to deploy (USD)</span>
            <input
              value={amount}
              onChange={(e) => setAmount(e.target.value)}
              inputMode="decimal"
              pattern="[0-9]*\.?[0-9]*"
              className="num w-32 rounded-lg border border-line bg-ink px-2 py-1.5"
            />
          </label>
          <Button type="submit" disabled={run.isPending}>
            {run.isPending ? "Analysing…" : "Analyse"}
          </Button>
        </form>
      </div>
      <p className="text-sm text-muted">
        Pools are ranked by a risk-adjusted score, not by APY, and only if they
        pass your limits. Recommendations are information, not advice; nothing
        is sent without your signature.
      </p>
      {run.isPending && <Skeleton className="h-40" />}
      {run.error && <ErrorBox error={run.error} retry={() => run.mutate()} />}
      {a && (
        <>
          <p className="text-xs text-muted">
            {a.pools_considered} pools considered · {a.pools_blocked} blocked by
            your limits · source: {a.data_source} · {timeAgo(a.generated_at)}
          </p>
          {a.recommendations.length === 0 ? (
            <Card>
              <Empty
                title="Nothing passed your limits"
                hint="Adjust amount or limits in Strategy. Blocked examples are listed below."
              />
            </Card>
          ) : (
            a.recommendations.map((r) => (
              <Card key={r.opportunity.pool_id}>
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div>
                    <p className="text-lg font-semibold">
                      {r.opportunity.protocol} · {r.opportunity.symbol}
                    </p>
                    <p className="text-sm text-muted">
                      {r.opportunity.chain}
                      {r.opportunity.pool_meta
                        ? ` · ${r.opportunity.pool_meta}`
                        : ""}
                    </p>
                  </div>
                  <div className="flex items-center gap-2">
                    <RiskBadge level={r.risk.level} score={r.risk.score} />
                    <span className="num rounded bg-white/10 px-2 py-0.5 text-sm font-semibold">
                      Score {r.score.total}
                    </span>
                  </div>
                </div>
                <dl className="num mt-3 grid grid-cols-2 gap-3 text-sm md:grid-cols-4">
                  <div>
                    <dt className="text-muted">APY</dt>
                    <dd className="text-lg font-semibold">
                      {formatPct(r.opportunity.apy_total)}
                    </dd>
                  </div>
                  <div>
                    <dt className="text-muted">TVL</dt>
                    <dd className="text-lg font-semibold">
                      {formatCompactUsd(r.opportunity.tvl_usd)}
                    </dd>
                  </div>
                  <div>
                    <dt className="text-muted">Est. yearly yield</dt>
                    <dd className="text-lg font-semibold">
                      {formatUsd(r.projected_yearly_yield_usd)}
                    </dd>
                  </div>
                  <div>
                    <dt className="text-muted">Reward share</dt>
                    <dd className="text-lg font-semibold">
                      {r.opportunity.apy_reward
                        ? formatPct(r.opportunity.apy_reward)
                        : "0%"}
                    </dd>
                  </div>
                </dl>
                <button
                  className="mt-3 text-sm underline"
                  aria-expanded={open === r.opportunity.pool_id}
                  onClick={() =>
                    setOpen(
                      open === r.opportunity.pool_id
                        ? null
                        : r.opportunity.pool_id,
                    )
                  }
                >
                  {open === r.opportunity.pool_id
                    ? "Hide explanation"
                    : "Why this? Risks & fees"}
                </button>
                {open === r.opportunity.pool_id && <Explain r={r} />}
              </Card>
            ))
          )}
          {a.excluded_examples.length > 0 && (
            <Card title="Highest-yield pools that were excluded">
              <ul className="space-y-2 text-sm">
                {a.excluded_examples.map((e) => (
                  <li key={e.pool_id}>
                    <b>
                      {e.protocol} {e.symbol}
                    </b>{" "}
                    on {e.chain} ({formatPct(e.apy_total)} APY) —{" "}
                    <span className="text-muted">{e.reasons[0]}</span>
                  </li>
                ))}
              </ul>
            </Card>
          )}
        </>
      )}
    </div>
  );
}
export default function Page() {
  return (
    <RequireSession>
      <Opportunities />
    </RequireSession>
  );
}
