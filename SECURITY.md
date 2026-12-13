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
- The desktop app

Keys, tokens and private keys in tests are invented for the tests and grant nothing.
