# Learning

Fusion learns from your corrections. Open **Teach › Models in use**. There is one loop for each model Fusion trains:

| Loop | Your corrections | What it trains | Scored on |
|---|---|---|---|
| **Faces**, **Voices**, **Pictures** | Answers on [Same or not?](same-or-not.md). For faces and voices, also what you say about people on [To review](to-review.md) and in the [games](games.md): only the clip you were shown, never the ones settled with it | A small adapter, on this computer, in seconds | Pairs AUC |
| **Search by meaning** | "Similar?" answers on Same or not? › Passages, and your similarity sets | An embedding adapter, on this computer | Pairs AUC |
| **Reranking** | Picks on **Which passage answers?** | An embedding adapter, on this computer, from your picks and passage answers | How often your picked passage comes first |
| **Speech model** | Lines you corrected or picked for the speech dataset | A Whisper LoRA, in Fusion's VM (or a node's, or a compute plugin's) | Word accuracy (1 − WER) on recordings it never saw |
| **Chats** | Requests you pick from your own conversations | Fusion's own chat model, on this computer, to do what you ask for in one go | Requests done right that it never saw |
| **Your agent** | Tasks you [showed Fusion](train-your-own-agent.md), and the steps you put right | Fusion's own chat model, on this computer, to pick the next step in your apps | Right next steps, on tasks it never saw |
| **Cheap model** | Picks on **Better answer?** | A fine-tune of the cheap model, on a fine-tuning plugin | Overlap with your chosen answers it never saw (F1) |

![The Learning page after a turn: the new faces model scores 1.000 on held-out answers against 0.889 for the one in use (the demo's invented faces)](../screenshots/brochure/learning.jpg)

Every turn of a loop does the same five things:

1. **Corrections.** The link on each loop takes you to where you make them.
2. **A dataset version.** Your corrections are frozen as a new version of the loop's dataset (`same-faces`,
   `similar-passages`, `reranking`, `prefer-sft` …) on the Datasets page, so you can always see what a model learnt
   from. Old versions stay as they were.
3. **Training.** Faces, voices, pictures, search by meaning and reranking train on this computer, on the CPU, in
   seconds; nothing leaves the computer. The speech model trains in Fusion's VM (minutes to hours), and the cheap
   model on the fine-tuning plugin you set up; while they train, the loop shows **Training** and judges the model
   when it is done.
4. **Scoring.** The new model, the one in use and the model as it is are scored on corrections none of them was
   trained on (a fixed share of your corrections is always kept back for this).
5. **Switching.** The new model is used only if it scores better than the one in use, by at least the margin you
   set. By default Fusion asks first: **Use it** or **Keep what is in use**. Faces are regrouped with the new model
   when it is used; a new speech model is used for the next recording transcribed.
   With **Use it at once**, Fusion also checks that the gain isn't luck: with few answers to judge by, a new model can
   look better by chance, and then it waits for your OK instead.

**Roll back** puts back the model that was in use before the last switch. When a new model scores worse, Fusion
keeps what is in use and says so; the run stays in the history, and you can still pick it with **Use this one**.

## Ask's own model

Ask can do things in Fusion for you. Fusion's own model comes taught for that, from practice requests made from Fusion's
own actions. This loop teaches it from your requests too, and the new one is used only when it does better than the one
that came with Fusion.

1. Open **Teach › Models in use** and find **Chats**. Press **Pick requests**.
2. Tick the requests that Chats got right, and press **Teach with …**. Each shows what Chats did. They go in the dataset
   **Requests to Ask** on the Datasets page, where you can put one right or drop it.
3. Press **Run now**, or leave it to the loop. The first training reads several hundred practice requests too, which
   Fusion makes from its own actions. It can take an hour or more, and you can keep working. When you pause Fusion, it puts
   the training away and carries on later.
4. The new model is judged on requests that it never saw. Press **Use it** when it does better.

Good to know:

- The teaching happens on your computer. The learning at night may have other ways to ask your requests written by the AI in
  Settings › AI. With an online AI, those requests go to it, as with everything else that AI does.
- Requests that an online AI answered aren't listed when its terms may not allow teaching another model with its
  answers.
- What you didn't say is never made up: Ask asks for what's missing. Steps that need your OK still ask.
- A model is taught for the one Chats uses. When you pick Fusion's larger model for Chats, it does one simple thing at a time
  until it's taught too.
- On a computer with 12 GB of memory or more, the models you can pick in Chats include **Fusion's larger model**. It's a
  2.5 GB download, made once, and it is slower. Teaching it takes 13 GB of memory while it runs; teaching the smaller one
  takes about 7.5 GB. If Fusion's memory limit is below that, it says so and doesn't start.

## Running by itself

Every loop runs by itself, except the cheap model's: fine-tuning it costs money, so turn it on yourself. Fusion looks
every 10 minutes. A loop runs a turn when enough new corrections are in, or when any are and it hasn't trained for a
week. A loop that couldn't run (too few corrections, nothing to train on) waits a day before trying again with the
same corrections.

Under **Settings and history**:

| Setting | Default | What it does |
|---|---|---|
| Run by itself | on (cheap model: off) | Turn a loop off to run it only by hand |
| New corrections to start a turn | 20 (speech and cheap model: 50) | How many new corrections start a turn |
| Or after this many days, with any new | 7 | A turn with fewer new corrections once this long has passed (0: never) |
| When it is better | Ask me first | Or **Use it at once** |
| Better by at least | 0.01 | The margin on the held-out score (0 to 1) |
| Trainings a day, at most | 4 (speech and cheap model: 1) | The budget: once reached, a turn stops and says so |
| Trains on | Fusion's VM (speech), the first fine-tuning plugin (cheap) | `sandbox`, `node:<id>` or `plugin:<id>` |

**Run now** runs a turn whenever you like, once there is at least one new correction. A paid plugin's run starts only
when the most it may cost fits your AI budgets.

The cheap model's loop needs the cheap model to be on a server that can fine-tune (an OpenAI-compatible **custom**
server, the same one your fine-tuning plugin uses). DeepSeek and Ollama can't fine-tune, so the loop says so and does
nothing.

## Learning at night

Turn on **Learn by itself at night** at the top of the page (it's off until you do). Then the loops no longer start by
day. Once a night, when the computer is free, Fusion:

1. writes questions about your newest files that have none (up to 40 a night), each with the passage that answers it;
2. looks at each model: are there at least 10 new corrections or examples since it last learned, or fewer but it's been
   a week? If not, it leaves that model alone and says why;
3. teaches the models that have something to learn, and scores each on examples it never saw;
4. uses a new model only if it does better and that isn't luck. **Roll back** goes back in one press. Choose **Wait for
   my OK** if you'd rather decide each time.

The computer is free when nobody has used it for 30 minutes, nothing else needs it, it's on mains power and cool, no
backup is running and at least 5 GB of the disk is free. If any of that changes, learning stops within seconds and goes
on later the same night. A computer that slept through the night learns the next time nobody has used it for an hour.
On a Mac, Fusion keeps the computer from falling asleep only while it's learning.

In the morning the page says what each model learned or why it didn't, Home has one line when something changed, and
there's a notification when a model got better, waits for you or couldn't be taught.

**What each model learns from at night**

| Model | Besides your corrections |
|---|---|
| Search by meaning | The questions Fusion wrote about your files. Your own answers count for more, and once there are enough of them they are what a new model is judged by |
| Faces | The faces you named, when you haven't answered enough pairs. Judged on other pictures |
| Reranking, voices, pictures, speech | Nothing: only your own answers and corrected lines teach these. Fusion put most voices' names on recordings itself, and learning from its own guesses would only make it surer of them |
| Cheap model | Only if you turned its loop on: it costs money |

Search by meaning and reranking share one adapter. A new one that is better at one but worse at the other waits for
your OK.

**Where.** On this computer. The speech model needs Fusion's VM and hours of work; when this computer can't run it, one
of your own nodes does. A rented machine is used only if you set that loop's **Trains on** to it yourself. A speech
training this computer had no time to finish stops when you come back, and starts again another night; after two such
nights Fusion says so and asks for another computer.

**Who writes the examples.** Models on this computer, for free; the first night downloads them. Or **Your connected
AI**, the one in Settings › AI. That sends it passages of your files (hidden numbers left out), so it needs your yes to
that provider by name, and a yes doesn't carry over when you change provider. It also has a limit a month in USD
(1 by default); once it's reached, or if the model's price isn't known, the models here write instead. A model on this
computer checks every question either way. The page shows what the provider's terms say about teaching a model with its
answers. In short, as read on 29 December 2026: OpenAI and Anthropic limit it, Google's rule against competing models has
no exception, DeepSeek allows it, Mistral has no rule against it for text, and OpenRouter leaves it to each model's own
terms. Check them yourself before you rely on this.

**Learn now** does the same at once, whether or not nights are on.

## In a workflow

The **Workflows** page has `learning-faces`, `learning-voices`, `learning-pictures`, `learning-meaning`,
`learning-rerank`, `learning-speech` and `learning-cheap`: **Learn from corrections** → if it is better, **Ask
before switching** (on the Approvals page and in Telegram) → **Use the better model**. Copy one to change it, for
example to switch without asking.

## Try it

With no faces yet, the Faces loop shows **Try it on invented faces**: Fusion invents 48 face prints of 6 people (no
pictures) and answers 100 pairs for you. Press **Run now** and the tuned model scores higher than the model as it is.
Do this in an empty home only, such as the demo.

## For agents

- MCP: `learning_status` shows every loop: the model in use, its score, corrections, the last runs.
- API: `GET|POST /api/ask/teach` (your requests that Ask's model can learn from, and `{"runs": [...]}` to pick some).
- API: `GET /api/learning`, `GET|PUT /api/learning/{kind}` (`kind`: face, voice, picture, meaning, rerank, speech,
  cheap, ask), `POST /api/learning/{kind}/run`, `POST /api/learning/runs/{id}/switch`,
  `POST /api/learning/runs/{id}/keep`, `POST /api/learning/{kind}/rollback`, `GET|PUT /api/learning/night`
  (`on`, `from`, `to`, `away`, `switch`, `writer`, `agree`, `budget`), `POST /api/learning/night/run`.
