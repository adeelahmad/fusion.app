# Training on a rented GPU (RunPod, AWS, Lambda, Azure)

Fusion can fine-tune your whisper model on a GPU you rent by the hour instead of on your computer.
Four compute plugins ship with Fusion: **RunPod** (a GPU pod), **AWS SageMaker** (a training job), **Lambda** (a GPU
instance) and **Azure Machine Learning** (a command job). All are off until you link them and give them keys; nothing
leaves your computer until you press "Train on …" for one of them.

## The short way

Open **Datasets › Fine-tune › Speech**. Under each rented-GPU button, Fusion asks for whatever key that plugin
doesn't have yet (for RunPod, only the API key: [RunPod › Settings › API Keys](https://www.runpod.io/console/user/settings),
with pods read and write). Paste it and press **Train on RunPod**: Fusion saves the key (in your keychain), asks the
price, and shows it in a confirm box. Press **Start**. Five steps: open the page, paste the key, press Train, confirm
the price, wait. The key is asked only once. AWS, Lambda and Azure ask for their keys the same way, all on that page.

RunPod needs no S3 key any more: with the S3 keys left empty, Fusion uploads the job to the pod itself and fetches
the result from it, through the pod's own HTTPS address (`https://<pod>-8000.proxy.runpod.net`), in 32 MiB pieces,
with a one-time token only that run knows. No network volume is made, so there's no storage to pay for or clean up.
Jobs over 20 GB still need the S3 keys (below).

## Set it up once (everything else)

1. Nothing to install: the plugins come built into Fusion's releases and show in Settings › Plugins. (Built from
   source? Run `make plugins` in Fusion's folder, then restart Fusion: it builds them into `fusion`.)
2. Settings › Plugins, then the plugin you want:
   - **RunPod:** an API key (RunPod › Settings › API Keys, with pods read and write), the GPU type (an RTX 4090 by
     default) and Secure or Community cloud. Optional: an S3 API key and its secret (RunPod › Settings › S3 API
     Keys; the API key then also needs network volumes) and a data center that has the S3 API (EU-RO-1 by default),
     for jobs over 20 GB: with both set, the job goes through a network volume instead of the pod's HTTPS address.
     Turn on **spot** to rent an interruptible pod at a bid (yours, or RunPod's lowest bid now when you leave it at
     0): it costs less, but RunPod can take it back. Spot needs the S3 keys, because training resumes from the network
     volume: when RunPod takes the pod back, Fusion removes it and starts another on the same volume, and training goes
     on from the last finished epoch. After 6 such restarts the run gives up and says so. Spot pods go through
     RunPod's GraphQL API, which RunPod plans to retire in early 2027.
   - **AWS SageMaker:** an access key and secret, the region, an S3 bucket in that region, a SageMaker execution
     role that can read and write that bucket, and the instance type (`ml.g5.xlarge` by default). Turn on spot
     capacity to pay less (the job may wait for a machine).
   - **Lambda:** a Cloud API key (Lambda › API keys), a Filesystem S3 Adapter key and its secret for your region
     (Lambda › API keys › Filesystem S3 Adapter), a region that has the adapter (us-east-3 by default; us-east-2 and
     us-midwest-2 too), the instance type (`gpu_1x_a10` by default) and the name of one of your SSH keys (Lambda
     puts one on every instance; Fusion doesn't use it). "Let the instance end itself" is off by default: on, the
     instance ends itself as soon as it's done even if Fusion is closed, but your API key is then written onto
     that instance.
   - **Azure Machine Learning:** a service principal (an app registration with a client secret) that is Contributor
     on the workspace and Storage Blob Data Contributor on its storage account; its tenant id, client id and secret;
     the subscription, resource group and workspace; the datastore (`workspaceblobstore` by default); and the VM
     size (`Standard_NC4as_T4_v3` by default, serverless) or the name of a compute cluster of yours. The trainer
     runs in a Docker image (the same PyTorch image RunPod uses, by default).
3. "Stop after this many hours" (4 by default) is the most a run may take. It also caps what a run can cost.

The keys are kept in your system's own secret store (Keychain, Credential Manager or Secret Service) when Fusion
keeps its secrets there, which it does by default; otherwise in `plugin-secrets.json` in Fusion's folder, readable
only by you.

## Try it first, on invented data

Before your own clips go anywhere, try the plugin with your real keys. From a terminal:

```sh
fusion train-remote check runpod     # or aws, lambda, azure: keys, storage, GPU, role and price; nothing is trained
fusion train-remote trial runpod     # the whole loop on invented clips; asks before it spends
```

**check** costs nothing, or a tiny fraction of a cent. For RunPod it reads the GPU catalog; with the S3 keys set it
also makes a 10 GB volume, writes, reads and deletes a small file through them, then removes the volume (without
them it says the job will go through the pod's HTTPS address). For AWS it asks who the key
is, writes, reads and deletes a small file in the bucket, lists SageMaker training jobs, and reads the execution
role when the key may. For Lambda it reads the instance types (the price, and whether one is free in your region),
looks for your SSH key, makes a filesystem, writes, reads and deletes a small file through the S3 Adapter keys, then
deletes the filesystem. For Azure it signs in as the service principal, finds the workspace, writes, reads and
deletes a small file in the datastore, and looks up the VM size's price. It prints each part as `ok` or `FAIL`, with
what to fix. The same check is on the API:
`POST /api/tune/speech/train` with `{"where": "plugin:runpod", "check": true}`.

**trial** shows the price and the most it may cost, then asks. It uploads invented clips (tones with invented
words) and whisper tiny (75 MB, fetched once and checked against its SHA-256), never anything of yours. It trains
for a few steps on the GPU, brings the result back and reads it, and the plugin removes what it made there:

- **RunPod:** the cheapest GPU with stock in your data center, unless you pass `--gpu`. Add `--cloud COMMUNITY`
  to pay less.
- **AWS:** an `ml.g4dn.xlarge`, unless you pass `--instance`.
- **Time limit:** it stops itself after 20 minutes (`--minutes N`, never more than the plugin's own "Stop after"
  setting).
- **Budget:** your AI budget is checked first, and what it cost goes to Settings › AI spend.
- **Stopping:** Ctrl-C stops it there too.

It prints the end of the trainer's log and writes a report to `tune/speech/trial/last.json` in Fusion's folder.
Nothing is imported: your models and settings stay as they are.

## Train

Datasets › Fine-tune › Speech. Under the buttons, each plugin shows its price, for example "1 × NVIDIA GeForce RTX
4090 (secure cloud) in EU-RO-1: $0.69 an hour, at most $2.77 (4 h)". Press **Train on RunPod** (or AWS). Fusion:

1. packs your corrected clips, their words and your whisper model into one file;
2. uploads it to the provider (in parts when it's over 5 GB);
3. starts the GPU, which installs the trainer and trains;
4. downloads the result, merges it into a copy of your model and measures it, as after training on your computer;
5. deletes what it made there: the pod and its volume (RunPod), the files in your bucket (AWS), the instance and its
   filesystem (Lambda), or the files in the datastore (Azure). If it can't, it says what's left and where.

While it runs, the run's card shows what it is doing and about how much it has cost so far. **Stop** stops it on the
provider too, even after Fusion restarted. Transcription switches to the new model only when you press "Use it".

## What it costs, and your budget

- **Before a run:** Fusion asks the plugin its hourly price. RunPod's comes from RunPod's own catalog (with spot,
  it's your bid, the most the pod may cost; marked "about"). AWS's comes
  from your "Price per hour" setting, or else from Fusion's table of us-east-1 list prices (marked "about": other
  regions cost a little more). Lambda's comes from Lambda's own price list. Azure's comes from your "Price per hour"
  setting, or else from Azure's public price list for that VM size in your region (Linux, pay as you go; marked
  "about"). The most a run may cost is that price times "Stop after this many hours".
- **Your AI budget:** if you set a monthly budget (Settings › AI spend), a run starts only when that most it may cost
  fits what's left. Otherwise Fusion says how much it would need and what to change: fewer hours in the plugin's
  settings, or a higher budget. If a plugin can't give a price while a budget is set, the run doesn't start.
- **After a run:** what it cost is written to Settings › AI spend, under "training", however the run ended
  (finished, failed or stopped). AWS's figure is SageMaker's own billable time at the hourly price (spot savings
  included); RunPod's is the pod's own hourly rate for the time it ran, plus its volume's storage; Lambda's and
  Azure's are the hourly price for the time from start to end (Azure's queue time included, so it may be a little
  high).

The figures are Fusion's own counts from the providers' prices, not your invoice. Check your provider's billing page
for the exact amount.

## What leaves your computer

Your clips for the corrected lines, their words, and your whisper model, uploaded to the provider you pressed, only
when you press it. They are deleted there when the run ends.

## For agents

The same is on the API:

- `GET /api/tune/speech`: `places` lists the compute plugins (`where: plugin:runpod`, `plugin:aws`, `plugin:lambda`,
  `plugin:azure`).
- `POST /api/tune/speech/train` with `{"where": "plugin:runpod", "quote": true}`: the price only, nothing made
  (`{quote: {usd_per_hour, max_hours, max_usd, estimated, what}}`).
- `POST /api/tune/speech/train` with `{"where": "plugin:runpod"}`: trains there (400 with the reason when it would
  cross a budget).
- `GET /api/tune/speech/runs/{name}`: the run, with `cost: {usd_per_hour, max_usd, estimated, what, spent}`;
  `POST /api/tune/speech/runs/{name}/stop` stops it.

## If something goes wrong

- **"maybe no RTX 4090 is free in EU-RO-1 now":** pick another GPU type or data center in the plugin's settings.
- **RunPod spot: "no other could start yet":** no spot pod of that type is free at your bid. Fusion keeps the volume
  and tries again every few minutes; raise the bid, or turn spot off for this run.
- **RunPod spot: "taken back 6 times":** train again without spot, or with a higher bid.
- **SageMaker says the image doesn't exist:** set a current PyTorch training image in the plugin's settings (AWS
  lists them on its Deep Learning Containers page). The default is
  `pytorch-training:2.10.0-gpu-py313-cu130-ubuntu22.04-sagemaker`.
- **"Fusion doesn't know what an ml.… costs":** set "Price per hour" in the AWS plugin's settings.
- **Lambda: "none free there right now":** Lambda has no instance of that type free in that region; pick another
  type, or another region that has the Filesystem S3 Adapter (and an adapter key for it).
- **Lambda: "the filesystem … is still attached":** Fusion ended the instance but the filesystem was still held 20
  minutes later. Delete it in Lambda's console once the instance shows as terminated.
- **Lambda and Fusion closed:** the instance bills until Fusion is open again and sees the result (unless "Let the
  instance end itself" is on). Training itself stops after "Stop after this many hours".
- **Azure: "signing in to Azure: …":** the tenant id, client id or secret is wrong, or the secret expired.
- **Azure: "looking up the datastore …: HTTP 403":** the service principal isn't Contributor on the workspace.
- **Azure: an upload refused with 403:** give the service principal Storage Blob Data Contributor on the workspace's
  storage account.

- **"service limit ... for training job usage is 0":** new AWS accounts may use no GPU instances for training until
  you ask. In the AWS console, go to Service Quotas › Amazon SageMaker and ask for "ml.g4dn.xlarge for training job
  usage" (or your instance type) of at least 1.
- **"torch can't use this GPU":** the pod's driver is older than the trainer's CUDA 13. RunPod pods now ask for
  CUDA 13 or later; on AWS, use a current training image.


These plugins are tested against stand-ins of RunPod's, AWS's, Lambda's and Azure's APIs. On 2026-12-08 every
request they make was checked against each provider's own published description of its API (RunPod v2's OpenAPI,
SageMaker's service model, Lambda Cloud API 1.10, Azure ML 2025-09-01, OpenAI's OpenAPI) and all were valid, and the
whole trial loop ran on a computer's CPU with the real trainer (whisper tiny, invented clips: the adapter learnt and
merged back). They haven't yet been run against real accounts: `fusion train-remote check` then `trial` is that
first real run.
