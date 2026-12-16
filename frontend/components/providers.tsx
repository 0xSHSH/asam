"use client";
import {
  QueryClient,
  QueryClientProvider,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { api, ApiError } from "@/lib/api";
import type { Me, Network } from "@/lib/types";
import {
  buildSiweMessage,
  personalSign,
  requestAccount,
  currentChainId,
} from "@/lib/wallet";

/* ---------- toasts ---------- */
type Toast = { id: number; kind: "ok" | "error" | "info"; text: string };
const ToastCtx = createContext<(kind: Toast["kind"], text: string) => void>(
  () => {},
);
export const useToast = () => useContext(ToastCtx);

/* ---------- session + network ---------- */
interface Session {
  me: Me | null;
  loading: boolean;
  signingIn: boolean;
  chainId: number | null;
  networks: Network[];
  setChainId: (id: number) => void;
  signIn: () => Promise<void>;
  signOut: () => Promise<void>;
}
const SessionCtx = createContext<Session | null>(null);
export function useSession(): Session {
  const s = useContext(SessionCtx);
  if (!s) throw new Error("useSession must be used inside <Providers>");
  return s;
}

function SessionProvider({ children }: { children: ReactNode }) {
  const qc = useQueryClient();
  const toast = useToast();
  const [signingIn, setSigningIn] = useState(false);
  const [chosen, setChosen] = useState<number | null>(null);

  const meQ = useQuery({
    queryKey: ["me"],
    queryFn: async () => {
      try {
        return await api<Me>("/auth/me");
      } catch (e) {
        if (e instanceof ApiError && e.status === 401) return null;
        throw e;
      }
    },
    retry: false,
    staleTime: 30_000,
  });
  const netsQ = useQuery({
    queryKey: ["networks"],
    queryFn: () => api<Network[]>("/networks"),
    staleTime: 300_000,
  });
  const networks = useMemo(
    () => (netsQ.data ?? []).filter((n) => n.enabled),
    [netsQ.data],
  );
  const chainId = chosen ?? networks[0]?.chain_id ?? null;

  const signIn = useCallback(async () => {
    setSigningIn(true);
    try {
      const address = await requestAccount();
      const wchain = await currentChainId();
      const n = await api<{ nonce: string; domain: string; uri: string }>(
        "/auth/nonce",
      );
      // The chain id in the message must be one the server supports; fall back to the selected network.
      const supported = networks.some((x) => x.chain_id === wchain)
        ? wchain
        : (chainId ?? wchain);
      const message = buildSiweMessage({
        domain: n.domain,
        uri: n.uri,
        address,
        chainId: supported,
        nonce: n.nonce,
      });
      const signature = await personalSign(address, message);
      await api<Me>("/auth/verify", {
        method: "POST",
        body: { message, signature },
      });
      await qc.invalidateQueries();
      toast("ok", "Signed in");
    } catch (e) {
      toast("error", e instanceof Error ? e.message : "Sign-in failed");
    } finally {
      setSigningIn(false);
    }
  }, [qc, toast, networks, chainId]);

  const signOut = useCallback(async () => {
    try {
      await api("/auth/logout", { method: "POST", body: {} });
    } catch {
      toast("error", "Could not revoke session. Please retry.");
      return;
    }
    qc.setQueryData(["me"], null);
    qc.clear();
    await qc.invalidateQueries();
  }, [qc, toast]);

  const value: Session = {
    me: meQ.data ?? null,
    loading: meQ.isLoading,
    signingIn,
    chainId,
    networks,
    setChainId: setChosen,
    signIn,
    signOut,
  };
  return <SessionCtx.Provider value={value}>{children}</SessionCtx.Provider>;
}

export function Providers({ children }: { children: ReactNode }) {
  const [qc] = useState(
    () =>
      new QueryClient({
        defaultOptions: { queries: { refetchOnWindowFocus: false, retry: 1 } },
      }),
  );
  const [toasts, setToasts] = useState<Toast[]>([]);
  const push = useCallback((kind: Toast["kind"], text: string) => {
    const id = Date.now() + Math.random();
    setToasts((t) => [...t.slice(-3), { id, kind, text }]);
    setTimeout(() => setToasts((t) => t.filter((x) => x.id !== id)), 6000);
  }, []);
  return (
    <QueryClientProvider client={qc}>
      <ToastCtx.Provider value={push}>
        <SessionProvider>{children}</SessionProvider>
        <div
          aria-live="polite"
          className="fixed right-4 bottom-4 z-[60] flex w-80 flex-col gap-2"
        >
          {toasts.map((t) => (
            <div
              key={t.id}
              role="status"
              className={`rounded-lg border p-3 text-sm shadow-lg ${t.kind === "error" ? "border-bad/50 bg-bad/15" : t.kind === "ok" ? "border-ok/50 bg-ok/15" : "border-line bg-panel"}`}
            >
              {t.text}
            </div>
          ))}
        </div>
      </ToastCtx.Provider>
    </QueryClientProvider>
  );
}
