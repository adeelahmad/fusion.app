#!/usr/bin/env bash
# Fusion's one version, kept the same in every file that carries it.
#
#   scripts/version.sh            print the version (rust/config's VERSION, the source of truth)
#   scripts/version.sh check      fail, naming the file, when any file disagrees
#   scripts/version.sh set X.Y.Z  write X.Y.Z into every file (and the lockfiles that repeat it)
#
# The files: rust/config/src/lib.rs (VERSION, what `fusion --version` and the web app show), pytts/__init__.py
# (the Python reference; a test keeps the two equal), web/package.json (+ lock), and the desktop app:
# desktop/Cargo.toml's workspace version (+ Cargo.lock), src-tauri/tauri.conf.json, ui-react/package.json (+ lock).
# And the iPhone and iPad app: ios/Config.xcconfig (MARKETING_VERSION).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

CONFIG=rust/config/src/lib.rs
PY=pytts/__init__.py
JSON_FILES=(web/package.json web/package-lock.json desktop/src-tauri/tauri.conf.json
  desktop/ui-react/package.json desktop/ui-react/package-lock.json)
DESKTOP_TOML=desktop/Cargo.toml
IOS_CONFIG=ios/Config.xcconfig

current() { sed -n 's/^pub const VERSION: &str = "\([^"]*\)";.*/\1/p' "$CONFIG"; }

# every file's version, one "file<TAB>version" line each
each() {
  printf '%s\t%s\n' "$CONFIG" "$(current)"
  printf '%s\t%s\n' "$PY" "$(sed -n 's/^__version__ = "\([^"]*\)".*/\1/p' "$PY")"
  for f in "${JSON_FILES[@]}"; do
    [ -f "$f" ] || continue
    printf '%s\t%s\n' "$f" "$(node -e 'const j=require(require("path").resolve(process.argv[1]));process.stdout.write(String(j.version??""));' "$f")"
  done
  # [workspace.package] version in the desktop app
  printf '%s\t%s\n' "$DESKTOP_TOML" "$(awk '/^\[workspace\.package\]/{w=1;next} /^\[/{w=0} w && /^version *=/{gsub(/.*= *"|".*/,"");print;exit}' "$DESKTOP_TOML")"
  printf '%s\t%s\n' "$IOS_CONFIG" "$(sed -n 's/^MARKETING_VERSION = //p' "$IOS_CONFIG")"
}

semver_ok() { [[ "$1" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?$ ]]; }

case "${1:-}" in
  "") current ;;
  check)
    want=$(current); bad=0
    while IFS=$'\t' read -r f v; do
      if [ "$v" != "$want" ]; then echo "$f has version \"$v\", but Fusion's version is $want ($CONFIG). Run: scripts/version.sh set $want" >&2; bad=1; fi
    done < <(each)
    [ $bad = 0 ] && echo "Every file says $want."
    exit $bad ;;
  set)
    new="${2:-}"
    semver_ok "$new" || { echo "\"$new\" isn't a version like 2.18.0" >&2; exit 2; }
    sed -i.bak "s/^pub const VERSION: &str = \"[^\"]*\";/pub const VERSION: \&str = \"$new\";/" "$CONFIG" && rm -f "$CONFIG.bak"
    sed -i.bak "s/^__version__ = \"[^\"]*\"/__version__ = \"$new\"/" "$PY" && rm -f "$PY.bak"
    for f in "${JSON_FILES[@]}"; do
      [ -f "$f" ] || continue
      # change only the version strings (top-level, and a lockfile's own package), keeping the file's layout
      node -e '
        const fs=require("fs"), f=process.argv[1], v=process.argv[2];
        let t=fs.readFileSync(f,"utf8"); const j=JSON.parse(t);
        const n=(j.packages && j.packages[""]) ? 2 : 1; let k=0;
        t=t.replace(/("version"\s*:\s*)"[^"]*"/g,(m,p)=>(k++<n ? p+JSON.stringify(v) : m));
        const o=JSON.parse(t);
        if (o.version!==v || (n===2 && o.packages[""].version!==v)) { console.error(f+": could not set the version"); process.exit(1); }
        fs.writeFileSync(f,t);' "$f" "$new"
    done
    awk -v v="$new" '/^\[workspace\.package\]/{w=1} /^\[/ && !/^\[workspace\.package\]/{w=0}
      w && /^version *=/ && !d {sub(/"[^"]*"/,"\"" v "\""); d=1} {print}' "$DESKTOP_TOML" > "$DESKTOP_TOML.new" && mv "$DESKTOP_TOML.new" "$DESKTOP_TOML"
    sed -i.bak "s/^MARKETING_VERSION = .*/MARKETING_VERSION = $new/" "$IOS_CONFIG" && rm -f "$IOS_CONFIG.bak"
    # the desktop app's own crates carry the workspace version in its Cargo.lock
    if command -v cargo >/dev/null; then
      cargo update --workspace --offline --quiet --manifest-path "$DESKTOP_TOML" 2>/dev/null ||
        cargo update --workspace --quiet --manifest-path "$DESKTOP_TOML"
    fi
    "$0" check ;;
  *) sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
