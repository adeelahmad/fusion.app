#!/bin/sh
# The AWS layer (rust/plugins/compute/kit, aws::) against moto, an AWS emulator, on this computer: every
# protocol with real answers and errors, no AWS account, nothing spent. moto runs from a venv in
# $HOME/scratch (development only; never shipped). Usage: sh rust/tools/aws_emulator_e2e.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
venv=${MOTO_VENV:-$HOME/scratch/moto-venv}
port=${MOTO_PORT:-5055}
export TMPDIR=${TMPDIR:-$HOME/scratch/tmp}
mkdir -p "$TMPDIR"
[ -x "$venv/bin/moto_server" ] || { python3 -m venv "$venv" && "$venv/bin/pip" install -q 'moto[server]==5.2.7'; }
"$venv/bin/moto_server" -p "$port" >"$TMPDIR/moto.log" 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null' EXIT
i=0; until curl -s "http://127.0.0.1:$port/moto-api/" >/dev/null 2>&1; do i=$((i+1)); [ $i -gt 50 ] && { cat "$TMPDIR/moto.log"; exit 1; }; sleep 0.2; done
cd "$here/../plugins/compute/kit"
FUSION_AWS_EMULATOR="http://127.0.0.1:$port" cargo test --release --test emulator -- --test-threads=1
