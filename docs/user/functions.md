# Functions: your Lambda code, on your own machines

A **function** is an AWS Lambda handler that Fusion runs unchanged, on this machine or one of your nodes. It runs in
a sandbox (a small Linux VM) made from **AWS's own Lambda image** for its runtime, with AWS's Runtime Interface
Emulator in front of it, so your handler gets the same event, context, environment variables and error shape it gets
on Lambda. Nothing else needs installing: the image downloads the first time (a few hundred MB, pinned by digest).

![Automate › Functions: a function and its settings](../screenshots/brochure/functions.jpg)

Functions are part of the serverless track (ADR-106): they never touch your recordings, people or other data unless
a flow of yours hands it to them.

## Make one

**Automate › Functions › New function**: give it a name and a runtime. It starts with a small handler you can edit
on the page. To bring code you already have, upload its **deployment package (.zip)**, the same file you'd give
Lambda.

From a terminal:

```sh
fusion functions add hello --code ./hello --runtime python3.12 --handler app.handler
fusion functions add resize --code resize.zip --runtime nodejs22.x --handler index.handler \
  --memory 1024 --timeout 60 --env BUCKET=pictures --net api.example.com --concurrency 3 --event-retries 1
fusion functions ls
```

| Runtime | Language | Handler looks like |
|---|---|---|
| `python3.13`, `python3.12` | Python | `app.handler` (file `app.py`, function `handler`) |
| `nodejs22.x`, `nodejs20.x` | Node.js | `index.handler` (file `index.js` or `index.mjs`) |
| `java21` | Java | `example.Handler::handleRequest` (classes, jars in `lib/`) |
| `ruby3.3` | Ruby | `function.handler` |
| `provided.al2023` | Your own (Rust, Go, C++, a script) | anything your `bootstrap` reads from `_HANDLER` |

## Run it

- **On the page**: type a test event and press **Run**. You see what it returned (or its error), how long it took,
  and what it printed.
- **From a terminal**: `fusion functions invoke hello '{"name": "Sam"}' --logs`.
- **In a workflow**: the **Run a function** node (`function.invoke`). Its input is the event; `result` is what the
  handler returned. A handler's error stops the run with Lambda's error type (`ValueError`, `Runtime.ExitError`,
  `Sandbox.Timedout`, …); turn **Stop the flow when it fails** off to get the error on `failed` instead.
- **From a Step Functions file** (the State machine node, `flow.states`): a Task with `Resource`
  `fusion:function:hello`, a Lambda function ARN ending in `:function:hello`, or `arn:aws:states:::lambda:invoke`
  with `"FunctionName": "hello"` runs your local function. Local first: real AWS Lambda is only called when no local
  function has that name and the AWS plugin is set up. `Retry` and `Catch` match Lambda's error types.

## Warm and cold

The first run starts the function's sandbox (a **cold start**: a second or two, longer the first time while the
image downloads). It then stays **warm** and answers the next runs straight away, until it has been idle for
**Keep warm for** (5 minutes unless you change it). One sandbox runs one invocation at a time, as a Lambda execution
environment does; others wait their turn. Saving new settings or code gives the next run a fresh sandbox, and so does
a run that goes over its time limit. **Stop sandbox** on the page (or `fusion functions stop NAME`) stops it now.

### Several runs at once

Set **Sandboxes at once** (1 unless you change it, up to 20) to let a function answer several calls side by side.
Another sandbox starts only when every one it has is busy, and each stops by itself once it's idle; calls past the
limit wait their turn. Each sandbox takes the function's whole **Memory**: 5 sandboxes of 1,024 MB can take 5 GB. As on
Lambda, two sandboxes share nothing but the code, so don't count on what a handler keeps in memory between runs.
The first sandbox writes what it prints to `logs/invocations.log`, the others to `logs/invocations-2.log` and so on;
the page shows them together.

`fusion functions invoke` from a terminal starts its own sandbox each time (it ends when the command does); the app's
warm sandboxes serve the page, workflows and state machines.

## Layers: code several functions share

A **layer** is code or libraries kept once and used by many functions, as on Lambda: a .zip whose folders follow
Lambda's layout (`python/` for Python modules, `nodejs/node_modules/`, `bin/`, `lib/`, `java/lib/`, `ruby/gems/`).

- **Functions › Layers › New layer**: a name, an optional description and the runtimes it's made for, and its .zip.
  **New .zip** on a layer replaces its files and counts its version up.
- A function lists up to **5 layers** under **Layers** in its settings (names, or layer ARNs ending in the name). When
  its sandbox starts, their files are laid one over the other in that order (a later layer's file wins) and mounted
  read-only at **`/opt`**, where AWS's images already look (`/opt/python`, `/opt/nodejs/node_modules`, `/opt/bin`,
  `/opt/lib`). A layer getting new files gives its functions a fresh sandbox on their next run.
- A layer a function still uses can't be removed: take it out of the function's settings first.

```sh
fusion functions layers add pandas --code pandas-layer.zip --runtimes python3.12,python3.13
fusion functions add report --layers pandas,shared-utils
fusion functions layers ls
```

Layers are kept at `<Fusion home>/functions/.layers/<name>/` (`layer.json` and `content/`). Only the latest version of
a layer is kept; a function always uses it.

## Call it from elsewhere: the invoke address

Programs on this machine, your private network or the mesh can call your functions as they call AWS Lambda: Fusion
answers Lambda's own **Invoke API** at `POST /2015-03-31/functions/<name>/invocations` on its API's port (8767
unless you changed it). An AWS SDK or the `aws` command works unchanged with its endpoint set to Fusion.

1. **Functions › Invoke address › New invoke key**. Say who uses it, and optionally which functions it may call.
   Copy its **secret** straight away: it's shown only once.
2. Call a function:

```sh
export AWS_ACCESS_KEY_ID=FKIA...            # the invoke key
export AWS_SECRET_ACCESS_KEY=...            # its secret
aws lambda invoke --endpoint-url http://127.0.0.1:8767 --region us-east-1 \
  --function-name hello --payload '{"name": "Sam"}' --cli-binary-format raw-in-base64-out out.json
```

```python
import boto3
lam = boto3.client("lambda", endpoint_url="http://10.73.0.1:8767", region_name="us-east-1")  # mesh address
print(lam.invoke(FunctionName="hello", Payload=b'{"name": "Sam"}')["Payload"].read())
```

Plain HTTP works too, with the secret as a Bearer token:
`curl -X POST http://127.0.0.1:8767/2015-03-31/functions/hello/invocations -H "Authorization: Bearer <secret>" -d '{}'`.

- **Private routes only.** The address answers only when it's reached at this machine's loopback, private (home or
  office network, VPN such as Tailscale) or mesh address, and never through a tunnel or proxy (a request carrying
  `X-Forwarded-For`, `CF-Connecting-IP` and the like is refused). To reach it from your network, Fusion's API must
  listen there (`api_host` in Settings); the mesh reaches it at this machine's mesh address.
- **Its own keys.** Invoke keys are separate from the web app's sign-in and only call functions. Any region is
  accepted in the signature. Remove a key and calls signed with it are refused at once. With no keys the address is
  off. Keys are kept in `<Fusion home>/functions/.keys.json`, readable only by you.
- **Lambda's answers.** What the handler returned, with status 200. A handler's error comes with 200 and
  `X-Amz-Function-Error: Unhandled`, as on Lambda. `--log-type Tail` (`X-Amz-Log-Type: Tail`) returns the last 4 KB of
  what it printed. `--invocation-type Event` answers 202 at once and runs it in the background; `DryRun` checks the
  call would be let in (204).
- **Background calls are tried again.** When an `Event` call fails, Fusion runs it again after 1 minute and once more
  after 2 minutes, as Lambda does. **Retries for background calls** sets how often (0, 1 or 2). Set it to 0 when
  running twice would do harm. Failed tries and what came of them are in the function's `logs/events.log`. Calls
  waiting for another try are kept in memory only: closing Fusion drops them.
- From the command line: `fusion functions keys add --label billing --only hello`, `fusion functions keys ls`,
  `fusion functions keys rm FKIA...`.

| Refusal | Why |
|---|---|
| `AccessDeniedException` (403) | Not a private or mesh route, the address is off (no keys), or the key may not call this function |
| `UnrecognizedClientException` (403) | The key isn't one Fusion knows (removed?) |
| `InvalidSignatureException` (403) | Wrong secret, a changed body, or the clocks are more than 15 minutes apart |
| `ResourceNotFoundException` (404) | No function has that name |
| `ServiceException` (500) | The sandbox couldn't run it; the message says why |

## What it can reach

- **Its code**, read-only, at `/var/task` (as on Lambda), and its **layers** at `/opt`. `/tmp` inside the sandbox is writable scratch space.
- **The network**: nothing out by default. **May reach (HTTPS)** lists domains it may call over HTTPS (their
  subdomains too); everything else is refused.
- **Environment variables** you set, plus Lambda's own (`AWS_LAMBDA_FUNCTION_NAME`, `AWS_REGION`, …). No AWS
  credentials are put in: give it keys through its environment only if it must call AWS itself.
- **Where it runs**: **Run on** picks this machine or one of your nodes (Settings › Sandboxes › Where they run decides when empty).
  On a node, traffic goes only over your private network or the mesh. What it prints is kept on this machine only
  when it runs here.

## Where it's kept

Each function is a folder: `<Fusion home>/functions/<name>/` with `function.json` (its settings), `code/` (its code)
and `logs/` (what it printed, and `events.log` for background calls that failed). Copy the folder to move a function.

```json
{
  "runtime": "python3.12",
  "handler": "app.handler",
  "memory_mb": 512,
  "timeout_s": 30,
  "env": {"TABLE": "orders"},
  "net": ["api.example.com"],
  "run_on": "",
  "description": "",
  "idle_s": 0,
  "layers": ["pandas"],
  "concurrency": 3,
  "event_retries": 1
}
```

`net` is `"none"` or a list of HTTPS hosts; `layers` (optional) up to five layer names; `concurrency` (optional, 1) how many
sandboxes at once, 1 to 20; `event_retries` (optional, 2) how often a failed background call is run again, 0 to 2. Memory is 128 to 10,240 MB (a second CPU from 1,769 MB, as on Lambda),
the time limit 1 to 900 seconds.

## When something's wrong

- **"Functions can't run on this machine yet"**: this Fusion was built without the sandbox. Use the Mac build
  (`make` turns it on), build with `--features sandbox`, or pick a node under Workflows › Sandboxes › Where they run.
- **`Lambda.ServiceException`**: the sandbox couldn't run it (the image didn't download, the VM didn't start); the
  message says why. Fusion tries again on the next run.
- **`Lambda.ResourceNotFoundException`**: no function has that name.
- **`Sandbox.Timedout`**: it ran past its time limit; raise **Time limit** or make it faster.
- **`Runtime.ExitError`**: the runtime crashed (often a missing module in the .zip); the printed lines say which.
