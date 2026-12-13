# Remote access: tunnel and mesh

Two ways to reach Fusion from elsewhere, both in **Settings**.

## MCP and remote access (Cloudflare tunnel)

Fusion's **MCP server** gives AI apps (Claude, ChatGPT, Cursor, VS Code…) read-only tools over your recordings. Turn
it on in **Settings › MCP and remote access**; it listens on this computer, and its token is shown there.

**Remote access** makes it reachable over HTTPS from anywhere:

- **Quick tunnel**: a random `https://….trycloudflare.com` address, no Cloudflare account needed. You start it there;
  it stops when you stop it or Fusion stops, and the address is new each time.
- **Your domain**: your own Cloudflare tunnel and hostname, kept connected while Fusion runs.

Only the MCP server is ever behind a tunnel, never the app itself. Anyone with the address and the token can read
your archive through it, so keep the token private (**New token** replaces it). ChatGPT and other apps that sign
in with OAuth: see [MCP sign-in](mcp-oauth.md).

![MCP and remote access](../screenshots/brochure/remote.jpg)

## Mesh

**Settings › Mesh** makes a private network for your phones, laptops and other Fusion machines, compatible with
Nebula: Fusion is its certificate authority. Add a device, scan its codes in Mobile Nebula, and revoke it in one
click if it's lost. Details: [mesh](mesh.md).

![Mesh](../screenshots/brochure/mesh.jpg)
