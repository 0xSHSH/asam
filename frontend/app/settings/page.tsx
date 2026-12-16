"use client";
import Link from "next/link";
import { useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { RequireSession } from "@/components/shell";
import { Card, Button, ErrorBox } from "@/components/ui";
import { useSession } from "@/components/providers";
import { api } from "@/lib/api";

interface Alert {
  id: string;
  kind: string;
  subject: string;
  created_at: string;
  read: boolean;
}
function Settings() {
  const { me, signOut } = useSession();
  const cache = useQueryClient();
  const alerts = useQuery({
    queryKey: ["alerts"],
    queryFn: () => api<Alert[]>("/alerts"),
  });
  const read = useMutation({
    mutationFn: (id: string) =>
      api("/alerts/" + id + "/read", { method: "POST" }),
    onSuccess: () => cache.invalidateQueries({ queryKey: ["alerts"] }),
  });
  return (
    <div className="space-y-5">
      <h1 className="text-2xl font-semibold">Settings & alerts</h1>
      <Card title="Signed-in wallet">
        <div className="flex flex-wrap items-center gap-4">
          <code className="break-all">{me?.address}</code>
          <Button variant="ghost" onClick={signOut}>
            Sign out
          </Button>
        </div>
        <Link className="text-brand underline" href="/strategy">
          Change risk limits and emergency pause
        </Link>
      </Card>
      <Card title="Alerts">
        <p className="text-sm text-muted">
          Risk scores of 50 or more, single assets over 50%, failed
          transactions, bridges pending over 30 minutes, hour-old
          recommendations and balance changes.
        </p>
        {alerts.error && <ErrorBox error={alerts.error} />}
        {read.error && <ErrorBox error={read.error} />}
        {alerts.data?.length === 0 && <p className="mt-4">No alerts yet.</p>}
        {alerts.data?.map((a) => (
          <div
            key={a.id}
            className="mt-3 flex items-center justify-between gap-4 border-t border-line pt-3"
          >
            <div className="break-all">
              <strong className={a.read ? "text-muted" : "text-brand"}>
                {a.kind.replaceAll("_", " ")}
              </strong>
              <p>{a.subject}</p>
              <small>{new Date(a.created_at).toLocaleString()}</small>
            </div>
            {!a.read && (
              <Button variant="ghost" onClick={() => read.mutate(a.id)}>
                Mark read
              </Button>
            )}
          </div>
        ))}
      </Card>
    </div>
  );
}
export default function Page() {
  return (
    <RequireSession>
      <Settings />
    </RequireSession>
  );
}
