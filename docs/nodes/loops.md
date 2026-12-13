# Loops

Built (ADR-086). A workflow can go round: over every element of a list (**For each**), or again and again until
something holds (**Repeat**, a while or until loop, "while true" included). Both are nodes on the canvas, under
**Control** in the step list; type "loop" in *Find a step*.

## How a loop works

A loop runs another workflow, its **body**, once per element or round, as Rivet's *Loop Until* does. The body is an
ordinary workflow: build it on the canvas, start it with **Loop input** and end it with **Loop result**, and run it
by itself to try it. Pick it in the loop node's **Body flow** setting.

| Node | Id | What it does |
|---|---|---|
| **For each (loop)** | `flow.for_each` | Runs the body once per element of the list on its `list` input, one after the other. Puts out `results` (what each element gave back, in order), `count` and `done`. |
| **Repeat (while / until loop)** | `flow.repeat` | Runs the body again and again. The first round is handed the loop's `value` input; each later round the last round's result. Puts out `value` (the last result), `rounds`, `results` (every round's), `hit_limit` and `done`. |
| **Loop input** | `flow.input` | In the body: what it was handed on `value` (the element, or the last result) and `index` (0 first). Its *Test value* is what it puts out when the body runs by itself. |
| **Loop result** | `flow.output` | In the body: what this element or round gives back (`value`). Anything reaching its `stop` input ends the loop after this round, as a `break` does: connect an if's `then` to it. |

## Ending a loop

- **For each** ends at the end of the list, or when a round says stop.
- **Repeat** ends when:
  - its **Until** test holds on a round's result, for example `{"cmp": "ge", "value": 5}` or
    `{"path": "/status", "cmp": "eq", "value": "ready"}` (the same tests an if uses);
  - the body says stop (Loop result's `stop`);
  - **Most rounds** have gone (default 100, at most 10,000). With no Until test and no stop, that cap is what ends a
    "while true" loop. **At the most rounds** chooses whether the step then stops with `hit_limit` true (the
    default) or fails.
- **Wait between rounds** (seconds) makes Repeat check something every so often, for example every minute until a
  file is ready.
- **Cancel** on the run stops a loop at once, in the middle of a round too.

For each refuses a list longer than **Most elements** (default 1,000), and fails when an element fails, unless
**When an element fails** is *skip* (that element's result is then empty and the loop goes on).

## Try it

Two built-in workflows show it working; run them by hand on any file from the Workflows page:

- **Loop body example: add 1, stop at 5** (`loop-body-example`): Loop input, *Add 1*, *5 or more?* (its `then` goes
  to Loop result's `stop`), Loop result.
- **Loop example: repeat until, and for each** (`loop-example`): Repeat runs the body from 0 and ends at 5 after
  five rounds; For each runs it over `[1, 2, 3]` and gives `[2, 3, 4]`.

Make a copy of either to build your own.

## One step per element

To run a single step once per element of a list, without a body workflow, select the step and set its **For each**
to the input that brings the list: the step runs once per element and puts out lists. Use a loop node when several
steps go together per element, when a round needs the last round's result, or when the loop must stop on a test.

## Agents and the API

- Loop nodes are saved in the workflow like any node, so agents build them with `PUT /api/flows/{id}`.
- A body can be run with a value, as a loop hands it: `POST /api/flows/{id}/runs` with
  `{"scope": {...}, "input": 41}` (or `{"input": {"value": 41, "index": 0}}`).
- Each round is a run of its own (it shows in the Runs list), so its steps can be looked at and
  debugged like any run's.

## Limits

- Rounds run one after the other, not side by side.
- A loop can't run the workflow it is in, directly or through others; that fails with why.
- Planned: a picker on the canvas to open the body from the loop node, and runs of rounds folded under their loop in
  the Runs list.
