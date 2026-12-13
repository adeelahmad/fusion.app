// A real MCP client, the official TypeScript SDK, connecting to Fusion's MCP server through OAuth (ADR-077) as a
// remote app (ChatGPT, Claude) does: the 401, protected-resource and authorization-server metadata, dynamic client
// registration, PKCE, the authorization page answered with the MCP token, the code exchanged, tools listed; then an
// access token gone bad is replaced with the refresh token, and the old refresh token is refused.
//
//   cargo run --release --example oauth_serve --manifest-path rust/mcp/Cargo.toml -- 18960 $HOME/scratch/oauth-home &
//   npm --prefix rust/tools/mcp_oauth_client ci && node rust/tools/mcp_oauth_client/client.mjs http://127.0.0.1:18960
//
// Exits 0 when every check passed, 1 otherwise. Invented data only: the server's home is a folder of its own.

import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import { UnauthorizedError } from "@modelcontextprotocol/sdk/client/auth.js";

const base = process.argv[2] ?? "http://127.0.0.1:18960";
const mcpUrl = new URL("/mcp", base);
const TOKEN = process.env.FUSION_MCP_TOKEN ?? "mcptok";
const REDIRECT = "http://localhost:6274/oauth/callback";

let failures = 0;
function check(ok, what) {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) failures++;
}

class Provider {
  constructor() {
    this.info = undefined;
    this.tok = undefined;
    this.verifier = undefined;
    this.code = undefined;
    this.iss = undefined;
  }
  get redirectUrl() { return REDIRECT; }
  get clientMetadata() {
    return { client_name: "SDK check", redirect_uris: [REDIRECT], grant_types: ["authorization_code", "refresh_token"],
             response_types: ["code"], token_endpoint_auth_method: "none" };
  }
  clientInformation() { return this.info; }
  saveClientInformation(i) { this.info = i; }
  tokens() { return this.tok; }
  saveTokens(t) { this.tok = t; }
  saveCodeVerifier(v) { this.verifier = v; }
  codeVerifier() { return this.verifier; }
  // the person's part: the page opens, they paste the MCP token and press Allow
  async redirectToAuthorization(url) {
    check(url.searchParams.get("code_challenge_method") === "S256", "authorization asks PKCE S256");
    check(url.searchParams.get("resource") === mcpUrl.href, `authorization names the resource (${url.searchParams.get("resource")})`);
    const page = await fetch(url, { redirect: "manual" });
    const html = await page.text();
    const m = html.match(/name="request" value="([^"]+)"/);
    check(page.status === 200 && !!m, `the authorization page shows (${page.status})`);
    if (!m) return;
    const r = await fetch(new URL("/oauth/authorize", base), {
      method: "POST", redirect: "manual",
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({ request: m[1], token: TOKEN, action: "allow" }),
    });
    const to = r.headers.get("location");
    check(r.status === 302 || r.status === 303, `Allow sends the browser back (${r.status})`);
    if (!to) return;
    const back = new URL(to);
    check(back.href.startsWith(REDIRECT), "back to the client's own redirect URI");
    this.code = back.searchParams.get("code");
    this.iss = back.searchParams.get("iss");
    check(!!this.code, "a code came back");
  }
}

async function connect(provider) {
  const client = new Client({ name: "sdk-check", version: "1" });
  const transport = new StreamableHTTPClientTransport(mcpUrl, { authProvider: provider });
  await client.connect(transport);
  return { client, transport };
}

const provider = new Provider();

// 1. no token: the SDK discovers everything from the 401 and sends the person to authorize
let first;
try {
  first = await connect(provider);
  check(false, "connected with no token");
} catch (e) {
  check(e instanceof UnauthorizedError, `unauthorized at first (${e?.constructor?.name}: ${e?.message})`);
}
check(!!provider.info?.client_id, "registered dynamically");
const asMeta = await (await fetch(new URL("/.well-known/oauth-authorization-server", base))).json();
check(provider.iss === asMeta.issuer, `iss on the redirect is the issuer (${provider.iss})`);

// 2. the code exchanged (PKCE verifier), then connected and the tools listed
if (provider.code) {
  const t = new StreamableHTTPClientTransport(mcpUrl, { authProvider: provider });
  await t.finishAuth(provider.code);
  check(provider.tok?.access_token?.startsWith("fmcp_at_"), "an access token");
  check(provider.tok?.refresh_token?.startsWith("fmcp_rt_"), "a refresh token");
  const { client } = await connect(provider);
  const tools = await client.listTools();
  check(tools.tools.length > 0, `tools listed with the token (${tools.tools.length}: ${tools.tools.slice(0, 4).map((t) => t.name).join(", ")}…)`);
  await client.close();

  // 3. the access token goes bad: the SDK refreshes and goes on; the old refresh token is then refused
  const oldRefresh = provider.tok.refresh_token;
  provider.tok = { ...provider.tok, access_token: "fmcp_at_not-a-real-one" };
  try {
    const again = await connect(provider);
    const t2 = await again.client.listTools();
    check(t2.tools.length > 0, "a bad access token is replaced by refreshing");
    await again.client.close();
  } catch (e) {
    check(false, `refreshing a bad access token (${e?.message})`);
  }
  check(provider.tok.refresh_token !== oldRefresh, "the refresh token was replaced at its use");
  const reuse = await fetch(new URL(asMeta.token_endpoint.replace(/^https?:\/\/[^/]+/, base)), {
    method: "POST", headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ grant_type: "refresh_token", refresh_token: oldRefresh, client_id: provider.info.client_id }),
  });
  check(reuse.status === 400, `an old refresh token used again is refused (${reuse.status})`);
}

console.log(failures ? `${failures} check(s) failed` : "all checks passed");
process.exit(failures ? 1 : 0);
