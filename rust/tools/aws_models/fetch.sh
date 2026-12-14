#!/bin/sh
# Downloads the pinned AWS Smithy models (awslabs/aws-sdk-rust, aws-models/) that ops.txt names into
# $AWS_MODELS (default $HOME/scratch/aws-models) and checks them against SHA256SUMS. Development only: the models
# are never shipped; gen.py turns the operations Fusion uses into rust/plugins/compute/kit/src/aws/model.rs.
set -eu
COMMIT=b0d1473f7b7ed551645168557c97350bb1702429
here=$(cd "$(dirname "$0")" && pwd)
out=${AWS_MODELS:-$HOME/scratch/aws-models}
mkdir -p "$out"
for m in $(grep -v '^#' "$here/ops.txt" | awk 'NF {print $1}' | sort -u); do
  [ -f "$out/$m.json" ] || curl -fsS -o "$out/$m.json" \
    "https://raw.githubusercontent.com/awslabs/aws-sdk-rust/$COMMIT/aws-models/$m.json"
done
cd "$out" && sha256sum -c "$here/SHA256SUMS"
