import { afterEach, describe, expect, it, vi } from "vitest";
import { api, ApiError } from "@/lib/api";

const mockFetch = (res: { status?: number; body?: string }) =>
  vi.stubGlobal("fetch", vi.fn(async () => ({ ok: (res.status ?? 200) < 400, status: res.status ?? 200, text: async () => res.body ?? "" }) as unknown as Response));
afterEach(() => vi.unstubAllGlobals());

describe("api client", () => {
  it("parses JSON and sends credentials + JSON body", async () => {
    mockFetch({ status: 200, body: '{"ok":true}' });
    await expect(api("/x", { method: "POST", body: { a: 1 } })).resolves.toEqual({ ok: true });
    const [url, init] = (fetch as unknown as ReturnType<typeof vi.fn>).mock.calls[0];
    expect(url).toBe("/api/x");
    expect(init).toMatchObject({ method: "POST", credentials: "same-origin", body: '{"a":1}' });
  });
  it("surfaces the server's safe error message", async () => {
    mockFetch({ status: 403, body: '{"error":{"code":"forbidden","message":"emergency pause is active"}}' });
    await expect(api("/x")).rejects.toMatchObject({ status: 403, code: "forbidden", message: "emergency pause is active" });
  });
  it("keeps the body of a 422 so the UI can show why it was blocked", async () => {
    mockFetch({ status: 422, body: '{"blocked":true,"risk":{"blocking":["x"]}}' });
    const e = await api("/x").catch((x) => x);
    expect(e).toBeInstanceOf(ApiError);
    expect((e as ApiError).body).toMatchObject({ blocked: true });
  });
  it("handles 204 and non-JSON error pages", async () => {
    mockFetch({ status: 204 });
    await expect(api("/x")).resolves.toBeUndefined();
    mockFetch({ status: 502, body: "<html>bad gateway</html>" });
    await expect(api("/x")).rejects.toMatchObject({ status: 502, code: "http_502" });
  });
  it("reports an unreachable backend plainly", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => { throw new TypeError("fetch failed"); }));
    await expect(api("/x")).rejects.toMatchObject({ code: "network", message: expect.stringContaining("Cannot reach") });
  });
});
