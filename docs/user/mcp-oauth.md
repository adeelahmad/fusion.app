# Connecting ChatGPT and other apps to Fusion (OAuth)

Fusion's MCP server lets AI apps search and read your archive, and, if you allow it, make datasets. Apps you run yourself
(Claude Code, Cursor, VS Code) can be given the MCP token. Apps on the web, such as ChatGPT, can't take a token:
they sign in with OAuth. Fusion is its own sign-in server for this, inside the app: no account anywhere else.

## Connect ChatGPT

1. In Fusion, open **Settings › MCP and remote access**, turn on the MCP server, and turn on **Remote access**
   (a quick tunnel, or your own domain). ChatGPT is on the web, so it needs the tunnel's https address.
2. Copy the endpoint shown under **Connecting a client** (for example `https://mcp.example.com/mcp`).
3. In ChatGPT, add it as an MCP server (a connector or app) and choose OAuth. ChatGPT finds everything else by
   itself.
4. ChatGPT opens a Fusion page that says who asks. Either:
   - press **Allow** on the request that appears in Fusion's **Settings › MCP and remote access** (the page then
     goes on by itself; if it doesn't, press **Continue** on it), or
   - paste your MCP token on that page and press **Allow**.
5. Until the page goes on, Settings says that ChatGPT is allowed and not connected yet. Then it's connected. It appears under **Apps signed in with OAuth**, with when it was last used.

Other apps that sign in with OAuth (MCP Inspector, Claude's custom connectors, Cursor) connect the same way.

## Disconnect

Press **Disconnect** next to the app in **Settings › MCP and remote access**. Its tokens stop working at once; to use
it again, connect it again. Making a new MCP token doesn't disconnect OAuth apps.

## What an app gets

- Fusion's tools that read (the scope `fusion.read`).
- If it asked for the scope `fusion.datasets`, and you allowed it, the tools that make datasets too. The Allow page
  and Settings › MCP say so, and each app in the list says "can make datasets" or "reads only". Every example it
  adds or changes waits for your review on the Datasets page. A refresh never widens what you allowed.
- If it asked for the scope `fusion.actions` and you allowed it, or you turned on **Can do things in Fusion** beside
  it, the tools that do things. Risky steps still wait for your yes: see
  [Letting an assistant do things](mcp.md#letting-an-assistant-do-things). Turning it off holds from the app's next call.
- An access token for one hour, renewed with a refresh token. A refresh token works once and lasts 30 days from its
  last use; an app that stays away longer connects again. If an old refresh token is ever used again (a sign that it
  was copied), Fusion disconnects that app.
- Tokens work only at the address they were given for: a token from the tunnel doesn't work on this computer's
  address, and a quick tunnel's new address each start means connecting again. Your own domain keeps its address.

## Where it's kept

`mcp-oauth.json` in Fusion's home (readable by you only) keeps the apps that registered and your connections, with
the SHA-256 of each token, never the tokens themselves. Waiting requests and sign-in codes live in memory only.

## For developers

| What | Where |
|---|---|
| Protected resource metadata (RFC 9728) | `/.well-known/oauth-protected-resource` and `/.well-known/oauth-protected-resource/mcp` |
| Authorization server metadata (RFC 8414) | `/.well-known/oauth-authorization-server` (also `/.well-known/openid-configuration`) |
| Dynamic client registration (RFC 7591) | `POST /oauth/register` (public clients, `token_endpoint_auth_method` `none`) |
| Client ID Metadata Documents | an `https://` client id, fetched once an hour (ChatGPT's `https://chatgpt.com/oauth/client.json`) |
| Authorization | `GET /oauth/authorize` (code with PKCE S256 only; `iss` in every answer, RFC 9207) |
| Token | `POST /oauth/token` (`authorization_code`, `refresh_token`; `resource`, RFC 8707, checked) |
| Revocation (RFC 7009) | `POST /oauth/revoke` |

The issuer is the address the request came to: `https://<tunnel hostname>` through a tunnel, `http://127.0.0.1:<port>`
on this computer. A request to `/mcp` without a token gets `401` with
`WWW-Authenticate: Bearer realm="Fusion", resource_metadata="<issuer>/.well-known/oauth-protected-resource/mcp",
scope="fusion.read"`. Every tool lists `_meta.securitySchemes` `[{"type": "oauth2", "scopes": ["fusion.read"]}]`;
the six that make datasets list `["fusion.read", "fusion.datasets"]`, and the five that do things
`["fusion.read", "fusion.actions"]`. `scopes_supported` is all three. An authorization
request without `scope` gets `fusion.read`; one asking for `fusion.datasets` or `fusion.actions` gets it too once
allowed; any other scope (but OpenID's `openid`, `profile`, `email`, `offline_access`, left out) is `invalid_scope`. `tools/list`
leaves out the dataset-making tools for a connection without `fusion.datasets` and the tools that do things for one
without `fusion.actions`, and calling one answers an error.
Agents on this computer answer requests and disconnect apps through the app's API: `GET /api/mcp` (`oauth.requests`,
`oauth.apps`), `POST /api/mcp/oauth/answer {"request": id, "allow": true}`, `POST /api/mcp/oauth/act {"id": id, "on": true}`, `POST /api/mcp/oauth/disconnect {"id": id}`.

Not done yet: ChatGPT's mTLS client certificate isn't checked (any OAuth client the owner allows may connect), and
`private_key_jwt` client authentication isn't offered (ChatGPT then uses `none` with PKCE). See ADR-077.
