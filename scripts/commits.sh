#!/usr/bin/env bash
# Conventional Commits for Fusion (https://www.conventionalcommits.org): the first line of every commit is
#
#   type(scope)!: what changed
#
# type is one of feat fix perf docs style refactor test build ci chore revert; (scope) and ! are optional;
# ! (or a "BREAKING CHANGE:" line in the body) marks a change that breaks something saved or scripted.
# feat makes the next release a minor one, fix and perf a patch one, a breaking change a major one.
#
#   scripts/commits.sh msg FILE        check a commit message file (the commit-msg hook)
#   scripts/commits.sh range A..B      check every commit in A..B (merge commits are let through)
#   scripts/commits.sh title "TEXT"    check one line (a pull request's title)
set -uo pipefail

TYPES='feat|fix|perf|docs|style|refactor|test|build|ci|chore|revert'
HEADER_RE="^($TYPES)(\([a-z0-9][a-z0-9._/,-]*\))?!?: [^[:space:]].*$"
MAX=140

# made by git itself or by GitHub: always fine
exempt() { [[ "$1" =~ ^(Merge |Revert \"|Initial commit$) ]]; }

why() { # the first line -> what's wrong with it, or nothing
  local h="$1"
  if exempt "$h"; then return; fi
  if [[ ! "$h" =~ $HEADER_RE ]]; then
    local t=""
    [[ "$h" =~ ^([A-Za-z]+)(\(.*\))?!?:\  ]] && t="${BASH_REMATCH[1]}"
    if [ -n "$t" ] && [[ ! "$t" =~ ^($TYPES)$ ]] && [[ ! "$t" =~ ^[A-Z] ]]; then
      echo "\"$t\" isn't a commit type; use one of: ${TYPES//|/, }"
    elif [[ "$h" =~ ^[A-Z][a-z]*(\(.*\))?: ]]; then
      echo "the type is lower case (feat, fix, ...)"
    else
      echo "it doesn't start with a type, like \"feat: ...\" or \"fix(faces): ...\""
    fi
    return
  fi
  [ "${#h}" -le $MAX ] || echo "it is ${#h} characters long; keep the first line to $MAX and put the rest in the body"
}

report() { # first-line where-label
  local w
  w=$(why "$1") || w="the check itself failed"
  [ -z "$w" ] && return 0
  {
    echo "Not a Conventional Commit${2:+ ($2)}: $w."
    echo "  $1"
    echo "  e.g.  feat(faces): match by a person's closest good faces"
    echo "        fix: no \"0 transcribed\" notifications"
    echo "  Types: ${TYPES//|/, }. Rules: docs/releases.md"
  } >&2
  return 1
}

case "${1:-}" in
  msg)
    f="${2:?a commit message file}"
    # the first line that isn't a comment (git strips "#" lines; a fixup!/squash! is checked when it's squashed)
    h=$(grep -v '^#' "$f" | sed '/^[[:space:]]*$/d' | head -1)
    [ -z "$h" ] && exit 0
    [[ "$h" =~ ^(fixup|squash|amend)!\  ]] && exit 0
    report "$h" ;;
  range)
    r="${2:?a range like origin/master..HEAD}"; bad=0
    while IFS=$'\t' read -r sha h; do
      [ -z "$sha" ] && continue
      report "$h" "commit ${sha:0:9}" || bad=1
    done < <(git log --no-merges --format='%H%x09%s' "$r")
    [ $bad = 0 ] && echo "Every commit in $r is a Conventional Commit."
    exit $bad ;;
  title)
    report "${2:?a title}" "title" && echo "The title is a Conventional Commit." ;;
  *) sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
