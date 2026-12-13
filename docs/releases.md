# Commits, versions and releases

Fusion has one version (2.17.0 when this was written). The program (`fusion --version`), the
web app's `package.json`, and the desktop app (`Fusion.app`, its `Cargo.toml`, `tauri.conf.json` and UI) all carry
it. Nobody edits it by hand: a release works it out from the commits and writes it everywhere.

## In short

| You want to | Do |
|---|---|
| Turn on the commit checks in a clone | `make hooks` (once; `make` does it too) |
| Write a commit | `type(scope): what changed`, e.g. `feat(faces): match by a person's closest good faces` |
| Note a change for the release notes | add `changes.d/<topic>.md` with one bullet (see [changes.d/README.md](../changes.d/README.md)) |
| Check your branch | `make commits` |
| See what the next release would be | `make changelog` |
| Release from your computer | `make release`, look it over, then `git tag -a vX.Y.Z -m 'Fusion X.Y.Z' && git push origin HEAD vX.Y.Z` |
| Release from GitHub | merge the open **chore(release): X.Y.Z** pull request |
| Force the kind of release | `make release BUMP=minor`, or Actions › Release › Run workflow › bump |
| Print or set the version | `make version`, `make version V=2.18.0` (`scripts/version.sh check` finds a file that disagrees) |

## Commits: Conventional Commits

The first line of every commit, and every pull request's title, is a
[Conventional Commit](https://www.conventionalcommits.org/en/v1.0.0/):

```text
type(scope)!: what changed, in plain words
```

- **type**: `feat` (something new a person can do), `fix` (something wrong put right), `perf` (faster or lighter),
  `docs`, `style` (formatting), `refactor`, `test`, `build` (Makefile, dependencies, packaging), `ci`, `chore`,
  `revert`.
- **scope** (optional): the part, lower case: `faces`, `flows`, `web`, `desktop`, `mesh` ...
- **!** (or a body line starting `BREAKING CHANGE:`): it breaks something saved or scripted (a flow, a setting, an
  API or CLI an agent uses). Use it rarely; most such changes come with an upgrade step instead.
- At most 140 characters; the rest goes in the body. Merge commits and `git revert`'s own messages are let through;
  `fixup!`/`squash!` commits pass the hook and are checked once squashed.

Where it's checked:

- **On your computer**, by the `commit-msg` hook in `.githooks/` (turned on by `make hooks`, which sets
  `core.hooksPath`). The `pre-commit` hook also runs `cargo fmt --check` on each Rust workspace you staged `.rs`
  files in, and checks the version when you staged a file that carries it. Both take seconds; skip once with
  `git commit --no-verify`.
- **On every pull request**, by the `Commits` workflow (`.github/workflows/commits.yml`): the commits, the title,
  one version everywhere, `cargo fmt --check` on every Rust workspace (`scripts/fmt.sh --check`; `make fmt`
  formats them all), and a warning when a `feat`/`fix` adds no release note.

The checks are one shell script, `scripts/commits.sh`, so the hook, CI and `make commits` say the same thing.

## Versions: semantic versioning

`MAJOR.MINOR.PATCH`, worked out from the commits since the last release:

| Since the last release there is | Next version (from 2.17.0) |
|---|---|
| a breaking change (`type!:` or `BREAKING CHANGE:`) | 3.0.0 |
| a `feat` | 2.18.0 |
| a `fix` or `perf`, or a note in `changes.d/` | 2.17.1 |
| only docs, tests, CI, refactors, chores | no release |

The version lives in `rust/config/src/lib.rs` (`VERSION`, the one source) and is copied by `scripts/version.sh set`
into `pytts/__init__.py` (the Python reference; a test keeps them equal), `web/package.json` and its lock, and the
desktop app's `Cargo.toml` (and `Cargo.lock`), `src-tauri/tauri.conf.json` and `ui-react/package.json` and its lock.
Crates inside `rust/` keep `0.1.0`: they're parts of the one binary, never published on their own.

Releases are tagged `vX.Y.Z`. The last release is the newest such tag; before the first tag, counting starts at the
commit that brought in `changes.d/`, since `CHANGES.md`'s 2.17.0 already lists everything before it.

## Release notes: changes.d/ and CHANGES.md

`CHANGES.md` stays what it was: plain-English bullets for the person using Fusion, newest version first. Only the
way the bullets get there changed. A pull request adds its bullet as its own file in `changes.d/` instead of
editing the top of `CHANGES.md` (parallel pull requests all inserting at the same line was a merge conflict every
time). At a release, `scripts/release.sh`:

1. works out the next version (above);
2. puts a new `# X.Y.Z (date)` section at the top of `CHANGES.md`: every `changes.d/` file's bullets, oldest first,
   then a folded **Every commit since …** list made by [git-cliff](https://git-cliff.org) from the commits, grouped
   (New, Fixed, Faster, Docs, Reworked, Tests, Build and CI, Other) and linked to the commits and pull requests
   (`cliff.toml`);
3. deletes the `changes.d/` files it used, writes the version into every file, and commits
   `chore(release): X.Y.Z`.

git-cliff is a Rust program (MIT or Apache-2.0); the script installs it with `cargo install git-cliff --locked` the
first time if it's missing (or `brew install git-cliff`).

## The release workflow

`.github/workflows/release.yml` runs on the owner's Mac (the self-hosted runner: GitHub-hosted runners are refused
for billing since 2026-12-04).

- **After every merge to master** it makes the release commit on the branch `release/next` and opens (or updates)
  the pull request **chore(release): X.Y.Z** with the notes as its description. When nothing calls for a release, it
  does nothing.
- **Merging that pull request** is the decision to release: the next run sees the new version, tags `vX.Y.Z` and
  makes the GitHub release with the notes.
- **Actions › Release › Run workflow** does the same with a chosen kind (`patch`, `minor`, `major`).

One repository setting is needed for the pull request: Settings › Actions › General › **Allow GitHub Actions to
create and approve pull requests**. Without it the run says so; the branch `release/next` is still pushed, so the
pull request can be opened by hand, or `make release` used instead.

Everything the workflows do runs on a computer too (`make commits`, `make changelog`, `make release`,
`scripts/release.sh publish` to tag and, with `GITHUB_TOKEN` and `GITHUB_REPOSITORY` set, make the GitHub release).

## What was chosen, and what wasn't

- **Hooks: plain git hooks in `.githooks/`**, not husky or lefthook. husky needs a `package.json` and `node_modules`
  at the top of the repository, which has neither (the web app and the desktop UI have their own); lefthook is one
  more program to install. `core.hooksPath` is built into git, and the check is a short shell script with no
  dependencies, shared with CI.
- **Commit check: our script**, not commitlint (Node packages at the top for one regular expression).
- **Changelog: git-cliff** for the commit list, which suits a Rust repository (one `cargo install`, no Node), plus
  the existing hand-written bullets. release-please was in the desktop template; it can't run on a computer
  without GitHub, writes only commit lines (the plain-English bullets are the point of CHANGES.md), and would have
  versioned the desktop app apart from Fusion. Its files are gone and the desktop app follows Fusion's version.
  cocogitto does commits, bumps and changelogs in one, but wants to own the changelog file and a tag on every
  package; one version for one binary is simpler.
- **Nx: not used.** Each crate is its own cargo workspace and `make` already builds only what changed; the one
  binary pulls in nearly every crate, so "affected projects" would be almost everything on almost every change.
  Nx would add a root `package.json`, `node_modules`, a `project.json` per crate and a daemon for little gain
  (the "keep it simple" rule). Worth another look if CI time on the Mac runner becomes the bottleneck.
