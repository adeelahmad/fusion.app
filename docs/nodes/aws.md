# AWS steps

The built-in **AWS** plugin adds steps that call your own AWS account from a workflow: S3 objects in and out,
links to share them, Lambda functions, SQS queues, SNS topics, EventBridge buses, Step Functions, DynamoDB tables, AWS
Batch jobs, ECS (Fargate) tasks and SageMaker processing and batch transform jobs. Nothing is sent to AWS until a workflow you built runs one of these
steps. They are part of the serverless track (ADR-106) and named in ADR-111.

## Set it up

1. Press Cmd+, (Ctrl+, on Linux) and open **Plugins › AWS**.
2. Paste an **access key id** and its **secret** (an IAM user's keys, or temporary keys with their session token).
3. Set the **Region** if it isn't `us-east-1`.
4. Optional: **Role to assume**. Fusion asks AWS STS for that role's short-lived keys before each run and uses
   those instead (add the **external id** if the role's trust policy asks for one).
5. Optional: **AWS address**, to try everything against an emulator on this computer (LocalStack at
   `http://localhost:4566`, moto, MinIO). Only `localhost` and `127.0.0.1` may be plain http.

Give the keys (or the role) only what the steps you use need. Each step's help names its IAM action.

![Settings › Plugins › AWS: the steps it adds, where it may call out to, and the key, region and role fields](../screenshots/brochure/awsplugin.jpg)

## The steps

Type **aws** in **Find a step** on the canvas to list them. An example, made up for the demo: each new meeting goes
up to S3, a Lambda function summarises it, and the summary is published to an SNS topic.

![A workflow on the canvas: Put in S3, then Invoke a Lambda function, then Publish to an SNS topic, with an S3 link beside them](../screenshots/brochure/aws.jpg)


| Step | Kind | What it does | IAM |
|---|---|---|---|
| Get from S3 | `plugin.aws.s3_get` | Downloads one object, or every object an S3 event wired to **event** names, and adds each as a new item (a child of the item the run is on, or one of its own in a run with no item), with the object's S3 facts. | `s3:GetObject` |
| Import from S3 | `plugin.aws.s3_import` | S3 as a source: every object under a prefix (optionally only those newer than some seconds) comes in as an item of its own, up to 1000 a run. | `s3:ListBucket`, `s3:GetObject` |
| Put in S3 | `plugin.aws.s3_put` | Uploads the item's own file, or a wired text or JSON. The key may use `{name} {stem} {ext} {id} {kind} {digest} {date}`. Files over 5 GB go up in parts. | `s3:PutObject` |
| List S3 objects | `plugin.aws.s3_list` | The objects under a prefix (every page, up to 10 000), their keys, and the "folders" with a delimiter. | `s3:ListBucket` |
| Delete from S3 | `plugin.aws.s3_delete` | Deletes one object. One that isn't there counts as deleted. | `s3:DeleteObject` |
| S3 link | `plugin.aws.s3_presign` | A link anyone holding it may use to download (or upload) one object, for up to 7 days. Made on this computer: nothing is sent. Temporary keys stop it working sooner, when they expire. | the action the link is for |
| Invoke a Lambda function | `plugin.aws.lambda_invoke` | Calls a function with the wired text or JSON (or the **Event** you typed) and gives back its answer, status, version and, with **Log tail**, the end of its log. | `lambda:InvokeFunction` |
| Send to an SQS queue | `plugin.aws.sqs_send` | Sends one message: the text or JSON wired in, else the **Message** param, else the item's own details as JSON. Plain attributes (`{"kind": "audio"}`) become SQS string or number attributes. Give the queue's URL, or its name. | `sqs:SendMessage` (`sqs:GetQueueUrl` for a name) |
| Receive from an SQS queue | `plugin.aws.sqs_receive` | Reads up to 10 waiting messages (waiting up to 20 s for one): the messages, their bodies (JSON when they are), their receipt handles and how many. With **Delete after reading** they are deleted at once. | `sqs:ReceiveMessage` (`sqs:DeleteMessage`) |
| Delete an SQS message | `plugin.aws.sqs_delete` | Deletes received messages by their receipt handles (one, or the list **Receive** gives), so it doesn't come back after the visibility timeout. | `sqs:DeleteMessage` |
| Publish to an SNS topic | `plugin.aws.sns_publish` | Publishes one message to a topic, an endpoint, or a phone number as a text message, with a subject and attributes. | `sns:Publish` |
| Put an EventBridge event | `plugin.aws.events_put` | Puts one event on a bus (the default unless you name one). Its detail is the JSON wired in, else the param, else the item's details; text goes as `{"text": ...}`. Source `fusion` and detail type `Fusion item` unless you set them. | `events:PutEvents` |
| Start a Step Functions execution | `plugin.aws.sfn_start` | Starts a state machine with the JSON wired in (else the param, else the item's details). With **Wait for it** the step waits until it ends and gives its output; failed, timed out or aborted fails the step. | `states:StartExecution` (`states:DescribeExecution`) |
| Look at a Step Functions execution | `plugin.aws.sfn_describe` | An execution's status, and its output once it ended. | `states:DescribeExecution` |
| Get a DynamoDB item | `plugin.aws.dynamodb_get` | One item by its key. Keys and items are plain JSON (`{"pk": "a", "n": 3}`); DynamoDB's typed form (`{"S": "a"}`) works too. | `dynamodb:GetItem` |
| Put a DynamoDB item | `plugin.aws.dynamodb_put` | Writes one item, optionally only if a condition holds. | `dynamodb:PutItem` |
| Query a DynamoDB table | `plugin.aws.dynamodb_query` | The items matching a key condition (`pk = :p`, with `{":p": "a"}`), every page up to 1000. | `dynamodb:Query` |
| Run an AWS Batch job | `plugin.aws.batch_submit` | Submits a job (queue, definition, parameters, overrides). With **Wait for it** the step waits until it ends; a failed job fails the step with Batch's reason and its log stream. | `batch:SubmitJob` (`batch:DescribeJobs`) |
| Run an ECS (Fargate) task | `plugin.aws.ecs_run_task` | Runs a task, on Fargate unless you say otherwise (give it subnets). With **Wait for it** the step waits until it stops; a container ending with a code other than 0 fails the step. No room on the cluster is tried again. | `ecs:RunTask`, `iam:PassRole` (`ecs:DescribeTasks`) |
| Run a SageMaker processing job | `plugin.aws.sagemaker_process` | Runs your container image over S3 inputs (`[{"name": "in", "s3_uri": "s3://b/in"}]`, copied in under `/opt/ml/processing/input/<name>`) and copies what it writes under `/opt/ml/processing/output/<name>` back to S3. The role is the param or the plugin's SageMaker role. | `sagemaker:CreateProcessingJob`, `iam:PassRole` |
| Run a SageMaker batch transform | `plugin.aws.sagemaker_transform` | Runs a SageMaker model over every file under an S3 prefix and writes its answers under another. | `sagemaker:CreateTransformJob` |

Every parameter is the snake_case of AWS's own request field (`storage_class`, `server_side_encryption`,
`function_name`, `invocation_type`...), so AWS's API reference describes it.

Waiting steps check again every 15 s (Step Functions) 30 s (Batch, ECS) or a minute (SageMaker) without holding anything on this
computer, for up to a day. **Cancelling a run doesn't stop the execution, job or task on AWS**: stop it in the
AWS console, and give Batch jobs, ECS tasks and SageMaker jobs a time limit of their own. SageMaker job names get the time
added (turn **Add the time to the name** off to keep yours as it is), since a name can't be used twice.

## Jobs that bill by the hour

Batch jobs, ECS tasks and SageMaker processing and transform jobs cost money while they run, so they go through
Fusion's costs (Settings › Costs, [costs](../user/costs.md)):

1. **Quote first.** The step says what it will cost (price per hour × hours) before it starts anything. Your budgets
   decide, and when one asks for your OK the item waits ("waiting for your OK") until you give it.
2. **Metered while it runs.** With **Wait for it** on, every check while the job runs is counted by the hour.
3. **Stopped at your cap.** When the OK's cap or a budget is reached, the step stops the job on AWS and fails,
   saying why.
4. **Not waited for:** the step can't see the job end, so it is counted at its quote.

The price: **Price per hour** if you set it (the whole job's, all instances), else the list price in us-east-1 for
SageMaker CPU and GPU instances (times the instances), else Fargate's for the task's CPU and memory (times the
count). Batch and ECS on EC2 don't say what their machines cost: set **Price per hour**, or they count as $0.
**Hours it may run**: yours, else the Batch timeout or SageMaker's **Stop after**, else 1.

## S3 as a source, and a queue as a trigger

These run with no item (ADR-113): the step fetches its own work, and what it brings in becomes items of their
own, each found again by its `s3://bucket/key` address so the same object is never added twice.

- **Poll a bucket.** A workflow with **Import from S3** (bucket, prefix, **Only newer than** 600) and the trigger
  `schedule:every 5m none`. Every five minutes, objects added in the last ten come in.
- **S3 events through a queue** (nothing missed, nothing downloaded twice). In AWS, send the bucket's
  "object created" notifications to an SQS queue. In Fusion: **Receive from an SQS queue** (at most 10, wait 20 s)
  → **Get from S3** with its **event** wired from **bodies** → **Delete an SQS message** with **receipt_handles**
  wired from Receive, and the trigger `schedule:every 1m none`. A message whose objects failed to download isn't
  deleted, so it comes back.
- **Pushed by AWS.** A start hook with scope `{"by": "none"}` (Workflows › Hooks): AWS (an EventBridge API
  destination, or a Lambda) posts the S3 event to it, and **Loop input**'s `value` wired to **Get from S3**'s
  **event** brings the objects in. Fusion must be reachable from AWS (the tunnel) for this one.

## When something goes wrong

AWS's answer decides what happens next:

- **Throttled** (`SlowDown`, `TooManyRequestsException`...): the step waits and tries again by itself.
- **AWS had a passing problem** (a 5xx, a timeout): tried again.
- **Anything else** (no such bucket, access denied, a bad parameter): the run stops with AWS's code and message
  and what to change, for example which IAM action the keys lack.
- **EventBridge refused the event** (it answers 200 with a failed entry): the run stops with its code, or tries
  again when the code is throttling or an internal failure.
- **The Lambda function itself failed**: the run stops with the function's error type and message, and the end of
  its log when **Log tail** is on. A function that timed out is tried again.

## Not yet

EC2 machines are the rented-machines pools' (`plugin.aws.machine`). Cancelling a run doesn't stop a job on AWS (a cost stop does).
