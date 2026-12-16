import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { Button, ConfirmDialog, Empty, EnvBadge, ErrorBox, RiskBadge, StatusPill } from "@/components/ui";

describe("environment and status labelling", () => {
  it.each(["TESTNET", "LIVE MAINNET", "SIMULATION"] as const)("shows %s unambiguously", (env) => {
    render(<EnvBadge env={env} />);
    expect(screen.getByTestId("env-badge")).toHaveTextContent(env);
  });
  it("never calls a prepared or submitted transaction 'confirmed'", () => {
    const { rerender } = render(<StatusPill status="prepared" />);
    expect(screen.getByText(/not sent/i)).toBeInTheDocument();
    rerender(<StatusPill status="submitted" />);
    expect(screen.getByText(/pending/i)).toBeInTheDocument();
    expect(screen.queryByText(/^Confirmed$/)).toBeNull();
    rerender(<StatusPill status="confirmed" />);
    expect(screen.getByText("Confirmed")).toBeInTheDocument();
    rerender(<StatusPill status="reverted" />);
    expect(screen.getByText(/Failed/)).toBeInTheDocument();
  });
  it("renders risk level text, not just colour", () => {
    render(<RiskBadge level="high" score={61} />);
    expect(screen.getByText(/high risk · 61/i)).toBeInTheDocument();
  });
});

describe("feedback states", () => {
  it("error box is an alert and offers retry", async () => {
    const retry = vi.fn();
    render(<ErrorBox error={new Error("Cannot reach the ASAM server")} retry={retry} />);
    expect(screen.getByRole("alert")).toHaveTextContent("Cannot reach the ASAM server");
    await userEvent.click(screen.getByText("Try again"));
    expect(retry).toHaveBeenCalled();
  });
  it("empty state explains what to do", () => {
    render(<Empty title="No transactions yet" hint="Prepare one" />);
    expect(screen.getByText("Prepare one")).toBeInTheDocument();
  });
  it("disabled button cannot be clicked", async () => {
    const onClick = vi.fn();
    render(<Button disabled onClick={onClick}>Go</Button>);
    await userEvent.click(screen.getByText("Go"));
    expect(onClick).not.toHaveBeenCalled();
  });
});

describe("confirmation dialog", () => {
  it("is a modal dialog, closes on Escape, and exposes both actions", async () => {
    const cancel = vi.fn(), ok = vi.fn();
    render(<ConfirmDialog title="Review before signing" onCancel={cancel} footer={<><Button onClick={cancel}>Cancel</Button><Button onClick={ok}>Sign in wallet</Button></>}><p>details</p></ConfirmDialog>);
    const dlg = screen.getByRole("dialog", { name: "Review before signing" });
    expect(dlg).toHaveAttribute("aria-modal", "true");
    await userEvent.click(screen.getByText("Sign in wallet"));
    expect(ok).toHaveBeenCalledOnce();
    dlg.focus();
    await userEvent.keyboard("{Escape}");
    expect(cancel).toHaveBeenCalled();
  });
});
