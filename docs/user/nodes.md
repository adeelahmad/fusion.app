# Nodes: other computers running Fusion

A node is another computer that runs its own Fusion and stays in sync with this one. You add it over SSH from
**Settings › Nodes › Add a node**. Fusion copies itself there, sets the node up
so the two trust each other, and starts it as a service. You don't install anything there yourself.

## What happens when you press Set it up

The dialog shows each step as it goes, for example:

1. **Connecting to 10.0.20.11.** Fusion signs in over SSH and shows the computer in one line:
   `10.0.20.11: Linux x86_64, NVIDIA GeForce RTX 3050 OEM (8192 MiB), 12 CPU cores`.
2. **Copying Fusion.** This step depends on the node's system and processor. See below.
3. **Setting it up as a node.** Fusion runs `fusion node init` there with the name, port, device and settings
   you chose.
4. **Starting it as a service** (when *Run as a service* is on).
5. **Trusting it here.**
6. **First sync.**

## A node on a different kind of computer (a Linux GPU box from a Mac)

A Mac's Fusion can't run on Linux. When the node's system or processor differs from this computer's,
Fusion gets a matching Fusion onto the node in one of three ways, trying them in this order:

1. **This Fusion's release (the default).** Fusion asks GitHub for the release of its own version at
   [adeelahmad/fusion.app](https://github.com/adeelahmad/fusion.app/releases), so the node runs the same
   version as this computer, or the newest release when its own has no build for the node (pre-releases
   included: every public alpha is one). It downloads the
   build for the node's platform (`fusion-Linux-X64.tar.gz` for Linux on Intel or AMD), checks it against
   the SHA-256 the release publishes, and keeps it in `node-builds/releases/<version>/` in Fusion's home so
   the next node doesn't download it again. It's unpacked on the node next to the old one and started once
   (`fusion --version`) before it replaces anything: a node whose system is too old for it keeps what it
   had and Fusion says so ("it needs a newer Linux (glibc 2.39 or later)"). Linux builds after 0.4.0 are
   made on Ubuntu 22.04 and need glibc 2.35 (Ubuntu 22.04, Debian 12 or newer); 0.4.0's needs glibc 2.43.
   - The releases are public, so no GitHub sign-in is needed. Set `FUSION_RELEASES_REPO` (owner/name)
     to use another repository's releases; when it is private, Fusion uses a GitHub token from this
     computer: `GH_TOKEN` or `GITHUB_TOKEN`, else the GitHub CLI's (`gh auth login` once). The token goes
     only to GitHub and is never logged.
   - Released Linux builds use the CPU. Set **Device** to *CUDA (NVIDIA)* to skip the release and build
     with CUDA on the node instead. That needs a Fusion built from source (`make`): an installed release
     has no source to send, so a CUDA node gets the released build and Fusion says so.
2. **A build you keep here.** If the `node-builds` folder in Fusion's home (`~/.config/fusion/node-builds/`
   on a new install) holds a build for the node's platform, Fusion copies it over (started once there first, the same way).
   The file is named as CI names it: `fusion-Linux-X64.tar.gz` (Linux on Intel or AMD) or
   `fusion-Linux-ARM64.tar.gz` (Linux on ARM). It's the `.tar.gz` from a CI run's artifacts.
3. **A build made on the node.** Otherwise Fusion sends the source it was built from (the checkout `make`
   ran in) and builds Fusion on the node. An installed release (the DMG, Homebrew, install.sh) has no
   source, so when neither 1 nor 2 works it stops and says why, for example "the released Fusion v0.4.0
   doesn't start on 10.0.20.11: it needs a newer Linux (glibc 2.43 or later)". Put a build that runs there in
   `node-builds`, or install Fusion on the node and add it as a node.
   - Rust goes into `<install folder>/build`, just for this build. Nothing is installed system-wide.
   - If the C build tools (cmake, clang, a C++ compiler) are missing and `sudo` there needs no password,
     Fusion installs them with `apt-get` or `dnf`. If `sudo` asks for a password, the setup stops and shows
     the one command to run on the node, for example
     `sudo apt-get install -y build-essential cmake clang libclang-dev curl bzip2 pkg-config`. Run it, then
     press **Set it up** again.
   - **CMake.** whisper.cpp's CUDA part needs CMake 3.18 or newer (Ubuntu 20.04 ships 3.16). When the
     node's cmake is older or doesn't run, Fusion downloads Kitware's CMake 3.31.10 into
     `<install folder>/build/cmake`, checked against its pinned SHA-256, and builds with that.
   - **The GPU.** When the node has an NVIDIA GPU and the CUDA toolkit (`nvcc`, also found in
     `/usr/local/cuda-*/bin` or `/opt/cuda/bin` when it's not on `PATH`), Fusion builds with CUDA for that
     GPU's architecture only, so transcription runs on the GPU. Before the long build it checks that `nvcc`
     can compile with the system's C++ compiler (adding `-allow-unsupported-compiler` when the only
     problem is a newer gcc than that CUDA knows). If there's a GPU but no `nvcc`, it builds for the CPU
     and says so. If the CUDA build fails, Fusion builds for the CPU instead and the result says why.
     Set **Device** to *cpu* to skip CUDA.
   - **When a build fails**, the setup shows the first real error from the build (CMake's, the
     compiler's or cargo's) and where the whole log is on the node: `<install folder>/build/build.log`
     (`build-cuda.log` for the CUDA build).
   - The first build takes 10 to 30 minutes. The build folder is kept, so **Update** rebuilds only what
     changed.

**Update** on a node works the same way: this Fusion's release, or a kept build, or a rebuild on the node.

What Fusion downloads for this: the release build from GitHub (1), and for a build on the node only Rust
(from rustup.rs), the system's build tools (from its package manager), CMake from Kitware when the node's
is too old, the crates `Cargo.lock` pins, and the sherpa-onnx libraries the build fetches. Fusion copies
its own source only to the node you're setting up, over the same SSH connection.

## When your Mac is away

Close your Mac, restart it or lose the network: a node goes on with the work it has. That's every step you set to run on it
(**Run on** in a flow) and that was handed over before the connection went, which happens as soon as the run gets to it.

- **Results wait on the node.** They're locked there, survive a restart, and come over by themselves when your Mac is back.
  The node deletes them once your Mac has saved them. If you back up automatically, it waits until a backup has them too.
- **Nothing is done twice**, wherever the connection broke.
- **The run says where each recording stands**, for example "gpu has it and carries on by itself. It can't be reached now;
  its answer comes once it can".
- **Pause and Cancel still work.** Fusion keeps what you pressed and tells the node as soon as it answers. Until then the
  node goes on. The last press counts.
- **A full disk on the node** stops new work from going there until there's room. Nothing is lost.
- **A rented machine** goes on too, but still turns itself off at its hour limit. Results your Mac hasn't fetched by then
  are gone, and that work is done again.

A node starts nothing new by itself: it does the tasks it was given, and never spends money or changes your archive.
Settings › Nodes shows how many tasks each node has. Both computers need this version of Fusion or a newer one; with an
older one on the node, your Mac has to stay connected.

## When you replace your Mac

Restore a backup on the new computer and your nodes follow it by themselves; you don't set them up again. Work they did for
the old one is used, not repeated.

If the old Mac wakes up later, nodes refuse it, and its **Settings › Nodes** says that another computer took over. Nothing on
it is deleted. If you'd rather keep using that one, press **Take over** there.

## Nodes on the mesh

When this machine runs the mesh (Settings › Mesh), a node joins it by itself the first time the two talk, and from then
on they reach each other at their mesh addresses first (10.73.x.y), then at the private addresses you gave. Revoking the
node in Settings › Mesh takes it off again. See [The mesh](mesh.md#your-other-fusion-machines-join-by-themselves).
Nodes are never dialled at a public address for a sandbox; the mesh keeps it private even across the internet.

## Agents

An agent can do the same thing through the API: `POST /api/nodes` with the same fields as the dialog
(`host`, `user`, `dir`, `device`, `node_port`, `env`, `paths`). It runs as a job that reports the same steps.
