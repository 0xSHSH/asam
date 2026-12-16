"use client";
import Link from "next/link";
import { usePathname } from "next/navigation";
import clsx from "clsx";
import { useEffect, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "@/lib/api";
import { shortAddr } from "@/lib/format";
import type { Strategy } from "@/lib/types";
import { useSession } from "./providers";
import { Button, EnvBadge, Skeleton } from "./ui";

const NAV = [
  ["/", "Overview"],
  ["/opportunities", "Opportunities"],
  ["/portfolio", "Portfolio"],
  ["/positions", "Positions"],
  ["/transactions", "Transactions"],
  ["/safe", "Safe"],
  ["/cross-chain", "Cross-chain"],
  ["/agents", "Agent Center"],
  ["/strategy", "Strategy"],
  ["/security", "Security"],
  ["/settings", "Settings & alerts"],
] as const;

export function Shell({ children }: { children: ReactNode }) {
  const path = usePathname();
  const {
    me,
    loading,
    chainId,
    networks,
    setChainId,
    signIn,
    signOut,
    signingIn,
  } = useSession();
  const net = networks.find((n) => n.chain_id === chainId);
  const cache = useQueryClient();
  useEffect(() => {
    if (!me) return;
    const groups: Record<string, string[]> = {
      "transaction.updated": ["transactions", "activity"],
      "portfolio.updated": ["portfolio", "history", "returns", "positions"],
      "bridge.updated": ["bridge"],
      "risk.alert": ["alerts"],
    };
    const refresh = (keys: string[]) =>
      keys.forEach((k) => void cache.invalidateQueries({ queryKey: [k] }));
    let fallback: ReturnType<typeof setInterval> | undefined;
    const poll = () => {
      fallback ??= setInterval(
        () => refresh(Object.values(groups).flat()),
        30000,
      );
    };
    const source =
      typeof EventSource === "undefined"
        ? null
        : new EventSource("/api/events");
    if (source) {
      source.onopen = () => {
        if (fallback) {
          clearInterval(fallback);
          fallback = undefined;
          refresh(Object.values(groups).flat());
        }
      };
      source.onerror = poll;
      Object.entries(groups).forEach(([event, keys]) =>
        source.addEventListener(event, () => refresh(keys)),
      );
    } else poll();
    return () => {
      source?.close();
      clearInterval(fallback);
    };
  }, [me, cache]);
  const strat = useQuery({
    queryKey: ["strategy"],
    queryFn: () => api<Strategy>("/strategy"),
    enabled: !!me,
  });

  return (
    <div className="min-h-screen md:grid md:grid-cols-[220px_1fr]">
      <aside className="border-b border-line p-4 md:min-h-screen md:border-r md:border-b-0">
        <p className="text-xl font-bold tracking-tight">ASAM</p>
        <p className="mb-4 text-xs text-muted">Non-custodial DeFi assistant</p>
        <nav
          aria-label="Main"
          className="flex gap-1 overflow-x-auto md:flex-col"
        >
          {NAV.map(([href, label]) => (
            <Link
              key={href}
              href={href}
              aria-current={path === href ? "page" : undefined}
              className={clsx(
                "rounded-lg px-3 py-2 text-sm whitespace-nowrap",
                path === href
                  ? "bg-white/10 font-medium"
                  : "text-muted hover:bg-white/5",
              )}
            >
              {label}
            </Link>
          ))}
        </nav>
      </aside>
      <div>
        <header className="flex flex-wrap items-center justify-between gap-3 border-b border-line px-4 py-3">
          <div className="flex items-center gap-3">
            {networks.length > 0 && (
              <label className="flex items-center gap-2 text-sm">
                <span className="sr-only">Network</span>
                <select
                  value={chainId ?? ""}
                  onChange={(e) => setChainId(Number(e.target.value))}
                  className="rounded-lg border border-line bg-panel px-2 py-1.5"
                >
                  {networks.map((n) => (
                    <option key={n.chain_id} value={n.chain_id}>
                      {n.name}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {net && <EnvBadge env={net.environment_label} />}
            {strat.data?.emergency_paused && (
              <span className="rounded border border-bad/60 bg-bad/20 px-2 py-0.5 text-xs font-bold text-bad">
                EMERGENCY PAUSE ON
              </span>
            )}
          </div>
          <div className="flex items-center gap-2">
            {loading ? (
              <Skeleton className="h-8 w-32" />
            ) : me ? (
              <>
                <span
                  className="num rounded-lg border border-line px-3 py-1.5 font-mono text-sm"
                  title={me.address}
                >
                  {shortAddr(me.address)}
                </span>
                <Button variant="ghost" onClick={signOut}>
                  Sign out
                </Button>
              </>
            ) : (
              <Button onClick={signIn} disabled={signingIn}>
                {signingIn ? "Check your wallet…" : "Connect wallet"}
              </Button>
            )}
          </div>
        </header>
        <main className="mx-auto max-w-6xl p-4">{children}</main>
      </div>
    </div>
  );
}

/** Gate for pages that need a session. */
export function RequireSession({ children }: { children: ReactNode }) {
  const { me, loading, signIn, signingIn } = useSession();
  if (loading) return <Skeleton className="h-40" />;
  if (!me) {
    return (
      <div className="mx-auto mt-16 max-w-md text-center">
        <h1 className="text-2xl font-semibold">
          Understand your portfolio before you sign
        </h1>
        <ol className="my-6 space-y-3 rounded-xl border border-line bg-panel p-5 text-left">
          <li>1. Connect on your chosen network.</li>
          <li>2. Track assets and set spending limits.</li>
          <li>3. Review a simulation before signing in your wallet.</li>
        </ol>
        <p className="mt-2 text-sm text-muted">
          Sign a message to prove you own the wallet (Sign-In With Ethereum).
          ASAM never asks for your private key and can&apos;t move funds without
          your signature on each transaction.
        </p>
        <Button className="mt-5" onClick={signIn} disabled={signingIn}>
          {signingIn ? "Check your wallet…" : "Connect wallet"}
        </Button>
      </div>
    );
  }
  return <>{children}</>;
}
