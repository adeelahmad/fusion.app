# Functions: your Lambda code, on your own machines

A **function** is an AWS Lambda handler that Fusion runs unchanged, on this machine or one of your nodes. It runs in
a sandbox (a small Linux VM) made from **AWS's own Lambda image** for its runtime, with AWS's Runtime Interface
Emulator in front of it, so your handler gets the same event, context, environment variables and error shape it gets
on Lambda. Nothing else needs installing: the image downloads the first time (a few hundred MB, pinned by digest).

Functions are part of the serverless track (ADR-106): they never touch your recordings, people or other data unless
a flow of yours hands it to them.

## Make one

**Workflows › Functions › New function**: give it a name and a runtime. It starts with a small handler you can edit
on the page. To bring code you already have, upload its **deployment package (.zip)**, the same file you'd give
Lambda.

From a terminal:

```sh
fusion functions add hello --code ./hello --runtime python3.12 --handler app.handler
fusion functions add resize --code resize.zip --runtime nodejs22.x --handler index.handler \
  --memory 1024 --timeout 60 --env BUCKET=pictures --net api.example.com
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
environment does; others wait their turn. Saving new settings or code, or a run that goes over its time limit, gives
the next run a fresh sandbox. **Stop sandbox** on the page (or `fusion functions stop NAME`) stops it now.

`fusion functions invoke` from a terminal starts its own sandbox each time (it ends when the command does); the app's
warm sandboxes serve the page, workflows and state machines.

## What it can reach

- **Its code**, read-only, at `/var/task` (as on Lambda). `/tmp` inside the sandbox is writable scratch space.
- **The network**: nothing out by default. **May reach (HTTPS)** lists domains it may call over HTTPS (their
  subdomains too); everything else is refused.
- **Environment variables** you set, plus Lambda's own (`AWS_LAMBDA_FUNCTION_NAME`, `AWS_REGION`, …). No AWS
  credentials are put in: give it keys through its environment only if it must call AWS itself.
- **Where it runs**: **Run on** picks this machine or one of your nodes (Workflows › Sandboxes › Where they run decides when empty).
  On a node, traffic goes only over your private network or the mesh. What it prints is kept on this machine only
  when it runs here.

## Where it's kept

Each function is a folder: `<Fusion home>/functions/<name>/` with `function.json` (its settings), `code/` (its code)
and `logs/invocations.log` (what it printed). Copy the folder to move a function.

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
  "idle_s": 0
}
```

`net` is `"none"` or a list of HTTPS hosts. Memory is 128 to 10,240 MB (a second CPU from 1,769 MB, as on Lambda),
the time limit 1 to 900 seconds.

## When something's wrong

- **"Functions can't run on this machine yet"**: this Fusion was built without the sandbox. Use the Mac build
  (`make` turns it on), build with `--features sandbox`, or pick a node under Workflows › Sandboxes › Where they run.
- **`Lambda.ServiceException`**: the sandbox couldn't run it (the image didn't download, the VM didn't start); the
  message says why. Fusion tries again on the next run.
- **`Lambda.ResourceNotFoundException`**: no function has that name.
- **`Sandbox.Timedout`**: it ran past its time limit; raise **Time limit** or make it faster.
- **`Runtime.ExitError`**: the runtime crashed (often a missing module in the .zip); the printed lines say which.
