# Ask: research, reports and several models

**Ask** (under Find) answers questions about everything you've recorded and, when you allow it, folders on this
computer and the web. Every answer cites what it used; every conversation is kept.

![Ask: quick or deep research](../screenshots/brochure/askmodes.jpg)

## How deep

- **Quick**: a few steps and a short answer.
- **Deep research**: as many steps and minutes as you set (for example 30 steps, 20 minutes). The AI shows each
  step as it goes. Turn on **Also write a report** and the report is saved with the AI notes, listed under
  **Reports** on the Ask page.
- **Build a collection**: the recordings that answer the question, gathered into a collection.

A question can be stopped. One that stopped or failed goes on from its last step with **Continue**, with another
model if you pick one.

## Sources and models

**Sources and models** (top right) sets the defaults; each conversation can change its own.

- **Recordings**: by their words, their meaning, or the knowledge graph.
- **Folders**: folders you add are searched and read, and only those (hidden files and anything ignored are skipped).
- **Web search**: your own SearXNG, the Brave Search API, the model's own web search, or DuckDuckGo. Hosts on your
  network can be allowed too.
- **Models**: **Settings › AI** is the main one. Add others (Ollama on this computer, a second provider); each
  question picks one, and the **fallback** model takes over when one can't be reached after its retries.

![Sources and models](../screenshots/brochure/asksources.jpg)

Ask needs a model. With nothing set up it uses Fusion's own small model (it downloads once, 1.1 GB, on the
first question); for better answers set a larger one in **Settings › AI**.
