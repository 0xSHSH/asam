"use client";
import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useRef, useState, type ReactNode } from "react";
import { api, ApiError } from "@/lib/api";
import { unitsToDecimal } from "@/lib/format";
import type { PrepareResponse, Tx } from "@/lib/types";
import { sendTransaction } from "@/lib/wallet";
import { useSession, useToast } from "./providers";
import { Button, ConfirmDialog, EnvBadge, RiskBadge } from "./ui";

export interface PrepareInput {
  chain_id: number;
  to: string;
  value_wei?: string;
  data?: string;
  label: string;
  recommendation_id?: string;
  review?: {
    token: string;
    amount: string;
    method: string;
    result: string;
    slippage?: number;
    recipient?: string;
    expires?: string;
    onSent?: (hash: string) => void;
  };
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** prepare (simulate + risk) → show details → user signs in wallet → server verifies on-chain → monitor. */
export function useTxFlow(): {
  start: (i: PrepareInput) => Promise<void>;
  dialog: ReactNode;
} {
  const qc = useQueryClient();
  const toast = useToast();
  const { networks } = useSession();
  const [prep, setPrep] = useState<PrepareResponse | null>(null);
  const [details, setDetails] = useState<PrepareInput | null>(null);
  const review = details?.review;
  const [confirmed, confirm] = useState(false);
  const [busy, setBusy] = useState<"preparing" | "signing" | null>(null);

  const pending = useRef(false);
  const close = () => {
    setPrep(null);
    setBusy(null);
  };

  const start = useCallback(
    async (input: PrepareInput) => {
      if (pending.current) return;
      pending.current = true;
      setBusy("preparing");
      confirm(false);
      setDetails(input);
      try {
        setPrep(
          await api<PrepareResponse>("/transactions/prepare", {
            method: "POST",
            body: { ...input, review: undefined },
          }),
        );
      } catch (e) {
        if (e instanceof ApiError && e.status === 422 && e.body)
          setPrep(e.body as PrepareResponse); // blocked: show why
        else
          toast(
            "error",
            e instanceof Error ? e.message : "Could not prepare transaction",
          );
      } finally {
        pending.current = false;
        setBusy(null);
      }
    },
    [toast],
  );

  const sign = async () => {
    if (!prep?.id || !confirmed) return;
    if (
      Date.now() >= Date.parse(prep.expires_at) ||
      (review?.expires && Date.now() >= Date.parse(review.expires))
    ) {
      toast("error", "Preparation or quote expired. Review again.");
      close();
      return;
    }
    let broadcast: string | undefined;
    setBusy("signing");
    try {
      const hash = await sendTransaction(prep.request); // wallet shows its own confirmation
      broadcast = hash;
      let lastErr: unknown;
      for (let i = 0; i < 8; i++) {
        // the node may need a moment to see the tx
        try {
          await api<Tx>(`/transactions/${prep.id}/submit`, {
            method: "POST",
            body: { tx_hash: hash, intent_hash: prep.intent_hash },
          });
          lastErr = undefined;
          break;
        } catch (e) {
          lastErr = e;
          if (!(e instanceof ApiError && e.status === 409)) break;
          await sleep(1500);
        }
      }
      if (lastErr) throw lastErr;
      review?.onSent?.(hash);
      toast(
        "info",
        "Submitted. Waiting for on-chain confirmation — this is not final yet.",
      );
      await qc.invalidateQueries({ queryKey: ["transactions"] });
      close();
    } catch (e) {
      if (broadcast) {
        close();
        toast(
          "error",
          "Wallet broadcast " +
            broadcast +
            ". Server tracking failed. Check the chain before retrying.",
        );
        return;
      }
      toast("error", e instanceof Error ? e.message : "Signing failed");
      setBusy(null);
    }
  };

  const net = prep
    ? networks.find((n) => n.chain_id === prep.request.chain_id)
    : undefined;
  const native = net?.native_symbol ?? "ETH";
  const dialog = prep ? (
    <ConfirmDialog
      title={
        prep.blocked ? "Blocked by safety checks" : "Review before signing"
      }
      onCancel={() => {
        if (busy !== "signing") close();
      }}
      footer={
        <>
          <Button variant="ghost" onClick={close} disabled={busy === "signing"}>
            {prep.blocked ? "Close" : "Cancel"}
          </Button>
          {!prep.blocked && (
            <Button onClick={sign} disabled={!confirmed || busy === "signing"}>
              {busy === "signing" ? "Waiting for wallet…" : "Sign in wallet"}
            </Button>
          )}
        </>
      }
    >
      <div className="space-y-3 text-sm">
        <div className="flex flex-wrap items-center gap-2">
          <EnvBadge env={prep.environment} />
          <span>{prep.network}</span>
          <RiskBadge level={prep.risk.level} score={prep.risk.score} />
        </div>
        <p className="font-medium">{details?.label}</p>
        <dl className="grid grid-cols-[110px_1fr] gap-y-1 break-all">
          <dt>Wallet</dt>
          <dd>{prep.request.from}</dd>
          <dt>Function</dt>
          <dd>
            {review?.method ?? "Native transfer"}{" "}
            {prep.request.data.slice(0, 10)}
          </dd>
          <dt>Recipient</dt>
          <dd>
            {review?.recipient ??
              (review ? prep.request.from : prep.request.to)}
          </dd>
          <dt>Token</dt>
          <dd>
            {review
              ? review.token + " · " + review.amount + " base units"
              : native}
          </dd>
          <dt>Gas limit</dt>
          <dd>{prep.request.gas_limit}</dd>
          <dt>Fee estimate</dt>
          <dd>
            {prep.request.max_fee_per_gas ?? "Unavailable"} wei/gas · priority{" "}
            {prep.request.max_priority_fee_per_gas ?? "Unavailable"}
          </dd>
          <dt>Slippage</dt>
          <dd>
            {review?.slippage != null
              ? review.slippage + " bps"
              : "Not applicable"}
          </dd>
          <dt>Expected</dt>
          <dd>
            {review?.result ??
              "Recipient receives the native amount if the transfer succeeds"}
          </dd>
          <dt className="text-muted">Target</dt>
          <dd className="font-mono">{prep.request.to}</dd>
          <dt className="text-muted">Native value</dt>
          <dd className="num">
            {unitsToDecimal(prep.request.value_wei, 18, 18)} {native}
          </dd>
          <dt className="text-muted">Data</dt>
          <dd className="font-mono">
            {prep.request.data === "0x"
              ? "none (plain transfer)"
              : `${prep.request.data.slice(0, 34)}… (${(prep.request.data.length - 2) / 2} bytes)`}
          </dd>
          <dt className="text-muted">Simulation</dt>
          <dd>
            {prep.simulation.success ? (
              <span className="text-ok">
                Succeeded — dry run only, nothing sent yet
              </span>
            ) : (
              <span className="text-bad">
                Failed: {prep.simulation.revert_reason}
              </span>
            )}
          </dd>
          {prep.simulation.max_gas_cost_wei && (
            <>
              <dt className="text-muted">Gas estimate</dt>
              <dd className="num">
                {unitsToDecimal(prep.simulation.max_gas_cost_wei, 18, 18)}{" "}
                {native}
              </dd>
            </>
          )}
        </dl>
        {prep.risk.blocking.length > 0 && (
          <ul className="list-disc space-y-1 rounded-lg border border-bad/40 bg-bad/10 p-3 pl-6 text-bad">
            {prep.risk.blocking.map((b) => (
              <li key={b}>{b}</li>
            ))}
          </ul>
        )}
        {prep.risk.warnings.length > 0 && (
          <ul className="list-disc space-y-1 rounded-lg border border-warn/30 bg-warn/10 p-3 pl-6">
            {prep.risk.warnings.map((w) => (
              <li key={w}>{w}</li>
            ))}
          </ul>
        )}
        {prep.risk.metrics.map((m) => (
          <p key={m.name}>
            {m.name.replaceAll("_", " ")} · {m.value}{" "}
            {m.limit ? " / limit " + m.limit : ""}
          </p>
        ))}
        <details>
          <summary>Full calldata and intent</summary>
          <code className="break-all">
            {prep.request.data} · {prep.intent_hash}
          </code>
        </details>
        {!prep.blocked && (
          <label className="flex gap-2">
            <input
              type="checkbox"
              checked={confirmed}
              onChange={(e) => confirm(e.target.checked)}
            />
            I reviewed the network, recipient, amount and fees. Wallet fee edits
            may raise gas cost to 3× the estimate.
          </label>
        )}
        {!prep.blocked && (
          <p className="text-xs text-muted">
            Your wallet will show the final confirmation. ASAM never holds your
            keys and cannot send this without you.
          </p>
        )}
      </div>
    </ConfirmDialog>
  ) : null;

  return { start, dialog };
}
