# Installing Fusion

On a Mac (Apple silicon, macOS 13.4 or later) or Linux (x86-64, glibc 2.35 or newer, so Ubuntu 22.04, Debian 12,
Fedora 36 or later), open Terminal and paste:

```sh
curl -fsSL https://fusion.app.adeelahmad.net/install.sh | sh
```

On Linux without curl, `wget -qO- https://fusion.app.adeelahmad.net/install.sh | sh` does the same. That's it: Fusion
opens when it's done. Then pick **Explore the demo** or **Add a folder** on the Welcome screen.

To watch a folder straight away, put its path after `sh -s --`:

```sh
curl -fsSL https://fusion.app.adeelahmad.net/install.sh | sh -s -- ~/Recordings
```

To update Fusion, paste the same line again.

## Windows

On Windows 10 or 11 (64-bit Intel or AMD), open PowerShell from the Start menu and paste:

```powershell
irm https://fusion.app.adeelahmad.net/install.ps1 | iex
```

The first release with a Windows build is 0.6.0, which opens in your browser. From the release after it, Fusion has an
installer and a window of its own.

It needs no administrator rights. It checks the download's SHA-256, puts Fusion in
`%LOCALAPPDATA%\Programs\Fusion`, adds it to the Start menu and your PATH, and opens it. Paste the line again to update.

By hand, from the release after 0.6.0: download `Fusion-<version>-Windows-X64-setup.exe` from
[Releases](https://github.com/adeelahmad/fusion.app/releases) and open it. Fusion isn't signed with a paid certificate, so
Windows asks before it runs a copy you downloaded in a browser: choose **More info**, then **Run anyway**. To remove
Fusion, use Windows' Settings › Apps; your recordings, settings and models stay in `%USERPROFILE%\.config\fusion`.

For the command line only: `fusion-Windows-X64.zip`, unpacked, then `fusion.exe serve --open`. The window needs Microsoft's
WebView2, which Windows 11 has and the installer adds to Windows 10. Sandboxed tools (Label Studio, Run a command) need a
Mac or Linux.

## What it needs

An ordinary computer: 8 GB of memory, no graphics card and about 3 GB of free disk space. A new install picks speech
models and a memory limit that suit the computer. No account, key or payment is needed: see [models](models.md).

## Homebrew

If you use [Homebrew](https://brew.sh), Fusion has its own tap (in the fusion.app repository):

```sh
brew tap adeelahmad/fusion https://github.com/adeelahmad/fusion.app
brew install --cask adeelahmad/fusion/fusion     # the Mac app, with `fusion` on your PATH
brew install adeelahmad/fusion/fusion            # or only the command line (Mac or Linux)
```

`brew upgrade` updates it. The cask clears macOS's quarantine flag after installing, because the alpha isn't
notarised ([why](install-macos.md#why-macos-asks)). With the formula, `brew services start fusion` keeps
`fusion serve` running in the background. Use one or the other, not both: they both put `fusion` on your PATH.

## What the script does

It's [one short shell script](https://github.com/adeelahmad/fusion.app/blob/master/site/install.sh) you can read first.
It needs no password (no sudo).

1. Finds the newest release on GitHub. That includes pre-releases, which `releases/latest` skips, and the alpha is
   one.
2. Downloads the build for your computer and checks it against the SHA-256 published beside it. If they don't match,
   it stops and changes nothing.
3. **On a Mac:** opens the DMG, copies Fusion.app into /Applications (or ~/Applications when /Applications isn't
   writable), clears the quarantine flag so macOS doesn't ask about the unnotarised app
   ([why](install-macos.md#why-macos-asks)), links the `fusion` command into ~/.local/bin, and opens Fusion. When
   it's updating, it quits Fusion first.
4. **On Linux:** unpacks Fusion into ~/.local/share/fusion, links `fusion` into ~/.local/bin, adds Fusion to your
   apps menu, and runs `fusion serve --open`, which opens Fusion in your browser, signed in. Press Ctrl+C in the
   terminal to stop it; next time, open it from the apps menu.
5. With a folder: adds it as a watched folder (`fusion watch --add`) before opening Fusion.

It stops with a plain message, and changes nothing, on an Intel Mac, a Mac older than macOS 13.4, a Linux machine
that isn't x86-64, glibc older than 2.35 (or none, as on Alpine), or a failed download. Those computers can
[build Fusion from source](../README.md#download-and-install).

Settings, for testing: `FUSION_VERSION=v0.6.0` installs that release, `FUSION_APPS=~/Apps` puts Fusion.app
elsewhere on a Mac, and `FUSION_NO_START=1` installs without opening it. Put them before `sh`, as in
`curl -fsSL … | FUSION_VERSION=v0.6.0 sh`.

## Without the script

- **Mac:** download the DMG from [Releases](https://github.com/adeelahmad/fusion.app/releases), open it and drag Fusion
  to Applications. A DMG downloaded in a browser is quarantined, so the first start needs one extra step:
  [Installing on a Mac](install-macos.md).
- **Linux:** download `fusion-Linux-X64.tar.gz` and its `.sha256`, check it with `sha256sum -c`, unpack it and run
  `./fusion serve --open`.

How many steps each feature takes from nothing: [setup steps](setup-steps.md).
