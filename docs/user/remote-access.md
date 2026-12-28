# Remote access: tunnel and mesh

Two ways to reach Fusion from elsewhere, both in **Settings**.

## Open Fusion from anywhere (Cloudflare tunnel)

The whole app on your phone or another computer, at an https address, behind a sign-in page. Off until you turn it
on, and it can't be turned on without a way to sign in.

![Fusion in a phone's browser: home, search and capture](../screenshots/brochure/phoneweb.jpg)

**The quick way, about a minute.** In **Settings › MCP and remote access**, under **Open Fusion from anywhere**:

1. Turn on **Open Fusion to the internet, with a sign-in**.
2. Type a username and a password (at least 12 characters), or press **Make one for me** and keep it in your password
   manager.
3. Press **Save the sign-in**, then **Get an address**.
4. Open the address on the other device and sign in.

That address is a free quick tunnel's (`https://….trycloudflare.com`), new each time it starts, and Cloudflare means
it for trying things out: live progress may arrive late, or only after a reload. For an address that stays, set up
**Your domain** below.

**Sign in with an account you have already.** With your own domain, you can sign in with Google, GitHub, or any
OpenID Connect provider (Microsoft, Okta, Keycloak, Cloudflare Access and others) instead of a password, or beside
it. The settings show the short steps for each: make an OAuth client there, give it the redirect address shown
(`https://your-hostname/signin/callback`), and paste its client ID and secret in Fusion. Then list the e-mail addresses that
may come in; everyone else is turned away. The provider must have verified the address. If your account has none, the
page that turns you away shows an account id (such as `github:123`) to add instead. A quick tunnel can't use this,
because the provider must know the address beforehand.

**Good to know:**

- Whoever signs in can do what you can do in Fusion, except change who may sign in, the tunnel and the MCP token:
  those change only on the computer Fusion runs on.
- **Signed in** lists every browser, with **Sign out** for each. A sign-in ends after 30 days, or 7 days without
  use, and any change to the password, the provider or the list ends them all.
- Ten wrong passwords in ten minutes stop more tries from that place for ten minutes.
- Cloudflare carries the traffic and can technically see it. For a private route with nobody between, use the
  [mesh](#mesh).
- Through the tunnel, public recordings and IIIF links need the sign-in too.

## MCP and remote access (Cloudflare tunnel)

Fusion's **MCP server** gives AI apps (Claude, ChatGPT, Cursor, VS Code…) read-only tools over your recordings. Turn
it on in **Settings › MCP and remote access**; it listens on this computer, and its token is shown there.

**Remote access** makes it reachable over HTTPS from anywhere:

- **Quick tunnel**: a random `https://….trycloudflare.com` address, no Cloudflare account needed. You start it there;
  it stops when you stop it or Fusion stops, and the address is new each time.
- **Your domain**: your own Cloudflare tunnel and hostname, kept connected while Fusion runs.

The tunnel carries the MCP server, your webhooks and the few calls a [paired iPhone or iPad](iphone.md) makes, and
Fusion itself only when you open it as above. Anyone with the address and the token can read
your archive through it, so keep the token private (**New token** replaces it). ChatGPT and other apps that sign
in with OAuth: see [MCP sign-in](mcp-oauth.md).

![MCP and remote access](../screenshots/brochure/remote.jpg)

## Mesh

**Settings › Mesh** makes a private network for your phones, laptops and other Fusion machines, compatible with
Nebula: Fusion is its certificate authority. Add a device, scan its codes in Mobile Nebula, and revoke it in one
click if it's lost. Details: [mesh](mesh.md).

![Mesh](../screenshots/brochure/mesh.jpg)
