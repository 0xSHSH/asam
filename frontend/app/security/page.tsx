"use client";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "@/lib/api";
import { formatUsd } from "@/lib/format";
import type { Strategy } from "@/lib/types";
import { RequireSession } from "@/components/shell";
import { useSession, useToast } from "@/components/providers";
import { Button, Card, ConfirmDialog, Skeleton } from "@/components/ui";

function Security() {
  const { me, signOut } = useSession();
  const toast = useToast();
  const qc = useQueryClient();
  const [confirm, setConfirm] = useState(false);
  const q = useQuery({ queryKey: ["strategy"], queryFn: () => api<Strategy>("/strategy") });
  const pause = useMutation({
    mutationFn: (paused: boolean) => api<Strategy>("/strategy/pause", { method: "POST", body: { paused } }),
    onSuccess: (d) => { qc.setQueryData(["strategy"], d); toast(d.emergency_paused ? "error" : "ok", d.emergency_paused ? "Emergency pause ON — all actions blocked" : "Resumed"); setConfirm(false); },
    onError: (e) => toast("error", e instanceof Error ? e.message : "Failed"),
  });
  const s = q.data;
  return (
    <div className="space-y-4">
      <h1 className="text-2xl font-semibold">Security</h1>
      <Card title="Emergency stop">
        {!s ? <Skeleton className="h-12" /> : (
          <div className="flex flex-wrap items-center justify-between gap-3">
            <p className="text-sm">{s.emergency_paused ? <b className="text-bad">Paused: every recommendation, preparation and submission is blocked.</b> : "Active. Pausing blocks all recommendations, transaction preparation and submission immediately."}</p>
            {s.emergency_paused ? <Button onClick={() => pause.mutate(false)} disabled={pause.isPending}>Resume</Button> : <Button variant="danger" onClick={() => setConfirm(true)}>Pause everything</Button>}
          </div>)}
      </Card>
      <Card title="Connected wallet">
        <p className="font-mono text-sm break-all">{me?.address}</p>
        <p className="mt-1 text-sm text-muted">Session expires {me ? new Date(me.session_expires_at).toLocaleString() : ""}. Signed in with Ethereum (EIP-4361); the session cookie is HttpOnly and not readable by page scripts.</p>
        <Button variant="ghost" className="mt-3" onClick={signOut}>Sign out &amp; revoke session</Button>
      </Card>
      <Card title="What ASAM can and cannot do">
        <ul className="list-disc space-y-1 pl-5 text-sm">
          <li>ASAM <b>cannot</b> sign or send transactions. Your wallet signs each one after you review it.</li>
          <li>Server-side, a submitted transaction must match exactly what you reviewed (sender, recipient, amount, data) or it is rejected.</li>
          <li>Unlimited token approvals are always blocked; approvals are for the exact amount.</li>
          {s && <li>Current per-transaction cap: {formatUsd(s.max_tx_value_usd)} (applies on mainnets where a USD price exists).</li>}
          <li>Every step is written to an append-only audit trail (see Overview).</li>
        </ul>
      </Card>
      {confirm && (
        <ConfirmDialog title="Pause everything?" onCancel={() => setConfirm(false)} footer={<><Button variant="ghost" onClick={() => setConfirm(false)}>Cancel</Button><Button variant="danger" onClick={() => pause.mutate(true)} disabled={pause.isPending}>Pause</Button></>}>
          <p className="text-sm">New recommendations and transactions will be blocked until you resume. Transactions already broadcast cannot be recalled.</p>
        </ConfirmDialog>)}
    </div>
  );
}
export default function Page() { return <RequireSession><Security /></RequireSession>; }
