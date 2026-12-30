# Hooks and triggers

A trigger says when a workflow runs by itself. A webhook lets another program start a workflow, or let a waiting run
go on, with one HTTP call. Both are built and on master unless marked planned.

## Triggers

A workflow's triggers are part of the workflow (`"triggers"` in its JSON; set them on the canvas). A workflow that is
**on** runs by itself as its triggers say; any workflow can also be run by hand.

| Trigger | Written | When it runs |
|---|---|---|
| By hand | `manual` | Only when you (or an agent) start it. |
| Files added | `resource.added` | Each file catalogued (watched folders, uploads, email attachments...). |
| Recordings added | `media.added` | Each recording catalogued. |
| Recordings transcribed | `media.transcribed` | Each recording once it is transcribed. |
| After a step elsewhere | `step.done:<step>` | Each file a step of that kind ran on in another workflow, as `step.done:image.ocr`. |
| A tag is added | `tag.added:<tag>` | Each file that gets that tag, as `tag.added:invoice`. Tags are lower case; the trigger is matched without case. |
| Any tag is added | `tag.added` | Each file that gets any tag. |
| On a schedule | `schedule:every <n><s/m/h/d>` | Over everything it takes, as `schedule:every 6h`. |
| On a schedule, with no resource | `schedule:every <n><s/m/h/d> none` | Once each time, with no resource (ADR-113): for steps that fetch their own work, such as **Import from S3** or **Receive from an SQS queue**. |
| At a time of day | `schedule:at <HH:MM>` or `schedule:at <HH:MM> on <days>` | Over everything it takes, at that time where you are, as `schedule:at 08:00 on mon,wed,fri`. A time missed while the computer slept is made up for up to twelve hours later. |
| At a time of day, with no resource | either with ` none` at the end | Once each time, with no resource, as `schedule:at 08:00 none`. |
| On an event | `event:<name>` | The files an event of that name names, as `event:invoice.paid` (events: [Flow control, events and waits](flow-control.md)). |

### Tag triggers

A tag can be added by you, by a step in a workflow, or by a plugin. Whoever adds it, the app announces
`{"type": "tag.added", "resource": <id>, "tag": "<tag>", "by": "user" | "step:<node kind>"}` (`step:tag.add`, or a plugin node's kind), and every workflow
that is on with a matching `tag.added` trigger takes that file. So one workflow can hand files on to another by tagging
them: workflow A ends with a step that tags a file `needs-review`, and workflow B, triggered by
`tag.added:needs-review`, picks it up.

- A run takes a file once, so a workflow that tags the files it runs over doesn't loop.
- Tagging the same file again with the same tag doesn't start it again.
- Tags and the tag steps themselves come from the search and metadata work (the `tags` field on a file, the tag
  nodes, `/api/resources/{id}/tags`); the trigger works as soon as tags are added.

## Webhooks

A webhook belongs to one workflow and does one of two things when it's called:

- **Start a run** (`action: start`): a run of the workflow, over the files the call names, else over the hook's own
  scope (everything the workflow takes, unless you set another).
- **Send an event** (`action: event`): the call's body is an event, `{"name"?, "resource" | "resources"?, "data"?}`
  (named `hook.<hook id>` when it gives no name; the whole body is its data when it gives no `data`). Workflows start on
  it (`event:<name>`), wait for it (**Wait for an event**) or stop a file's run on it (`cancel_on`); see
  [Flow control, events and waits](flow-control.md). Answers `202` with `{"event": "<name>"}`.
- **Resume** (`action: resume`): the runs of the workflow waiting at a **Wait for a webhook** step (`hook.wait`) that
  names this hook go on. The call's JSON body comes out of that step on its `payload` port, so the steps after it can
  use what the caller sent.

### Making one

On the workflow's page (or Workflows › Webhooks), **New webhook**: pick what a call does and, if you like, a name.
Fusion shows the hook's address and its token once it's made, with a ready curl line. You can see the token again
from the hook's menu (**Show the token and curl line**), give it a **New token** (the old one stops working at once),
**Call it now** to test it, turn it off (calls get 403) or delete it (calls get 401).

Agents and scripts use the API:

```sh
# make a hook (the answer holds the token)
curl -X POST http://127.0.0.1:8767/api/hooks -H "Authorization: Bearer $FUSION_TOKEN" -H "X-Fusion: 1" \
  -H "Content-Type: application/json" -d '{"flow": "photos", "title": "From the scanner", "action": "start"}'
```

| Route | What |
|---|---|
| `GET /api/hooks` (`?flow=`) | The hooks, with their address and last call; no tokens. |
| `POST /api/hooks` | `{flow, title?, action?: "start" \| "resume" \| "event", scope?, per_minute?}`: made, `201` with `{hook, token}`. |
| `GET /api/hooks/{id}` | One hook, its last 20 calls, and how many items wait for it (resume hooks). |
| `PATCH /api/hooks/{id}` | `title`, `enabled`, `action`, `scope`, `per_minute`. |
| `DELETE /api/hooks/{id}` | Gone; its token too. |
| `GET /api/hooks/{id}/token` | Its token. |
| `POST /api/hooks/{id}/token` | A new token. |
| `POST /api/hooks/{id}/test` | A call as if from outside (signed in, no token needed). |

These need Fusion's own sign-in, like every `/api` route.

### From a terminal

`fusion hooks` does the same through the running app:

```sh
fusion hooks                              # the webhooks, and the last call to each
fusion hooks new photos --title "From the scanner" --per-minute 10
fusion hooks show h1a2b3c4d5e6            # its last calls; on, off, delete, token, new-token work the same way
fusion hooks limit h1a2b3c4d5e6 100       # calls a minute; 0 for no limit
fusion hooks test h1a2b3c4d5e6 '{"ids": ["x12"]}'
```

Add `--json` for the API's own answer.

### How often one can be called

A new webhook takes 60 calls a minute. Change it in its **⋯** menu (**Limit how often it's called**); 0 means no limit.
Webhooks made before this had no limit, and still have none until you set one. Only calls with the right token
count, and your own test calls don't.

### Calling one

```sh
curl -X POST https://<your address>/hooks/<id> \
  -H "Authorization: Bearer <hook token>" -H "Content-Type: application/json" \
  -d '{"ids": ["x12", "m3"]}'
```

- **Address.** `POST /hooks/<id>` on Fusion's own address (on this computer: `http://127.0.0.1:<port>/hooks/<id>`).
  When the Cloudflare tunnel is connected (Settings › MCP and remote access), the same path works on the tunnel's
  address, as `https://<name>.trycloudflare.com/hooks/<id>` or your named tunnel's hostname, so services on the
  internet can call it. The Webhooks list shows the tunnel's address when it's up.
- **The token** is the only check (no Fusion sign-in, no `X-Fusion` header), sent one of three ways:
  - `Authorization: Bearer <token>`
  - `X-Fusion-Hook-Token: <token>`
  - a GitHub-style signature: `X-Hub-Signature-256: sha256=<hex HMAC-SHA256 of the body, keyed with the token>`. Set
    the token as the webhook's "secret" in GitHub (or any service that signs this way) and the call is accepted
    without the token itself being sent.
- **The body** is JSON, or nothing:
  - start hooks: `{"scope": {"by": "all"}}`, `{"scope": {"by": "collection", "id": "Inbox"}}`,
    `{"scope": {"by": "search", "q": "invoice"}}`, `{"scope": {"by": "ids", "ids": ["x12"]}}`, or the shorthand
    `{"ids": ["x12", "m3"]}`. Nothing: the hook's scope.
  - a start hook whose scope is `{"by": "none"}` runs once with no resource: the whole body (less `scope`) is what
    the workflow's **Loop input** node puts out on `value`. Use it for a message, an event or a Step Functions
    execution's input (ADR-113).
  - resume hooks: any JSON; `run`, `item` or `resource` in it let only those waiting items go on. It's handed to the
    step as `payload`. A body that isn't JSON is handed on as `{"text": "..."}`.

Answers:

| Status | Meaning |
|---|---|
| `202` | Started: `{"run": "<id>", "page": "/workflows/runs/<id>"}`; or an event sent: `{"event": "<name>"}`. |
| `200` | Resumed: `{"items": [...]}`, the items that go on. |
| `400` | The body or scope is wrong, or the workflow has problems. |
| `401` | Unknown hook or wrong token (the same answer for both). |
| `403` | The hook is off. |
| `409` | A resume hook was called, but nothing waits for it. |
| `429` | More calls than the hook takes in a minute. `Retry-After` says how many seconds to wait. |
| `503` | The workflow engine isn't running. |

Every call (but those refused for the token) is kept with the hook: when, from where (this computer, the tunnel, a
test), the answer, the run or items it touched, and the first 2 KB of the body.

### Waiting for a webhook in the middle of a run

Add **Wait for a webhook** (`hook.wait`, in the canvas palette's control group) where the run should stop, and set its
`hook` to the id of a resume hook of the same workflow. Each file's item waits there (shown as waiting to try again,
looked at again hourly) until the hook is called, then goes on at once with the call's body on `payload`. Connect
`payload` (or `value`) to the next step's `go` input to run it only after the call.

Set **Time limit (minutes)** to stop waiting after that long. Then the item fails, or, with **When the time is up** set to
*It goes on along "late"*, what it was given comes out on `late`, so the workflow can do something else instead.

Example: a workflow transcribes a meeting, then waits for an outside service to finish its own job; the service calls
the hook with `{"resource": "x41", "summary_url": "..."}` and the run carries on for that file only.

### Where the tokens are kept

Hooks are listed in `<home>/hooks.json` (no secrets). Their tokens are in `<home>/hook-secrets.json`, which moves into
the system's own secret store (Keychain on macOS, Credential Manager on Windows, Secret Service on Linux) with Fusion's
other secrets (`fusion secrets os`), and is an owner-only file otherwise. A token is 256 random bits (`fh_` and 64 hex
digits).

### Planned

- Running a single step of a run from a webhook (today a webhook starts a whole run or resumes a `hook.wait` step).
