# Security

Fusion keeps people's recordings, pictures, documents and email on their own computer, so security reports matter.

## Reporting a problem

Please don't open a public issue for a security problem. Use GitHub's private reporting instead: **Security ›
Report a vulnerability** on this repository. Say what you found, how to reproduce it, and what it affects. You'll
get a reply within a week.

## What's in scope

- The `fusion` server, its web app and API, the MCP server and its OAuth sign-in
- The sandbox (microVMs) and the WebAssembly plugin host
- Secrets handling (the OS keychain), backups, the mesh (Nebula) and the Cloudflare tunnel
- The desktop app, and the iPhone, iPad and Watch app
- What Ask and the assistant may do, and what they must never reach
- Encryption of databases, stores and phone calls

Keys, tokens and private keys in tests are invented for the tests and grant nothing.

## What we've checked

- [PRIVACY.md](PRIVACY.md): what Fusion keeps, what can leave your computer, what is opt-in.
- [docs/network.md](docs/network.md): every connection Fusion can make.
- [docs/threat-model.md](docs/threat-model.md): what we defend, from whom, and the known gaps.
- [docs/security/scan.md](docs/security/scan.md): the latest secret, advisory and licence scan (`scripts/scan.sh`;
  CI runs it weekly and on every pull request).

Fusion 0.6.0 is a public alpha and has had no external security audit.
