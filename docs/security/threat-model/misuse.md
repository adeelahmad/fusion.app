# 7. Misuse

**Fifteen ways to use Fusion that look harmless and quietly remove a protection.**

**What:** Common set-ups that weaken a defence, what each actually does, and the fix.

**Where:** Section 7 of the [threat model](../../threat-model.md).

**Why:** Each looks safe, so it is easy to fall into without noticing.

**How:** Read what it looks like, what it does, and the fix.

<details markdown="1" open>
<summary>Exposure (1 minute)</summary>

- **Setting `web_host` to `0.0.0.0` to use Fusion from your phone.** It looks like the quick way. It opens the web
  app to everyone on your network and turns the Host check off; only the token is left. Use the mesh instead
  ([mesh](../../user/mesh.md)).
- **Sharing the link `fusion serve` prints.** It looks like a local address. It carries the token, which is all-or-
  nothing access to the archive. Make a new one with `--new-token` if it leaked (this signs every browser out).
- **Giving out a webhook's address with its token in a public repository's settings.** Anyone who reads it can start
  or resume that run. Keep it in the other service's secret settings; rotate it from the Webhooks tab.
- **Leaving a quick tunnel running.** It looks idle. Its address is on the internet while it runs, and the OAuth page
  waits there. Stop it when you are done.
- **A password you use elsewhere for opening Fusion from anywhere.** It looks private. The sign-in page is on the
  internet, and passwords leaked from other sites are tried everywhere. Use *Make one for me*, or your Google or
  GitHub account with its second step on.
- **Posting your podcast's address.** It looks like any show's address. Whoever has it can hear your episodes. Press *Make a
  new address* if it got out.
- **Leaving an old phone paired.** It looks unused. It can read what its switches allow until you press *Unpair*.

</details>

<details markdown="1">
<summary>Code and data (1 minute)</summary>

- **Leaving the assistant on *Allow everything*.** It looks like fewer questions. It also deletes and pays without asking, and
  text in a file it reads can steer it. Use *Autopilot*, and set budgets.
- **Connecting an AI app with *make datasets* when it only needs to read.** What it writes waits for you, but it can fill a
  draft with examples you have to go through. Allow reading alone.
- **Deleting nothing after locking the databases.** It looks locked. The readable copies stay beside the locked ones until you
  delete them (Settings › Backups).
- **Keeping the recovery key on the same computer.** It looks safe there. Whoever has the disk has both. Write it on paper or
  keep it in a password manager.
- **Allowing a plugin's programs because its WebAssembly nodes were fine.** The allow is for the plugin's outside
  programs, which on Windows, or with *Keep its programs in the sandbox* off, run as you. Allow only plugins whose
  authors you trust.
- **Approving a Python node without reading it.** Approval is by the code's SHA-256: what you approve is what runs.
  Read the first lines Automate › Plugins › Python shows.
- **Adding your home folder, or a folder with keys, to an Ask conversation and turning the shell on.** The shell sees
  every file in the folders you add, including secret-looking ones that Ask's own file tools skip (ADR-031). Add only
  the folders the question needs.
- **Adding a device you don't own to the mesh.** A mesh device is trusted like a browser on this machine, short of
  the token. Revoke devices you no longer use.

</details>

## Next

- [8. Change conditions](change-conditions.md)
- [6. What Fusion does not provide](not-provided.md)
