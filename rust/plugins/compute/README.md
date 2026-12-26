# Compute plugins (ADR-041)

Plugins that train a Fusion job on a rented GPU. Each is a WebAssembly node in the group `compute/train`, run in
Fusion's own sandbox; it reaches only its provider's hosts.

| Plugin | Where it trains | What you set (Settings › Plugins) |
|---|---|---|
| `runpod` | A RunPod GPU pod; the job and the result go through the pod's own HTTPS proxy (or, with the optional S3 keys, a network volume made for the run) | API key (pods; network volumes too for the S3 way), GPU type, data center; S3 API key and secret only for jobs over 20 GB |
| `aws` | An Amazon SageMaker training job | Access key and secret, region, an S3 bucket there, a SageMaker execution role that can read and write it, instance type, price per hour (optional) |
| `lambda` | A Lambda GPU instance, with a filesystem made for the run (reached through the Filesystem S3 Adapter) | Cloud API key, Filesystem S3 Adapter key and secret, region (one with the adapter), instance type, an SSH key name |
| `azure` | An Azure Machine Learning command job (serverless, or your compute cluster) | Service principal (tenant, client id, secret), subscription, resource group, workspace, datastore, VM size or cluster, price per hour (optional) |

`lambda` has a second node, `machine` (`compute/machine`, ADR-134). It rents GPU instances for a pool that runs Fusion's
own GPU steps: docs/user/rented-machines.md, GPU pools.

They come built into Fusion's releases: Fusion unpacks them into `plugins/.bundled/` in its home on start (a copy of
your own, installed or linked, wins). Built from source, `make plugins` builds them as WebAssembly and into `fusion`;
restart Fusion and set the keys. Then
Datasets › Fine-tune › Speech shows "Train on …" for each one set up.

What leaves your computer: the run's folder (your clips and corrected words) and your whisper model, uploaded to
the provider you pressed, only when you press it. When the run ends, the plugin deletes the pod (and the volume, if
it made one) (RunPod), the files in your bucket (AWS), the instance and its filesystem (Lambda) or the files in the datastore
(Azure); if it can't, Fusion says what's left and where.

Costs: the GPU bills until the run ends. A run stops itself after "Stop after this many hours" (4 by default), and
Stop in Fusion stops it there, even after Fusion restarted. Before a run Fusion asks the plugin its price (`quote`)
and starts only if price × hours fits your AI budget; what the run cost is written to Settings › AI spend when it
ends. Jobs over 5 GB upload in parts (S3 multipart). The guide: docs/user/remote-training.md.

Try one with real keys before your own clips go there: `fusion train-remote check <id>` (spends nothing) and
`fusion train-remote trial <id>` (whisper tiny on invented clips, 20 minutes at most).

The contract, for writing another one: `kit/src/lib.rs` and ADR-041 in `rust/DECISIONS.md`.

## AWS calls for any plugin (ADR-108)

`kit/src/aws/` signs and sends any operation listed in `rust/tools/aws_models/ops.txt`, in its service's protocol:

```rust
let aws = Aws::from_job(&job).map_err(|f| f.reply())?;   // keys, region, endpoint, role to assume
let sent = aws.call("sqs", "SendMessage", &json!({"queue_url": q, "message_body": "hi"}), json!({}));
```

Params are snake_case (or AWS's own names); answers are snake_case; errors are `Fault`s whose `reply()` is the node's
error reply (throttling waits, AWS's trouble retries, the rest says what to check). Settings: `access_key_id`,
`secret_access_key`, `session_token`, `region`, `endpoint` or `<service>_endpoint` (an emulator), `assume_role_arn`,
`external_id`. Try it against moto: `sh rust/tools/aws_emulator_e2e.sh`.

