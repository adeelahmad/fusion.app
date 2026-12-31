# Every workflow step

All 246 steps you can put on a workflow canvas, grouped as the canvas groups them. Written by `rust/tools/nodes_doc.py` from `docs/nodes/steps.json`, a snapshot of `GET /api/flows/steps`; the other pages in this folder explain the bigger ones with examples.

## The 60 built-in workflows

Ready-made workflows (Workflows page): copy one to change it.

| Workflow | Id | Steps | Starts |
|---|---|---|---|
| Transcription (today's pipeline) | `transcription` | 7 | manual |
| Dataset: work and tech Q&A from your voice | `dataset-work-tech` | 11 | manual |
| Videos: keyframes, scenes, text, objects, captions and faces | `video-frames` | 12 | media.added, resource.added, manual |
| Pictures: metadata, place, colours and codes | `picture-facts` | 6 | manual |
| Dataset: screen text for vision models | `dataset-screen-text` | 5 | manual |
| Actions on screen (vision model) | `video-actions` | 3 | manual |
| Dataset: screen actions for computer-use models | `dataset-screen-actions` | 5 | manual |
| Restore the sound | `audio-restore` | 1 | manual |
| Pictures: upscale and restore faces | `picture-restore` | 2 | manual |
| Video frames: upscale | `video-frames-upscale` | 2 | manual |
| Transcription, step by step | `transcription-steps` | 14 | manual |
| Entities, judged, doubtful ones to an agent | `entities-check` | 5 | manual |
| Pictures: search, objects, captions and text | `pictures` | 15 | resource.added, manual |
| Faces in videos | `video-faces` | 3 | media.added, resource.added, manual |
| Faces in pictures | `picture-faces` | 2 | resource.added, manual |
| Evaluate: fine-tuned vs base model | `dataset-eval` | 2 | manual |
| Benchmark loop: simulate, judge, improve, run | `bench-loop` | 5 | manual |
| Loop body example: add 1, stop at 5 | `loop-body-example` | 4 | manual |
| Loop example: repeat until, and for each | `loop-example` | 4 | manual |
| Video analysis, step by step | `video-analysis` | 8 | manual |
| Text: key phrases, links, tone, names | `text-analysis` | 5 | manual |
| Sounds: what each recording sounds like (search) | `sounds` | 3 | media.added, resource.added, manual |
| Bodies, gaze and cut-outs (pictures) | `bodies-and-gaze` | 4 | manual |
| Bodies, gaze and cut-outs (videos) | `video-bodies-and-gaze` | 5 | manual |
| Videos by frames: sample, drop repeats, describe, transcribe | `video-by-frames` | 10 | manual |
| Videos by shots: cut, describe, label, index, clip, transcribe | `video-by-shots` | 10 | manual |
| Videos: scenes for scene search | `video-scenes` | 4 | media.added, resource.added, manual |
| Video training set: shots, scores, filter, captions, export | `video-dataset` | 10 | manual |
| Dataset: questions and answers from documents | `dataset-doc-qa` | 13 | manual |
| Dataset: conversations from documents | `dataset-doc-dialogue` | 8 | manual |
| Eval set: questions with known answers from documents | `dataset-doc-eval` | 8 | manual |
| Dataset: distil a topic (no documents) | `dataset-distill` | 6 | manual |
| Dataset: questions and answers about pictures | `dataset-image-qa` | 5 | manual |
| Ask an AI agent | `ask-agent` | 1 | manual |
| Pictures in detail: hands, faces, bodies, cut-outs | `picture-detail` | 7 | manual |
| Follow things through a video | `video-follow` | 3 | manual |
| Which sounds, second by second | `sound-classes` | 2 | manual |
| Search everything by meaning | `meaning` | 6 | manual |
| Catch up | `catch-up` | 1 | media.transcribed, manual |
| What's happening, where, and how people look | `happening` | 4 | media.added, resource.added, manual |
| How people sound, and the dates they say | `heard` | 2 | media.transcribed, manual |
| Where recordings and videos were made | `recording-place` | 2 | media.added, resource.added, manual |
| Video: add subtitles | `video-subtitles` | 1 | manual |
| Video: blur faces and private text | `video-blur` | 1 | manual |
| Split a long recording | `split-recording` | 2 | manual |
| Video: convert or make smaller | `video-convert` | 1 | manual |
| Video: quiet parts and its own subtitles | `video-quiet-parts` | 2 | manual |
| Video: make larger | `video-larger` | 1 | manual |
| Video: subtitles from your own text | `video-script-subtitles` | 2 | manual |
| Call: who said what, by its two sides | `call-sides` | 1 | manual |
| Recording: how loud it is | `loudness` | 1 | manual |
| Make a text | `make-text` | 2 | manual |
| Make a podcast episode | `make-episode` | 3 | manual |
| Read a text aloud | `make-speech` | 2 | manual |
| Translate a text | `make-translation` | 2 | manual |
| Make a picture | `make-picture` | 2 | manual |
| Make a video | `make-clip` | 2 | manual |
| Make music | `make-music` | 2 | manual |
| Video: blur or keep what you press on | `video-spotlight` | 1 | manual |
| Cut a recording by its words | `cut-by-words` | 1 | manual |


## general

| Step | What it does |
|---|---|
| **Find the language** `lang.detect` | Finds the language of this file's text on this computer (nothing is sent anywhere, nothing downloads) and keeps it as the file's language, a tag such as en, ur or ur-Latn (Urdu in Latin letters). The file's own metadata, when it names a language, still wins. Put it after the nodes that find the text (connect any of their outputs to After), or connect a text to Text. |
| **Catch up** `people.catch_up` | Finds what the people in a conversation said they would do for each other, and what is coming up in their lives (an exam, a trip, someone ill), with the words and the moment. Rules on this computer read it: no AI model, nothing to pay, nothing sent anywhere. The Catch up page shows it by person. Read again only when its lines change. |
| **Suggest whose document it is** `people.papers` | Says what a document is (a passport, a school report, a lease), reads its number and dates, and whose it is, by its words. It then waits on Review: nothing is filed under anyone until you accept it. Rules on this computer read it: no AI model, nothing to pay, nothing sent anywhere. |
| **Facts and questions** `text.facts` | Finds the facts this file's text states and the questions it answers, with two small local models (no AI provider, no LLM): a question writer, and a reader that checks each question is answered by the text. Only English text is read (a recording's English translation counts). They show in the file's Facts and Questions tabs, where you can change, add or take them out. Read again only when the text changes, unless Read again is on. |
| **Find names (people, places)** `text.names` | Reads the names this document, email or web page says (your people, places, organisations and what the graph already knows, and capitalised names) into the graph, as a recording's are: its page marks them in the text, and the person and topic pages list it. Put it after the nodes that find the text (connect any of their outputs to After). |

## agent

| Step | What it does |
|---|---|
| **Do a task on this computer** `computer.routine` | Does a task you showed Fusion on Train your own agent: opens the app, presses and types, step by step. It asks you first before anything is sent, bought or deleted, and waits for you when a password is needed or a thing isn't where it was. Works on a Mac. |
| **Press or type on this computer** `computer.step` | One step in an app on this computer: press a button, type in a field, open an app, choose from a menu. Things are named as they're written on the screen, so it finds them wherever they are. It asks you first before anything is sent, bought or deleted. Works on a Mac. |

## ai

| Step | What it does |
|---|---|
| **Do it** `agent.do` | Adds the to-dos, notes, events and tags, and writes the draft emails. Nothing is sent to anyone, and everything can be undone on the agent's page. |
| **Look at your things** `agent.look` | What's new in your email, documents, recordings and notes since the last time, and what's on your calendar and to-do list, in words for a model to read. No AI is used. With nothing new, the nodes after it are left out. |
| **Check the answer** `agent.plan` | Reads what a model answered and keeps only what the agent may do, about things it was shown, with days that make sense. With nothing left to do, the nodes after it are left out. |

## budget

| Step | What it does |
|---|---|
| **Within AI budget?** `budget.check` | Passes its value on `ok` when a cost fits every budget (this month's, the workflow's, the run's, the item's), else on `over`. The cost is the `usd` input (from Estimate AI cost or your own maths), else `max_usd`, else estimated from `text` on the model the params pick. With `keep`, it also says no when less than that would be left after. |
| **Estimate AI cost** `budget.estimate` | What a model call with this text would cost (USD, from the price table in Settings › AI spend), its tokens, whether the model is paid, and whether it fits every budget. Pick the model as an AI prompt node does. |
| **AI budget** `budget.state` | What paid model calls have spent (USD) this month in all of Fusion and in this workflow, in this run and for this item, what each budget has left, and today's date. Free and local models never count. Feed it to Maths or If to decide whether a call is worth sending. |

## code/python

| Step | What it does |
|---|---|
| **Python** `code.python` | Python code run inside Fusion, in its sandbox: define run(job) and return what the node gives (or set `result`). job holds inputs, params and resource (its file at resource.path, read-only); files written to the work folder can be returned under files. Pure Python only (CPython 3.12, its standard library, and the packages added under Settings › Plugins › Python); it calls only the sites you name, has no keys, and is capped in time, memory and CPU. New code runs once the owner approves it. |

## control

| Step | What it does |
|---|---|
| **By kind of file** `control.by_kind` | Sends the resource on the output for its kind (audio, video, picture, document, email, web page), else on `other`: one flow takes everything in and gives each kind its own sub-flow. |
| **If / else** `control.if` | Tests the value it is given (or the resource) and passes the value on `then` when the test holds, else on `else`. What hangs off the other port is skipped. Connect a port to a node's `go` input to run that node only on that branch. |
| **Merge** `control.merge` | Joins branches again: it waits for every node before it, then passes on the first value that came (a, then b, c, d) and all of them as a list. A branch that wasn't taken brings nothing. |
| **Pick a part** `control.pick` | Passes on the part of a value at `path` (a JSON pointer, as /speakers or /items/0/text); with `each` on the next node, a list picked here is gone through one element at a time. |
| **Switch** `control.switch` | Tests up to four cases in order and passes the value on the first one that holds (`case1` to `case4`), else on `other`. Each case is a test as an if's is. |
| **Run a program** `exec.cli` | Runs a command-line program in a sandbox (a small Linux VM with no network) and passes on what it printed. The command is a template: {a} to {d} are this node's inputs (a part of one as {a/field}), {file} is the resource's file (read-only) and {out} a folder for what it writes; each value is quoted for the shell. `succeeded` or `failed` carries on by how it ended, so the flow can branch. |
| **Ask a person to approve** `flow.approve` | Stops the run here until a person approves or rejects, then passes the value on `approved` or `rejected` (what hangs off the other port is skipped). The request shows as a notification that opens the Approvals page, and as a Telegram message with Approve and Reject buttons when the bot is linked. Several people can be needed (`people`), or only certain ones asked (`who`). With a timeout, a request nobody answers in time is decided by `on_timeout`. Who answered, how and when is kept, and comes out on `answer`. |
| **Run another flow** `flow.call` | Runs another flow on this resource as a sub-flow and waits for it: a step-by-step pipeline made once and used in many flows. Puts out what each of its nodes put out. A flow can't call itself, directly or through others. |
| **For each (loop)** `flow.for_each` | Loops over a list: runs the body flow once per element, one after the other, each handed its element and place (Loop input), and puts out what each gave back (Loop result) as a list. A round that says stop ends the loop there. To run one step per element instead, set that step's For each. |
| **Loop input** `flow.input` | Starts a loop's body: what the loop handed it, the element (For each) or the last round's result (Repeat) on `value`, and its place on `index` (0 first). Run by itself, the body gets the test value set here. A run with no resource (ADR-113) gets what it was handed on `value`. |
| **Loop result** `flow.output` | Ends a loop's body: what this element or round gives back (`value`; Repeat hands it to the next round). Anything that reaches `stop` ends the loop after this round, as a break does: connect an if's `then` to it. |
| **Repeat (while / until loop)** `flow.repeat` | Runs the body flow again and again, each round handed the last round's result (Loop input; the first gets `value`), until the test holds on a result, the body says stop (Loop result's `stop`), or the most rounds have gone. With no test it's a "while true" loop that only a stop or the cap ends. Cancelling the run stops it. |
| **Sleep** `flow.sleep` | Waits, then passes its value on: for a while (`for`: 30s, 5m, 2h, 1d) or until a time (`until`, 2026-12-08T09:00:00Z, or the `until` input). The wait takes no place in any lane and survives a restart. |
| **State machine** `flow.states` | Runs an Amazon States Language state machine (AWS Step Functions' format, JSONPath or JSONata) as it is written: Pass, Task, Choice, Wait, Succeed, Fail, Parallel and Map (inline or Distributed), with Retry, Catch, variables and the intrinsic functions. Tasks run Fusion steps (fusion:step:<kind>), flows (fusion:flow:<id>) and functions. Its place is kept after every state, so a stopped run takes up where it was. Paste the definition, or name an .asl.json file in flows/states. |
| **Wait for an event** `flow.wait_event` | Waits for an event (tag.added, media.transcribed, or any name sent to POST /api/events or by a webhook) about this resource (`match`: resource), or any event of the name (`match`: any), whose data passes the `if` test, for up to `timeout` (7d by default). Puts out the event, or null with `timed_out` true when the time is up. Only events after the wait starts count. |
| **Run a function** `function.invoke` | Runs one of your functions (Automate › Functions): an AWS Lambda handler, unchanged, in a sandbox made from AWS's own image for its runtime. The input is the event; `result` is what the handler returned. The first run starts the sandbox; it stays warm for the next ones. A handler's error stops the flow with Lambda's error type, or goes out on `failed` when "Stop the flow when it fails" is off. |
| **Wait for a webhook** `hook.wait` | Holds each item here until the webhook named in `hook` is called (POST /hooks/<id> with its token; make one with action "resume" on the workflow's page). Puts out what it was given on `value` and the call's JSON body on `payload`. A call can name a run, an item or a resource to let only those go on. With `timeout_minutes`, an item whose call hasn't come by then fails, or goes on along `late`. |
| **Maths** `math.expr` | Works out an expression over its inputs: + - * / % ^, comparisons (< <= == != >= >), && &#124;&#124; !, min(), max(), floor(), round(), if(cond, a, b), text in quotes. The inputs are `a` to `d`; a number, true/false or text is the variable itself, and an object (Estimate AI cost's `estimate`, AI budget's `state`) gives each of its fields by name too (`usd`, `remaining_month`, `days_left`). Today's date is there as `year`, `month_num`, `day_of_month`, `weekday` (1 Monday) and `hour`. A budget not set is infinite. When the result is true or false the value goes on `then` or `else`. |

## datasets

| Step | What it does |
|---|---|
| **Fill Better answer?** `prefer.fill` | Keeps Better answer?'s queue topped up: when fewer than `keep` prompts wait for your picks, the models write questions about a topic from your archive and answer them, as Write about it does on the page. With no topic it takes the next one with the fewest prompts so far, so a schedule goes round your topics. With no models named it uses every model set up (Settings › AI, Settings › Ask › Models). |

## datasets/evals

| Step | What it does |
|---|---|
| **Write weak replies again** `bench.improve` | Improve: each reply experts didn't rate good is written again from their feedback, with the same tools, and goes back for review. Good ones are set aside as reference answers. |
| **Judge replies by the guide** `bench.judge` | Use: the benchmark's judge model labels replies by the annotation guide, and is compared with the experts' labels (agreement and Cohen's kappa per question). Trust its scores only where it agrees. |
| **Run the agent on the benchmark** `bench.run` | Use: the agent (the model below; empty: the benchmark's agent model) answers every benchmark item, and the judge labels each reply by the guide and against the experts' reference. `good` is the share that passed every gate (give the node a score from it to compare runs on Workflows › Compare). Made once per agent, judge, guide and items. |
| **Simulate conversations** `bench.simulate` | Prepare: a model plays customers talking to your agent. Goals come from the agent's own instructions and tools, so every capability gets exercised; Targeted probes the risky cases (jailbreaks, advice it shouldn't give, someone else's data, …). Tools answer from the benchmark's mock data, never anything real. The conversations go to the benchmark, waiting for review. |
| **Compare base and fine-tuned** `eval.compare` | Asks a base model and a fine-tuned one every question of an eval set and scores both against the set's answers: right or not and word overlap (F1), each kind of eval question by its own rule and on its own line, and a model as judge if asked. Made once per set and models: every item of a run gets the same report, and asked again, it costs nothing. |
| **Eval questions** `eval.questions` | A model writes questions with known answers from each masked chunk: true or false, one right choice of four, several right choices, a short answer, or an open one with a reference answer. Each is an `eval` row whose input is the question as a model is asked it (choices and how to answer included) and whose output is the answer an exact match checks (true, B, A, C); open ones are for a judge. Freeze them as a dataset, carve an eval set (eval.set) and compare models on it (eval.compare). |
| **Carve an eval set** `eval.set` | Takes a frozen dataset version's held-out rows (its test split, or validation) as a fixed eval set: rows whose question is also in the training split are left out, then up to `size` rows are picked by the seed. Written once to Fusion's home (evals/sets/) with a manifest and a digest; asked again, the same set. Waits while the version isn't frozen. |

## datasets/export

| Step | What it does |
|---|---|
| **Export JSON Lines** `data.export.jsonl` | Writes a frozen version as JSON Lines in Fusion's home (datasets/<name>/v<N>/): a file per split and a manifest, each written in full before it's put in place, then read back and checked against the version's digest. Made once per version: asked again, the same files. |
| **Export boxes for training** `export.boxes` | Writes the boxes found on a picture, or on a video's frames (from Objects, Find in picture, Faces, Barcodes), as a training set for a detector: COCO (annotations.json) or YOLO (a labels file a picture and classes.txt), with copies of the pictures, in Fusion's home (exports/<resource>/<name>). |
| **Export video training set** `export.video_dataset` | Writes the shots that come in (with their clips from Clip each shot, and captions from Describe each shot) as a training set for a video model, in Fusion's home (exports/<video>/<name>): the clips in videos/, videos.txt and prompts.txt (finetrainers and diffusers), metadata.jsonl and metadata.csv (Hugging Face's video folder), shots.jsonl with every score. Shots without a clip are left out; without a caption, their labels stand in. |

## datasets/filter

| Step | What it does |
|---|---|
| **Filter pairs** `data.filter` | Keeps pairs whose overall score (data.judge) is high enough, whose question and answer are neither too short nor too long, and that aren't the same, or nearly (shared three-word runs), as one kept before. What's left out comes out on `dropped` with why. |

## datasets/judge

| Step | What it does |
|---|---|
| **Score pairs (model)** `data.judge` | A model scores each pair against the passage it came from, 0 to 5 for grounded, useful and on topic (the rubric can be changed). The scores and an overall percentage (grounded counted twice) go into the row, for data.filter. |

## datasets/make

| Step | What it does |
|---|---|
| **Answers with reasoning** `data.answers` | A model answers each question from the chunk it was made from (its context), thinking it through first: the answer is the row's output and the reasoning is kept as `cot` (chain of thought), for training models that reason. Improve sends each answer back once to be made clearer and better grounded. Questions with no chunk (distilled from a topic) are answered from the model's own knowledge and marked so. What comes back is masked again. |
| **Conversations from chunks** `data.dialogue` | A model writes a multi-turn conversation about each masked chunk between the roles you set (a curious learner and an expert, a customer and support...) in a scenario, the assistant saying only what the chunk supports. Each is a `conversation` row: its messages in `data.messages` (fine-tuning exports them as a whole chat), the first question as input and the last answer as output. |
| **Distil a topic** `data.distill` | No documents needed: a model lays out a field (your topic) as a tree of areas and sub-areas, and writes questions about each, from its own knowledge. The tree joins the dataset's label tree and each question is tagged with its area; data.answers answers them. Run it once, on any one file (the flow dataset-distill does). |
| **Genre and audience pairs** `data.ga` | A model reads a document's chunks and suggests genres (a FAQ, a tutorial, an exam, a chat with a colleague...) and audiences (a beginner, an expert, a manager...) that suit it; each chunk is passed on once per pair, carrying it, so the questions, answers and conversations made from it are written for different readers and the data isn't all alike. One call per document. |
| **Picture questions and answers** `data.image_qa` | A vision model writes question-and-answer pairs about what a picture shows (or each page of a PDF, drawn by Draw pages): what is in it, the text on it, how things relate. Each is an `image_text` row whose picture is kept beside it and copied into the export's images folder. Uses Settings › AI's model unless the node names another; it must read pictures. It never guesses who someone is. Pictures come from a watched folder or a run over a folder's files. |
| **Domain label tree** `data.labels` | Builds the dataset's tree of domain labels (broad areas, and the topics within them) from each document's headings and text, and grows it as more documents come: labels already there stay as written. The tree is kept with the dataset (Make data › Label trees, where you can change it) and passed on for data.tag. The chunks go through as they came. |
| **Questions from chunks** `data.questions` | A model writes the questions each masked chunk answers, in a style you pick (facts, how and why, comparisons, practical, terms, or mixed), for the genre and audience a chunk carries (data.ga). Each becomes a row with no answer yet, its chunk kept as context: data.answers answers them. The prompt is the home's (Make data › Prompts) unless the node has its own. |
| **Tag chunks with labels** `data.tag` | A model picks, for each chunk, the label of the dataset's tree it is most about (`Top › Child`); it becomes the chunk's topic, so every question, answer and conversation made from it carries it, and datasets can be balanced and filtered by it. Ten chunks per call. The tree comes from data.labels, or the one kept with the dataset. |
| **Split text into chunks** `text.chunk` | Cuts a document's text (or the text coming in) into chunks for the dataset nodes: at headings (markdown, each chunk keeps the headings it is under), at paragraphs, lines, sentences and words packed to a size (recursive), every so many characters (fixed), or at functions and classes (code). Auto picks by the text. Cuts you made by hand on Make data › Chunks are used while the text is the same. |

## datasets/mask

| Step | What it does |
|---|---|
| **Mask personal details** `data.mask` | Masks what identifies people in each passage: the names the knowledge graph knows (people, places, organisations, their other names, voices, your own names), e-mail addresses, phone numbers, card numbers, IBANs, TFNs and ABNs, passwords and tokens in links, street addresses, and your own rules. Names, e-mail addresses and phone numbers get pseudonyms ([PERSON_3f2a9c]: the same name always the same one in a dataset, made with a key kept in Fusion's home); the rest is redacted ([CARD]). Only the masks and where they are are kept, never what they hid. |

## datasets/pairs

| Step | What it does |
|---|---|
| **Questions and answers (model)** `data.pairs.llm` | A model writes question-and-answer pairs from each passage, the answers in your words. It is only given masked passages (data.mask first: unmasked ones are refused), and what it writes is masked again. Each pair keeps its passage (masked) as context, its topics, and what made it. |

## datasets/refine

| Step | What it does |
|---|---|
| **Replay OpenRefine** `data.openrefine` | Replays OpenRefine operations over the examples: the ones in Operations (OpenRefine's Undo/Redo › Extract), or, when that's empty, those that made the dataset's newest version refined in OpenRefine. Needs OpenRefine running (Open in OpenRefine on a dataset's page starts it); items wait for it. Edited text is masked again; rows removed there come out on `dropped`. |
| **Fix with Python** `data.python` | A Python script over the examples, in Fusion's sandbox (no network, capped): define run(job); job['inputs']['input']['rows'] holds the rows ({row, kind, split, state, input, output, data}); return the rows (a list, or {'rows': [...]}). Keep `row` so a row stays tied to where it came from; set state 'dropped' (or leave a row out) to drop it. Edited text is masked again. New code runs once you approve it. |

## datasets/review

| Step | What it does |
|---|---|
| **Your review** `data.review` | Waits for you. Look over a recording's rows on the Datasets page (Review): keep or drop each, or the rest at once; when every row of the recording is decided, this step goes on by itself. Approving it in the run instead keeps the rows you didn't drop; rejecting it leaves them waiting on the Datasets page. |

## datasets/select

| Step | What it does |
|---|---|
| **Screen actions** `data.actions` | Makes examples for computer-use models from a recording whose steps you reviewed (Infer actions, then each step checked on the video's page): the screen before a step and the session's task as the prompt, the actions taken as the answer (JSON). Label the session's task first; typed text is masked, and a step whose text had anything masked is left out. |
| **Screen frames** `data.frames` | Makes examples for vision models from a video's keyframes (a screen recording, a meeting's slides): each is a picture of the screen, a prompt, and the text read on it (Read text, OCR) as the answer, with personal details in the text masked. A frame whose text had anything masked is left out, since the picture still shows it; frames with little text are left out too. |
| **Your voice** `data.select` | A recording's transcript, each line marked with who said it as a role: `me` for your own voices (the voices named with your names in Settings › Graph › Your own names, or the names listed here), `other 1`, `other 2`... for the rest, never by name. Until Fusion knows which voice is yours, every speaker's lines count as yours (the item's trace says so). Recordings where you say fewer lines than the least asked go no further. |

## datasets/split

| Step | What it does |
|---|---|
| **Split by recording** `data.split` | Puts every pair from a recording in the same split (train, validation or test), chosen from the recording's content and a fixed seed: the same recording, or a copy of it, always lands in the same split, so nothing it says leaks from one split into another. Then the pairs go into the dataset's draft version, waiting for your review (a row decided before keeps its decision). |

## datasets/topics

| Step | What it does |
|---|---|
| **Keep to topics** `data.topics` | Goes on only with recordings about one of the topics named (the ontology's: Datasets › Topics). By keywords: the topic's own keywords counted in the lines (a topic the ontology hasn't got is proposed to it with this step's keywords); or by a model, given the topics' definitions. |

## datasets/version

| Step | What it does |
|---|---|
| **Freeze the version** `data.version` | Makes the recording's rows final in the dataset's draft (rows nobody reviewed are kept: put data.review before it to look first), then waits until you freeze the version on the Datasets page: a frozen version never changes, and its digest names exactly its rows. It goes on then by itself, with the frozen version. |

## datasets/window

| Step | What it does |
|---|---|
| **Cut into passages** `data.window` | Passages around what you said: a few of your lines with the others' between them, and the others' lines just before (what you were answering). A long silence starts a new passage; a passage where you say too little is left out. Lines are written `Me:` and `Other 1:`, never by name. |

## decide

| Step | What it does |
|---|---|
| **Choose one** `decide.choice` | Picks which of your answers fits best, and says how likely each is: what an email is about, who should see it, what a photo is for. It runs on this computer and writes nothing, so the answer is always one you offered. Text is read by Laya (many languages; 678 MB, downloaded once), a long one in parts. Pictures and sounds are read by EmbeddingGemma 2. With a few examples for every answer it learns yours instead: 4 to 8 each do better than a description. Send the choice to Switch to do something different for each. |
| **Score** `decide.score` | Places what comes in on a scale you describe, from the lowest level to the highest, such as how urgent a message is. The score lies between levels when the model is between them. It runs on this computer and writes nothing, so the answer is always one you offered. Text is read by Laya (many languages; 678 MB, downloaded once), a long one in parts. Pictures and sounds are read by EmbeddingGemma 2. |
| **Yes or no** `decide.yes_no` | Checks whether a statement is true of what comes in, such as "The sender asks for a refund", and passes the value on `then` when it is, else on `else`, as If / else does. It runs on this computer and writes nothing, so the answer is always one you offered. Text is read by Laya (many languages; 678 MB, downloaded once), a long one in parts. Pictures and sounds are read by EmbeddingGemma 2. Say one thing, and say it as true: "The user wants the newsletter", not "The user does not want to leave". |
| **Ask Gemma** `media.ask` | Reads, looks or listens, and answers in words: what is written on this sign, what are they doing, write down what is said, translate this into French, list the dates. Google's Gemma 4 (E2B) on this computer, with no AI provider set up: 3.4 GB, downloaded once, and it needs about 3 GB of memory while it works. Expect several words a second. It can be wrong: check names and numbers. Of a very long text it reads the beginning and the end. Decide does better when the answer is one of a few. |

## external/http

| Step | What it does |
|---|---|
| **HTTP request** `http.request` | One request to an address flows.json's http_allow lets flows call. The URL, the headers and the body are templates: {input} and {input.key} (what the input brings), {resource.title}, {resource.name}, {resource.path}, {resource.ref} and the resource's other facts; in the URL they're percent-encoded. Without a body param, a POST, PUT or PATCH sends the input (text as it is, anything else as JSON). The answer: its JSON (or its text) as data, its text, and its status. |

## external/llm

| Step | What it does |
|---|---|
| **AI agent** `agent.run` | Gives a model an objective and lets it work on the resource with tools (the archive's searches, the knowledge graph, the file's folder, a sandboxed shell with the file read-only at /work/in, the web when picked) until it has an answer of the shape asked for: tags, metadata, items with confidences, predictions. The objective is filled like a prompt's: {text}, {data}, {data_<field>}, {title}, {name}, {kind}, {path}, {ref}, {date}. Its limits: turns, minutes, tokens, the model's context, when the conversation compacts. Put it behind an if so it runs only where the local models failed or weren't sure. |
| **Ask, with citations** `llm.ask` | A question answered only from numbered passages, each claim cited by number: the passages its input brings, else the resource's transcript or text cut into passages. When they don't all fit the model's context, those sharing most words with the question are kept. The answer lists what each citation points at (resource, page, time, a quote) and any number cited that isn't a passage. |
| **Judge with a model** `llm.judge` | A model scores each item it is given (entities, tags, labels, predictions: a list, or an object holding one under items, entities or tags) against the resource's text, 0 to 1, with a reason. The items under the threshold go out on `low`, the rest on `high`; `low` carries nothing when every item passed, so what hangs off it runs only when something was doubtful. |
| **Map a prompt over parts** `llm.map` | As the AI workflows' map: the text (the input, else the resource's transcript or text) cut into parts that fit the model's context, and the prompt run on each ({chunk}, {part}, {parts}, and the prompt's other placeholders). Each part's answer is kept as it comes, so a stopped run goes on where it was. |
| **Prompt a model** `llm.prompt` | One call to a model (Settings › AI's, or one the node names) with a prompt filled from its inputs and resource: {text} (the text input, else the resource's transcript or text), {data} (the data input; each field of an object also as {data_<field>}), {title}, {name}, {kind}, {path}, {ref}, {date}, {output_language}. The answer is text, or JSON checked against a schema. |
| **Reduce parts to one** `llm.reduce` | As the AI workflows' reduce: the parts merged into one answer with the prompt ({parts}), in rounds when they don't fit one call. |

## learning

| Step | What it does |
|---|---|
| **Use what was learnt** `learn.switch` | Uses the adapter a turn of the learning loop trained (the run it is given), in place of what is in use; the Learning page can roll it back in one click. |
| **Learn from corrections** `learn.turn` | One turn of a learning loop: your corrections frozen in a new version of the loop's dataset, a model trained on them, judged against the one in use on corrections it never saw. A better one is used at once only when the loop is set to switch by itself; otherwise it waits (`waiting` is true) for a person (connect it to Ask a person to approve, then Use what was learnt). The speech model and the cheap model train elsewhere: their turn starts a training (`training`), judged when it ends. Every turn is on the Learning page. |

## look-at/pictures

| Step | What it does |
|---|---|
| **How good it looks** `image.aesthetic` | Scores how good a picture looks, about 1 to 10 (5 is ordinary), with LAION's aesthetic predictor (a small layer over CLIP, MIT; nothing else to download). Given a video's frames, scores each; given shots too, each shot (its frames' mean), to keep only the good-looking ones in a training set. |
| **Watermark or logo** `image.watermark` | How likely a picture carries a watermark, a logo or text laid over it, 0 to 1 (CLIP zero-shot: no model of its own, so a guess to filter by, not a detector). Given a video's frames, scores each; given shots too, each shot. |

## make

| Step | What it does |
|---|---|
| **Write a briefing** `make.briefing` | Your morning or evening briefing in words: what's on, what's to do, who wrote, whose birthday it is and what's new, as you chose on the Briefing page. No AI writes it: it says what Fusion knows, and works on any computer. Read it aloud makes it a podcast episode; or send the text on to any other node. |
| **Make a video** `make.clip` | Puts your pictures and moments of your videos one after another as a short video, with your words read aloud over it if you give any, and music under it if you say what it should sound like. With words only, it looks in your own pictures for the ones that fit each part of the text. |
| **Draw it** `make.image` | A picture from words, made by your own ComfyUI: start it, and Fusion finds it on this computer. Without a workflow of yours it uses ComfyUI's first model in a plain one. To use your own, export it from ComfyUI (Workflow › Export (API)), put {prompt} where the words go, and paste it. A ComfyUI on another computer also needs its address in Automate › Engine settings › Addresses workflows may call. |
| **Make music** `make.music` | Music as your words describe it: the instruments, the style, the mood and the pace. Google's Magenta RealTime 2 makes it on this computer; its files (about 1 GB) come once, the first time. It plays instruments and can't sing words. Describe the sound instead of naming an artist. |
| **Read it aloud** `make.speech` | Reads a text aloud into one recording, made on this computer. A script whose lines start with names, as Write it makes for a conversation, is read by a voice for each host, up to four; say who has which voice in Hosts, or let Fusion pick voices that speak the text's language. It keeps when each line is said, so the words can be followed while it plays. The voices are the ones of the Read aloud node, or your own once you've recorded it; the file says it was made by AI. The voice studio gives it lines instead, each with its own voice, pace and pause. Say what music you'd like, and it plays quietly under the words. |
| **Write it** `make.text` | Writes a bulletin, a podcast script for up to four hosts, a summary to read or to hear, a letter or an article: from the text that comes in, from files, a collection, a person or a topic you name, from the newest files, or from an idea alone. It keeps to what the files say. What is too long to read at once is read piece by piece, and a long script is written part by part. The text is kept as a file of its own, with the files it was made from. |
| **Translate it** `make.translate` | Puts a text into another language with the model in Settings › AI, part by part, keeping its lines. The translation is kept as a file of its own. Name the language as you'd say it: Urdu, Roman Urdu, French. |

## make/document

| Step | What it does |
|---|---|
| **Make a PDF** `doc.to_pdf` | Makes a searchable PDF/A (the archival kind) of a document on this computer, with the owner's anytopdf: a Word, PowerPoint, Excel, EPUB, Markdown, HTML or text file becomes tagged text pages; a PDF (a scan most of all) becomes its pages as pictures with their text laid invisibly on top, where OCR read each line, so any PDF viewer can search and copy it. |

## make/video

| Step | What it does |
|---|---|
| **Subtitles on the video** `video.add_subtitles` | Puts the transcript on a copy of the video as subtitles: drawn into the picture, so they show in every player and on every phone, or as a track the viewer switches on (quick, and the picture stays as it is). In the words said, their translation, or both; long lines are cut into pieces that can be read in time. The subtitle file (.srt) is kept too. Your original isn't changed. |
| **Blur faces and private text** `video.redact` | Makes a copy of a video to share: every face blurred as it moves, private text on the screen blurred (emails, phone, card and ID numbers, addresses, passwords and keys, and the names in your graph) and private words silenced in the sound. Faces are looked for several times a second and stay hidden in between; the copy carries no location, date or other metadata. It never says whose face it is. It can miss one (turned away, far off, very quick), so watch the copy through before you share it. Your original isn't changed. |
| **Blur or keep what you press on** `video.spotlight` | Makes a copy of a video with the things you press on in one of its pictures blurred, or kept while everything else is dimmed, blurred, black or green. Each is cut out and followed as it moves, forwards and backwards from where you pressed, and picked up again when it comes back into sight (Google's mask tracker, on this computer). It can lose a thing or take something else for it, so watch the copy through before you share it. Your original isn't changed. |
| **Enlarge the video** `video.upscale` | Makes a copy of a video 2 or 4 times larger, for an old or small one. Quick cleans, enlarges and sharpens a little, at about the speed the video plays, with no model. Detail redraws every picture with Real-ESRGAN (BSD-3-Clause, 70 MB, downloaded the first time): sharper, but it takes seconds a picture on an ordinary computer, so it does the first 10 seconds unless you give it another stretch. What it draws in is a guess: don't use it as evidence of what was there. |

## metadata

| Step | What it does |
|---|---|
| **Get metadata** `meta.get` | The resource's metadata as it is when this node runs: one key (a dot path such as exif.make reads inside a value), or all of it. Each key's value is the best source's: yours first, then the file's own, then what nodes found. `found` says whether the key has a value. |
| **Put metadata** `meta.put` | Sets one key of the resource's metadata (yours, so it wins over what the file says) to the value it is given, else to the node's Value. A dot path (exif.make) sets a key inside an object. An empty value takes the key off. The value goes on, for the next node. |
| **Update metadata** `meta.update` | Sets the keys of an object in the resource's metadata (from its input, over the node's Set), and takes the keys in Remove off. Keys may be dot paths (exif.make). Keys it doesn't name stay as they are. |
| **Add tags** `tag.add` | Tags the resource: with what comes in on tags (texts, or results such as Dominant colours' labels), else with the node's Tags. Tags are kept trimmed and in lower case, each once. A tag new to the resource is announced (tag.added), so a flow can start on it. |
| **Remove tags** `tag.remove` | Takes these tags off the resource (what comes in on tags, else the node's Tags); `All` takes every tag off. |

## output/files

| Step | What it does |
|---|---|
| **Save as JSON or XML** `export.file` | Writes whatever comes in (a node's results, the facts, a transcript, a list of tracks) as a JSON or XML file in Fusion's home (exports/<resource>/<name>), for another program to read. Nothing leaves this computer. |

## outputs

| Step | What it does |
|---|---|
| **Archive store** `out.archive_store` | The copier: when the watcher finishes a run it is asked to look, and it copies new recordings and their transcripts to the archive store (Settings › Storage). As a node it asks the copier to look now. |
| **Email it to me** `out.email` | Emails what comes in to your own address, from one of the accounts in Settings › Email accounts. It can't write to anyone else. The subject and the words around it are templates: {input}, {resource.title}, {resource.name}. |
| **Notifications** `out.notify` | The notifier tells of finished and failed recordings by itself (and Telegram, when it's set up). As a node it has nothing to add. |

## search

| Step | What it does |
|---|---|
| **Index media by meaning** `media.embed` | Reads a picture, a video (its keyframes, a few at a time) or a sound (half a minute at a time) with Google's EmbeddingGemma 2 on this computer, and keeps what it means beside your text, so one search finds a photo, a moment of a video, a sound or a passage. Connect one of the three. A picture takes a few seconds. The parts of the model that see and hear download once (about 150 MB). |
| **Search everything** `search.content` | Words anywhere: in the transcripts (each recording with its lines), in what nodes found (labels, text read from pictures and pages, facts and metadata) and in file names. Fuzzy (on by default) also finds words spelled otherwise or cut short. The words take the search box's filters too (speaker:John, node:image.ocr, label:car, confidence:>0.8). |
| **Search everything by meaning** `search.everything` | Finds what is close in meaning to words, or to this file, among recordings' words, files' text, pictures, moments of videos and sounds. Each kind comes in its own group, the closest first. Dates, tags and a collection narrow it. Pictures, videos and sounds are found once Index media by meaning has read them. |
| **Search the graph** `search.graph` | People, places, organisations and things in the graph by a name: exactly (case, accents and punctuation aside), holding the words, or spelled otherwise (Fuzzy, the default: "Muhamad" finds Muhammad). Other names count. Type keeps one kind (person, location, organization, ...). The most alike come first, then the most heard. |
| **Search scenes** `search.scenes` | Finds the shots of your videos closest to words ("a dog running on a beach"), from the scene index Shot vectors keeps (CLIP, on this computer). Each comes with its video, number, start and end, and its caption, labels and clip when those ran. |
| **Find sounds by words** `search.sounds` | The recordings and videos whose sound is most like what the words say ("a crowd cheering", "rain on a window"), each at its closest moment, among those "What it sounds like" has heard, most similar first. |
| **Find by tags** `search.tags` | The files and recordings that have all these tags (newest tagged first), with their tags. |
| **Index text by meaning** `text.embed` | Keeps the text found in this file (a document's pages, an email, text read from scans, pictures and video frames, captions) for search by meaning: cut into passages and embedded with the model Settings › Ask uses, so Ask and MCP's search_meaning find it whatever words it uses. Put it after the nodes that find the text (connect any of their outputs to After). The built-in local model costs nothing; an AI provider's embeddings are made only with Paid embeddings too on (or when you build the index in Settings › Ask). |

## take-in/audio

| Step | What it does |
|---|---|
| **Check the transcript** `asr.compare` | Checks whisper's lines against what SenseVoice heard in them: how far the words agree (0 to 1), and the lines below `min_agree` as doubtful, for review or a second pass. |
| **Transcribe (Parakeet)** `asr.parakeet` | What was said, with full stops and capitals, by NVIDIA's Parakeet (670 MB, downloaded once): several times faster than whisper on a computer without a graphics card, and it tells the language by itself. It knows 25 European languages, English among them; for Punjabi, Urdu, Hindi, Arabic or Chinese use Transcribe (whisper). Connect spans to hear only those (VAD speech). |
| **SenseVoice** `asr.sensevoice` | What SenseVoice hears in each line: its language, sounds (laughter, music, applause) and words. Lines from a transcript, else speech spans, else 20-second pieces. |
| **Transcribe (whisper)** `asr.whisper` | Whisper's lines (whisper.cpp in Fusion, the model and language of Settings › Transcription), on the recording's clock, kept as searchable text. Connect spans to hear only those (VAD speech). |
| **Line up a text** `audio.align` | Takes a text you have already (a script, a speech, a corrected transcript, lyrics) and finds when each of its lines is said in the recording, by comparing its words with the transcript's. The text comes out word for word, with times: join it to Subtitles on the video for exact subtitles. Lines nobody says are left out and counted. No model. |
| **The two sides of a call** `audio.channels` | For a call recorded with each side by itself, on the left and right channels or on two sound tracks: gives each side's sound alone, when each side talks, and the recording's lines with the side that said them. Surer than telling voices apart, because the recording says who it was. When both talk at once, a line goes to the louder one. A recording with the same sound on both sides is refused. No model. |
| **Keep spans** `audio.cut` | Only the spans given, back to back (the pauses cut out). What comes after still tells the time on the recording's own clock. |
| **Decode** `audio.decode` | The recording as 16 kHz mono, as the batch decodes it (ffmpeg; another way in when it won't open the file). The first stage of every audio flow. |
| **Light denoise** `audio.denoise` | The batch's light filter: a band-pass for speech and an FFT denoise. |
| **Sound features** `audio.features` | Measures what the sound is like, with no model: loudness (RMS), how noisy or hissy (zero crossings, flatness), how bright (the spectrum's centre, spread and roll-off), the 12 pitch classes and the strongest, the tempo, and the length. Kept as the fact audio_features, for sorting music from speech or as columns in a dataset. It reads the sound only, never who is speaking or how they feel. |
| **Lift quiet voices** `audio.level` | Evens out the voices (speechnorm and a limiter): normal, strong, whisper, or auto from how close the speech is to the noise. |
| **How loud it is** `audio.loudness` | Measures loudness as broadcasters do (EBU R 128, in LUFS): the whole recording, how much it varies, its highest peak, and the stretches much louder than the rest, such as a cheer, a door slamming or people talking over each other. No model. It measures sound, never how anyone feels. |
| **Measure** `audio.measure` | How the audio sounds: its noise floor and speech level, clipping, clicks, hum and bandwidth. A switch can send noisy recordings to the repairs and clean ones past them. |
| **Sound print** `audio.print` | The audio's print, as the batch makes it to find parts heard before. |
| **Repair** `audio.restore` | The repairs before speech recognition: DSP steps (de-hum, de-click, de-ess) and model steps (GTCRN denoise). `auto` picks them from the audio's measures, as the batch's `enhance: auto` does; or name them (denoise:gtcrn,dehum). |
| **Restore the sound** `audio.restore_file` | Repairs a recording's sound for listening, the way transcription does when Save restored audio is on: clipping, clicks, mains hum and noise, and a narrow (phone) band widened; auto picks what the measurements call for, or name the steps (declip, declick, dehum, gtcrn, isolate, vocals, lavasr, dereverb). Kept as a 48 kHz FLAC beside the recording, its loudness evened out. Runs on this computer. |
| **Find pauses** `audio.silence` | Where the sound rises above the room's noise (ffmpeg's silencedetect, its threshold from the noise floor): the spans to keep. `auto` cuts gently when voices are quiet. |
| **Speech or music** `audio.speech_check` | inaVAMOS's word on the audio: mixed, speech likely, music likely or uncertain, and its speech seconds. A switch can skip transcribing music. |
| **Speech (VAD)** `audio.vad` | Where speech is, by Silero's voice activity detector, with the settings' pause and padding. |
| **Cut by its words** `media.cut` | Makes a copy of a recording without the lines you leave out of its transcript, or with only the lines you pick. Long silences can be shortened too. Your original isn't changed. |
| **Where to split** `media.parts` | Finds where to split a long meeting or recording, from its transcript: at every long break in the talk (two meetings in one recording), then into parts of about the length you ask, cut at the longest pause near each even time so nobody is cut off. Each part is named by the words that set it apart. Nothing is cut yet: Split into files does that. |
| **Split into files** `media.split` | Cuts a recording into a file for each part that comes in (from Where to split, Scenes or Shot cuts). Copying takes seconds and loses nothing, and a video's part may start a moment early; exact makes each part again. Your original isn't changed. |
| **How people sound** `people.sound` | Guesses, for each speaker of a transcribed recording, whether the voice is a man's or a woman's (from the voiceprint it already has), and which lines sound happy, sad, angry, afraid, disgusted or surprised (SenseVoice, on this computer; its model, 240 MB, downloads once). Guesses, often wrong: each waits on Review for you, stays on this computer, and can be switched off there. |
| **Which sounds** `sound.classify` | Names the sounds heard, second by second, from 521 kinds (speech, music, dog, doorbell, siren, keyboard, rain...) with Google's YAMNet on this computer (its model, 4 MB, downloads once): each stretch of a sound with its times and how sure it is, as results and words. Quicker and finer in time than What it sounds like, which also finds sounds by any words. A voice is only ever Speech or Singing: whose voice it is, how old they are or how they feel is never said. |
| **What it sounds like** `sound.embed` | Listens to the sound every 10 seconds with CLAP (on this computer; its models, 161 MB, download once): keeps a vector of each stretch, so words find the moment ("applause", "rain on a window", "a dog barking") and so do sounds like it, and tags it from a list of everyday sounds (music, applause, traffic, rain, typing, call to prayer...) as results at their times and as words. The tags name sounds, never anything about a person. |
| **Speakers on lines** `transcript.speakers` | Puts the speakers (from Speakers) on the transcript's lines (from Whisper): each line gets the speaker who talks most while it is said, or the nearest within a second. Name a speaker on their person page and every line follows. |
| **Speakers** `voice.prints` | Who speaks when: CAM++ voiceprints over the speech, clustered into speakers (S1, S2, ...), on the recording's clock. |

## take-in/document

| Step | What it does |
|---|---|
| **Open an archive** `archive.split` | Takes the files out of a zip, tar or gz: each becomes an item of its own, read by the flows of its kind. The archive stays as it is. |
| **Files inside a PDF** `doc.embedded` | Takes out the files kept inside a PDF, such as an invoice's data or a portfolio's documents: each becomes an item of its own. |
| **Fields (keys and values)** `doc.fields` | A form's or a letter's fields: keys and their values (Invoice date: 3 March 2026, Name, Account number), ticked and empty boxes, and the pairs the layout model linked. Read from Page layout and, for a scan, Read scanned pages' lines. Kept as the document's facts (fields) and findable in Search › Results (kind:fields). |
| **Page layout** `doc.layout` | Finds what is where on each page of a PDF, on this computer: the title, headings, paragraphs, lists, tables, pictures and their captions, page headers and footers, formulas, check boxes and forms (docling's layout model). Tables are read into rows and columns (TableFormer) and scanned pages are read by OCR. Reading order, Tables and Fields take what it finds. The models (about 310 MB) download the first time. |
| **Document details** `doc.meta` | A document's own details: its title, author, subject and keywords, when it was made and last changed, its language, how many pages (slides, sheets, chapters) and words it has. Read from the file itself (a PDF's info, a Word or PowerPoint file's properties, an EPUB's package, a Markdown file's front matter, a web page's <meta>). |
| **Read scanned pages (OCR)** `doc.ocr` | Reads the text of a PDF's pages that have none of their own (a scan, a photographed page, a fax) on this computer, with the same reader as Read text (OCR). Pages that have text are left alone unless you ask for every page. Each line is kept with where it is on the page, and the text is searchable by page. |
| **Reading order** `doc.reading_order` | Puts what Page layout found in the order one reads it: columns one after another, a table or picture where it stands, page headers and footers left out. Gives the document as Markdown (headings, lists, tables) and as blocks, ready for models, datasets and splitting. |
| **Rows as records** `doc.records` | Reads a spreadsheet, CSV or JSON file as records: each row with its columns' names. Kept as a JSON Lines file, for datasets, models and exports. |
| **Draw pages** `doc.render` | Draws a document's pages as pictures on this computer, for the picture nodes (faces, objects, captions) and to look at. A PDF is drawn as it is; any other document is made into a PDF first (its text laid out on plain pages: Word's own layout would need Microsoft Office or LibreOffice). |
| **Split into parts** `doc.split` | Cuts a document into pieces for models, search by meaning and datasets: its pages (slides, sheets, chapters), its sections (by heading), or chunks of about a size cut at paragraph and sentence ends. Each piece knows the page and heading it came from. Pages read by OCR are used when they're given. |
| **Tables** `doc.tables` | Each table Page layout found, as rows and columns: kept with the document as CSV and Markdown, findable in Search › Results (kind:table) and ready for datasets and spreadsheets. |
| **Document text** `doc.text` | The text of a PDF, Word, PowerPoint, Excel, OpenDocument, EPUB, Markdown, HTML or text file, page by page (slides, sheets, chapters) or heading by heading, kept for search by words (and by meaning through Index text by meaning, last in the document flow). Pages with no text of their own (a scan) are listed for Read scanned pages. |

## take-in/email

| Step | What it does |
|---|---|
| **Read the email** `email.parse` | Reads an email: who sent it, to whom, when, its subject and the thread it's in become its facts, and each attachment becomes a resource of its own (a recording, a picture, a document, another email) that goes on to its own flows. An account set to take only some kinds of file (Settings › Email) leaves the other attachments out, and says which. |
| **Take the emails out of a mailbox** `email.split` | Reads a mailbox file (.mbox: Gmail's Takeout, a Thunderbird or Apple Mail export) and puts each email in the Inbox, as a watched account does: the ones worth keeping become emails of their own in your library, the rest are held back there to read. Spam and binned mail is left out, and so is anything already here, so the same file can be run again after it grew. |
| **Email text** `email.text` | The subject and the body of an email (an HTML body as plain text), kept for search by words; Index text by meaning (text.embed, next in the email flow) makes it searchable by meaning. |
| **The whole conversation** `email.thread` | The conversation an email is in, oldest message first, held-back ones too: who wrote what and when, each without the older messages it quotes. As text it goes to an AI node (summarise it, draft an answer); as a list, one entry a message. |

## take-in/files

| Step | What it does |
|---|---|
| **Inspect the file** `files.inspect` | Triage's look at a file, without reading it: readable, empty (0 bytes), gone, in iCloud only, no permission, or unreadable. The answer is the fact `state`, so a flow can route on it. |

## take-in/graph

| Step | What it does |
|---|---|
| **Knowledge graph** `graph.build` | The graph keeper reads new and changed recordings by itself (people, places and things, DBpedia links) unless it's turned off. As a node it asks the keeper to look now. |

## take-in/image

| Step | What it does |
|---|---|
| **Change the background** `image.background` | Clears, blurs or paints over everything but the cut-outs it is given (from Cut out people and things, Cut out what I mark or Segment Anything), as a copy: the picture itself is never changed. Cleared, the copy is a PNG with nothing behind. |
| **Draw boxes** `image.boxes` | Draws the boxes another node found (Objects, Find in picture, Faces, Barcodes, Read text) on a copy of the picture, a colour per kind, to check what was found or to share it. The picture itself is never changed. |
| **Describe picture (vision model)** `image.caption` | Asks a vision language model what the picture shows and what is going on in it, and what people or animals are doing (cooking, presenting slides...). Kept as results and as words, so "a birthday cake on a table" finds it. Uses Settings › AI's model unless the node names another; it must read pictures. It never guesses anything about a person beyond what they are doing. |
| **What kind of thing** `image.classify` | Says what the picture is of, from ImageNet's 1,000 kinds (cheeseburger, violin, golden retriever, lighthouse...), each with how likely it is. For a picture of one thing; Objects finds several and where they are. Google's EfficientNet-Lite on this computer (its model, 19 MB, downloads once). Kept as results and words, so "violin" finds the picture. Given a video's keyframes, does the same on each, at its time. |
| **Barcodes and QR codes** `image.codes` | Reads every QR code, Data Matrix, Aztec, PDF417 and 1D barcode (EAN, UPC, Code 128, Code 39, ITF, Codabar) in the picture: what each says is searchable, and its box shows on the picture. |
| **Dominant colours** `image.colors` | Up to five colours that cover most of the picture, named the way people search ("navy" is also "blue"), with their share. Searching red finds red pictures; label:blue in Files finds them as results. |
| **Corners** `image.corners` | Finds corners, where edges meet (Harris; no model): how busy or textured a picture is (a blank wall has few, a page of text many), and points a later node can follow from frame to frame. |
| **Cut out people and things** `image.cutout` | Cuts out everyone from what is behind them; or hair, skin, clothes and accessories each on its own; or hair alone; or twenty everyday things (cars, cats, chairs, sofas...). Quick: Google's MediaPipe and DeepLab on this computer (each model, under 17 MB, downloads once). Wire it into Change the background to clear, blur or paint what is behind. Says where things are, never who anyone is. Given a video's keyframes, does the same on each, at its time. |
| **Open the picture** `image.decode` | Opens any picture as frames a browser shows: a camera RAW's embedded preview (CR2, CR3, NEF, ARW, DNG, RAF, ORF, RW2 and more), every page of a TIFF and frame of a GIF, HEIC by Fusion itself, and AVIF through FFmpeg (downloaded on first use). A JPEG, PNG, WebP or single-frame GIF is used as it is. Writes width, height, format and frames as facts. |
| **Describe picture (built-in)** `image.describe` | Writes what the picture shows ("a man cooking in a kitchen") with a captioner built into Fusion, on this computer, with no model server or set-up: BLIP (271 MB, a short sentence, about a second) or Florence-2 (275 MB, a sentence to a paragraph, a few seconds). Its model downloads once. Kept as results and as words, like Describe picture (vision model). Given a video's keyframes, describes each one at its time, so words find the moment. |
| **Objects** `image.detect` | Finds everyday objects in the picture (people, cars, cups, laptops, dogs...: 80 kinds) with YOLOX on this computer (its model, 36 MB, downloads once), each with its box. Kept as results, as the fact objects (how many of each) and as words, so "laptop" finds the picture. Given a video's keyframes, does the same on each, at its time. Two more models can be picked: RF-DETR, better on small, crowded and half-hidden things, and EfficientDet, small and quick. A person is only ever "person". |
| **What it shows** `image.embed` | Reads what the picture shows with CLIP (run on this computer; its models, 154 MB, download once): keeps a vector of it, so words find it ("a beach at sunset") and so do pictures like it, and tags it from a list of everyday subjects (people, beach, receipt, screenshot...). Given a video's keyframes, does the same for each one, so words find the moment in the video. The tags say what a picture is of, never anything about a person in it. |
| **Find faces (quick)** `image.face_boxes` | Finds where the faces are, each with its box and six points (eyes, nose, mouth, ears), with Google's BlazeFace on this computer (its model, 1 MB, downloads once). Quicker than Faces, which is the one that can also match a face to a person: this one only says where a face is, never whose. Given a video's keyframes, does the same on each, at its time. |
| **Face mesh** `image.face_mesh` | Puts 478 points on each face, in three dimensions, and says how the head is turned (up and down, left and right, tilted) as angles and as the matrix that lays Google's standard face over it, for effects, masks and avatars. When asked, also gives how far each of 51 parts of the face is moved (jawOpen, eyeBlinkLeft...), for moving an avatar: those are shapes, not feelings, and Fusion never reads a mood from them. Google's MediaPipe on this computer (its model, 4 MB, downloads once). Never says whose face it is. Given a video's keyframes, does the same on each, at its time. |
| **Faces** `image.faces` | Finds the faces in the picture, or on each of a video's keyframes (YuNet, built in, run on this computer): each one's box, eyes, nose and mouth, which way the head is turned and how sharp and frontal the shot is, and a small aligned crop of it. It doesn't recognise anyone, and reads nothing else off a face (no age, gender or mood). |
| **Find in picture** `image.find` | Finds what you name in the picture ("a red umbrella", "a whiteboard", "a receipt"), anything, not only a fixed list, with OWLv2 on this computer (its model, 155 MB, downloads once), each with its box. Name several things on separate lines or with commas. Kept as results and as words. |
| **Flatten a photographed page** `image.flatten` | Finds the sheet of paper in a photo, fixes its perspective and straightens its text lines, so OCR reads an upright, flat page. In auto mode it changes only photos that clearly show a document; anything else goes on as it is. |
| **Where they look** `image.gaze` | Finds each face (YuNet) and where it is looking (MobileGaze on this computer; its model, 5 MB, downloads once): at the camera, left, right, up, down or away, as angles and words, and which other face in the picture it looks at, so a meeting's keyframes show who looks at whom. Left and right are the picture's. Kept as results and words ("at the camera"). Given a video's keyframes, does the same on each, at its time. Only the direction of a look: never who the person is, nor how they feel. |
| **Hands and gestures** `image.hands` | Finds each hand and puts 21 points on it (the wrist and four on each finger), in the picture and in metres, says whether it is a left or a right hand, and names its gesture: closed fist, open palm, pointing up, thumb down, thumb up, victory or I love you. Google's MediaPipe on this computer (its model, 9 MB, downloads once). Kept as results and words, so "thumb up" finds the picture. Given a video's keyframes, does the same on each, at its time. |
| **How alike two pictures look** `image.look` | Turns the picture into a vector of how it looks with Google's MobileNetV3 on this computer (its model, 4 MB, downloads once) and, given another picture's vector, says how alike the two look, from 0 to 1: the same thing photographed again is near 1. Wire one of these into the other's "compare with". What it shows (CLIP) is the one that finds pictures by words. |
| **Cut out (Segment Anything)** `image.masks` | Draws the exact outline of each thing in the picture with Segment Anything (SlimSAM on this computer; its models, 14 MB, download once): of the objects wired in from Objects or Find in picture, of the points in its settings, or else of the everyday objects it finds itself (YOLOX). Each mask is kept as a result with its box, its share of the picture and the mask itself (COCO run lengths), ready for a dataset or Export boxes. Given a video's keyframes, does the same on each. Reading a picture takes a few seconds, so it is in no automatic workflow. |
| **Sensitive content** `image.moderate` | How likely the picture shows nudity, violence or weapons, each from 0 to 1, on this computer (a nudity model, 88 MB, downloads once; violence and weapons are read with CLIP, as "What it shows" does). Kept as the fact moderation with what is flagged, so a flow can skip flagged pictures and a dataset can leave them out. These are guesses about the picture, never about the person in it. |
| **Perceptual hash** `image.phash` | A 64-bit fingerprint of how the picture looks (a difference hash), kept as the fact phash: copies resized, recompressed or lightly edited differ in at most about 10 of its bits. Given a video's keyframes, one for each. Kept for lookalike search and Find duplicates, so near-copies of a picture are found among pictures and video frames. |
| **Body pose** `image.pose` | Finds each person in the picture (YOLOX) and puts 17 points on their body: nose, eyes, ears, shoulders, elbows, wrists, hips, knees and ankles (ViTPose on this computer; its model, 87 MB, downloads once). Left and right are the person's own. Kept as results, so a flow can tell raised hands or who is standing at the whiteboard. Given a video's keyframes, does the same on each, at its time. Says where a body's parts are, never who it is or anything about them. |
| **Body pose in 3D** `image.pose3d` | Finds each person and puts 33 points on their body, down to the fingers, heels and toes, each with how likely it is to be in sight, and the same points in metres around the hips, so the angle of a knee or the length of a step can be worked out. When asked, also cuts each person out. Google's MediaPipe on this computer (its model downloads once). Body pose gives 17 points and copes better with a crowd. Says where a body's parts are, never who it is or anything about them. Given a video's keyframes, does the same on each, at its time. |
| **Resize** `image.resize` | A smaller copy of the picture, its longer side at most so many pixels, as JPEG at a quality or as PNG: lighter pictures for a dataset, a model or sharing. The picture itself is kept as it is. |
| **Restore faces** `image.restore_faces` | Restores blurred, small or damaged faces in a picture, on this computer: each face (found by YuNet) is sharpened and rebuilt by GFPGAN v1.4 (Apache-2.0, 340 MB, downloaded the first time) and put back with soft edges. Each restored face is also kept on its own at 512 × 512. CodeFormer can be picked instead: its licence allows non-commercial use only. Given a video's keyframes, restores the faces on each keyframe that has one and keeps only the faces (the keyframes stay as they are). It changes only how faces look, and reads nothing off them. |
| **Regions** `image.segments` | Cuts the picture into regions of like colour (SLIC superpixels, no model): each with its box, its share of the picture and its mean colour, and a picture of the regions. A first step for masks, labelling and finding the parts of a screen. |
| **Cut out what I mark** `image.touch` | Cuts out the thing under a stroke or a dot, whatever it is; a second stroke, on what isn't the thing, takes that part away. Google's MagicTouch on this computer (its model, 31 MB, downloads once). The strokes are places on the picture from 0 to 1, across and down. On a picture's page, Cut out does the same by drawing. Given a video's keyframes, uses the same strokes on each; Follow things keeps to one thing as it moves. |
| **Upscale** `image.upscale` | Makes a picture, or each of a video's keyframes, 2 or 4 times larger and sharper with Real-ESRGAN (BSD-3-Clause), on this computer. The model (70 MB) downloads the first time. A large picture is worked on in tiles, so it needs no more memory than one tile; the result's longest side is capped. "Only smaller than" leaves keyframes that are already large alone. |
| **Whole body** `image.whole_body` | Each person's body (33 points), both hands (21 points each and the gesture) and face (478 points and how the head is turned) together, as one result per person, for reading sign language, exercise or how a tool is held. Google's MediaPipe on this computer (its models, 22 MB, download once); it finds everyone in the picture. Never says who anyone is or how they feel. Given a video's keyframes, does the same on each, at its time. |
| **How people look** `people.look` | Guesses, for each face in a picture or on a video's keyframes, whether it's a man's or a woman's and whether it looks happy, sad, angry, afraid or disgusted. Guesses by small models on this computer, often wrong: each waits on Review for you, stays on this computer, and can be switched off there. It works with face recognition off and never says who someone is, how old they are or where they're from. |
| **Find pictures by words** `search.images` | The pictures that look most like what the words say ("a whiteboard with a diagram"), among those "What it shows" has read, most similar first. |
| **What's happening** `see.happening` | Guesses what people are doing (dancing, cooking, riding a horse) and what kind of place it is (a kitchen, a beach, a street) in a picture or on a video's keyframes, with two small models on this computer that have to agree. Each guess waits on Review until you confirm it, the most common first. Most pictures get none: it says nothing when it isn't sure. |

## take-in/index

| Step | What it does |
|---|---|
| **Search index** `index.extra` | The catalogue's upkeep indexes a recording's notes, fields, AI notes and versions whenever they change, by itself. As a node it has nothing to add. |
| **Spelling index** `index.spelling` | Words spelled otherwise (the search's near words) follow the catalogue by themselves. As a node it has nothing to add. |

## take-in/metadata

| Step | What it does |
|---|---|
| **Picture metadata (EXIF)** `image.meta` | What the camera wrote into the picture: make and model, lens, exposure, ISO, when it was taken, its orientation and its GPS fix (latitude, longitude, altitude), as the file's own facts. Reads JPEG, TIFF, camera RAW, HEIC, PNG and WebP. |
| **File system facts** `meta.fs` | What the file system says of a file: its times (created, changed, opened), size, owner, mode, inode, extended attributes, Finder tags and Spotlight's comment where there are any. |
| **Place from GPS** `meta.place` | Names where a photo or video was taken, "City, Region, Country", from its GPS fix, with nothing sent anywhere: the nearest town in GeoNames' table of places over 1,000 people (built in; GeoNames, CC BY 4.0). Further than 50 km from a town, the place is the coordinates. The fix comes from image.meta's facts, or a video's QuickTime location tag. |
| **Probe (ffprobe)** `meta.probe` | What ffprobe reads of a file: its container and duration, its sound (codec, rate, channels) and picture (codec, size, frame rate, rotation), bit rate and every tag, kept as the file's own facts. |
| **Written metadata (XMP, Takeout)** `meta.sidecar` | What you or your apps wrote about a photo or video: the XMP inside it and in a sidecar beside it (IMG_0001.xmp, from Lightroom, darktable or digiKam), and Google Takeout's JSON (IMG_0001.jpg.json). Its title, description, keywords, star rating, when and where it was taken and the people tagged in it become facts and searchable words. A sidecar wins over what is inside the file; Takeout fills what both leave out. |

## take-in/people

| Step | What it does |
|---|---|
| **Who wrote in a chat** `chat.people` | Links the people who wrote in a chat (from Mattermost, WhatsApp or Telegram) to the people Fusion knows: by an email address you've linked to someone, or a name that's exactly theirs. The chat is then on their page, and is found by who wrote in it. Other documents pass by. |
| **People in the email** `email.people` | Links an email's sender and recipients to people: an address you've linked to someone (Settings › Email › People), or whose name is exactly the name of someone Fusion knows (from their voice or face), is them. Their names become the email's `people` fact, so it's found by who was in it. |
| **Index faces** `face.index` | Keeps a print of each face Faces found, so Face search and the Faces page find it, and puts it with its lookalikes for you to name once. It names nobody (Who is in it does that); a face already someone's stays theirs. Runs only when face recognition is on (Faces page); the prints stay on this computer. |
| **Face search** `face.search` | Finds the faces in the index most like a person's (Who: their named faces), or like the faces of this picture (indexed first by Index faces or Who is in it): in other pictures and frames, with who each is and how alike (0 to 1). Needs face recognition on. |
| **Tag a person's face** `face.tag` | Names faces of this picture after a person, as naming them on its page does: the one person the voice side has by that name (made when there's none). Which: the biggest face, every face, or one by its number (face=000 is 0). Named faces become the person's examples, so Who is in it recognises them from then on. Needs the faces indexed (Index faces or Who is in it) first. |
| **Who is in it** `faces.match` | Names the faces Faces found after the people you've named (on the Faces page): a face close enough to someone's is taken for them, two faces in one picture are never the same person, and a face you said isn't someone is never taken for them again. Faces nobody is named for are put with their lookalikes, for you to name once. Runs only when face recognition is on (Settings › Faces); the face prints stay on this computer. |
| **Pictures of someone** `search.face` | The pictures a person you've named is in, from the faces recognised so far (newest first). |
| **Index voices** `voice.index` | Keeps each speaker's voiceprint (from Speakers) in the voice index, so Voice search finds them, and names each after the person whose voice is closest when it is close enough (the setting transcription groups speakers by, else 0.70; 0 here: that). Recordings the watcher transcribes are indexed already; this is for flows' own speakers. |
| **Voice search** `voice.search` | Finds the voices most like these voiceprints (from Speakers), or like a person's voice (Who): the people, the recordings' speakers and the speakers flows indexed, with how alike (0 to 1), most alike first. |

## take-in/pipeline

| Step | What it does |
|---|---|
| **Transcribe (the batch)** `pipeline.transcribe` | The whole transcription as one step: decide, metadata, prepare (decode, level, restore, silence), the same sound, parts heard before, the speech check, voiceprints and speakers, the language probe, whisper in pieces with checkpoints, the outputs (txt, srt, dialog, json), the catalogue's rows and the listening copy, the print, the translation. It runs as it always has: the recording goes into the watcher's queue (as Add to queue does) and the step waits while the watcher has it. |

## take-in/sources

| Step | What it does |
|---|---|
| **Watched folders** `source.watched_folders` | Today's watcher: it finds recordings in the watched folders (local ones and remotes), waits for them to settle, claims them among this node's peers and fetches remote ones, then hands them to transcription. In a flow run by hand it passes on the recordings of the run whose files can be read. |

## take-in/text

| Step | What it does |
|---|---|
| **Tidy text** `text.clean` | Tidies text read from pictures and scans: words broken over lines joined, a paragraph's lines put together, the usual misreadings (l'm for I'm) fixed and stray spaces taken out, so the next node (key phrases, a model, a dataset) reads clean sentences. |
| **Clean text (model)** `text.clean.llm` | A model takes the noise out of a text: page numbers, running headers and footers, navigation and cookie notices, broken hyphenation, OCR mistakes; broken lines are joined into paragraphs. Headings, lists, tables and every fact stay. Long texts go in pieces. Tidy text (text.clean) does the simple part with no model; use this when that isn't enough. |
| **Names in the text** `text.entities` | The people, places, organisations, dates, events and products a text names, each with its kind, from the model Settings › AI uses (on this computer by default): kept as words to search and as the fact entities. It names; it never guesses anything about a person. |
| **Key phrases** `text.keywords` | The phrases that say what a text is about (RAKE, English; no model), best first, kept as words to search and as the fact keywords. Fast enough for every document, email and transcript. |
| **Links and addresses** `text.links` | Finds the web addresses and email addresses in a text (a screen recording's OCR, a document, an email) and their domains, each once: kept as words to search and as the fact links. |
| **Find personal details** `text.pii` | Finds where a text has personal details: names the graph knows, email addresses, phone numbers, card, bank and tax numbers, addresses and secrets. Gives each one's place, type and the rule that found it, and a count per type, never the details themselves. Local rules only. |
| **Proofread** `text.proofread` | Puts English spelling and grammar right with a small model on this computer (Google's, 118 MB, downloaded once), and lists every change. The file itself isn't touched: the corrected text comes out for the next node. English only; text in another language comes out as it was, and Note says so. |
| **Remove personal details** `text.redact` | Masks every personal detail and secret in a text the way dataset masking does: names, emails and phones become steady pseudonyms (the same person reads the same everywhere), the rest become [TYPE]. Set how to redact to replace everything with [TYPE]. |
| **Find secrets** `text.secrets` | Finds API keys, access tokens, private keys and passwords in a text (code, logs, notes, chats), each with its place and kind, never the secret itself. Local rules only. |
| **Tone of the text** `text.sentiment` | How positive or negative a document, email or web page reads, from its words alone (VADER's lexicon, English, built in; or one of two small local models): -1 to 1 with positive, negative or neutral, and the most positive and negative sentences. It never reads a face or a voice. |
| **Read aloud** `text.speak` | Reads text aloud in one of 68 voices, or your own, made on this computer: English, Chinese, Hindi and Japanese by Kokoro (157 MB, downloaded once), French, German, Spanish, Italian, Portuguese and Dutch by Pocket TTS (about 125 MB for each language), five more English voices by Phonon (86 MB), Punjabi (both alphabets) and Urdu by ZONOS3-Mini (1.1 GB). My voice is a copy of your own, once you've recorded it in Settings › Languages and speech. Pick a voice that speaks the text's own language. The recording is kept beside the file as a WAV, with captions that say when each word is said. Connect Summarise to hear a long document in a minute. Kokoro's voices are made up; Pocket TTS's (Kyutai, CC BY 4.0) were made from openly licensed recordings. The file says it was made by AI. |
| **Summarise** `text.summarise` | Says what an English text is about, in a sentence or two or as key points, with a small model on this computer (Google's, 118 MB, downloaded once): no AI provider needed. The summary shows on the file's page and is found by search. A long text is read in parts and their summaries summarised. For other languages or your own instructions, use Prompt with a model from Settings › AI. A small model can get a detail wrong: check names and numbers against the text. |

## take-in/video

| Step | What it does |
|---|---|
| **Drop repeats** `frames.dedupe` | Leaves out frames that look like one just before them (their difference hashes this close and the brightness alike), so a still slide or a paused screen is looked at once. The rule Keyframes uses, as a node of its own; the frames stay in the store. |
| **Keep frames like this** `frames.like` | Keeps the frames, or the shots, that look like a picture you name (a file's x-id, and a keyframe's key for a moment in a video) or like words ("a birthday cake"), CLIP similarity at least so close. For picking the shots of one subject out of many videos, as a training set needs. |
| **Frames to PDF** `frames.pdf` | A PDF of the frames, one a page with its time in the video under it: slides from a recorded talk, or a screen recording's steps, to read or print. Kept with the resource. |
| **Frames to video** `frames.video` | Puts frames back together as a video (a timelapse of a long recording, or the frames another node marked up), so many a second, kept with the resource. |
| **Read text (OCR)** `image.ocr` | The text on a video's keyframes (slides, documents and apps on a screen recording or a meeting) or on a picture, read on this computer. Each line is kept with where it is on the picture, and the text is searchable at the frame's time, beside what was said. |
| **Follow things** `objects.follow` | Follows things through a video's frames: shown a thing once, by its box or cut-out (from Objects, Find in picture or a cut-out node on the same frames) or by a place on the first frame, it cuts the same thing out of every frame after, and says when it goes out of sight and comes back. A thing found later is followed from there. EdgeTAM on this computer (its model, 37 MB, downloads once), about a second a frame. Works best on frames close together (Frames every second or less). It follows a shape and never says who a person is. |
| **Track objects** `objects.track` | Follows the objects found on a video's frames (from Objects or Find in picture given the frames) from one frame to the next: a box overlapping the last box of the same kind is the same object. Each track keeps its label, when it was first and last seen and its boxes, so "the red car was in view from 0:12 to 0:40" can be asked. No model; it never tells people apart. |
| **Label each shot** `shots.classify` | Gives each shot a label from each list, the one CLIP finds closest to its frames (zero-shot: no training): by default how it's filmed (shot size, light, colour, indoors or out). Write your own lists ("sport": ["football", "tennis"]). Kept as results and as words at the shot's time. Labels describe the picture, never a person's traits. |
| **Clip each shot** `shots.clips` | Cuts every shot into a file of its own, kept with the video (a clip a shot, keyed shot=001), so Scene search can play it and a video training set can copy it. Copying is instant but starts at the keyframe before; re-encoding is exact. |
| **Describe each shot** `shots.describe` | Writes what happens in each shot, kept as results and as words at the shot's time (so Search finds the moment and Scene search shows it). Built in, on this computer: Florence-2 or BLIP on the shot's middle frame. Or a vision model (Settings › AI, local by default; any endpoint you add) shown the shot's frames together, which reads what moves; its calls count against your AI budgets. It never says who someone is or guesses their traits. |
| **Shot vectors (scene search)** `shots.embed` | Gives each shot one vector: the mean of its frames' CLIP vectors (on this computer; the model, 154 MB, downloads once), and keeps them in the scene index, so words ("a goal celebration") and pictures find the shot on the Scene search page, in Search's API and in MCP's search_scenes. A video's shots replace those it had. Frames What it shows already read aren't read again. |
| **Keep good shots** `shots.filter` | Keeps the shots that pass your limits: long enough and not too long, and any score the shot nodes added at least (aesthetic 5, motion 0.02, like 0.25) or at most (watermark 0.5). A shot a score is missing for passes, unless Strict is on. |
| **Frames of each shot** `shots.frames` | Picks the frames that stand for each shot from a frame list (Frames or Keyframes): its middle frame, its first, middle and last, or all of them. Nothing is read again: the frames are the ones already taken. A shot shorter than the frames' spacing gets the frame nearest its middle. |
| **Motion in each shot** `shots.motion` | Scores how much each shot moves, 0 (still) to 1, from how much its frames differ one to the next (small grey copies; no model). Use it to drop still shots from a training set, or to find the busy ones. A shot with one frame scores nothing. |
| **Infer actions (vision model)** `video.actions` | Shows a vision language model each pair of consecutive keyframes of a screen recording, with the text read on them, and asks what changed and which clicks, typing, key presses and scrolling most likely caused it. Each pair's actions are kept under the later keyframe and are searchable at its time. They are guesses: review them before they become training rows. Uses Settings › AI's model unless the node names another; it must read pictures. |
| **Clip** `video.clip` | Cuts a stretch of the video (from start to end, or the first span that comes in) into a file of its own, kept with the video. Copying is instant but starts at the keyframe before; re-encoding is exact. |
| **Black, frozen and silent parts** `video.cues` | Finds the stretches where nothing is there to see or hear: a black picture, a frozen picture (a stuck camera, a paused share) and silence, each with its times, on the video's timeline. No model. |
| **Shot cuts** `video.cuts` | Finds where the video cuts from one shot to the next, looking at every frame (ffmpeg's scene score; no model), and cuts it into shots. Scenes does the same from keyframes only; this one needs no frames first and catches short shots. A shot shorter than the shortest is joined to the one before it. |
| **Frames** `video.frames` | Takes a frame from the video every so often (every 1 s by default, or so many a second), and keeps every one: no scene detection and no near repeats dropped (Keyframes does those; Shot cuts and Drop repeats are their own nodes). Every frame node (Read text, Objects, Faces, Describe) reads these frames. |
| **Keyframes** `video.keyframes` | The frames worth looking at from a video: one every so often, one at each change of scene, near-repeats dropped (a difference hash). Kept as keyframes at their time in the video, so a meeting's or a screen recording's frames sit beside its transcript and the people speaking. |
| **Motion** `video.motion` | How much the picture moves over time, from small grey frames a few times a second (the mean difference from one to the next, or how much their brightness histograms differ): the score at each moment, the events where it jumps well above the usual (someone walks in, a screen changes) and the stretches where nothing moves. Frame differencing, not optical flow; no model. |
| **Scenes** `video.scenes` | Cuts a video into scenes from its keyframes: a new scene starts where a keyframe looks unlike the one before it (their perceptual hashes far apart, or the brightness jumps). Each scene is kept with its start and end and its keyframes, so a video can be read scene by scene. No model. |
| **Even stretches** `video.segments` | Cuts the video into stretches of the same length (10 s by default) instead of at its shot cuts, for videos with long shots or none (a screen recording, a talk). They come out shaped like Shot cuts' shots, so every shot node takes them. |
| **Subtitles it came with** `video.subtitles` | Reads the subtitles a video came with: the tracks inside the file, and .srt or .vtt files beside it with the same name that somebody else wrote (never the ones Fusion writes). Their words can then be searched, and Subtitles on the video can put them back on. Picture subtitles (from a DVD or Blu-ray) aren't read. |
| **Summary reel** `video.summary` | A short video of each scene's first seconds back to back (from Scenes or Shot cuts), kept with the video: skim an hour in a minute. |
| **Convert** `video.transcode` | Makes a copy of the video that plays everywhere (H.264 and AAC in an MP4): at its own size or smaller, at the quality you pick, or made to fit under a size in megabytes (for an email). Or only its sound, as an M4A. Your original isn't changed. |

## understand/text

| Step | What it does |
|---|---|
| **Dates and times said** `text.dates` | Finds the dates and times a file says, with the words around them: in a recording's lines, or in the text of a document, an email, a web page or a picture (put it after the nodes that read the text). “Tomorrow” and “last Friday” are worked out from the day a recording was made. Rules on this computer read it, in English and in numbers: no model, nothing to download. Each date waits on Review until you confirm it. |
