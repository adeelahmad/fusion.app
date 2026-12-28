# 4. Adversaries

**Hostile web pages, content and plugins are in scope; someone already acting as you is not.**

**What:** Who might attack Fusion, what each can and cannot do, and what they want.

**Where:** Section 4 of the [threat model](../../threat-model.md). Every actor assumes the deployment in
[scope](scope.md): one user, their own computer, default settings unless the row says otherwise.

**Why:** A report's attacker must match a row here. A finding that needs a capability listed as excluded is out of
scope.

**How:** Find the row that matches the attacker, then check the [entry point](entry-points.md) they would use.

| Adversary | Example | In scope? |
|---|---|---|
| A web page in your browser | A site that tries to call `http://127.0.0.1:8765` (CSRF, DNS rebinding) | Yes |
| Someone on your network | A laptop on the same Wi-Fi reaching Fusion's port | Yes |
| Hostile content | A PDF, email, picture or web page Fusion reads, crafted to exploit a parser or to inject instructions into an AI model (prompt injection) | Yes |
| A plugin or workflow you install | A plugin that wants to read your files or send data out | Yes |
| A model that acts for you | Ask or the assistant, wrong or steered by text it read, tries to delete, send or spend | Yes, within the mode you picked |
| An AI app you connected | An MCP client with your Allow that reads more than you expected, or writes bad examples | Partly: it reads what its scope covers; what it writes waits for you |
| Someone on the internet | A caller at the tunnel's address, a webhook URL, or a stranger messaging your bot | Yes, when you turned those on |
| A linked node, rented machine, phone or mesh device | A machine of yours that was compromised, a lost phone, or a revoked device | Yes, within what linking gave it |
| Someone with your disk, not your session | A stolen computer, a copied home folder, the service that keeps your default store | Yes, for what you locked; the rest relies on disk encryption |
| A cloud service you chose | An AI provider or tunnel provider seeing what you send it | Partly: it sees what you sent |
| Supply chain | A compromised dependency, model file or downloaded tool | Yes |
| Someone with your unlocked computer | They are you, as far as the OS is concerned. Use disk encryption and a screen lock | No |

<details markdown="1">
<summary>In scope: the browser and the network (1 minute)</summary>

| Actor | Holds | Cannot | Wants |
|---|---|---|---|
| Web page | Any request the browser lets a page send to `127.0.0.1`, including simple cross-site forms; DNS names it controls | Read `web.token`; set custom headers cross-site without a CORS allow; make the browser send a `SameSite=Strict` cookie cross-site | Read or change the archive, start runs, read secrets |
| Network neighbour | TCP and UDP to your computer's addresses | Reach `127.0.0.1` ports; get past Noise or Nebula without keys you made | The same, from outside |

</details>

<details markdown="1">
<summary>In scope: content, code and remote callers (1 minute)</summary>

| Actor | Holds | Cannot | Wants |
|---|---|---|---|
| Content author | The bytes of a file, email or page Fusion reads; text a model will see | Choose which tools a task has; run code outside a sandbox | Crash or exploit a parser; make a model leak, act or lie |
| Plugin author | Code you installed and the permissions you approved | Reach folders other than its own, hosts it didn't declare, or secrets not in its own settings (WebAssembly); run programs you didn't allow | Read the archive or keys; send data out |
| Internet caller via the tunnel | HTTP to the MCP server's tunnel hostname | Reach the API or web app without signing in (and not at all unless you opened it, ADR-140); call tools without a token you allowed | Read the archive through MCP; start runs |
| Webhook caller | The hook's URL | Act without its token | Start or resume runs |
| Steered model | The actions Ask and the assistant have, under the mode you picked | Reach keys, sign-in, budgets, approvals, code approvals, the clipboard history, the recorder, encryption, sync, phones or its own mode; run what the mode doesn't allow without your yes | Delete, send, spend; hide what it did |
| Marketplace author | A workflow or plugin in a registry you use | Turn a workflow on, or get hosts, programs or hooks you didn't approve | The same as a plugin author |
| Telegram stranger | Messages and button presses to your bot | Be treated as the owner without a valid pairing code | Ask questions, answer approvals |

</details>

<details markdown="1">
<summary>In scope within limits: your machines and devices (1 minute)</summary>

| Actor | Holds | Cannot | Wants |
|---|---|---|---|
| Compromised linked node | Its Noise key; requests over the node link | Get its key re-signed after you revoke it on the mesh; renew or remove another node's membership unless it is the hub that node joined through; run sandboxes on a node that turned serving off | Read synced data; run code on your other machines |
| Compromised rented machine | The sandboxes and steps it was given, the files that go with them, its own key | Read the archive or the catalogue; send steps to other machines; stay after it stops | Read what it was handed |
| Lost phone | Its token and lock key, in its keychain; what it kept of the library you opened on it | Act after Unpair; change settings, sign-in, workflows or plugins | Read the library while it's paired |
| Compromised mesh device | Its certificate; the web app, API and node ports at 10.73.0.1 | Act without the token; stay after revocation; spoof another device's mesh address | The same as a local browser with the token |

</details>

<details markdown="1">
<summary>Out of scope (1 minute)</summary>

| Actor | Why |
|---|---|
| Someone with your unlocked computer, or a program running as you | They can read your files, the token file and, once unlocked, the OS secret store |
| A cloud provider's own misuse of data you sent | Governed by that provider's terms; Fusion only limits what it sends |
| A malicious OS, hypervisor or hardware | Fusion relies on them |
| Someone who can write to Fusion's home folder | They can replace the binary's compiled Python runtime and much else; ADR-040 treats that folder as Fusion's own |

</details>

## Next

- [5. What Fusion provides](provided-properties.md)
- [3. Entry points](entry-points.md)
