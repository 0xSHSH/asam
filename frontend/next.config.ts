import type { NextConfig } from "next";

// The browser only ever talks to this origin; /api is proxied to the Rust backend. That keeps the
// session cookie first-party (SameSite=Strict) and the backend's Origin/CSRF check meaningful.
const backend = process.env.BACKEND_URL ?? "http://127.0.0.1:8080";

const config: NextConfig = {
  turbopack: { root: process.cwd() },
  reactStrictMode: true,
  poweredByHeader: false,
  async rewrites() {
    return [{ source: "/api/:path*", destination: `${backend}/api/:path*` }];
  },
  async headers() {
    return [
      {
        source: "/(.*)",
        headers: [
          { key: "X-Content-Type-Options", value: "nosniff" },
          { key: "X-Frame-Options", value: "DENY" },
          { key: "Referrer-Policy", value: "same-origin" },
          { key: "Permissions-Policy", value: "camera=(), microphone=(), geolocation=()" },
        ],
      },
    ];
  },
};
export default config;
