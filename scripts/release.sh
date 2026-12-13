#!/usr/bin/env bash
# Fusion's releases: the next version from the Conventional Commits since the last one, the notes from
# changes.d/ and git-cliff, the version written everywhere, a tag and a GitHub release. docs/releases.md.
#
#   scripts/release.sh next   [--bump auto|patch|minor|major]   the next version, and why
#   scripts/release.sh notes  [--bump ...]                      what the next release's notes would say
#   scripts/release.sh make   [--bump ...]                      the release commit and its tag, here (not pushed)
#   scripts/release.sh publish                                  tag this version and make its GitHub release, if not done yet
#   scripts/release.sh ci     [--bump ...]                      in GitHub Actions on master: publish a merged release,
#                                                               else open or update the release pull request
#
# --bump auto (the default): a breaking change (type!: or "BREAKING CHANGE:") -> major, feat -> minor, fix or
# perf -> patch; notes in changes.d/ alone -> patch; nothing of these -> nothing to release.
set -euo pipefail
shopt -s inherit_errexit 2>/dev/null || true  # bash 4.4+; macOS's bash 3.2 lacks it, so steps check themselves
ROOT=$(git rev-parse --show-toplevel); cd "$ROOT"
S="$ROOT/scripts"
RELEASE_BRANCH=${RELEASE_BRANCH:-release/next}
MAIN=${MAIN_BRANCH:-master}

die() { echo "$*" >&2; exit 1; }

cliff() {
  if ! command -v git-cliff >/dev/null; then
    command -v cargo >/dev/null || die "git-cliff isn't installed and there's no cargo to install it. Install it: brew install git-cliff (or cargo install git-cliff --locked)"
    echo "Installing git-cliff (once): cargo install git-cliff --locked" >&2
    cargo install git-cliff --locked --quiet >&2
  fi
  git-cliff --config "$ROOT/cliff.toml" "$@"
}

# the last release: the newest v* tag in HEAD's history; before the first tag, the commit that started changes.d/
base() {
  local t
  if t=$(git describe --tags --abbrev=0 --match 'v[0-9]*' HEAD 2>/dev/null); then echo "$t"; return; fi
  t=$(git log --diff-filter=A --format=%H --reverse -- changes.d/README.md | head -1)
  [ -n "$t" ] || die "No v* tag and no changes.d/README.md in the history: nothing to count from."
  echo "$t"
}

fragments() { find changes.d -maxdepth 1 -type f -name '*.md' ! -name README.md | while read -r f; do
  printf '%s\t%s\n' "$(git log --diff-filter=A --format=%ct -1 -- "$f" 2>/dev/null || true)" "$f"; done |
  sort -n -k1,1 | cut -f2; }

# auto | patch | minor | major -> the level this release needs (prints "none" when nothing calls for one)
level() {
  local want="$1" b lvl=none
  b=$(base)
  if [ "$want" != auto ]; then echo "$want"; return; fi
  while IFS= read -r -d $'\x1e' c; do
    c=${c#$'\n'}; local subj=${c%%$'\n'*}
    [[ "$subj" =~ ^chore\(release\) ]] && continue
    if [[ "$subj" =~ ^[a-z]+(\([^\)]*\))?!: ]] || grep -qE '^BREAKING[ -]CHANGE:' <<<"$c"; then lvl=major; break; fi
    if [[ "$subj" =~ ^feat(\([^\)]*\))?: ]]; then lvl=minor
    elif [[ "$subj" =~ ^(fix|perf)(\([^\)]*\))?: ]] && [ "$lvl" = none ]; then lvl=patch; fi
  done < <(git log --no-merges --format='%B%x1e' "$b..HEAD")
  if [ "$lvl" = none ] && [ -n "$(fragments)" ]; then lvl=patch; fi
  echo "$lvl"
}

bumped() { # version level -> next version
  local IFS=. ; read -r ma mi pa <<<"${1%%-*}"
  case "$2" in major) echo "$((ma+1)).0.0" ;; minor) echo "$ma.$((mi+1)).0" ;; patch) echo "$ma.$mi.$((pa+1))" ;; *) return 1 ;; esac
}

parse_bump() { BUMP=auto; while [ $# -gt 0 ]; do case "$1" in --bump) BUMP="${2:?}"; shift 2 ;; *) die "unknown: $1" ;; esac; done
  [[ "$BUMP" =~ ^(auto|patch|minor|major)$ ]] || die "--bump is auto, patch, minor or major"; }

# the release's section of CHANGES.md
notes() { # version
  local v="$1" b cur f n=0
  b=$(base); cur=$("$S/version.sh")
  printf '# %s (%s)\n\n' "$v" "$(date -u +%Y-%m-%d)"
  while read -r f; do [ -n "$f" ] || continue; awk 1 "$f"; n=$((n+1)); done < <(fragments)
  [ $n = 0 ] && printf -- '- Fixes and upkeep; every change is listed below.\n'
  printf '\n<details>\n<summary>Every commit since %s</summary>\n\n' "$cur"
  cliff "$b..HEAD" --strip all | sed '/./,$!d' || return 1
  printf '\n</details>\n'
}

# the top section of CHANGES.md (a release's notes, for its GitHub release)
top_section() { awk 'NR>1 && /^# /{exit} {print}' CHANGES.md; }

make_release() { # -> leaves a release commit at HEAD; prints the version
  local lvl next cur tmp
  lvl=$(level "$BUMP"); cur=$("$S/version.sh")
  [ "$lvl" = none ] && { echo "Nothing to release since $(base): no feat, fix, perf or breaking commit, and no notes in changes.d/." >&2; return 3; }
  next=$(bumped "$cur" "$lvl")
  tmp=$(mktemp "${TMPDIR:-$HOME}/fusion-notes.XXXXXX")
  notes "$next" > "$tmp" || { rm -f "$tmp"; return 1; }
  printf '\n' >> "$tmp"; cat CHANGES.md >> "$tmp" && mv "$tmp" CHANGES.md || return 1
  "$S/version.sh" set "$next" >/dev/null || return 1
  fragments | while read -r f; do [ -n "$f" ] && git rm -q -- "$f"; done
  git add -A CHANGES.md rust/config/src/lib.rs pytts/__init__.py web/package.json web/package-lock.json \
    desktop/Cargo.toml desktop/Cargo.lock desktop/src-tauri/tauri.conf.json desktop/ui-react/package.json desktop/ui-react/package-lock.json || return 1
  git commit -q --no-verify -m "chore(release): $next" -m "$lvl release: $cur -> $next. Notes in CHANGES.md."
  echo "$next"
}

gh_api() { node "$S/github.mjs" "$@"; }

publish() {
  local v; v=$("$S/version.sh")
  if git rev-parse -q --verify "refs/tags/v$v" >/dev/null || git ls-remote --exit-code --tags origin "v$v" >/dev/null 2>&1; then
    echo "v$v is already tagged."
  else
    git tag -a "v$v" -m "Fusion $v"
    git push origin "v$v"
    echo "Tagged v$v."
  fi
  if [ -n "${GITHUB_TOKEN:-}" ] && [ -n "${GITHUB_REPOSITORY:-}" ]; then top_section | gh_api release "v$v" "Fusion $v"
  else echo "No GITHUB_TOKEN: the GitHub release for v$v isn't made here (the release workflow makes it)."; fi
}

cmd="${1:-}"; [ $# -gt 0 ] && shift
case "$cmd" in
  next)
    parse_bump "$@"; lvl=$(level "$BUMP"); cur=$("$S/version.sh")
    if [ "$lvl" = none ]; then echo "Nothing to release since $(base) ($cur)."; else echo "$cur -> $(bumped "$cur" "$lvl") ($lvl; counted from $(base))"; fi ;;
  notes)
    parse_bump "$@"; lvl=$(level "$BUMP")
    [ "$lvl" = none ] && { echo "Nothing to release since $(base)."; exit 0; }
    notes "$(bumped "$("$S/version.sh")" "$lvl")" ;;
  make)
    parse_bump "$@"
    [ -z "$(git status --porcelain --untracked-files=no)" ] || die "Commit or stash your changes first: a release commit holds only the release."
    rc=0; v=$(make_release) || rc=$?
    [ $rc = 3 ] && exit 0; [ $rc = 0 ] || exit $rc
    echo "Made the release commit for $v. Look it over (git show), then: git tag -a v$v -m 'Fusion $v' && git push origin HEAD v$v"
    echo "(or push the commit to a branch and open a pull request; merging it to $MAIN makes the tag and the GitHub release)" ;;
  publish) publish ;;
  ci)
    parse_bump "$@"
    git config user.name >/dev/null || git config user.name "github-actions[bot]"
    git config user.email >/dev/null || git config user.email "41898282+github-actions[bot]@users.noreply.github.com"
    git fetch -q --tags origin
    v=$("$S/version.sh")
    prev=$(git show HEAD^1:rust/config/src/lib.rs 2>/dev/null | sed -n 's/^pub const VERSION: &str = "\([^"]*\)";.*/\1/p' || true)
    if [ "$v" != "$prev" ] && ! git rev-parse -q --verify "refs/tags/v$v" >/dev/null; then
      echo "Fusion $v was just merged: publishing it."; publish; exit 0
    fi
    rc=0; v=$(make_release) || rc=$?
    [ $rc = 3 ] && { echo "No release pull request needed."; exit 0; }; [ $rc = 0 ] || exit $rc
    git push -f origin "HEAD:refs/heads/$RELEASE_BRANCH"
    { top_section; printf '\n---\nMerging this pull request releases Fusion %s: the release workflow tags `v%s` and publishes the GitHub release with these notes. It is opened and kept up to date by `.github/workflows/release.yml` (docs/releases.md); every merge to %s updates it.\n' "$v" "$v" "$MAIN"; } |
      gh_api pr "$RELEASE_BRANCH" "$MAIN" "chore(release): $v" ;;
  *) sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
