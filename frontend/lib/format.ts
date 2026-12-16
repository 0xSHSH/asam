/** Display helpers. They operate on decimal strings and never convert money through floats for arithmetic. */

export function formatUsd(v: string | null | undefined): string {
  if (v == null) return "—";
  const [int, frac = ""] = v.split(".");
  const neg = int.startsWith("-");
  const digits = neg ? int.slice(1) : int;
  const grouped = digits.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  const cents = (frac + "00").slice(0, 2);
  return `${neg ? "-" : ""}$${grouped}.${cents}`;
}

export function formatCompactUsd(v: string): string {
  return formatUsd(v);
}

export function formatPct(v: string | null | undefined, dp = 2): string {
  if (!v || !/^-?\d+(\.\d+)?$/.test(v)) return "—";
  const [whole, fraction = ""] = v.replace(/^-/, "").split(".");
  const scale = 10n ** BigInt(dp);
  const rounded =
    BigInt(whole) * scale +
    BigInt(fraction.padEnd(dp, "0").slice(0, dp) || "0") +
    ((fraction[dp] ?? "0") >= "5" ? 1n : 0n);
  return (
    (v.startsWith("-") && rounded ? "-" : "") +
    String(rounded / scale) +
    (dp ? "." + String(rounded % scale).padStart(dp, "0") : "") +
    "%"
  );
}

/** Chart coordinates are integer cents. Hide charts outside JS's safe integer range. */
export function chartCents(v: string | null): number | null {
  if (v == null) return null;
  const cents = BigInt(decimalToUnits(v, 2));
  return cents <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(cents) : null;
}
export function centsLabel(cents: unknown): string {
  return formatUsd(unitsToDecimal(String(cents), 2, 2));
}

/** Convert a base-unit integer string to a decimal string using BigInt (exact). */
export function unitsToDecimal(
  raw: string,
  decimals: number,
  maxDp = 6,
): string {
  if (!/^\d+$/.test(raw)) return "—";
  const s = raw.padStart(decimals + 1, "0");
  const int = s.slice(0, s.length - decimals);
  let frac = s
    .slice(s.length - decimals)
    .slice(0, maxDp)
    .replace(/0+$/, "");
  return frac ? `${int}.${frac}` : int;
}

/** Parse a decimal string like "0.1" into base units (BigInt string). Throws on bad input. */
export function decimalToUnits(input: string, decimals: number): string {
  const t = input.trim();
  if (!/^\d+(\.\d+)?$/.test(t)) throw new Error("Enter a positive number");
  const [i, f = ""] = t.split(".");
  if (f.length > decimals)
    throw new Error(`At most ${decimals} decimal places`);
  return (
    BigInt(i) * 10n ** BigInt(decimals) +
    BigInt((f + "0".repeat(decimals)).slice(0, decimals) || "0")
  ).toString();
}

export const shortAddr = (a: string) =>
  a.length > 12 ? `${a.slice(0, 6)}…${a.slice(-4)}` : a;

export function timeAgo(iso: string, now = Date.now()): string {
  const s = Math.max(0, Math.round((now - new Date(iso).getTime()) / 1000));
  if (s < 60) return `${s}s ago`;
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86400)}d ago`;
}
