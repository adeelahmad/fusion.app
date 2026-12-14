# Contributing to Fusion

Thanks for helping. Fusion is a local-first app for one person and their own data, shipped as one binary. These
rules keep it that way.

## Before you start

- Know the non-negotiables: one binary with nothing else to install; local models first (cloud AI only as
  plugins); never break existing users' data (migrations are forward-only); people are the hub, face
  recognition is opt-in and local, and no feature infers emotion, age, gender or other personal traits.
- For anything bigger than a fix, open an issue first and say what you want to build and why.
- Never use real personal recordings, pictures, emails or documents in code, tests or issues. Use the invented
  fixture in `rust/fixture` or make your own invented data.

## Build and test

```sh
make            # installs what building needs, builds the web app, fusion and (on a Mac) Fusion.app
make run        # starts Fusion on http://127.0.0.1:8765
make test       # the Rust app's tests
```

For every Rust crate you touch (each `rust/*` folder is its own workspace):

```sh
export CARGO_TARGET_DIR=$PWD/rust/app/target
cargo fmt --check
cargo clippy --release --all-targets -- -D warnings
cargo test --release
```

## Pull requests

- One concern per pull request, on its own branch.
- Commit messages and the PR title are [Conventional Commits](https://www.conventionalcommits.org/):
  `type(scope): what changed`. Run `make hooks` once so the commit-msg hook checks them.
- Add a release note as its own file, `changes.d/<topic>.md` (one bullet), and update the user docs in `docs/`
  for what you change.
- A change to a stored format, a key or a name that saved flows carry is a one-way door: it needs an ADR in
  `rust/DECISIONS.md` and the maintainer's OK first.
- UI text is plain English that says what happened and what to do.

## How master is protected

The rules live in `.github/rulesets/` and `scripts/protect-repo.sh` applies them (the maintainer runs it once
per repository, and again after changing a rule):

- `master` can't be deleted or force-pushed, and every change reaches it through a pull request, squashed or
  rebased so the history stays a straight line. No approving review is required: Fusion has one maintainer.
- In the public repository the pull request also needs the `conventional commits` and `scan` checks to pass.
  The builds aren't required because they only run when Rust or web files change.
- Release tags (`v*`) can only be made, moved or deleted by the maintainer and the release workflows.
- Repository admins can merge a pull request past a failing check, but can't push to `master` directly.
- Also turned on: Dependabot alerts and security fixes, secret scanning with push protection, private
  vulnerability reporting, read-only workflow tokens by default, and workflows from forks wait for approval.
- Signed commits are not required. To require them, add `{ "type": "required_signatures" }` to the rules in
  `.github/rulesets/master.json` and run the script again.

## Licence

By contributing you agree that your contribution is licensed under the [MIT licence](LICENSE).
