# Dataset-making nodes

Under **Datasets › Make** on the canvas (Eval questions under **Datasets › Evals**, Clean text (model) under
**Take in › Text**). Built (ADR-090). Each is one operation; chain them with the existing `data.mask`, `data.judge`,
`data.filter`, `data.split`, `data.review`, `data.version` and `data.export.jsonl` nodes.

| Node | Kind | In | Out | Main settings |
|---|---|---|---|---|
| Split text into chunks | `text.chunk` | text (optional; else the resource's) | passages, chunks | how to cut (auto, markdown, recursive, fixed, code), size, overlap, shortest chunk, use cuts made by hand |
| Questions from chunks | `data.questions` | masked passages | examples (unanswered) | questions per chunk, kind of question (mixed, facts, how and why, compare, practical, terms) |
| Answers with reasoning | `data.answers` | examples | examples | reasoning (kept in `data.cot`), improve (a second pass), only unanswered |
| Conversations from chunks | `data.dialogue` | masked passages | examples (`conversation`, `data.messages`) | turns, user role, assistant role, scenario |
| Genre and audience pairs | `data.ga` | masked passages | passages (with `ga`), pairs | pairs per document, also keep a plain version |
| Domain label tree | `data.labels` | masked passages | passages, labels | grow the saved tree, top labels, children each |
| Tag chunks with labels | `data.tag` | passages, labels | passages (topics "Top › Child") | |
| Distil a topic | `data.distill` | none | examples, labels | topic, depth, breadth, questions per area, at most |
| Eval questions | `eval.questions` | masked passages | examples (`eval`) | types (true/false, single, multiple, short, open), per chunk |
| Picture questions and answers | `data.image_qa` | a picture or pages | examples (`image_text`, `data.image`) | questions per picture |
| Clean text (model) | `text.clean.llm` | text | text | piece size |

All model nodes read their prompt from the node, then from **Make data › Prompts**, then the built-in text, and add
`prompt` and `system` settings to override it. They refuse text that wasn't masked first.
