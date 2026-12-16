import { describe, expect, it } from "vitest";
import { decimalToUnits, formatPct, formatUsd, shortAddr, timeAgo, unitsToDecimal } from "@/lib/format";

describe("money formatting is exact (no float rounding)", () => {
  it("formats USD from decimal strings", () => {
    expect(formatUsd("1234567.8")).toBe("$1,234,567.80");
    expect(formatUsd("0.1")).toBe("$0.10");
    expect(formatUsd("5000")).toBe("$5,000.00");
    expect(formatUsd("-12.345")).toBe("-$12.34");
    expect(formatUsd(null)).toBe("—");
  });
  it("converts base units without precision loss", () => {
    expect(unitsToDecimal("1500000000000000000", 18)).toBe("1.5");
    expect(unitsToDecimal("1", 18, 18)).toBe("0.000000000000000001");
    expect(unitsToDecimal("123456789012345678901234567890", 18)).toBe("123456789012.345678");
    expect(unitsToDecimal("abc", 18)).toBe("—");
  });
  it("parses user input to base units exactly", () => {
    expect(decimalToUnits("0.1", 18)).toBe("100000000000000000");
    expect(decimalToUnits("1", 6)).toBe("1000000");
    expect(decimalToUnits("123456789.123456789", 18)).toBe("123456789123456789000000000");
  });
  it("rejects bad input", () => {
    expect(() => decimalToUnits("1e18", 18)).toThrow();
    expect(() => decimalToUnits("-1", 18)).toThrow();
    expect(() => decimalToUnits("", 18)).toThrow();
    expect(() => decimalToUnits("0.1234567", 6)).toThrow(/decimal places/);
  });
  it("misc helpers", () => {
    expect(formatPct("4.5")).toBe("4.50%");
    expect(formatPct(undefined)).toBe("—");
    expect(shortAddr("0x1234567890123456789012345678901234567890")).toBe("0x1234…7890");
    expect(timeAgo("2026-01-01T00:00:00Z", Date.parse("2026-01-01T00:02:30Z"))).toBe("2m ago");
  });
});
it("rounds decimal percentages without converting through binary floats",()=>{
 expect(formatPct("1.005")).toBe("1.01%");
 expect(formatPct("-9007199254740993.225")).toBe("-9007199254740993.23%");
});
