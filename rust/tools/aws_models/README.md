# AWS operations for plugins (ADR-108)

`rust/plugins/compute/kit/src/aws/model.rs` is generated from AWS's own Smithy models (awslabs/aws-sdk-rust,
`aws-models/`), pinned to the commit in `fetch.sh` and checked against `SHA256SUMS`. Only the operations in
`ops.txt` are kept, with what a call needs (method, URI, each member's snake_case name, wire names and HTTP
location).

To add an operation: add `<model> <Operation>` to `ops.txt`, then

```sh
sh rust/tools/aws_models/fetch.sh          # models into $HOME/scratch/aws-models (AWS_MODELS to change)
python3 -I rust/tools/aws_models/gen.py    # writes model.rs
sh rust/tools/aws_emulator_e2e.sh          # the layer against moto on this computer
```

A new model file also needs its line in `SHA256SUMS` (`sha256sum <model>.json`). To move to newer models, change
`COMMIT` in `fetch.sh`, delete the downloaded files, fetch, update `SHA256SUMS` and generate again. Nothing here is
built into Fusion but `model.rs`.
