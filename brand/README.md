# Fusion brand assets

The canonical source of Fusion's logo, icons and campaign pictures. How to use them: [docs/STYLE_GUIDE.md](../docs/STYLE_GUIDE.md).

Everything here is made by **`build.mjs`** from the mark's path, **`tokens.json`** and the layouts in `build.mjs`. Change
those, never an SVG or PNG by hand.

```sh
node brand/build.mjs           # writes the SVGs, renders the PNGs, writes favicon.ico, copies what the apps serve
node brand/build.mjs --check   # renders nothing; fails if anything committed is out of date (CI runs this)
```

Rendering needs Playwright's Chromium (`npx playwright install chromium`, or `NODE_PATH` pointing at a playwright
install). The check needs only Node.

## Inventory

| Folder | Files | Size | Notes |
|---|---|---|---|
| `logo/` | `mark-light`, `mark-dark` (.svg, .png) | 128 × 96 | The bare mark (Signal to graph), transparent |
| `logo/` | `logo-light`, `logo-dark` (.svg, .png) | 560 × 160 | Mark + wordmark, transparent |
| `icon/` | `icon.svg` | 1024 master | White mark on the accent tile, full square |
| `icon/` | `icon-app.svg` | 1024 master | The same in macOS's 824 px grid: the desktop app's source |
| `icon/` | `icon-maskable.svg` | 512 master | Full-bleed, mark in the 80% safe zone (Android, PWA) |
| `icon/png/` | `icon-16` … `icon-1024`, `icon-app-1024`, `icon-maskable-512` | as named | Each drawn at its size |
| `icon/` | `favicon.ico` | 16, 32, 48 | PNG entries |
| `social/` | `readme-banner-*` | 1280 × 320 | README header |
| `social/` | `opengraph-*` | 1200 × 630 | Link previews |
| `social/` | `github-social-preview-*` | 1280 × 640 | Repository social preview |
| `social/` | `hero-*` | 1920 × 1080 | Website hero |
| `social/` | `social-square-*`, `social-story-*` | 1080², 1080 × 1920 | Posts and stories |
| `social/` | `linkedin-banner-*` | 1584 × 396 | Banners |

Every social asset has a `-light` and a `-dark` version.

## Copies the apps serve

`build.mjs` copies these, so neither the web build nor Tauri reads `brand/` (the check fails if a copy drifts):

| From | To |
|---|---|
| `icon/icon.svg` | `web/public/favicon.svg` |
| `icon/favicon.ico` | `web/public/favicon.ico` |
| `icon/png/icon-180.png` | `web/public/apple-touch-icon.png` |
| `icon/png/icon-192.png`, `icon-512.png`, `icon-maskable-512.png` | `web/public/` (the manifest's icons) |
| `social/opengraph-light.png` | `web/public/og-image.png` |
| `icon/png/icon-app-1024.png` | `desktop/src-tauri/icons/source-1024.png` |

`web/public/manifest.webmanifest` is written by hand. The desktop's platform icons come from its source with the
repository's Tauri CLI:

```sh
cd desktop && cargo tauri icon src-tauri/icons/source-1024.png
# or, without the Rust CLI: npx @tauri-apps/cli@3.0.0-alpha.6 icon src-tauri/icons/source-1024.png
```

Keep only the files already in `src-tauri/icons/` (`32x32.png`, `64x64.png`, `128x128.png`, `128x128@2x.png`,
`icon.png`, `icon.icns`, `icon.ico`); delete the Android, iOS and Square*/StoreLogo files it also writes.

## Where it came from

The owner's branding kit (`Fusion-branding-kit.zip`, 8 Dec 2026): the palette and the export sizes. Its infinity
mark was replaced on 14 Dec 2026 by "Signal to graph" (sound bars into linked nodes), since the loop sat too close
to Meta's mark. Where it was changed and why: [Decisions and discrepancies](../docs/STYLE_GUIDE.md#decisions-and-discrepancies).

## By hand: GitHub's social preview

GitHub has no API for a repository's social preview picture, so it's set in the browser (needs admin rights on the
repository; it doesn't change who can see the repository):

1. Open the repository on GitHub › **Settings** › **General**.
2. Under **Social preview**, click **Edit** › **Upload an image…**.
3. Pick `brand/social/github-social-preview-light.png` (1280 × 640, under 1 MB) and save.

GitHub shows the picture only where the repository can be seen; while it is private, that's its members.
