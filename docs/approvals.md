# Approvals: a person in the loop

Some steps shouldn't happen without a yes from you: sending an email, publishing a dataset, deleting files, spending
money on a cloud GPU. Put an **Ask a person to approve** node (`flow.approve`, under *Control* on the canvas) before
them. The run stops there until you approve or reject, then carries on down the matching branch.

## Building it into a flow

The node has one input and three outputs:

| Port | What it carries |
|---|---|
| `value` (in, optional) | What you're asked about. It's shown with the request and passed on. |
| `approved` (out) | The value, when you approve. Nothing when you reject. |
| `rejected` (out) | The value, when you reject. Nothing when you approve. |
| `answer` (out) | `{approved, state, by, via, at, note}`: who answered, how and when. |

Connect what should happen on a yes to `approved` and what should happen on a no to `rejected`. Whatever hangs off
the port that carries nothing is skipped, just as after an **If / else**. To run a node only on one branch without
passing it the value, connect the branch to that node's `go` input. A **Merge** after both branches joins them again.

### Settings

| Setting | Default | What it does |
|---|---|---|
| Title | `Go on with <flow> for <file>?` | The question. `{file}` and `{flow}` are filled in. |
| Message | empty | More to read. `{file}`, `{flow}` and `{value}` are filled in. |
| Timeout (minutes) | 0 (wait for you) | Decide by itself after this long. |
| On timeout | reject | What a timeout decides: `reject` or `approve`. |
| Telegram | on | Also ask in Telegram, with buttons, when the bot is linked. |

While it waits, the run's item shows as waiting ("waiting for a person to approve request N"). It holds no worker and
uses no tries, so a request can wait for days. If the run is cancelled first, the request is marked *withdrawn* and
can no longer be answered.

## Answering

You're asked in three places at once. Answer in whichever is handy: the first answer counts, and the others then
show it.

- **In the app.** A notification appears in the bell (and as a pop-up, outside quiet hours). Click it to open the
  **Approvals** page on that request. The page lists what's waiting, with the flow, the file and the value it was
  given. Type an optional note, then press **Approve** (or Enter) or **Reject**. You can also open **Approvals** from
  the side bar.
- **In Telegram.** When the Telegram bot is linked (Settings › Telegram), the request arrives as a message with
  **✅ Approve** and **❌ Reject** buttons. Only your own linked account can press them. Once the request is
  decided, anywhere, the message says how and its buttons go away. Approval requests are sent whatever "what to
  send" is set to, as long as the bot is on.
- **From an agent or a script**, through the API (below).

## The record

Every request is kept with its answer in `approvals.json` in Fusion's home folder: approved or rejected, who answered
(you, your Telegram name, or "timeout"), how (app, telegram, api, timeout), when, and your note. The Approvals page
shows the history under *Approved*, *Rejected* and *All*.

## API

| Route | What it does |
|---|---|
| `GET /api/approvals?state=pending` | Requests (`pending`, `approved`, `rejected`, `withdrawn` or `all`), newest first, and how many are waiting. |
| `GET /api/approvals/{id}` | One request. |
| `POST /api/approvals/{id}/answer` | Body `{"approve": true, "note": "...", "by": "...", "via": "api"}`. Records the answer and wakes the run at once. A request already decided, or whose run ended, is refused with a message that says so. |

Example: approve request 12 from the command line (`HOME_DIR` is Fusion's home folder, which holds `web.token`;
use your own port):

```sh
curl -X POST http://127.0.0.1:8765/api/approvals/12/answer \
  -H "Authorization: Bearer $(cat "$HOME_DIR/web.token")" -H "X-Fusion: 1" \
  -H "Content-Type: application/json" -d '{"approve": true, "via": "api", "by": "my script"}'
```

## Not yet

- Webhooks that start or resume runs are in [hooks-and-triggers.md](hooks-and-triggers.md); `hook.wait` and the
  approval node wait the same way.
- Several approvers, or "two of three must approve".
- Approving from the desktop app's own notification without opening Fusion.
