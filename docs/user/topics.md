# Topics: make a dataset about what your library is about

Open **Teach › Topics** (or **Datasets › Topics**). Everything your library is about, in the namespace that's open,
shows as a **word cloud**: the bigger a topic, the more of your library is about it. Topics come from the graph (the
things, places and events your recordings and files mention, not people or dates), the topics you add yourself (under
**Topics for flows** at the bottom of the tab), and the graph's groups. Switch namespace (Work, Home…) and you see
that namespace's topics only.

Under the cloud is a **grid** of the same topics, with where each comes from, its weight and how many datasets were
made about it. Type in **Find a topic** to narrow both.

- **Click a topic** (in the cloud or the grid) to open its page: what it is, what's said about it, its connections,
  where it comes up and its quotes, a reader with every mention highlighted, your own notes, and every dataset made
  about it, alone or with other topics, newest first ([Topic and person pages](topic-and-person-pages.md)).
- **Tick several topics** in the grid and press **Generate dataset** to make one about them. A topic's own page has
  **Generate dataset** too.

## 1. Look over the data

Before any model is asked anything, Fusion shows what your library says about the topics you picked: a few passages
per topic (the lines the graph's evidence points at, then a full-text search of your transcripts, documents, email
and the text in pictures), with names, e-mail addresses, phone and card numbers already masked. They're kept in a
dataset of their own, `topic-sources-<n>`.

- **Leave out** a passage that's wrong or off topic: the models never see it.
- **Open in OpenRefine** opens all of it as a table in OpenRefine (facets, clustering, GREL and Python transforms).
  Fusion starts OpenRefine for you the first time (it downloads it once, about 150 MB). Work there, then **close the
  OpenRefine tab**: Fusion notices, brings your changes back as the dataset's version, and shows them here again.
  When Fusion can't see that tab (some desktop setups open it in your browser), it brings your changes back as soon
  as you come back to Fusion with something done there. **Bring it back now** and **Close without changes** are
  always there too.
- **Open in Label Studio** does the same in Label Studio: one click opens the *keep or drop and fix the answer*
  screen, and Fusion signs you in. For another template (fix both sides, rate each row, your own labels, or Label
  Studio's XML written by you), use **⋯ › Another Label Studio screen…**. Close Label Studio's tab when you're done
  and your labels come back.

## 2. Generate

- **Models**: tick one or more: Settings › AI's model (on your computer by default) and every model in Settings › Search and chats
  › Models. **Add a model** adds one there without leaving the page (provider, model, server address, key).
- **Samples about each topic, from each model**: the page shows the total (topics × models × samples).
- **Grounded in**: **My data** (the passages above, which the answers must stick to and cite as [1], [2]) or **The
  general topic** (what's generally known about it, nothing from your library).
- **Prompt**: change it as you like. `{n}` is how many samples a call asks for, `{topic}` the topic, `{grounding}` the
  passages and how to use them (or, for a general topic, to use what's generally known), `{passages}` the passages
  alone. Grounded, a prompt with neither gets the passages at its end. **Back to the usual prompt** undoes your
  changes.

Press **Generate**. It runs in the background and the page shows how far it is. Every model call goes through AI spend
and your budgets, counted as `topics`. A model that fails is reported; the others carry on.

## 3. The samples

The samples go in a dataset of their own, `topic-data-<n>` (question as input, answer as output, kind `chat_sft`),
waiting for you to look over on its page, where you can open them in OpenRefine or Label Studio too. Each row keeps its
topic, the model that wrote it, whether it was grounded and which passages it cites. The dataset shows on **every
chosen topic's page**. Press **Generate more** to add to it.

## Every dataset's page

Every dataset (**Datasets**, each by name) opens its own page with **Open in OpenRefine** and **Open in Label Studio**
for the version shown, plus **…** for Fix with Python, Replay OpenRefine operations and OpenRefine setup (Fusion's own
or one you run). What comes back is a new version (or the draft, if you opened the draft); changed text is masked
again. The old separate Refine tab is gone: it all happens from the dataset.

## For agents

Everything here is in the API: `GET /api/topic-data/topics`, `GET /api/topic-data/topic?ref=`,
`POST /api/topic-data/runs` (`{topics}`), `GET /api/topic-data/runs/{id}`, `POST /api/topic-data/runs/{id}/generate`
(`{models, samples, grounded, prompt}`), and `/api/refine/labelstudio…` next to `/api/refine…` for both tools.
