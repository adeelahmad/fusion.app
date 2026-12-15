# State machines (AWS Step Functions)

Built, stage 1 (ADR-106, the serverless track). The **State machine** node (`flow.states`) runs an AWS Step Functions
state machine, written in Amazon States Language (ASL), on your own machine. The definition stays exactly as Step
Functions writes it, so a `.asl.json` you already have runs here once its Tasks point at something Fusion has.

It's a node like any other, under **Control** in the step list (type "state" in *Find a step*). Your saved workflows
don't change: a state machine lives inside the one node, so it can loop (a Choice going back), catch errors and pass
one JSON document from state to state while the workflow around it stays as it is.

![A State machine node on the canvas, with its Definition, Test input and When the machine fails settings (an invented example)](../screenshots/brochure/states.jpg)

## Set it up

| Setting | What it does |
|---|---|
| **Definition** | Paste the state machine (the JSON Step Functions shows under *Definition*). |
| **File** | Or name a file in the home's `flows/states/` folder, for example `orders` for `flows/states/orders.asl.json`. |
| **Test input** | The execution's input when nothing is connected to the `input` port. `{}` when empty. |
| **When the machine fails** | *fail* (the default): the node fails with the machine's error. *output*: the node puts out `status` FAILED with `error` and `cause`, and the workflow goes on. |
| **Most transitions** | A safety cap on how many states may run (default 25,000, as AWS's history limit), so a loop that never ends stops. |

Ports: `input` (the execution's input) in; `output`, `status` (SUCCEEDED or FAILED), `error` and `cause` out.

The definition is checked before anything runs. Every problem is listed at once with where it is, for example
`States.Ship.Resource: there's no step 'image.oc' here`.

## What runs

| ASL | Supported |
|---|---|
| States | Pass, Task, Choice, Wait, Succeed, Fail, Parallel, Map (inline and Distributed) |
| Data | `InputPath`, `Parameters`, `ResultSelector`, `ResultPath`, `OutputPath`, `"name.$"` fields, the context object (`$$.Execution`, `$$.State`, `$$.Task.Token`, `$$.Map.Item.Index`/`Value`) |
| JSONPath | `$.a.b`, `['a']`, `[0]`, `[-1]`, `[*]`, `..a`, `[1:3]`, `[0,2]`, filters `[?(@.price < 10 && @.isbn)]` |
| Variables | `Assign` on states, Choice rules and Catch; `$name` in any path |
| Intrinsic functions | all 18: `States.Format`, `StringToJson`, `JsonToString`, `Array`, `ArrayPartition`, `ArrayContains`, `ArrayRange`, `ArrayGetItem`, `ArrayLength`, `ArrayUnique`, `Base64Encode`, `Base64Decode`, `Hash`, `JsonMerge`, `MathRandom`, `MathAdd`, `StringSplit`, `UUID` |
| Choice | every comparison (`String*`, `Numeric*`, `Boolean*`, `Timestamp*`, their `Path` forms, `StringMatches`), `Is*` tests, `And`, `Or`, `Not`, `Default` |
| Errors | `Retry` (`IntervalSeconds`, `MaxAttempts`, `BackoffRate`, `MaxDelaySeconds`, `JitterStrategy`), `Catch` with `ResultPath`, `States.ALL`, `States.TaskFailed`, `States.Timeout`, `TimeoutSeconds`/`TimeoutSecondsPath` on Tasks and on the whole machine |

Callbacks: `.waitForTaskToken` with `HeartbeatSeconds`/`HeartbeatSecondsPath` (see *Wait for a callback* below).

JSONata: `QueryLanguage: "JSONata"` on the machine or on one state (see *JSONata* below).

Distributed Map: `ProcessorConfig` `Mode: "DISTRIBUTED"` (see *Distributed Map* below).

## Distributed Map

Set `"ProcessorConfig": {"Mode": "DISTRIBUTED", "ExecutionType": "STANDARD"}` in a Map's `ItemProcessor` to go
through big lists. It runs on this machine like an inline Map, up to 1,000 children at once, and adds:

| Field | What it does here |
|---|---|
| `ItemReader` | Reads the items. `arn:aws:states:::s3:getObject` reads one file (`ReaderConfig.InputType` `CSV`, `JSON` or `JSONL`); `arn:aws:states:::s3:listObjectsV2` lists objects (every page), and with `Transformation: "LOAD_AND_FLATTEN"` reads each listed file and gives its items. Any Task resource works too: a `fusion:step`, flow or function that gives a list or a file's text. `CSVHeaderLocation` (`FIRST_ROW`, `GIVEN` with `CSVHeaders`), `CSVDelimiter`, `ItemsPointer` and `MaxItems` work as AWS documents them. CSV fields are text. A failed read is `States.ItemReaderFailed`. |
| `ItemBatcher` | Sends items in batches: `MaxItemsPerBatch`, `MaxInputBytesPerBatch` (up to 256 KiB), with `BatchInput` beside them. Each child gets `{"Items": [...], ...BatchInput}`. |
| `ToleratedFailureCount`, `ToleratedFailurePercentage` | How many items may fail before the Map does. With neither, one failed item fails it. When too many fail, the Map stops the rest and fails with `States.ExceedToleratedFailureThreshold`. A failed item's result is its `Status`, `Error` and `Cause`. |
| `ResultWriter` | `WriterConfig` alone gives the results back shaped by `Transformation` (`NONE`, `COMPACT`, `FLATTEN`) and `OutputType`. With `Resource` (`arn:aws:states:::s3:putObject`) and `Bucket`/`Prefix`, it writes `SUCCEEDED_0.json`, `FAILED_0.json` and `manifest.json` under `<Prefix>/<run id>/`. The Map then gives `MapRunArn` and `ResultWriterDetails`. A failed write is `States.ResultWriterFailed`. |
| `Label` | Names the Map's run in `MapRunArn`. |

The S3 resources run through the aws plugin, so set that up first. A local list or file needs no AWS: use `ItemsPath`
or `Items`, or a reader that is a Fusion step.

Not here yet: `InputType` `PARQUET` and `MANIFEST` (S3 inventory). A definition that uses them is refused with a
message saying so.

## Tasks

A Task's `Resource` names what it runs. Each Task runs as a nested run on the same file, listed with the run, so you
can open it, see its trace and debug it alone.

| Resource | Runs |
|---|---|
| `fusion:step:<kind>` | That Fusion step, for example `fusion:step:image.ocr` or `fusion:step:math.expr`. `Parameters` fields named after the step's inputs feed them; the rest are its settings. The result is the step's outputs by name. |
| `fusion:flow:<id>` | A saved workflow, handed the input as its Loop input's `value`. The result is its Loop result. |
| `fusion:function:<name>` | A local function (Workflows › Functions), when that's set up. |
| `arn:aws:lambda:<region>:<account>:function:<name>`, `arn:aws:states:::lambda:invoke` | The local function of that name; AWS Lambda through the AWS plugin only when there's no local one. `lambda:invoke` answers `{"Payload": ..., "StatusCode": 200}` as AWS does. |
| `arn:aws:states:::<service>:<action>` | The AWS plugin's `plugin.aws.<service>_<action>` node (for example `s3:putObject` runs `plugin.aws.s3_put_object`), once the AWS plugin is set up. |

A failed Fusion step is the error `States.TaskFailed`; its cause is `{"kind": ..., "message": ...}`. A function keeps
its own error name (Lambda's `errorType`), so `"ErrorEquals": ["ValueError"]` works as on AWS.

## JSONata

Set `"QueryLanguage": "JSONata"` at the top of the machine, or on one state of a JSONPath machine, and the state
works as Step Functions' JSONata states do:

- `Arguments` (Task, Parallel) and `Output` (every state but Fail) take the place of `InputPath`, `Parameters`,
  `ResultSelector`, `ResultPath` and `OutputPath`; `Assign` sets variables.
- A string that starts with `{%` and ends with `%}` is a JSONata expression, anywhere in a field: `"title": "{%
  $states.input.title %}"`. Other strings are themselves; there's no `.$` on names.
- Expressions see `$states.input`, `$states.result` (in `Output` and `Assign` of a Task, Parallel or Map),
  `$states.errorOutput` (in a `Catch`'s `Output` and `Assign`), `$states.context`, and the workflow's variables.
- `…Path` fields go: `TimeoutSeconds`, `HeartbeatSeconds`, `Seconds`, `Timestamp`, `MaxConcurrency`, `Error` and
  `Cause` take a value or an expression; a Map's `Items` takes a list or an expression; a Choice rule is
  `{"Condition": "{% $price < 10 %}", "Next": "Buy"}`.
- Step Functions' own functions are there: `$partition`, `$range`, `$hash`, `$random` (with a seed), `$uuid` and
  `$parse`. `$eval` isn't.
- An expression that fails, gives nothing, or runs longer than a second is the error `States.QueryEvaluationError`,
  which `Retry` and `Catch` see.

```json
{
  "QueryLanguage": "JSONata",
  "StartAt": "Price",
  "States": {
    "Price": {"Type": "Task", "Resource": "fusion:step:math.expr",
              "Arguments": {"a": "{% $count($states.input.items) %}", "expr": "a * 10"},
              "Output": {"total": "{% $states.result.result %}"}, "End": true}
  }
}
```

The engine is [jlens](https://github.com/thkprado/jlens) (MIT), which passes 98% of jsonata-js's own test suite.

## Wait for a callback

Add `.waitForTaskToken` to a Task's resource and the Task waits, after its work, until someone hands its token back:
a person who approves, another program, a function that finishes later. Pass the token on in `Parameters` with
`"token.$": "$$.Task.Token"`.

It works on `arn:aws:states:::<service>:<action>.waitForTaskToken` (for example `lambda:invoke.waitForTaskToken` or
`sqs:sendMessage.waitForTaskToken`), and on `fusion:step:<kind>.waitForTaskToken` and `fusion:flow:<id>.waitForTaskToken`.

The token comes back by one of three calls, with the same names and fields as Step Functions:

| Call | Body | What the Task does |
|---|---|---|
| `POST /api/states/task-success` | `{"taskToken": "...", "output": {...}}` | Ends with `output` as its result (JSON, or JSON text as AWS sends it). |
| `POST /api/states/task-failure` | `{"taskToken": "...", "error": "Order.Rejected", "cause": "no stock"}` | Fails with that error, so `Catch` and `Retry` see it (`States.TaskFailed` when `error` is empty). |
| `POST /api/states/task-heartbeat` | `{"taskToken": "..."}` | Keeps waiting: the `HeartbeatSeconds` clock starts again. |

```sh
curl -X POST http://localhost:8765/api/states/task-success -H 'content-type: application/json' \
  -d '{"taskToken": "6f1c…", "output": {"approved": true}}'
```

The token is the check: these three calls need no sign-in, so a program that only has the token can answer. Keep
tokens as you would a password.

An AWS SDK works unchanged: point its Step Functions endpoint at Fusion, for example
`AWS_ENDPOINT_URL_SFN=http://localhost:8765/api/states` (in a local function, set it under the function's `env`), and
`SendTaskSuccess`, `SendTaskFailure` and `SendTaskHeartbeat` go to Fusion. The keys the SDK signs with aren't checked.

`GET /api/states/tasks` lists the Tasks waiting now (token, state, resource, since when, heartbeat).

The wait ends with `States.Timeout` after the Task's `TimeoutSeconds`, and with `States.HeartbeatTimeout` when
`HeartbeatSeconds` pass, after its work, without a heartbeat. An answer to a token nobody waits for any more is
refused (`TaskDoesNotExist`).

A waiting Task holds its run, as a running one does. Tokens live in memory: if the app stops, the run takes up at the
Task, which runs again and hands out a new token.

## Stopping and taking up again

The node keeps its place after every state (which state, the document, the variables, the retry counts). If the run
is paused, cancelled and retried, or the app stops, it takes up at the state it was in. A Task that was running then
runs again; a Parallel branch or Map item that had finished doesn't. Change the definition and it starts over.

## Example

A loop that adds 1 until 3, a Map that runs a workflow on each element, and a failed step caught:

```json
{
  "StartAt": "Init",
  "States": {
    "Init": {"Type": "Pass", "Assign": {"i": 0}, "Next": "Check"},
    "Check": {"Type": "Choice", "Default": "Add",
              "Choices": [{"Variable": "$i", "NumericGreaterThanEquals": 3, "Next": "Each"}]},
    "Add": {"Type": "Task", "Resource": "fusion:step:math.expr",
            "Parameters": {"a.$": "$i", "expr": "a + 1"}, "ResultPath": null,
            "Assign": {"i.$": "$.result"}, "Next": "Check"},
    "Each": {"Type": "Map", "ItemsPath": "$.list", "ResultPath": "$.plus", "Next": "Bad",
             "ItemProcessor": {"StartAt": "One", "States": {
               "One": {"Type": "Task", "Resource": "fusion:flow:add-one", "End": true}}}},
    "Bad": {"Type": "Task", "Resource": "fusion:step:math.expr", "Parameters": {"expr": "nope +"}, "End": true,
            "Catch": [{"ErrorEquals": ["States.TaskFailed"], "ResultPath": "$.caught", "Next": "Done"}]},
    "Done": {"Type": "Pass", "End": true,
             "Parameters": {"i.$": "$i", "plus.$": "$.plus", "error.$": "$.caught.Error"}}
  }
}
```

With the input `{"list": [1, 2]}` it puts out `{"i": 3, "plus": [2, 3], "error": "States.TaskFailed"}`.

## Run it with no resource

A state machine often isn't about any file: it gets its input from whoever starts it. Start the workflow with no
resource and it runs once on what you hand it (ADR-113):

1. Put a **Loop input** node before the State machine and connect its `value` to the machine's `input`.
2. Start a run with scope `{"by": "none"}`:

```sh
curl -X POST http://localhost:8765/api/flows/orders/runs -H 'content-type: application/json' \
  -d '{"scope": {"by": "none"}, "input": {"order": 17, "qty": 2}}'
```

A webhook with scope `{"by": "none"}` does the same with the body it's sent. Resources the steps find (for example
files read from a bucket) are added as new resources; anything said about "the resource" itself is dropped.

## How it differs from AWS

- Executions behave like **Standard** workflows: one at a time per node, kept between states, at most once per Task
  except after a stop (then the running Task runs again).
- An execution runs on a file of the workflow's run, or on none (see above).
- Inline Map runs at most 40 items at once (`MaxConcurrency` 0 means 40).
- Distributed Map runs on this machine: at most 1,000 children at once and 100,000 items per reader (set `MaxItems`
  to go through part of a bigger file). `ExecutionType` `EXPRESS` runs like `STANDARD`. Its place is saved at most once
  a second, so after a crash a few finished items may run again.
- `States.StringSplit` drops empty pieces; check this against AWS if you rely on it.

See also [Loops](loops.md) and [Flow control](../flow-control.md).
