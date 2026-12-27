#!/usr/bin/env node
// Fusion's brand assets, made from one place: the mark's shapes below, the colours in tokens.json and
// the layouts in this file. `node brand/build.mjs` writes every SVG master, renders the PNGs (Chromium through
// Playwright), writes favicon.ico and copies what the web app and the desktop app serve. `--check` renders
// nothing: it fails when a committed SVG or a served copy differs from what this file makes (CI runs it).
// See brand/README.md for the inventory and docs/STYLE_GUIDE.md for how to use them.
import {readFileSync, writeFileSync, mkdirSync, existsSync, copyFileSync} from 'node:fs';
import {dirname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {createRequire} from 'node:module';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = join(HERE, '..');
const T = JSON.parse(readFileSync(join(HERE, 'tokens.json'), 'utf8'));
const CHECK = process.argv.includes('--check');

// The mark, "Signal to graph" (14 Dec 2026, in place of the infinity loop): three sound bars run into three linked
// nodes, sound becoming knowledge. Drawn in a 96-unit box; its drawn box (strokes and dots included) is x 9.5..90,
// y 17.5..79, so it is 80.5 × 61.5 with its centre at (49.75, 48.25). web/src/ui/FusionMark.tsx, rust/app/src/ui.rs,
// desktop/ui-react/public/starting.html and the site draw the same shapes: change them here first.
export const MARK_BARS = 'M14 34v28M28 22v52M42 30v36';    // stroke 9, round caps
export const MARK_LINKS = 'M42 48 64 28 82 56 60 72Z';     // stroke 5, round joins
export const MARK_NODES = [[64, 28, 8], [82, 56, 8], [60, 72, 7]];  // [cx, cy, r]
/** The mark's shapes in its 96-unit box, in one colour. */
export const markShapes = colour =>
  `<path d="${MARK_BARS}" fill="none" stroke="${colour}" stroke-width="9" stroke-linecap="round"/>` +
  `<path d="${MARK_LINKS}" fill="none" stroke="${colour}" stroke-width="5" stroke-linejoin="round"/>` +
  MARK_NODES.map(([x, y, rr]) => `<circle cx="${x}" cy="${y}" r="${rr}" fill="${colour}"/>`).join('');
// scale 1 draws the mark 86 units tall (113 wide), the infinity mark's height, so layouts kept their sizes
const CX = 49.75, CY = 48.25, BASE = 1.4;
const FONT = "-apple-system,BlinkMacSystemFont,'SF Pro Text','Segoe UI',system-ui,sans-serif";
const TAGLINE = 'Capture. Understand. Connect. Learn. Repeat.';
const STATUS = 'Local-first · learning loops in development';

const r = n => Math.round(n * 1000) / 1000;
const svg = (w, h, body, label) =>
  `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" role="img" aria-label="${label}">` +
  `<title>${label}</title>${body}</svg>\n`;
/** The mark centred on (x, y), `scale` times its drawn size (113 × 86 at scale 1). */
const mark = (x, y, scale, colour) => {
  let k = scale * BASE;
  return `<g transform="translate(${r(x - CX * k)} ${r(y - CY * k)}) scale(${r(k)})">${markShapes(colour)}</g>`;
};
const text = (x, y, size, weight, colour, s, anchor = 'start', spacing = 0) =>
  `<text x="${r(x)}" y="${r(y)}" font-family="${FONT}" font-size="${r(size)}" font-weight="${weight}" fill="${colour}"` +
  (anchor === 'start' ? '' : ` text-anchor="${anchor}"`) + (spacing ? ` letter-spacing="${spacing}em"` : '') + `>${s}</text>`;

const files = {};  // path under brand/ -> {svg, png: [w, h, transparent]}
const add = (path, w, h, body, label, transparent) => { files[path] = {svg: svg(w, h, body, label), w, h, transparent}; };

for (let scheme of ['light', 'dark']) {
  let c = T[scheme];
  // the bare mark, and the logo (mark + wordmark, weight 900, tracking -0.03em as in the app's header)
  add(`logo/mark-${scheme}.svg`, 128, 96, mark(64, 48, 1, c.accent), 'Fusion', true);
  add(`logo/logo-${scheme}.svg`, 560, 160,
    mark(84, 80, 1.2, c.accent) + text(202, 113, 92, 900, c.ink, 'Fusion', 'start', -0.03), 'Fusion', true);

  // banners: mark left, wordmark and tagline right
  let banner = (w, h, k) =>
    `<rect width="${w}" height="${h}" fill="${c.bg}"/>` + mark(150 * k, h / 2, 1.6 * k, c.accent) +
    text(310 * k, h / 2 - 22 * k, 76.8 * k, 900, c.ink, 'Fusion', 'start', -0.03) +
    text(310 * k, h / 2 + 54 * k, 28.8 * k, 600, c.secondary, TAGLINE);
  add(`social/readme-banner-${scheme}.svg`, 1280, 320, banner(1280, 320, 1), `Fusion: ${TAGLINE}`);
  add(`social/linkedin-banner-${scheme}.svg`, 1584, 396, banner(1584, 396, 1.2375), `Fusion: ${TAGLINE}`);

  // campaign pictures: everything centred and stacked, so nothing overlaps at any shape
  let stacked = (w, h, k, lines, markY) => {
    let y = markY;
    let out = `<rect width="${w}" height="${h}" fill="${c.bg}"/>` + mark(w / 2, y, 1.7 * k, c.accent);
    y += 180 * k;
    out += text(w / 2, y, 100 * k, 900, c.ink, 'Fusion', 'middle', -0.03);
    y += 80 * k;
    for (let l of lines) {
      out += text(w / 2, y, (lines.length > 1 ? 46 : 38) * k, 700, c.ink, l, 'middle');
      y += (lines.length > 1 ? 60 : 50) * k;
    }
    out += text(w / 2, y + 30 * k, 24 * k, 500, c.secondary, STATUS, 'middle');
    return out;
  };
  let one = [TAGLINE], two = ['Capture. Understand.', 'Connect. Learn. Repeat.'];
  add(`social/opengraph-${scheme}.svg`, 1200, 630, stacked(1200, 630, 1, one, 175), `Fusion: ${TAGLINE}`);
  add(`social/github-social-preview-${scheme}.svg`, 1280, 640, stacked(1280, 640, 1.016, one, 178), `Fusion: ${TAGLINE}`);
  add(`social/hero-${scheme}.svg`, 1920, 1080, stacked(1920, 1080, 1.714, one, 300), `Fusion: ${TAGLINE}`);
  add(`social/social-square-${scheme}.svg`, 1080, 1080, stacked(1080, 1080, 1.55, two, 300), `Fusion: ${TAGLINE}`);
  add(`social/social-story-${scheme}.svg`, 1080, 1920, stacked(1080, 1920, 1.75, two, 640), `Fusion: ${TAGLINE}`);
}

// icons: white mark on the accent tile. icon.svg is full-bleed (favicons, web, Windows, Linux); icon-app.svg
// keeps macOS's grid (an 824 px tile in 1024, as the old desktop icon did) and is the desktop's source.
const tile = (s, inset, accent) => {
  let t = s - 2 * inset;
  return `<rect x="${inset}" y="${inset}" width="${t}" height="${t}" rx="${r(t * 0.22)}" fill="${accent}"/>` +
    mark(s / 2, s / 2, t * 0.0052, '#FFFFFF');
};
add('icon/icon.svg', 1024, 1024, tile(1024, 0, T.light.accent), 'Fusion', true);
add('icon/icon-app.svg', 1024, 1024, tile(1024, 100, T.light.accent), 'Fusion', true);
// maskable (Android and PWA): full square, the mark inside the 80% safe circle
add('icon/icon-maskable.svg', 512, 512, `<rect width="512" height="512" fill="${T.light.accent}"/>` +
  mark(256, 256, 2.3, '#FFFFFF'), 'Fusion', false);
// the macOS menu bar's icon: the bare mark in black on nothing, drawn as a template image (macOS recolours it for a
// light or dark menu bar). 4:3 like the mark; the menu bar shows it 18 pt high, so 48x36 px is sharp on Retina.
add('icon/tray-template.svg', 48, 36, mark(24, 18, 0.38, '#000000'), 'Fusion', true);

// PNG exports: [master, size or [w, h], output]
const SIZES = [16, 32, 48, 64, 128, 180, 192, 256, 512, 1024];
const PNGS = [
  ...Object.keys(files).filter(p => !p.startsWith('icon/')).map(p => [p, [files[p].w, files[p].h], p.replace(/\.svg$/, '.png')]),
  ...SIZES.map(s => ['icon/icon.svg', [s, s], `icon/png/icon-${s}.png`]),
  ['icon/icon-app.svg', [1024, 1024], 'icon/png/icon-app-1024.png'],
  ['icon/icon-maskable.svg', [512, 512], 'icon/png/icon-maskable-512.png'],
  // iOS rounds the corners itself: a full square (ADR-139)
  ['icon/icon-maskable.svg', [1024, 1024], 'icon/png/icon-ios-1024.png'],
  ['icon/tray-template.svg', [48, 36], 'icon/png/tray-template.png'],
];

// what the apps serve: copies, so the web build and Tauri need nothing from here at build time
const COPIES = [
  ['icon/icon.svg', 'web/public/favicon.svg'],
  ['icon/favicon.ico', 'web/public/favicon.ico'],
  ['icon/png/icon-180.png', 'web/public/apple-touch-icon.png'],
  ['icon/png/icon-192.png', 'web/public/icon-192.png'],
  ['icon/png/icon-512.png', 'web/public/icon-512.png'],
  ['icon/png/icon-maskable-512.png', 'web/public/icon-maskable-512.png'],
  ['social/opengraph-light.png', 'web/public/og-image.png'],
  ['icon/png/icon-app-1024.png', 'desktop/src-tauri/icons/source-1024.png'],
  ['icon/png/icon-ios-1024.png', 'ios/app/Assets.xcassets/AppIcon.appiconset/icon-1024.png'],
  ['icon/png/tray-template.png', 'desktop/src-tauri/icons/tray-template.png'],
];

/** favicon.ico: 16, 32 and 48 px PNGs in one file (Vista and later read PNG entries). */
function ico(pngs) {
  let head = Buffer.alloc(6 + 16 * pngs.length);
  head.writeUInt16LE(0, 0); head.writeUInt16LE(1, 2); head.writeUInt16LE(pngs.length, 4);
  let offset = head.length;
  pngs.forEach(([size, data], i) => {
    let e = 6 + 16 * i;
    head.writeUInt8(size >= 256 ? 0 : size, e); head.writeUInt8(size >= 256 ? 0 : size, e + 1);
    head.writeUInt16LE(1, e + 4); head.writeUInt16LE(32, e + 6);
    head.writeUInt32LE(data.length, e + 8); head.writeUInt32LE(offset, e + 12);
    offset += data.length;
  });
  return Buffer.concat([head, ...pngs.map(p => p[1])]);
}

const same = (a, b) => existsSync(a) && existsSync(b) && readFileSync(a).equals(readFileSync(b));

if (CHECK) {
  let bad = [];
  for (let [p, f] of Object.entries(files)) {
    let at = join(HERE, p);
    if (!existsSync(at) || readFileSync(at, 'utf8') !== f.svg) bad.push(`${p} differs from brand/build.mjs`);
  }
  for (let [, , out] of PNGS) if (!existsSync(join(HERE, out))) bad.push(`${out} is missing`);
  for (let [from, to] of COPIES) if (!same(join(HERE, from), join(ROOT, to))) bad.push(`${to} isn't a copy of brand/${from}`);
  if (bad.length) {
    console.error(bad.join('\n') + '\nRun `node brand/build.mjs` and commit what it writes.');
    process.exit(1);
  }
  console.log(`brand: ${Object.keys(files).length} SVG masters, ${PNGS.length} PNGs and ${COPIES.length} copies are current`);
  process.exit(0);
}

for (let [p, f] of Object.entries(files)) {
  mkdirSync(dirname(join(HERE, p)), {recursive: true});
  writeFileSync(join(HERE, p), f.svg);
}
let chromium;
try {
  ({chromium} = createRequire(import.meta.url)('playwright'));
} catch {
  console.error('Rendering the PNGs needs Playwright and its Chromium: npx playwright install chromium (or run with NODE_PATH pointing at a playwright install).');
  process.exit(1);
}
const browser = await chromium.launch();
const page = await browser.newPage({deviceScaleFactor: 1});
for (let [master, [w, h], out] of PNGS) {
  let f = files[master];
  await page.setViewportSize({width: w, height: h});
  // the master drawn at the export's size (small icons are drawn, not shrunk from a big picture)
  let src = f.svg.replace(/width="\d+" height="\d+"/, `width="${w}" height="${h}"`);
  await page.setContent(`<!doctype html><style>html,body{margin:0;background:transparent}svg{display:block}</style>${src}`);
  mkdirSync(dirname(join(HERE, out)), {recursive: true});
  await page.screenshot({path: join(HERE, out), omitBackground: f.transparent, clip: {x: 0, y: 0, width: w, height: h}});
}
await browser.close();
writeFileSync(join(HERE, 'icon/favicon.ico'),
  ico([16, 32, 48].map(s => [s, readFileSync(join(HERE, `icon/png/icon-${s}.png`))])));
for (let [from, to] of COPIES) {
  mkdirSync(dirname(join(ROOT, to)), {recursive: true});
  copyFileSync(join(HERE, from), join(ROOT, to));
}
console.log(`brand: wrote ${Object.keys(files).length} SVG masters, ${PNGS.length} PNGs, favicon.ico and ${COPIES.length} copies`);
