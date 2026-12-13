# Compute plugins (ADR-041)

Plugins that train a Fusion job on a rented GPU. Each is a WebAssembly node in the group `compute/train`, run in
Fusion's own sandbox; it reaches only its provider's hosts.

| Plugin | Where it trains | What you set (Settings › Plugins) |
|---|---|---|
| `runpod` | A RunPod GPU pod, with a network volume made for the run | API key (pods and network volumes), S3 API key and secret, data center (one with the S3 API), GPU type |
| `aws` | An Amazon SageMaker training job | Access key and secret, region, an S3 bucket there, a SageMaker execution role that can read and write it, instance type, price per hour (optional) |
| `lambda` | A Lambda GPU instance, with a filesystem made for the run (reached through the Filesystem S3 Adapter) | Cloud API key, Filesystem S3 Adapter key and secret, region (one with the adapter), instance type, an SSH key name |
| `azure` | An Azure Machine Learning command job (serverless, or your compute cluster) | Service principal (tenant, client id, secret), subscription, resource group, workspace, datastore, VM size or cluster, price per hour (optional) |

Build and link them: `make plugins` (from the repository's folder), then restart Fusion and set the keys. Then
Datasets › Fine-tune › Speech shows "Train on …" for each one set up.

What leaves your computer: the run's folder (your clips and corrected words) and your whisper model, uploaded to
the provider you pressed, only when you press it. When the run ends, the plugin deletes the pod and the volume
(RunPod), the files in your bucket (AWS), the instance and its filesystem (Lambda) or the files in the datastore
(Azure); if it can't, Fusion says what's left and where.

Costs: the GPU bills until the run ends. A run stops itself after "Stop after this many hours" (4 by default), and
Stop in Fusion stops it there, even after Fusion restarted. Before a run Fusion asks the plugin its price (`quote`)
and starts only if price × hours fits your AI budget; what the run cost is written to Settings › AI spend when it
ends. Jobs over 5 GB upload in parts (S3 multipart). The guide: docs/user/remote-training.md.

Try one with real keys before your own clips go there: `fusion train-remote check <id>` (spends nothing) and
`fusion train-remote trial <id>` (whisper tiny on invented clips, 20 minutes at most).

The contract, for writing another one: `kit/src/lib.rs` and ADR-041 in `rust/DECISIONS.md`.
