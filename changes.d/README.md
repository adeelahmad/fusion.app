# Notes for the next release

Each pull request that changes what a person sees or does adds one file here, say `changes.d/faces-match-again.md`,
holding its bullet for CHANGES.md: plain English, what changed and what to do, like the bullets in CHANGES.md.

```markdown
- **Faces no longer taken for strangers.** Fusion now matches only good faces ... Docs: `docs/user/faces.md`.
```

A file per pull request means parallel pull requests never fight over the top of CHANGES.md. The release
(`make release`, or the release pull request the release workflow keeps open) puts every file's bullets under the
new version's heading in CHANGES.md, oldest first, followed by every commit grouped by type, and deletes the files.
A pull request with nothing a person would notice (tests, CI, refactors) needs no file. See docs/releases.md.
