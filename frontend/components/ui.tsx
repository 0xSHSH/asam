"use client";
import clsx from "clsx";
import type { ButtonHTMLAttributes, ReactNode } from "react";
import type { Env, RiskLevel, TxStatus } from "@/lib/types";

export function Card({ title, action, children, className }: { title?: string; action?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <section className={clsx("rounded-xl border border-line bg-panel p-4", className)}>
      {(title || action) && (
        <header className="mb-3 flex items-center justify-between gap-2">
          {title && <h2 className="text-sm font-semibold tracking-wide text-muted uppercase">{title}</h2>}
          {action}
        </header>
      )}
      {children}
    </section>
  );
}

export function Button({ variant = "primary", className, ...p }: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: "primary" | "ghost" | "danger" }) {
  return (
    <button
      {...p}
      className={clsx(
        "rounded-lg px-3 py-2 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-50",
        variant === "primary" && "bg-brand text-ink hover:brightness-110",
        variant === "ghost" && "border border-line text-slate-200 hover:bg-white/5",
        variant === "danger" && "bg-bad text-ink hover:brightness-110",
        className,
      )}
    />
  );
}

export function Skeleton({ className }: { className?: string }) {
  return <div aria-hidden className={clsx("animate-pulse rounded bg-white/5", className ?? "h-5 w-full")} />;
}

export function Empty({ title, hint }: { title: string; hint?: string }) {
  return (
    <div className="py-8 text-center">
      <p className="font-medium">{title}</p>
      {hint && <p className="mt-1 text-sm text-muted">{hint}</p>}
    </div>
  );
}

export function ErrorBox({ error, retry }: { error: unknown; retry?: () => void }) {
  const msg = error instanceof Error ? error.message : "Something went wrong";
  return (
    <div role="alert" className="rounded-lg border border-bad/40 bg-bad/10 p-3 text-sm">
      <p>{msg}</p>
      {retry && <button onClick={retry} className="mt-2 underline">Try again</button>}
    </div>
  );
}

const riskColors: Record<RiskLevel, string> = { low: "text-ok border-ok/40", medium: "text-warn border-warn/40", high: "text-orange-400 border-orange-400/40", critical: "text-bad border-bad/40" };
export function RiskBadge({ level, score }: { level: RiskLevel; score?: number }) {
  return (
    <span className={clsx("rounded-full border px-2 py-0.5 text-xs font-semibold uppercase", riskColors[level])}>
      {level==="medium"?"moderate":level} risk{score !== undefined ? ` · ${score}` : ""}
    </span>
  );
}

/** Never blur environments: SIMULATION / TESTNET / LIVE MAINNET are always visually distinct. */
export function EnvBadge({ env }: { env: Env | "SIMULATION" }) {
  const cls = env === "LIVE MAINNET" ? "bg-bad/20 text-bad border-bad/50" : env === "TESTNET" ? "bg-warn/15 text-warn border-warn/40" : "bg-sky-400/15 text-sky-300 border-sky-400/40";
  return <span className={clsx("rounded border px-2 py-0.5 text-xs font-bold tracking-wider", cls)} data-testid="env-badge">{env}</span>;
}

const statusCls: Record<TxStatus, string> = {
  prepared: "text-sky-300", submitted: "text-warn", confirmed: "text-ok", reverted: "text-bad", expired: "text-muted", dropped: "text-muted",
};
const statusText: Record<TxStatus, string> = {
  prepared: "Prepared — not sent", submitted: "Pending on-chain", confirmed: "Confirmed", reverted: "Failed (reverted)", expired: "Expired", dropped: "Dropped",
};
export function StatusPill({ status }: { status: TxStatus }) {
  return <span className={clsx("text-sm font-medium", statusCls[status])}>{statusText[status]}</span>;
}

export function ConfirmDialog({ title, onCancel, children, footer }: { title: string; onCancel: () => void; children: ReactNode; footer: ReactNode }) {
  return (
    <div role="dialog" aria-modal="true" aria-label={title} className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4" onKeyDown={(e) => e.key === "Escape" && onCancel()}>
      <div className="max-h-[90vh] w-full max-w-lg overflow-y-auto rounded-xl border border-line bg-panel p-5">
        <h2 className="mb-3 text-lg font-semibold">{title}</h2>
        {children}
        <div className="mt-4 flex justify-end gap-2">{footer}</div>
      </div>
    </div>
  );
}

export function Stat({ label, value, sub }: { label: string; value: ReactNode; sub?: ReactNode }) {
  return (
    <div>
      <p className="text-xs uppercase tracking-wide text-muted">{label}</p>
      <p className="num mt-1 text-2xl font-semibold">{value}</p>
      {sub && <p className="mt-0.5 text-xs text-muted">{sub}</p>}
    </div>
  );
}
