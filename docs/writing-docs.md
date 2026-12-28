# Writing these docs

**Every page answers one question, shows it in a diagram, and marks what is built and what is not.**

**What.** How the pages on this site are written, laid out and built.

**Where.** Pages are Markdown under `docs/` (plus `PRIVACY.md`, `SECURITY.md`, `CONTRIBUTING.md` and `CHANGES.md`
at the repo root). The menu is the `nav` list in `mkdocs.yml`. The theme is `site/docs-theme/`.

**Why.** Readers skim. A fixed shape lets them find the answer, the picture and the status in the same place on
every page.

**How.** MkDocs Material builds the site at deploy time; `rust/tools/docs_site.py` stages the pages, rewrites links
and runs the build with `--strict`, so a broken link fails it. A page missing from the menu shows under "More pages" until you add it to `nav`.

```mermaid
flowchart LR
  A["docs/*.md"] --> S["docs_site.py stages"]
  R["PRIVACY.md, SECURITY.md ..."] --> S
  T["site/docs-theme"] --> S
  S --> M["mkdocs build --strict"]
  M --> O["_site/docs on GitHub Pages"]
```

*Pages and theme are staged together, built strictly, and published under /docs.*

## Page shape

1. A `# Title`, then one **bold line** that states the point of the page.
2. **What.**, **Where.**, **Why.** and **How.** in one to three sentences each.
3. A diagram near the top when the page explains structure or a sequence of steps.
4. Tables for anything with more than three items. Status in a column, with these marks:
   ✅ built, ⚙️ built but limited (say how), 💡 planned only.
5. Detail in collapsible blocks with a reading time:

    ```
    <details markdown="1">
    <summary>Every module, by part (1 minute)</summary>

    ...

    </details>
    ```

6. A short "See also" list at the end, with relative links to the `.md` files.

Wording follows the [content guide](CONTENT_GUIDE.md): plain English, short sentences, say what happens and what to do.
Use invented data only (John, Foo, Bar, "Team meeting"), never real recordings, names or keys.

## Diagrams

Write Mermaid in a fenced block. The site draws it in Fusion's colours, follows the light and dark switch, and opens
it full screen to zoom when clicked.

````
```mermaid
flowchart LR
  A[Watched folder] --> B(Transcription flow) --> C[(Catalogue)]
```
````

Keep labels to a few words and quote any label with punctuation (`A["Settings › AI"]`). Don't set colours; the
theme does. Put a one-line italic caption under each diagram.

## Videos

No demo videos are recorded yet. Where a screen recording would help, leave a slot:

```
!!! video "Video coming: Add a watched folder (90 s)"
    Shows: Settings › Sources › Add folder, the first files appearing, and a transcript opening.
```

[Videos](videos.md) lists every slot. When a video is recorded, replace the slot with the video and its captions.

## Build it yourself

```sh
python3 -m venv ~/scratch/docs-venv && ~/scratch/docs-venv/bin/pip install -r site/docs-theme/requirements.txt
npm install --prefix target/docs-npm mermaid@11.17.2
~/scratch/docs-venv/bin/python rust/tools/docs_site.py      # writes target/docs-site/out
```

Open `target/docs-site/out/index.html` in a browser. The pages workflow (`.github/workflows/pages.yml`) runs the same
script into `_site/docs` on the public repository.

## See also

- [Content guide](CONTENT_GUIDE.md)
- [Style guide](STYLE_GUIDE.md)
- [Contributing](../CONTRIBUTING.md)
