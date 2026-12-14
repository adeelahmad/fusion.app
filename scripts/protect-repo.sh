#!/usr/bin/env bash
# Applies the repository rules in .github/rulesets/ and the security settings to a GitHub repository.
# Run it on your own computer, signed in to gh as an admin of the repository (cloud sessions can't
# change repository settings). Safe to run again: it updates the rulesets it made before.
#
#   bash scripts/protect-repo.sh                      # this clone's GitHub repository
#   bash scripts/protect-repo.sh adeelahmad/fusion.app
#
# What it sets is written down in CONTRIBUTING.md ("How master is protected").
set -euo pipefail

cd "$(dirname "$0")/.."
command -v gh >/dev/null || { echo "gh is not installed: brew install gh, then gh auth login" >&2; exit 1; }
repo="${1:-$(gh repo view --json nameWithOwner -q .nameWithOwner)}"
private=$(gh api "repos/$repo" -q .private)
echo "Protecting $repo (private: $private)"

ruleset() { # $1 = file in .github/rulesets
  local file=".github/rulesets/$1" name id out
  name=$(sed -n 's/^  "name": "\(.*\)",$/\1/p' "$file" | head -1)
  if ! out=$(gh api "repos/$repo/rulesets?includes_parents=false" 2>&1); then
    if grep -q "Upgrade to GitHub Pro" <<<"$out"; then
      echo "  ! $name: GitHub only protects branches of a private repository on a paid plan (Pro, \$4 a month)."
      echo "    Upgrade at https://github.com/settings/billing/plans and run this again."
      return 0
    fi
    echo "$out" >&2; return 1
  fi
  id=$(gh api "repos/$repo/rulesets?includes_parents=false" -q ".[] | select(.name == \"$name\") | .id" | head -1)
  if [ -n "$id" ]; then
    gh api -X PUT "repos/$repo/rulesets/$id" --input "$file" >/dev/null && echo "  updated ruleset: $name"
  else
    gh api -X POST "repos/$repo/rulesets" --input "$file" >/dev/null && echo "  added ruleset: $name"
  fi
}

ruleset master.json
ruleset tags.json
if [ "$private" = "false" ]; then
  # Only where hosted CI runs for every pull request: the private repository's hosted runners are unpaid
  # and its self-hosted Mac is often off, so a required check there would block every merge.
  ruleset master-checks.json
fi

try() { # $1 = what, rest = gh api arguments
  local what="$1"; shift
  if gh api "$@" >/dev/null 2>&1; then echo "  $what"; else echo "  ! $what: not available for this repository or plan"; fi
}

try "branches are deleted after their pull request merges" -X PATCH "repos/$repo" -F delete_branch_on_merge=true
try "Dependabot alerts on" -X PUT "repos/$repo/vulnerability-alerts"
try "Dependabot security fixes on" -X PUT "repos/$repo/automated-security-fixes"
try "workflows get a read-only token unless they ask for more; Actions may open the release pull request" \
  -X PUT "repos/$repo/actions/permissions/workflow" \
  -f default_workflow_permissions=read -F can_approve_pull_request_reviews=true
if [ "$private" = "false" ]; then
  try "secret scanning and push protection on" -X PATCH "repos/$repo" --input - <<'JSON'
{"security_and_analysis": {"secret_scanning": {"status": "enabled"}, "secret_scanning_push_protection": {"status": "enabled"}}}
JSON
  try "private vulnerability reporting on" -X PUT "repos/$repo/private-vulnerability-reporting"
  try "workflows from forks wait for your approval (every outside contributor)" \
    -X PUT "repos/$repo/actions/permissions/fork-pr-contributor-approval" -f approval_policy=all_external_contributors
fi
echo "Done. Check: https://github.com/$repo/rules"
