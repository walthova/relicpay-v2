const path = require("path");
/** @type {import('next').NextConfig} */
const securityHeaders = [
  { key: "X-Frame-Options", value: "DENY" },
  { key: "X-Content-Type-Options", value: "nosniff" },
  { key: "Referrer-Policy", value: "strict-origin-when-cross-origin" },
  { key: "Permissions-Policy", value: "camera=(), microphone=(), geolocation=()" },
];

const nextConfig = {
  poweredByHeader: false,
  // The merchant page imports ../packages/checkout, so trace files from the
  // repo root. This also silences Next 15's multiple-lockfile warning.
  outputFileTracingRoot: path.join(__dirname, ".."),
  experimental: { externalDir: true },
  async headers() {
    return [{ source: "/:path*", headers: securityHeaders }];
  },
  webpack: (config) => {
    // The shared checkout SDK lives outside app/; pin its Solana deps to the
    // app's own copies so there is a single PublicKey class in the bundle.
    config.resolve.alias = {
      ...config.resolve.alias,
      "@solana/web3.js": path.join(__dirname, "node_modules/@solana/web3.js"),
      "@solana/spl-token": path.join(__dirname, "node_modules/@solana/spl-token"),
    };
    return config;
  },
};

module.exports = nextConfig;
