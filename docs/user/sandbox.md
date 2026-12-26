# The sandbox

Some of Fusion's tools run programs: the Ask chat's shell, the *Run a command* node (`exec.cli`), the AI agent's
shell (`agent.run`), Label Studio for labelling and OpenRefine for cleaning datasets. Fusion runs each of them in a
small Linux virtual machine (a microVM, through [microsandbox](https://github.com/microsandbox/microsandbox)) so they
see only the folders you gave them and, for the chat's shell and commands, have no network.

![The Sandboxes page](../screenshots/brochure/sandboxes.jpg)

## Is it on?

- On an Apple silicon Mac, `make` (and `make desktop`, `make install`) builds Fusion with the sandbox.
- The Linux release (`fusion-Linux-X64.tar.gz`) has it too: it needs KVM (`ls -l /dev/kvm`; if it isn't yours,
  `sudo usermod -aG kvm $USER`, then log out and back in). Building from source elsewhere, it is off by default:
  `make FEATURES=sandbox` turns it on on a Linux computer with KVM. Intel Macs can't run it.
- `make FEATURES=` builds without it.

Check it with:

```sh
fusion sandbox check     # or: make sandbox
```

It boots the microVM once (Alpine Linux, no network) and prints `The sandbox works`. The first check sets up the
sandbox's runtime under `~/.microsandbox` and fetches the Alpine image (a few MB), so it takes longer.

## What it needs

- The runtime (`msb` and `libkrunfw`) is fetched when Fusion is built, into `~/.microsandbox`.
- Each tool's image is fetched the first time that tool runs: Alpine for the shell and commands (small), a Java
  runtime for OpenRefine, and Label Studio's image (355 MB to download, about 1.5 GB unpacked). With the shell
  and OpenRefine fetched, `~/.microsandbox` was about 420 MB on a Mac. Keep space free for them.
- Each VM takes 512 MB to 2 GB of memory while it runs, within Fusion's memory limit (Settings › Memory).

When a build has no sandbox, these tools say so and the rest of Fusion works as before.

## The Sandboxes page

**Sandboxes** in the menu (under Storage) shows the VMs and what they take, laid out as a container app does it.

- **Sandboxes:** every VM, running or stopped, with:
  - what started it: an Ask chat's shell (links to the chat), a workflow's command or agent (links to the run and
    the file), or a tool (Label Studio, OpenRefine, speech fine-tuning). VMs Fusion didn't start, such as your own
    `msb` ones, show as *Not Fusion*;
  - its image, CPUs and memory size, and while it runs its CPU use, memory in use and uptime; else when it was last
    used;
  - the disk it takes;
  - buttons to stop, start, restart, read its logs (what its commands printed) and remove it. Removing a running VM
    stops it first. Label Studio and OpenRefine start from their own pages (Datasets), so their start and restart
    buttons are off here; stopping them here is the same as stopping them there.
- **Images:** each image pulled, its size, when a VM last used it and whether one uses it now. Pull one by name
  (`alpine:3.22`, `ghcr.io/owner/name:tag`) or remove one no VM uses.
- **Disk:** how much the images, VMs, snapshots and volumes take, how much is free on that disk, and **Clean up**.

**Clean up** (also at the top of the page) removes Fusion's stopped VMs and every image no VM uses. Nothing of yours
goes: your files are only ever mounted into a VM, never copied in. A removed VM or image comes back by itself the
next time it's needed (an image is fetched again, so the first run after a clean-up is slower).

Two things keep the disk from filling by itself:

- A *Run a command* node's VM is removed as soon as its command ends (its output is already in Fusion).
- **Remove stopped sandboxes by themselves** (Disk tab, default *After 3 days*): every hour, Fusion's own stopped
  VMs that haven't been used for that long are removed. *Never* turns it off. A chat's VM removed this way loses only
  what its commands wrote outside your folders; your folders are untouched. Kept in `<home>/sandboxes.json`
  (`{"keep_days": 3}`); `GET`/`PUT /api/sandboxes/settings` for agents.

The page refreshes every 3 seconds while a VM runs or an image is being pulled.

### From the command line, and for agents

```sh
fusion sandbox ls                # the VMs: status, who started it, CPU, memory, disk
fusion sandbox logs <name> [N]   # the last N entries its commands printed (200)
fusion sandbox stop|start|restart|rm <name>
fusion sandbox images            # the images, their size, whether one is in use
fusion sandbox pull <image>      # fetch an image now
fusion sandbox rmi <image> [--force]
fusion sandbox prune             # what Clean up does
fusion sandbox df                # disk use and what's free
```

Add `--json` for the same answers as the API. The API (signed in, as every route):

| Route | What |
|---|---|
| `GET /api/sandboxes` | `{available, sandboxes, images, disk, pulls}` |
| `GET /api/sandboxes/{name}/logs?tail=N` | `{entries: [{at, source, text}]}` |
| `POST /api/sandboxes/{name}/stop`, `/start`, `/restart` | the VM as it is after |
| `DELETE /api/sandboxes/{name}` | stopped first when it runs |
| `POST /api/sandboxes/images/pull` `{image}` | pulled in the background; `pulls` on the list says how it went |
| `POST /api/sandboxes/images/remove` `{image, force?}` | 409 while a VM uses it |
| `POST /api/sandboxes/prune` `{sandboxes?, images?}` | `{removed, images_removed, freed_bytes}` |
| `GET`/`PUT /api/sandboxes/pools` `{pools}`; `POST /api/sandboxes/pools/{id}/stop`, `…/check` | the pools of rented machines, their machines and log; stop every machine of a pool now; check the provider plugin's settings ([Rented machines](rented-machines.md)) |
| `GET`/`PUT /api/sandboxes/settings` `{keep_days?, place?, serve_nodes?}` | the automatic clean-up (0: never, up to 365) and its last check; where sandboxes run (`here` or `node:<id>`), the `machines` they can run on, whether this machine runs them (and transcription steps) for other Fusions, and `step_machines`: where each of Fusion's own steps that can travel can run, by step |
| `POST /api/sandboxes/check` `{place?}` | boots a VM where `place` says and runs `uname`: `{ok, about, seconds, stdout, stderr}` |

Add `?node=<id>` to any route above but `settings` and `check` to ask a node's Fusion instead (its own VMs, images
and disk).

Each VM Fusion starts carries labels saying what started it: `fusion.by` (`chat`, `flow` or `tool`),
`fusion.what`, and where it applies `fusion.chat`, `fusion.run`, `fusion.node` and `fusion.resource`. VMs from
before this version are told apart by their names (`fusion-chat-…`, `fusion-cli-…`, `fusion-agent-…`).

## Running a sandbox on a node

Every tool that starts a sandbox can run it on this computer or on one of your compute nodes (Settings › Nodes):

- **The chat's shell:** *Run the shell on* in the chat's folders menu (shown once you have a node).
- **Workflows:** *Run a command* (`exec.cli`) and the agent (`agent.run`) have a *Run on* setting (`run_on`).
- **OpenRefine and Label Studio:** *Run on* on their setup cards (Datasets). They move the next time they start, and
  open here at the same `127.0.0.1` address as before.
- **Speech training:** *Train in a VM on* (Datasets › Speech). `where: node:<id>` in the API says the same.
- **Default:** Sandboxes › *Where they run* › *Run sandboxes on*. Each tool's *Default* follows it.
- **A pool of rented machines:** pick `pool:<id>` in any of these to run on a machine Fusion rents for that pool and
  stops when it's idle. See [Rented machines](rented-machines.md).

What happens when one runs on a node:

- Only the files it needs go there: the folder (or, for a workflow command, the one file) it reads, cached on the node
  by fingerprint so an unchanged folder isn't sent twice. What it changes in writable folders comes back; nothing
  else does.
- Data a tool keeps between runs (OpenRefine's projects, Label Studio's database, the training cache) stays on the
  node, under `<node home>/sandbox-remote/keep/`.
- A port the tool serves (OpenRefine, Label Studio) is carried back over the same encrypted link to `127.0.0.1` on
  this computer. Nothing is opened on the node's network.
- The chat's tools (search, read, the graph) still answer from this computer.

**Only private routes are used.** The link is the same Noise-encrypted one the nodes already use, and Fusion connects
only to a node's mesh address (Settings › Mesh) or a private address (10.x, 172.16–31.x, 192.168.x, 100.64–127.x,
`fc00::/7`, link-local). A node known only by a public address can't run sandboxes: the picker says why. Add it to
the mesh or reach it over your LAN or VPN.

A node runs sandboxes for other Fusions when its build has the sandbox and *Run sandboxes for other Fusions that use
this machine as a node* is on (Sandboxes › *Where they run*, on by default). Its own Sandboxes page shows those VMs
as started by a tool, labelled `fusion.from`.

**Check** on the same tab boots a VM on the machine picked and tells you whether it works and how it was reached.
