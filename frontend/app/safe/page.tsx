"use client";
import { useState } from "react";
import { useMutation } from "@tanstack/react-query";
import { api } from "@/lib/api";
import { decimalToUnits, unitsToDecimal } from "@/lib/format";
import { ensureChain, getProvider } from "@/lib/wallet";
import { RequireSession } from "@/components/shell";
import { useSession } from "@/components/providers";
import { useTxFlow } from "@/components/tx-flow";
import { Button, Card, ErrorBox } from "@/components/ui";

interface Proposal {
  safe: string;
  chain_id: number;
  recipient: string;
  amount_wei: string;
  nonce: string;
  owners: string[];
  approved: string[];
  threshold: string;
  digest: string;
  data: string | null;
}
const zero = "0x" + "0".repeat(40);
function typed(p: Proposal) {
  const fields = (list: string[]) =>
    list.map((v) => {
      const [name, type] = v.split(" ");
      return { name, type };
    });
  return {
    primaryType: "SafeTx",
    domain: { chainId: p.chain_id, verifyingContract: p.safe },
    types: {
      EIP712Domain: fields(["chainId uint256", "verifyingContract address"]),
      SafeTx: fields([
        "to address",
        "value uint256",
        "data bytes",
        "operation uint8",
        "safeTxGas uint256",
        "baseGas uint256",
        "gasPrice uint256",
        "gasToken address",
        "refundReceiver address",
        "nonce uint256",
      ]),
    },
    message: {
      to: p.recipient,
      value: p.amount_wei,
      data: "0x",
      operation: 0,
      safeTxGas: "0",
      baseGas: "0",
      gasPrice: "0",
      gasToken: zero,
      refundReceiver: zero,
      nonce: p.nonce,
    },
  };
}
function Transfer({ chain }: { chain: number }) {
  const { me, networks } = useSession();
  const { start, dialog } = useTxFlow();
  const [recipient, setRecipient] = useState(""),
    [amount, setAmount] = useState(""),
    [consent, setConsent] = useState(false);
  const symbol = networks.find((n) => n.chain_id === chain)?.native_symbol;
  const task = useMutation({
    mutationFn: async (p: Proposal | null) => {
      const input = {
        chain_id: chain,
        recipient: recipient.trim(),
        amount_wei: decimalToUnits(amount, 18),
      };
      let signature;
      if (p) {
        await ensureChain(chain);
        signature = await getProvider().request({
          method: "eth_signTypedData_v4",
          params: [me?.address, JSON.stringify(typed(p))],
        });
      }
      return api<Proposal>("/safe/proposal", {
        method: "POST",
        body: { ...input, digest: p?.digest, signature },
      });
    },
    onSettled: () => setConsent(false),
  });
  const p = task.data;
  const reset = () => {
    task.reset();
    setConsent(false);
  };
  return (
    <div className="space-y-5">
      {dialog}
      <h1 className="text-2xl font-semibold">Safe transfers</h1>
      <Card title="Propose or retrieve a transfer">
        <p className="text-muted text-sm">
          Each owner enters the same recipient and amount on the same chain. The
          current Safe nonce identifies the proposal. Refresh to see new
          approvals.
        </p>
        <form
          className="flex flex-wrap gap-3 mt-4"
          onSubmit={(e) => {
            e.preventDefault();
            task.mutate(null);
          }}
        >
          <label>
            Recipient
            <input
              className="block p-2 border border-line rounded"
              placeholder="0x…"
              required
              pattern="0x[0-9a-fA-F]{40}"
              disabled={task.isPending}
              value={recipient}
              onChange={(e) => {
                reset();
                setRecipient(e.target.value);
              }}
            />
          </label>
          <label>
            Amount ({symbol})
            <input
              className="block p-2 border border-line rounded"
              required
              disabled={task.isPending}
              value={amount}
              onChange={(e) => {
                reset();
                setAmount(e.target.value);
              }}
            />
          </label>
          <Button className="self-end" type="submit" disabled={task.isPending}>
            {task.isPending
              ? "Checking…"
              : p
                ? "Refresh approvals"
                : "Review proposal"}
          </Button>
        </form>
      </Card>
      {task.error && <ErrorBox error={task.error} />}
      {p && (
        <Card
          title={
            "Approvals · " +
            p.approved.length +
            " of " +
            p.threshold +
            " required"
          }
        >
          <div className="space-y-3 break-all text-sm">
            <p>
              Chain {chain} · Safe {p.safe} · Nonce {p.nonce}
            </p>
            <p className="font-semibold">
              Send {unitsToDecimal(p.amount_wei, 18, 18)} {symbol} to{" "}
              {p.recipient}
            </p>
            <p>Proposal hash {p.digest}</p>
            {p.owners.map((o) => (
              <p key={o}>
                {p.approved.includes(o) ? "Approved" : "Waiting"} · {o}
              </p>
            ))}
            {p.data ? (
              <Button
                onClick={() =>
                  start({
                    to: p.safe,
                    data: p.data!,
                    chain_id: chain,
                    label: "Execute Safe native transfer",
                    review: {
                      recipient: p.recipient,
                      amount: p.amount_wei,
                      token: symbol ?? "Native",
                      method: "execTransaction",
                      result:
                        "Send funds from the Safe. Your connected wallet pays gas.",
                    },
                  })
                }
              >
                Simulate execution
              </Button>
            ) : (
              !p.approved.some(
                (o) => o.toLowerCase() === me?.address.toLowerCase(),
              ) && (
                <>
                  <p className="text-warn">
                    This signature authorizes spending. Once the threshold is
                    reached anyone with the signatures can execute. Local expiry
                    or pause cannot cancel a shared signature.
                  </p>
                  <label className="flex gap-2">
                    <input
                      type="checkbox"
                      checked={consent}
                      onChange={(e) => setConsent(e.target.checked)}
                    />
                    I verified the Safe, network, amount, recipient and nonce.
                  </label>
                  <Button
                    disabled={!consent || task.isPending}
                    onClick={() => task.mutate(p)}
                  >
                    Sign Safe approval
                  </Button>
                </>
              )
            )}
          </div>
        </Card>
      )}
    </div>
  );
}
function SafePage() {
  const { chainId, me } = useSession();
  return chainId ? (
    <Transfer key={chainId + String(me?.address)} chain={chainId} />
  ) : null;
}
export default function Page() {
  return (
    <RequireSession>
      <SafePage />
    </RequireSession>
  );
}
