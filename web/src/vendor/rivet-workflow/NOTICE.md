# Rivet workflow visualizer (vendored)

These files come from Rivet's dashboard, the last version published in the open repository before the dashboard left
it: https://github.com/rivet-dev/rivet, commit `fc23024b3ff7ee303ae757fe1c9b9760f87a0069` (25 Oct 2026),
`frontend/src/components/actors/workflow/`.

Copyright Rivet Gaming, Inc. Licensed under the Apache License, Version 2.0
(https://www.apache.org/licenses/LICENSE-2.0). Fusion is MIT; Apache-2.0 code may be included in it as long as this
notice and the licence stay with it.

| File | From | Changes |
|---|---|---|
| `workflow-types.ts` | `workflow-types.ts` | none |
| `workflow-to-xyflow.ts` | `workflow-to-xyflow.ts` | the layout (steps, joins, races, loops, try groups); one line: a step's string output is its summary |
| `xyflow-nodes.tsx` | `xyflow-nodes.tsx` | Tailwind and Rivet's icon set replaced by `rivet.css` and glyphs |
| `rivet.css` | (new) | the Tailwind classes above as plain CSS, plus Fusion's trace panel |

Fusion's own code maps a run's items to Rivet's `WorkflowHistory` (`web/src/flows/trace.ts`) and draws the panel
(`web/src/flows/RunTrace.tsx`). Update by copying the files again from a newer commit only if Rivet republishes them
under an open licence.
