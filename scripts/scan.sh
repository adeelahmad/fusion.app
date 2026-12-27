#!/usr/bin/env bash
# Security scans before a release: secrets in the whole git history, known advisories in every lockfile, and
# licences that would not fit an MIT program. Tools are built from source with cargo/go the first time.
#
#   scripts/scan.sh            # all three
#   scripts/scan.sh secrets    # or deps, or licences
#
# Advisories listed in IGNORE are known and can't be fixed until upstream moves; docs/security/scan.md says why
# each one does not reach Fusion's own use. Anything else fails the scan.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
what="${1:-all}"
fail=0

# hickory/rustls 0.21/rustls-webpki 0.101/capnp: only through cloudflare-quick-tunnel 0.3.1 (the optional MCP tunnel)
# curve25519-dalek 4: through microsandbox -> age (the sandbox's own image keys), AVX-512 backend only
# heapless 0.8: only through flacenc 0.5.1 (FLAC encoding), which uses heapless::Vec of integers, none of the advised types
# rsa (RUSTSEC-2023-0071, the timing of private keys): through openidconnect, which only checks signatures with public keys
IGNORE=(RUSTSEC-2023-0071 RUSTSEC-2025-0143 RUSTSEC-2026-0620 RUSTSEC-2026-0119 RUSTSEC-2026-0487 RUSTSEC-2026-0489 RUSTSEC-2026-0490
  RUSTSEC-2026-0491 RUSTSEC-2026-0505 RUSTSEC-2026-0511 RUSTSEC-2026-0512 RUSTSEC-2026-0514 RUSTSEC-2026-0530
  RUSTSEC-2026-0531 RUSTSEC-2026-0550 RUSTSEC-2026-0551 RUSTSEC-2026-0098 RUSTSEC-2026-0099 RUSTSEC-2026-0104
  RUSTSEC-2026-0382 RUSTSEC-2026-0346 RUSTSEC-2026-0349
  RUSTSEC-2026-0574 RUSTSEC-2026-0575 RUSTSEC-2026-0576 RUSTSEC-2026-0577 RUSTSEC-2026-0578 RUSTSEC-2026-0579
  RUSTSEC-2026-0580 RUSTSEC-2026-0581 RUSTSEC-2026-0582)

# Known in one lockfile only; the same advisory anywhere else fails the scan.
# zbus 5 (RUSTSEC-2026-0724): in the desktop app on Linux, only through tauri -> tray-icon -> ksni 0.3 (the tray icon's
# own D-Bus connection). Added 27 Dec 2026; goes when tray-icon takes ksni 0.4. After the date below the scan says to look.
DESKTOP_IGNORE=(RUSTSEC-2026-0724)
DESKTOP_LOOK_AGAIN=2027-03-31

need() { command -v "$1" >/dev/null || { echo "installing $1"; eval "$2" >/dev/null 2>&1 || { echo "could not install $1" >&2; exit 2; }; }; }

if [ "$what" = all ] || [ "$what" = secrets ]; then
  PATH="$PATH:$(go env GOPATH 2>/dev/null)/bin"
  need gitleaks "go install github.com/zricethezav/gitleaks/v8@latest"
  echo "== secrets (whole history)"
  gitleaks git --no-banner --redact -c .gitleaks.toml . || fail=1
fi

if [ "$what" = all ] || [ "$what" = deps ]; then
  need cargo-audit "cargo install cargo-audit --locked"
  echo "== advisories"
  args=(); for id in "${IGNORE[@]}"; do args+=(--ignore "$id"); done
  [[ "$(date +%F)" > "$DESKTOP_LOOK_AGAIN" ]] && echo "  desktop/Cargo.lock: see whether ${DESKTOP_IGNORE[*]} still has to be ignored"
  for lock in $(git ls-files '*Cargo.lock'); do
    here=("${args[@]}")
    [ "$lock" = desktop/Cargo.lock ] && for id in "${DESKTOP_IGNORE[@]}"; do here+=(--ignore "$id"); done
    cargo audit -q -f "$lock" "${here[@]}" >/dev/null 2>&1 || { echo "  $lock:"; cargo audit -q -f "$lock" "${here[@]}" 2>&1 | grep -E '^(Crate|ID|Title|Solution)' | sed 's/^/    /'; fail=1; }
  done
  for d in web desktop/ui-react; do
    (cd "$d" && npm audit --package-lock-only --omit=dev --audit-level=critical >/dev/null) || { echo "  $d: npm audit found critical advisories"; fail=1; }
  done
fi

if [ "$what" = all ] || [ "$what" = licences ]; then
  echo "== licences (strong copyleft in what ships)"
  for ws in rust/app desktop rust/plugins; do
    cargo metadata --format-version 1 --locked --manifest-path "$ws/Cargo.toml" 2>/dev/null | python3 -I -c '
import json, sys
bad = []
for p in json.load(sys.stdin)["packages"]:
    lic = p.get("license") or ""
    if p["source"] is None:
        continue
    options = [o.strip("() ") for o in lic.replace("/", " OR ").split(" OR ")]
    if lic and all(("GPL" in o and "LGPL" not in o) or "AGPL" in o or "SSPL" in o for o in options):
        bad.append(f"{p['name']} {p['version']}: {lic}")
bad and print("\n".join("  " + b for b in bad))
sys.exit(1 if bad else 0)' || fail=1
  done
fi

[ $fail = 0 ] && echo "scan: clean (known, documented advisories ignored)" || echo "scan: something needs a look (above)"
exit $fail
