# The sandbox

Some of Fusion's tools run programs: the Ask chat's shell, the *Run a command* node (`exec.cli`), the AI agent's
shell (`agent.run`), Label Studio for labelling and OpenRefine for cleaning datasets. Fusion runs each of them in a
small Linux virtual machine (a microVM, through [microsandbox](https://github.com/microsandbox/microsandbox)) so they
see only the folders you gave them and, for the chat's shell and commands, have no network.

## Is it on?

- On an Apple silicon Mac, `make` (and `make desktop`, `make install`) builds Fusion with the sandbox.
- Elsewhere it is off by default: `make FEATURES=sandbox` turns it on on a Linux computer with KVM. Intel Macs
  can't run it.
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
| `GET`/`PUT /api/sandboxes/settings` `{keep_days}` | the automatic clean-up (0: never, up to 365) and its last check |

Each VM Fusion starts carries labels saying what started it: `fusion.by` (`chat`, `flow` or `tool`),
`fusion.what`, and where it applies `fusion.chat`, `fusion.run`, `fusion.node` and `fusion.resource`. VMs from
before this version are told apart by their names (`fusion-chat-…`, `fusion-cli-…`, `fusion-agent-…`).
