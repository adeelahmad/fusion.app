#!/bin/sh
# Fusion's speech trainer on a computer with a GPU, as a compute plugin runs it (ADR-041): in the unpacked job,
# with job/ (the run's folder) and base/ (the owner's model as safetensors). Python 3.12 and an NVIDIA GPU; the
# pinned packages (torch from PyPI, built for CUDA) into ./venv. The result, job/out/ with train.log and
# exit_code, goes to $FUSION_RESULT as a tar, whether training worked or not. How far it is (the end of
# out/progress.jsonl) goes to $FUSION_PROGRESS every 20 seconds, when that's set, for Fusion to show.
set -u
ROOT=$(pwd)
RESULT=${FUSION_RESULT:-$ROOT/out.tar}
LIMIT=${FUSION_MAX_SECONDS:-14400}
mkdir -p job/out
train() {
  set -e
  nvidia-smi --query-gpu=name,driver_version,memory.total --format=csv,noheader 2>&1 || true
  # an image without python3-venv: its own Python, which Ubuntu 24.04 guards (PEP 668) unless told
  if python3 -m venv "$ROOT/venv" 2>/dev/null; then PY="$ROOT/venv/bin/python"; else PY=python3; export PIP_BREAK_SYSTEM_PACKAGES=1; fi
  export PIP_DISABLE_PIP_VERSION_CHECK=1 HF_HOME="$ROOT/hf"
  echo '{"phase": "installing"}' >> job/out/progress.jsonl
  "$PY" -m pip install -q -r job/requirements.txt
  # the GPU rented for this has to be one torch can use: never train on its CPU by mistake (2026-12-07)
  "$PY" -c "import sys, torch; ok = torch.cuda.is_available(); print('torch', torch.__version__, 'CUDA', torch.version.cuda, 'GPU', torch.cuda.get_device_name(0) if ok else 'none'); sys.exit(0 if ok else 3)" \
    || { echo "torch can't use this GPU: its driver may be older than torch's CUDA"; exit 3; }
  cd job
  timeout "$LIMIT" "$PY" train.py --job . --base ../base --device cuda
}
TELL=
if [ -n "${FUSION_PROGRESS:-}" ]; then
  mkdir -p "$(dirname "$FUSION_PROGRESS")"
  while :; do
    [ -f "$ROOT/job/out/progress.jsonl" ] && tail -n 3 "$ROOT/job/out/progress.jsonl" > "$FUSION_PROGRESS.part" 2>/dev/null \
      && mv "$FUSION_PROGRESS.part" "$FUSION_PROGRESS" 2>/dev/null
    sleep 20
  done &
  TELL=$!
fi
(train) > job/out/train.log 2>&1
echo $? > job/out/exit_code
[ -n "$TELL" ] && kill "$TELL" 2>/dev/null
mkdir -p "$(dirname "$RESULT")"
tar -cf "$RESULT.part" -C job out && mv "$RESULT.part" "$RESULT"
