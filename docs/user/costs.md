# Costs

Fusion runs on your computer and costs nothing by itself. Some things you turn on reach out to services that charge:
a paid AI model, a plugin that calls a paid web service, AWS (S3, Lambda, queues, Bedrock), a rented machine or a
GPU cloud, or training a model on RunPod, Lambda, Azure or OpenAI. All of them go through one place, so you always
know what something will cost before it runs, and nothing expensive starts without you.

## What happens every time

1. **Estimated before it runs.** From the provider's own price when it gives one (a machine's hourly price, a
   training run's quote), otherwise from Fusion's price table: your own prices first, then Fusion's defaults
   (common AWS prices, dated).
2. **Checked against your budgets.** The month for all of Fusion, each workflow's month, a run, one file in a run
   ([AI budgets](ai-budgets.md)), and now a month per kind: rented machines, remote training, AWS, plugins' calls
   out. Over a budget, it waits for room (or fails, if you chose that).
3. **Your OK, when it matters.** Rented machines and training runs always ask first. Anything else asks when one
   use would cost more than **$1** (change it in Settings › Costs). Small things, such as an S3 upload for a few
   hundredths of a cent, just go.
4. **The real cost written down.** The provider's bill when it gives one (OpenRouter tells Fusion what each call
   cost; training plugins report what the run was billed), otherwise the estimate, marked as an estimate. Machines
   are counted by the hour while they run.

## Saying yes or no

When something waits for your OK, a button appears in the header (**1 cost to OK**). It opens **Settings ›
Costs**, where each waiting use shows what it is, why it asked and about how much it costs. Press **Yes** to let it
run up to the amount in *Allow up to* (raise it to give room for more of the same), or **No**.

![Settings › Costs: two uses waiting for your OK (a training run and a rented machine) with Yes and No, this month by kind, and a machine running by the hour](../screenshots/brochure/costs.jpg)

- A yes covers the same service for the same workflow until the amount is used, for 24 hours (change it in
  Settings › Costs). Asking again inside that doesn't ask you twice.
- A workflow step that waits for your OK picks up again by itself as soon as you answer.
- A rented machine stops by itself when it reaches the amount you allowed, or when a budget is reached.
- Pressing **Start** in a training price box, or `fusion train-remote … --yes` (or answering *y*), is your yes:
  it isn't asked again.

## Seeing what it cost

Settings › Costs shows this month by kind (model calls, plugins' calls out, AWS, rented machines, training), by
service (`aws:s3:PutObject`, `machine:runpod:A40`, `http:api.example.com`), and what is running by the hour now.
Settings › AI spend below it still has the model calls in detail.

![The rest of Settings › Costs: what runs by the hour now, when to ask first, how long a yes lasts, and a month's cap per kind](../screenshots/brochure/costsbudgets.jpg)

## Prices for other services

Add your own in the price file's `services` list (`<home>/prices.json`), per `request`, `hour`, `gb`, `minute` or
`character`:

```json
{"services": [
  {"match": "http:api.deepgram.com", "unit": "request", "usd": 0.0043},
  {"match": "aws:s3:*", "unit": "request", "usd": 0.000005}
]}
```

A plugin's calls out are named by what they reach: AWS operations as `aws:<service>:<operation>` (worked out from
the address and AWS's own headers), any other host as `http:<host>`. A host with no price costs nothing and isn't
written down.

## For plugin and node authors

Anything new that spends money calls the same layer in `fusion_spend` (ADR-112): describe the use
(`Use::new(Kind::Machine, "machine:lambda:gpu_1x_a10").quantity(4.0, "hour").at(0.75)`), `ask` before, then
`record_cost` after, or `meter_start` / `meter_tick` / `meter_stop` for something that runs by the hour. A step
turns a refusal into "waiting for a budget" or "waiting for your OK" with `fusion_steps::budget::held`. The API:
`GET /api/spend/grants`, `POST /api/spend/grants/{id}` (`{"answer": "yes", "cap_usd": 5}`), `POST /api/spend/cost`
(what a use would cost and whether it would ask), `GET /api/spend/meters`.

### Plugin jobs that bill by the hour

A plugin node whose job runs on its own (a SageMaker training or processing job, a Batch or ECS task) adds `meter`
to its replies, and Fusion does the rest:

1. **Quote first.** Before starting anything, reply `{"pending": true, "meter": {"key": "train", "service":
   "aws:sagemaker:ml.g5.xlarge", "usd_per_hour": 1.41, "hours": 3, "what": "fine-tune on ml.g5.xlarge",
   "running": false}, "retry_after_s": 1}`. Fusion checks the budgets and, if it needs one, asks for your OK. Until
   then the item waits ("waiting for your OK"); when you answer, the node is called again from the start.
2. **Start on the next call.** Called again with its checkpoint, the node starts the job and replies `pending`
   with `"running": true` in `meter` on every poll. Fusion meters it by the hour.
3. **Stop when told.** When the OK's cap or a budget is reached, the next call's checkpoint carries
   `"fusion_stop": "<why>"`: stop the job and reply with outputs (or an error).
4. **The bill.** The final reply's `cost` (USD) is the real bill; Fusion adds whatever it came to beyond what was
   metered.
