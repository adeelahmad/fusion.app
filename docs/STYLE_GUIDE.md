# Fusion style guide

The one source for how Fusion looks and speaks: the brand, the web app's design system (Fusion Wave 4 on React
Spectrum 2) and the desktop app. When this guide and the code disagree, the code is what users see: fix whichever is
wrong and note it under [Decisions and discrepancies](#decisions-and-discrepancies).

| What | Where it lives |
|---|---|
| Brand assets (masters, exports, regeneration) | [`brand/`](../brand/README.md), made by `brand/build.mjs` from `brand/tokens.json` |
| Web colours, type, spacing, density | `web/src/ui/fusion.css` (`--fu-*`) |
| Appearance (scheme, accent, text size, density) | `web/src/theme.tsx` |
| Accent ramps and contrast | `web/src/color.ts` |
| The mark in the web app | `web/src/ui/FusionMark.tsx` |
| Desktop app colours and icon | `desktop/BRAND.md`, `desktop/ui-react/`, `desktop/src-tauri/icons/` |
| Names, folders, variables kept from pytts | `rust/config/src/brand.rs`, ADR-026 in `rust/DECISIONS.md` |

## 1. Identity and positioning

**Name:** Fusion. Always one word, capital F, never "FUSION" or "fusion" in prose (the command is `fusion`).

**Campaign tagline:** *Capture. Understand. Connect. Learn. Repeat.* Five verbs, each with a full stop. Use it on
banners, social pictures and the README; not inside functional screens.

**What Fusion is (one line):** a local-first app for one person's own recordings, videos, pictures, documents and
email, which understands them, connects them around the people in them, and turns them into datasets for models the
person owns.

**The mark:** "Signal to graph". Three sound bars run into three linked nodes: sound becoming knowledge, the
audio app and the knowledge-graph app that Fusion was made from. It replaced the infinity loop on 14 Dec 2026, which
sat too close to Meta's mark (see [Decisions and discrepancies](#decisions-and-discrepancies), item 9).

**Voice:** plain English that says what happened and what to do next. No hype, no
superlatives, no claims a test doesn't back.
The words themselves (voice and tone, the word list, capitals, punctuation, numbers, dates and times) are in the
[content guide](CONTENT_GUIDE.md).

### Honest status in marketing

Marketing says only what the latest "what really works" audit and the feature list support. Use these labels, and never present a lower one as a higher one:

| Label | Means | Today (audit of 8 Dec 2026) |
|---|---|---|
| **Used daily** | Runs end to end on the owner's Mac | Transcription, speakers, voice search, remote folders; Keychain secrets; the sandbox VM |
| **Cloud-tested** | Runs by itself in tests and cloud builds, not yet seen on a real Mac | Pictures and faces flows, picture search, video keyframes, search by meaning, documents and email, flow control, loop nodes, namespaces (merged 8 Dec), mesh, MCP OAuth |
| **Experimental** | Built, never run for real | Whisper LoRA, remote training (RunPod, AWS, Lambda, Azure, OpenAI-compatible), Better answer? |
| **Needs a real device** | Needs a permission or a real account to confirm | Screen capture (macOS permission), Telegram approvals, joining the mesh from a phone |
| **Planned** | Not built | The learning loop as one end-to-end flow (corrections → dataset → training → better model, by itself) |

So: the *loop* in "Learn. Repeat." is the direction, and every campaign picture says **"learning loops in
development"** under the tagline. Don't call training providers, continuous learning or unverified integrations
production-ready. No testimonials, benchmarks, endorsements or security guarantees. The repository is private:
don't say "open source" or put "Explore on GitHub" on a picture until it's public.

## 2. Logo

### Construction

- The mark is three shapes in a 96-unit box (`MARK_BARS`, `MARK_LINKS`, `MARK_NODES` in `brand/build.mjs` and
  `FusionMark.tsx`): three bars with a 9-unit round-capped stroke, a closed run of links with a 5-unit round-joined
  stroke, and three filled nodes (radius 8, 8 and 7). Its drawn box is 80.5 × 61.5, about 4:3, so inline marks use
  `viewBox="8 16 84 63"`. The mark files use a 128 × 96 box with the mark centred. One flat colour, never a
  gradient.
- The **logo** is the mark followed by the wordmark "Fusion" in the system font, weight 900, tracking −0.03em, the
  same as the app's header (`.fu-brand b`). The wordmark's cap height is about the mark's height; the gap between
  them is about half the mark's height.
- The **app icon** is the white mark on an accent tile with corners of 22% of its side. `icon.svg` fills its
  square (favicons, web, Windows, Linux); `icon-app.svg` puts an 824 px tile in a 1024 canvas, the macOS icon grid,
  as the desktop icon always has. `icon-maskable.svg` fills the square and keeps the mark inside Android's 80% safe
  circle.

### Clear space and minimum size

- Clear space around the mark or logo: at least a node's diameter at that size (16 units in the master), and more
  where there's room. Nothing else enters it.
- Minimum sizes: the mark 24 px wide on screen (the app header uses 32); the logo 96 px wide; the icon 16 px
  (`icon-16.png` is drawn at that size, not shrunk).

### Light and dark

| Variant | Mark | Wordmark | Use on |
|---|---|---|---|
| `*-light` | `#3B63FB` | `#131313` | light backgrounds (`#F8F8F8`, `#FFFFFF`) |
| `*-dark` | `#5B82FF` | `#F1F1F1` | dark backgrounds (`#161616`, `#1F1F1F`) |

In the web app the mark is drawn inline with `currentColor` from `--fu-accent`, so it follows the scheme chosen in
Appearance (including a light or dark override on a system set the other way) and a custom accent. Don't use the
PNG or SVG files inside the app.

### Correct and incorrect use

| Do | Don't |
|---|---|
| Use the files in `brand/` as they are | Redraw, stretch, rotate, outline or add effects (shadows, glows, gradients) |
| Pick the light or dark variant for the background | Put the light variant on a dark background or the other way round |
| Let the in-app mark take the user's accent | Hard-code `#3B63FB` for the mark in app code |
| Keep the wordmark in the system font, weight 900 | Set "Fusion" in another typeface or weight in the logo |
| Keep the mark subordinate on working screens | Put the mark on every card, empty state or dialog |
| Use the old sound-bar icon nowhere | Mix the old pytts icon with the new mark |

## 3. Colour

### Brand tokens

`brand/tokens.json` holds the palette; `web/src/ui/fusion.css` uses the same values as `--fu-*` variables with
`light-dark()`.

| Token | Light | Dark | CSS variable |
|---|---|---|---|
| Background | `#F8F8F8` | `#161616` | `--fu-bg` |
| Surface | `#FFFFFF` | `#1F1F1F` | `--fu-surface` |
| Primary text | `#131313` | `#F1F1F1` | `--fu-ink` |
| Secondary text | `#505050` | `#B4B4B4` | `--fu-ink-2` |
| Border | `#E1E1E1` | `#363636` | `--fu-line` |
| Accent | `#3B63FB` | `#5B82FF` | `--fu-accent` |
| Positive | `#05834E` | `#44C98E` | `--fu-positive`, `--fu-good` |

Further semantic tokens (not in the brand palette, only in the app): `--fu-ink-3` (tertiary), `--fu-link`,
`--fu-negative` / `--fu-bad`, `--fu-notice` / `--fu-warn`, the tinted backgrounds `--fu-*-bg`, the fills, and the
recording kinds `--fu-conv`, `--fu-mixed`, `--fu-music`.

**Rules.** One blue for what acts; green for what's safe or done; red for what failed or deletes; amber for what
needs a look. No neon, no gradients. In app code, use a `--fu-*` variable or an S2 style token, never a literal
colour, where one exists.

### Custom accent

Appearance lets the user pick an accent. `theme.tsx` builds an OKLCH ramp from it (`color.ts`'s `accentRamp`) and
sets it as `--fu-b-<hex>` (S2's own blues, rewritten by the Vite plugin in `vite.config.ts`) and the `--fu-accent*`
variables. Anything branded inside the app takes it through `--fu-accent`, so the mark turns the user's colour. The
text on an accent fill is whichever of white or `#131313` reaches 4.5:1 (`--fu-accent-ink`). Marketing pictures
always use the brand blue.

### Graphs and data

Charts use their own palettes in `theme.tsx` (`slotColor`, `SEQUENTIAL`, `INK`) and the graph's families in
`flows.css`: categorical slots in a fixed order, a neutral grey past eight, colour never the only cue (shapes,
labels, the dot beside a recording kind). The brand accent isn't a series colour, so a chart never reads as an
action. These palettes are deliberately separate from the brand and stay as they are.

## 4. Typography

- Stack: `-apple-system, BlinkMacSystemFont, 'SF Pro Text', 'Segoe UI', system-ui, sans-serif` (`--fu-font`,
  `--s2-font-family-sans`). SF Pro on Apple devices, Segoe UI on Windows, the system's sans elsewhere. No web
  fonts are downloaded.
- Base 16 px; Appearance's text sizes 15, 16, 18 and 20 px set the root size (S2 and Fusion size in rem). S2's
  scale is 1.125; on a touch screen (`pointer: coarse`) 1.25 with a 17 px base.
- Hierarchy: the wordmark 900 with −0.03em; page headings 800 at 2.125rem; section headings 800; tabs 600 (800 when
  current); body 400; secondary text in `--fu-ink-2`.

## 5. React Spectrum 2

Fusion's controls are Adobe React Spectrum 2 (`@react-spectrum/s2`) on React Aria. Its keyboard, focus, disabled
and screen-reader behaviour is the reason it's there.

- Use an S2 component for anything interactive: `Button`, `ActionButton`, `Menu`/`MenuTrigger`, `Picker`,
  `TextField`, `Switch`, `Checkbox`, `Dialog`, `InlineAlert`, `ProgressCircle`, `Toast`. Use `style()` macros for
  layout around them.
- Fusion's own markup (`.fu-*` classes) is for surfaces S2 doesn't have: the top bar, cards, panels, the player,
  the canvas.
- Keep the provider and theme wiring in `App.tsx` and `theme.tsx` as they are; don't override S2's generated class
  names; don't add a second component library (no Tailwind, Material UI or shadcn).
- Icons: S2's workflow icons (`@react-spectrum/s2/icons/*`) first; a small inline SVG with `currentColor` and
  `aria-hidden` when none fits.

## 6. Layout, spacing, density

- Page widths: reading 768 px, standard 1128 px, full 1488 px (`.fu-page[data-width]`); padding 24 px (12 px under
  640 px); 40 px between page sections.
- Controls: 44 px targets, pill buttons, cards with a hairline `--fu-line` border.
- Density: comfortable (`--fu-d: 1`) and compact (`.65`), set from Appearance as `data-density` on `<html>`.
  Spacing that should tighten multiplies by `var(--fu-d)`.
- Responsive: when the top tabs don't fit they fold into the Menu button (measured, not a fixed width); under 560 px
  the bar's buttons lose their words and the mark and wordmark step aside (the Menu still opens every page).

## 7. Attention

Fusion Attention v2: one high-attention surface a screen (lifted, `--fu-lift`), medium ones outlined, low ones on
the page. Branding is low attention: the header mark and wordmark, nothing louder. It never competes with the
content or with the screen's one primary action.

## 8. Accessibility

- Contrast, measured on the brand palette: primary text 17.5:1 (light) and 16.0:1 (dark); secondary text 8.1:1 and
  8.0:1 on surfaces; accent on surface 4.8:1 (light) and 4.8:1 (dark); positive 4.8:1 and 7.8:1; the white mark on
  the icon tile 4.8:1. Body text needs 4.5:1, large text and meaningful controls 3:1.
- White on the dark accent `#5B82FF` is 3.45:1, under 4.5:1 for body text: `#131313` goes on it (5.4:1) where text
  sits on a dark-scheme accent fill (`--fu-accent-ink` does this since 14 Dec 2026). See [discrepancies](#decisions-and-discrepancies).
- Every control works from the keyboard; focus shows as a 2 px `--fu-accent` ring (`:focus-visible`) or S2's own.
  A skip link opens each page (`.fu-skip`).
- The decorative mark is `aria-hidden`; the header link carries the label "Fusion: dashboard"; the startup screen
  is a `role="status"` live region that says "Opening Fusion".
- Status is never colour alone: a word, an icon or a dot shape goes with it.
- The full rules and the check that enforces them: [Accessibility](ACCESSIBILITY.md).

## 9. Loading, empty and error states

- **Starting up** (web, while it checks who's signed in): the mark draws itself once (bars, then links, then the
  nodes) over the words "Opening Fusion" (`FusionStartup`). **Desktop** "Starting Fusion" window: the mark's nodes
  pulse in turn until the server answers.
- **Loading inside a page:** S2's `ProgressCircle` (`Loading` in `components/Page.tsx`), no brand.
- **Empty:** `.fu-empty` with a heading that says what isn't there and, if there is one, the action that fills it.
  No mark in functional empty states.
- **Errors:** `ErrorNote` ("That didn't work" and what to do). The page the binary shows when the web app isn't
  built carries the mark and the brand colours.

## 10. Motion

Short and purposeful: the startup draw (about 1.9 s, once) and the desktop's pulsing nodes. Everything animated stops under
`prefers-reduced-motion: reduce`: the mark is then drawn whole and still.

## 11. Marketing and social assets

All in `brand/social/`, light and dark, SVG master beside its PNG:

| Asset | Size | Use |
|---|---|---|
| `readme-banner-*` | 1280 × 320 | README header (GitHub picks light or dark) |
| `opengraph-*` | 1200 × 630 | Link previews (`og:image`); the web app serves the light one as `/og-image.png` |
| `github-social-preview-*` | 1280 × 640 | Repository settings › Social preview |
| `hero-*` | 1920 × 1080 | Website hero, slides |
| `social-square-*` | 1080 × 1080 | Posts |
| `social-story-*` | 1080 × 1920 | Stories |
| `linkedin-banner-*` | 1584 × 396 | Profile and page banners |

Campaign pictures stack the mark, the wordmark, the tagline and the status line, centred, so nothing overlaps at any
shape. Alt text for all of them: "The Fusion mark, sound bars linked into a graph, above the words Fusion and Capture.
Understand. Connect. Learn. Repeat."

### Link previews

The web app's `index.html` has the title, description, Open Graph and X (Twitter) large-image card tags with the
1200 × 630 picture, its size and alt text. Fusion runs on the user's own machine at an address only they know, so
there's no production domain: `og:image` is the relative `/og-image.png`, and there is no `og:url` or canonical
link. Most chat apps resolve the relative picture against the page; some crawlers want an absolute URL. When Fusion
gets a public site or a configured public address, set `og:url` and an absolute `og:image` from that setting (don't
invent one).

## 12. Regenerating assets

```sh
node brand/build.mjs           # SVG masters, PNGs (Chromium via Playwright), favicon.ico, the apps' copies
node brand/build.mjs --check   # CI: fails when anything committed differs from what build.mjs makes
cd desktop && cargo tauri icon src-tauri/icons/source-1024.png   # icns, ico and PNGs (or npx @tauri-apps/cli@3.0.0-alpha.6 icon)
```

Change the mark, colours or layouts in `brand/build.mjs` and `brand/tokens.json` only; the rest is generated. After
`cargo tauri icon`, keep only the files already in `src-tauri/icons/` (it also writes Android, iOS and Windows Store
sizes the app doesn't ship). Rendered PNGs use the machine's system font (SF Pro on a Mac, Inter or similar
elsewhere), so text in PNGs differs slightly by machine; the SVGs keep the font stack. Details: `brand/README.md`.

## Decisions and discrepancies

Where the supplied kit (`Fusion-branding-kit.zip`, 8 Dec 2026) and the code differed, and what was done:

1. **Campaign layouts overlapped.** In the kit's `opengraph`, `github-social-preview` and `hero` pictures the mark
   ran over the tagline. Rebuilt with a stacked, centred layout in `brand/build.mjs`; banners kept the kit's layout.
2. **"Explore on GitHub" button on pictures.** The repository is private and the kit's own guide says not to imply
   public access. Removed; add it back in `build.mjs` when the repository is public.
3. **"Loops (in development)".** Loop nodes (For each, Repeat) are merged; the *learning* loop isn't proven. The
   status line now reads "Local-first · learning loops in development".
4. **Mark not centred in the icon.** The kit's icon put the loop about 3% right of centre. Centred. (Moot since
   item 9: the new mark is centred by `brand/build.mjs`.)
5. **Desktop icon grid.** The kit's `icon-1024` fills its square; macOS icons sit in an 824 px tile with transparent
   margin (as the old desktop source did). Added `icon-app.svg` for the desktop; Windows and Linux icons come from
   the same source, as before.
6. **No ICNS in the kit.** Generated with the repository's Tauri CLI (3.0.0-alpha.6) from `icon-app-1024.png`.
7. **Kit said "requires approval before replacing desktop icons".** The owner's request (8 Dec 2026) asked for the
   replacement, so the desktop icons are replaced.
8. **PWA manifest.** There was none; `web/public/manifest.webmanifest` adds name, colours and icons (any and
   maskable). Fusion isn't an offline PWA: there is no service worker, and none was added.
9. **Dark accent ink.** `fusion.css` sets `--fu-accent-ink: #FFFFFF` for both schemes, though white on `#5B82FF` is
   3.45:1. Only custom accents pick their ink by contrast. Left as it is (S2's own buttons draw their own fills);
   noted here to fix with the next theme change.
   **Fixed 14 Dec 2026:** `--fu-accent-ink` is now `light-dark(#FFFFFF, #131313)` (5.4:1 on `#5B82FF`), and the
   website, catalogue and docs use the same dark ink on accent buttons. See [Accessibility](ACCESSIBILITY.md).
10. **Desktop windows follow the system scheme.** The desktop's starting and quick windows have no Appearance
    setting of their own, so they use `prefers-color-scheme` (and plain media queries, since macOS 13's WebKit may
    not have `light-dark()`).
11. **Tray icon.** The tray uses the app icon in colour; a monochrome macOS template icon would suit the menu bar
    better. Not done.

9. **The infinity mark looked too much like Meta's (14 Dec 2026).** A blue, single-stroke infinity loop about twice
   as wide as tall matched Meta's mark in shape, colour and proportion. The owner picked "Signal to graph" from
   twelve options (sound bars into linked nodes); colours, wordmark and layouts stayed. Not legal advice: a
   trademark clearance search on the mark (and on the name, given Autodesk Fusion) is still advised before launch.
