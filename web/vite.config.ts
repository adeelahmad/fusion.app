// Fusion's web app. `npm run build` writes web/dist, which the fusion binary embeds and `fusion ui` serves.
// `npm run dev` proxies /api and /media to a running `fusion api` (default port 8767).
import {readdirSync, readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {dirname, join} from 'node:path';
import {defineConfig} from 'vite';
import react from '@vitejs/plugin-react';
import macros from 'unplugin-parcel-macros';
import optimizeLocales from '@react-aria/optimize-locales-plugin';
import {FEATURES, PLACES} from './src/shell/places';
import {TOPICS} from './src/settings/topics';

const api = process.env.PYTTS_API || 'http://127.0.0.1:8767';

// S2 compiles its colours to literal values. Its blues (the list in src/color.ts) become
// var(--fu-b-<hex>, <hex>): with no accent chosen nothing changes; with one (Appearance: theme.tsx sets the
// variables) buttons, switches, checkboxes, links, focus rings and selected rows all take it.
const BLUES = ['0f1c52', '243054', '0c2175', '1a3ac3', '2549e5', '274dea', '345bf8', '3b63fb', '4069fd', '4b75ff',
  '5681ff', '6995fe', 'c8d3fe', 'dee4fe', 'e2e8fe', 'ebeeff', 'ebefff'];

function accentVars() {
  let blue = new RegExp(`#(${BLUES.join('|')})(?![0-9a-f])`, 'gi');
  let rewrite = (css: string) => css.replace(blue, (_m, h: string) => `var(--fu-b-${h.toLowerCase()},#${h.toLowerCase()})`);
  return [
    {
      // dev: each stylesheet as it's served
      name: 'pytts-accent-vars-dev',
      apply: 'serve' as const,
      transform(code: string, id: string) {
        if (!/\.css($|\?)/.test(id)) {
          return null;
        }
        let out = rewrite(code);
        return out === code ? null : {code: out, map: null};
      }
    },
    {
      // build: the final, minified CSS (lightningcss lowers light-dark() for older WebKit and would drop a var()
      // inside it; after it, var(--lightningcss-light,#3b63fb) becomes var(--lightningcss-light,var(--fu-b-...)))
      name: 'pytts-accent-vars',
      apply: 'build' as const,
      generateBundle(_options: unknown, bundle: Record<string, any>) {
        for (let f of Object.values(bundle)) {
          if (f.type === 'asset' && String(f.fileName).endsWith('.css')) {
            f.source = rewrite(String(f.source));
          }
        }
      }
    }
  ];
}

// The app's pages by name, for the box that finds everything (rust/app/src/spotlight): from places.ts, so a page added
// there is found by itself, by its old name too.
function placesFile() {
  let also = new Map(TOPICS.map(t => [t.href || `/settings/${t.id}`, t.also]));
  let pages = [
    ...PLACES.map(p => ({href: p.href, label: p.label, place: '', icon: p.icon, about: p.about})),
    {href: '/more', label: 'All features', place: '', icon: 'more', about: 'Everything Fusion can do, and where it is'},
    ...FEATURES.map(f => ({href: f.href, label: f.label, place: f.place.label, icon: f.icon || f.place.icon, about: f.about, was: f.was, can: f.can, also: also.get(f.href)}))
  ];
  return {
    name: 'fusion-places',
    apply: 'build' as const,
    generateBundle(this: any) {
      this.emitFile({type: 'asset', fileName: 'places.json', source: JSON.stringify(pages.filter((p, i) => !pages.some((o, j) => j > i && o.href === p.href && o.label === p.label)))});
    }
  };
}

// What pdf.js reads beside its code, in the app under /pdf so it's never fetched from anywhere else: its worker,
// character maps, the fonts every PDF may use without carrying them, picture decoders, a colour profile. Without the
// parts that run a PDF's own scripts (quickjs), which Fusion never does.
function pdfFiles() {
  let from = dirname(createRequire(import.meta.url).resolve('pdfjs-dist/package.json'));
  let all = ['cmaps', 'standard_fonts', 'wasm', 'iccs'].flatMap(d => readdirSync(join(from, d)).filter(f => !/quickjs/i.test(f)).map(f => `${d}/${f}`));
  // (its worker, named .js so it's served as a script)
  let read = (f: string) => readFileSync(join(from, f === 'worker.js' ? 'legacy/build/pdf.worker.min.mjs' : f));
  all.push('worker.js');
  return {
    name: 'fusion-pdf-files',
    generateBundle(this: any) {
      all.forEach(f => this.emitFile({type: 'asset', fileName: `pdf/${f}`, source: read(f)}));
      this.emitFile({type: 'asset', fileName: 'pdf/LICENSE', source: readFileSync(join(from, 'LICENSE'))});
    },
    configureServer(server: any) {
      server.middlewares.use('/pdf/', (req: any, res: any, next: () => void) => {
        let f = String(req.url || '').replace(/^\//, '').split('?')[0];
        if (!all.includes(f)) {
          return next();
        }
        res.setHeader('Content-Type', f.endsWith('.wasm') ? 'application/wasm' : f.endsWith('.js') ? 'text/javascript' : 'application/octet-stream');
        res.end(read(f));
      });
    }
  };
}

export default defineConfig({
  plugins: [
    macros.vite(), // must be first: runs the style macros at build time
    {...optimizeLocales.vite({locales: ['en-US']}), enforce: 'pre'},
    react(),
    ...accentVars(),
    placesFile(),
    pdfFiles()
  ],
  base: '/',
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: ['es2022'],
    cssMinify: 'lightningcss',
    chunkSizeWarningLimit: 2500,
    rollupOptions: {
      output: {
        // all S2 / style-macro CSS in one bundle: atomic CSS overlaps heavily between pages
        manualChunks(id) {
          if (/macro-(.*)\.css$/.test(id) || /@react-spectrum\/s2\/.*\.css$/.test(id)) {
            return 's2-styles';
          }
        }
      }
    }
  },
  server: {
    port: 5173,
    proxy: {
      '/api': {target: api, changeOrigin: true},
      '/media': {target: api, changeOrigin: true}
    }
  }
});
