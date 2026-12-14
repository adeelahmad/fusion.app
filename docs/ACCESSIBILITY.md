# Accessibility

**Everyone can use Fusion with a keyboard, a screen reader, large text or a touch screen, and a check in the gates
keeps it that way.**

**What.** The rules every screen of the app, the website and these docs follow, so people with low vision, no
vision, limited movement or limited attention can use them. They follow WCAG 2.2 level AA, adapted for Fusion.

**Where.** The app is `web/` (React Spectrum 2 plus `web/src/ui/fusion.css`). The website is `site/` and
`rust/tools/site_build.py`. The docs theme is `site/docs-theme/`. The check is `rust/tools/a11y_check.py`.

**Why.** Fusion is one person's app, and that person may be blind, use only a keyboard, read at 200% or be tired.
Accessible screens are also faster and calmer for everyone else.

**How.** Use semantic HTML and React Spectrum's components, which handle keys and focus for you. Follow the rules
below for anything custom. Then run the check, which fails on any problem it finds.

```mermaid
flowchart LR
  N["Who needs what"] --> K["Keyboard and focus"]
  N --> C["Colour and contrast"]
  N --> T["Text and layout"]
  N --> A["Names, pictures, landmarks"]
  K --> G["a11y_check.py in the gates"]
  C --> G
  T --> G
  A --> G
```

*Each rule comes from a need. The check runs every page against all of them.*

Wording follows the [content guide](CONTENT_GUIDE.md): short, plain sentences and short sections help people
who find dense text hard. Colours come from the style guide ([Style guide](STYLE_GUIDE.md)).

## Who needs what

| Who | How they use Fusion | What it means for us |
|---|---|---|
| Blind people | A screen reader (VoiceOver, NVDA), moving by headings, links, landmarks and form fields | Real headings in order, a name on every control, pictures with text alternatives, links that make sense on their own |
| People with low vision | Zoom, large text, high contrast | 4.5:1 text contrast, never colour alone, layouts that hold at 200% text |
| Keyboard users | Tab, Shift+Tab, arrows, Enter, Space, Esc | Everything reachable and usable by keys, a visible focus ring, a sensible order |
| Mouse and touch users | Pointers, sometimes with tremor | Targets at least 24 px (44 px for Fusion's own controls) |
| People who find dense text hard | Reading in short bursts | Clear, short copy, one task per screen part, short sections |

## Keyboard and focus

| Key | Does |
|---|---|
| Tab / Shift+Tab | Moves to the next / previous control, top to bottom and left to right. Shift+Tab always goes back the way Tab came. |
| Arrows | Moves inside one group: tabs, menu items, radio buttons, segmented controls, list and grid rows. |
| Enter | Presses a button, follows a link, submits a form, opens a row. |
| Space | Presses a button, ticks a checkbox. Elsewhere it scrolls the page down. |
| Esc | Closes the top dialog, popover, menu or panel. |
| ⌘, (Ctrl+, on Windows and Linux) | Opens Settings. |

Rules:

1. **Everything works by keyboard.** Use `<button>`, `<a href>`, `<input>` or a React Spectrum component. If a
   row or a line must be clickable, give it `tabIndex={0}` and the same action on Enter and Space (see
   `FailedFiles.tsx` and the transcript lines in `pages/file/Reading.tsx`), or put a real link or button inside it.
2. **Focus is always visible.** `fusion.css` draws a 2 px accent outline on `:focus-visible` for every link,
   button, field and `[tabindex]`. Never remove an outline without drawing another ring; a changed background alone
   isn't enough.
3. **Initial focus.** A dialog puts focus on its first field, or on its main button when it has no field. A new page
   moves focus to `<main>` (the router does this). "Skip to the page" is the first Tab stop on every page.
4. **Focus returns.** Closing a dialog, popover or menu puts focus back on the control that opened it. React
   Spectrum's `DialogTrigger`, `MenuTrigger` and `Popover` do this; a custom overlay must do it itself.
5. **When something gets focus, its help shows.** A tooltip or a hint that appears on hover also appears on focus and
   goes when focus leaves.
6. **Tab order follows reading order.** Don't use a positive `tabIndex`, and don't reorder with CSS what the DOM
   says.

## Colour and contrast

| What | Needs at least | Fusion's values |
|---|---|---|
| Body and control text | 4.5:1 against its background | `--fu-ink` 18:1, `--fu-ink-2` 8:1, `--fu-ink-3` 5.7:1 light / 5.9:1 dark |
| Large text (24 px, or 18.5 px bold) | 3:1 | Headings use `--fu-ink` |
| Text on an accent fill | 4.5:1 | `--fu-accent-ink`: white on `#3B63FB` (4.8:1), `#131313` on dark `#5B82FF` (5.4:1) |
| Links in text | 4.5:1, and underlined | `--fu-link` 6.3:1 light, 7.1:1 dark |
| Focus rings, borders of fields and toggles, hover and pressed states | 3:1 against what's next to them | The accent ring: 4.8:1 light, 5.2:1 dark |
| Disabled controls | No minimum | Still use `--fu-ink-3`, which passes anyway |

Rules:

1. **Never colour alone.** A state, a kind or a result also has a word, an icon, a shape or an underline: status
   pills say "Failed" as well as being red, recording kinds have their dot and their name, chart series have labels,
   the site's feature table says "Verified" as well as showing a green tick, and the Inbox's held-back mail says
   "Held back" as well as being dimmed.
2. **Use the variables.** `--fu-*` in the app, `--md-*` in the docs, the brochure's own in the site. Check a new
   colour pair with any contrast checker before you add it.
3. **Custom accents.** The accent the user picks in Appearance gets a darker shade for fills and its own text colour,
   so text on it stays at 4.5:1 (`theme.tsx`).
4. **Dim with ink, not opacity.** Text shown "dimmed" (such as held-back email in the Inbox) uses
   `--fu-ink-3`, which still passes 4.5:1. Opacity drops text below AA.
5. **Exceptions.** Read-only notices (a banner, a toast) may go below AA for their decorative parts, but any link or
   button inside them still needs 4.5:1 and 3:1. Charts' series colours are checked for 3:1 against the chart
   background only.

## Text and layout

1. **Size in `rem`.** Appearance › Text size (Small to Largest, 15 to 24 px) and the browser's own zoom scale the
   whole app. Use `rem` or S2's type tokens, never fixed `px` font sizes, so text grows with them.
2. **Hold when text grows.** In the app, at Largest (150%), nothing overlaps and no page scrolls sideways at 1280 px;
   past that, the browser's zoom (to 200% and beyond) shrinks the page's width too, and the narrow layouts take over.
   The website and docs hold at 200% text. Let rows wrap, and use `minmax(0, 1fr)` and `min-width: 0` so long words
   can't push a column out.
3. **Reflow at 320 px.** The website and the docs work at 320 px wide without sideways scrolling. In the app, only
   things that are two-dimensional by nature (the workflow canvas, the graph, wide data tables, the waveform) may
   scroll sideways, inside their own frame.
4. **Targets.** Fusion's own buttons are 44 px tall (`.fu-btn`, `.fu-iconbtn`). Anything smaller, such as a dot or a
   close cross, has a hit area of at least 24 × 24 px or 24 px of space around it.
5. **Motion.** Animations respect `prefers-reduced-motion`; the site's scroll tour shows its screens without
   movement then.

## Names, pictures and structure

1. **Every control has a name** a screen reader can read: its text, a `<label>`, or `aria-label` on an icon-only
   button. A name says what happens ("Remove Sara from the photo"), not what it looks like ("×").
2. **Pictures.** Every `<img>` has `alt`: what it shows, or `alt=""` when it is decoration. An icon next to a word
   is decoration (`aria-hidden`). An SVG that means something has `role="img"` and an `aria-label`; a chart also
   has its numbers as text nearby or in a table. A person's face or avatar is named after the person.
3. **Video and audio.** Recordings have their transcript beside the player, with times; the transcript's lines are
   keyboard stops that play from that line.
4. **Headings in order.** One `<h1>` per page, then `<h2>`, `<h3>` without skipping. Section titles are real headings,
   not bold text.
5. **Landmarks.** One `<header>`, one `<nav aria-label="…">` per menu, one `<main>`, and a `<footer>` where there is
   one. Overlays are `role="dialog"` with a name.
6. **Live updates.** Toasts, progress and "Saved" use a live region (React Spectrum's `ToastQueue`, or
   `aria-live="polite"`), so a screen reader hears them without moving focus.
7. **Links make sense on their own.** "Open the run" rather than "here".
8. **Language of parts (3.1.2).** Text in another language than the page carries `lang` with its BCP-47 tag (a
   document's blocks in the reader, a transcript's lines), so a screen reader reads Urdu as Urdu.

## The check

`rust/tools/a11y_check.py` opens every page in headless Chromium and fails on any problem:

| Check | How | Status |
|---|---|---|
| WCAG 2.2 A and AA, plus axe best practices | axe-core (`web/node_modules/axe-core`) on every page, in the light and the dark scheme | ✅ |
| Focus is visible | The first 12 Tab stops each show an outline or a ring | ✅ |
| Shift+Tab goes back | Tab forward, Shift+Tab once, land on the previous stop | ✅ |
| Larger text | Root font size at 200% (site and docs) or 150% (the app's Largest); no sideways scrolling at 1280 px | ✅ |
| Reflow at 320 px | Website and docs only (the app's canvases may scroll) | ✅ |
| Esc closes, focus returns, focus starts inside | The app's dialogs listed in `DIALOGS` | ✅ |
| Screen reader reading order and wording | By hand with VoiceOver before a release | ⚙️ not automated |

Run it:

```sh
npm --prefix web ci                                   # axe-core, at build time only
python3 rust/tools/a11y_check.py site _site           # the website and docs, after putting _site together
python3 rust/tools/a11y_check.py app                  # the app (build web and rust/app first, like pages_sweep.py)
ONLY=/settings python3 rust/tools/a11y_check.py app   # just the pages whose address has /settings
```

The website's check runs in `.github/workflows/pages.yml` before it publishes. The app's check is one of the
end-to-end gates next to `pages_sweep.py`. A finding that can't be fixed goes in `ACCEPT` in the script with its
reason; keep that list short.

<details markdown="1">
<summary>Before you ship a screen (1 minute)</summary>

- Unplug the mouse: can you reach and use every part with Tab, arrows, Enter, Space and Esc? Does focus show?
- Set Appearance › Text size to Largest, and zoom the browser to 200%. Does anything overlap or get cut off?
- Switch to dark. Is every text still easy to read?
- Turn on VoiceOver (⌘F5) and move by headings (VO+⌘H). Do they outline the page?
- Run `ONLY=<your page> python3 rust/tools/a11y_check.py app`.

</details>
