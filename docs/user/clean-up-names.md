# Clean up names (people, places and the rest)

Fusion picks the people, places, organisations, projects, occasions and dates out of what is said in your recordings
and documents, and shows them on topic and person pages (the **People** and **Places** cards) and in the graph.

Speech-to-text writes Roman Urdu, Punjabi and Hindi in Latin letters and often starts a line, or a phrase after a
pause, with a capital: "Hoon zara late", "Kaha tha na". Fusion used to take such everyday words for names, and DBpedia
took some of them for places. Now names are cleaned up in three steps, cheapest first.

## How it works

1. **Word lists (free, always on).** Everyday words are never names: English and Roman Urdu stop words plus a list of
   common Roman Urdu, Punjabi and Hindi words (hoon, dekhi, kaha, ghar, bahar, jao, dete, bade, sare, tumara...).
   They are dropped at the ends of a name too ("Woh Office" is "Office"). A word written only in lower case
   ("zara", "naila") is not taken for a name. Words that are also given names (Zara, Naila, Sabah, Sara) are kept
   when written with a capital in the middle of a sentence. More country and city names are known as places.
2. **DBpedia** still types and links names (Settings › Knowledge graph › DBpedia), but only names written with a
   capital, and never an everyday word.
3. **AI, in batches.** The names nobody has checked yet, most mentioned first, go to the AI model in **Settings › AI**
   (your local model by default; a remote one if you set it), or to the [cheap model](cheap-model.md) when it's on
   for cleaning up names, 40 to a call, each with two of the lines it came from.
   The model says whether each is a name, its type (person, place, organisation, project, occasion, product, idea,
   date), its usual spelling ("karachi" → "Karachi"), and whether it is someone or something you already have (then
   it is merged into that one, so one person keeps all their names). Each name is asked about **once**: rebuilding a
   recording asks nothing again. Every call is counted in AI spend and stops at your budgets (Settings › AI budgets).
4. **Duplicates.** Names that look like one person or thing under two spellings (the pairs on the graph's
   **Duplicates** page, looked for again once a day) are checked by AI in batches too, and the same ones merged.

This runs on its own as recordings come in: the word lists each time the graph is updated, and one AI batch a
minute while there are names waiting (none at all when Settings › AI has no model).

Fusion's own small model, which answers when Settings › AI has nothing else, is never asked steps 3 and 4: it takes
real names for words. Choose a larger model in **Settings › AI** for those.

## Clean up names now

On any topic or person page, press **Clean up names** (top right; the number is how many names are waiting). It
shows how many names were hidden, checked and merged, and the latest decisions. There:

- **Clean up now** runs every step over all names waiting, existing junk included.
- **Clean up on its own as recordings come in**: on by default.
- **Use AI**: on by default; it only does anything when Settings › AI has a model. Off: only the free word lists.
- **Undo** beside a hidden name shows it again; it is then yours and never hidden by the review again. A merge is
  undone from the graph's merges (Duplicates page, or **Undo** in the node panel).

## Fix one name yourself

Hover a name in **People** or **Places** (or tap on a phone) and press **⋯**:

- **Not a person / Not a place: hide it** hides it everywhere and it is never picked out again. **Undo** in the
  message brings it back.
- **It's a place / a person / an organisation / a project...** sets its type.

The **⋯** beside a page's own name changes what that page is. Your fixes always win over the word lists and the AI.

## For agents and scripts

- `GET /api/graph/review`: names waiting, how many hidden, checked and merged, the latest decisions, the switches.
- `PUT /api/graph/review` with `{"auto": true|false, "ai": true|false}`.
- `POST /api/graph/review` (`{"ai": false}` for the word lists only): runs it as a job.
- `POST /api/graph/review/undo` with `{"key": "<name's key>"}`.
- `POST /api/graph/entities/{id}/fix` with `{"not_a_name": true}` or `{"type": "Location"}`.
- Command line: `fusion graph review` (`--no-ai` for the word lists only).
- Stop words, including the "never names" list, are in Settings › Search › Stop words; press a word there to count it
  after all.
