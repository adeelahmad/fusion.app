// A plugin's own screens (ADR-162). Each is one HTML document in a frame with an origin of its own
// (sandbox="allow-scripts allow-forms"), so it reads nothing of the app: not its page, its storage or its sign-in. It
// asks for data with messages; the app makes each call as that plugin (/api/plugins/{id}/as/api/...), and Fusion
// answers only the calls you allowed.
import {useEffect, useRef, useState} from 'react';
import {get, put, useApi} from '../api';
import {ErrorNote, Loading, Section} from '../components/Page';
import type {PanelTab} from '../components/PanelDeck';
import {navigate} from '../router';
import {useTheme} from '../theme';

export interface Screen {plugin: string; plugin_name: string; id: string; title: string; doc: string; kinds: string[]}
export interface Screens {pages: Screen[]; panels: Screen[]; themes: {plugin: string; name: string}[]; theme: string | null}

const NONE: Screens = {pages: [], panels: [], themes: [], theme: null};
let known: Screens | null = null;
const listeners = new Set<(s: Screens) => void>();

/** Reads the plugins' screens again (after one was added, taken away or allowed something). */
export function refreshScreens() {
  get<Screens>('/api/plugins/screens').then(s => {
    known = s;
    listeners.forEach(l => l(s));
  }, () => {});  // (an older Fusion behind the app has none)
}

/** Every plugin's pages, panels and themes: none until they're read. */
export function useScreens(): Screens {
  let [screens, setScreens] = useState(known || NONE);
  useEffect(() => {
    listeners.add(setScreens);
    if (known) {
      setScreens(known);
    } else {
      refreshScreens();
    }
    return () => {
      listeners.delete(setScreens);
    };
  }, []);
  return screens;
}

const keyOf = (s: Screen) => `plugin:${s.plugin}/${s.id}`;

/** The plugins' panels for a kind of file, as tabs, and what each shows. */
export function usePluginPanels(kind: string, resource: string): {tabs: PanelTab[]; panel: (key: string) => React.ReactNode} {
  let {panels} = useScreens();
  let mine = panels.filter(s => !s.kinds.length || s.kinds.includes(kind));
  return {
    tabs: mine.map(s => ({key: keyOf(s), label: s.title})),
    panel: key => {
      let s = mine.find(x => keyOf(x) === key);
      return s ? <PluginFrame key={key} plugin={s.plugin} screen={s.id} title={s.title} resource={resource} /> : null;
    }
  };
}

/** The plugins' panels one under the other, for a page that isn't made of tabs. */
export function PluginPanels({kind, resource}: {kind: string; resource: string}) {
  let {tabs, panel} = usePluginPanels(kind, resource);
  return <>{tabs.map(t => <Section key={t.key} title={t.label}>{panel(t.key)}</Section>)}</>;
}

const COLORS: Record<string, string> = {
  background: '--fu-surface', page: '--fu-bg', text: '--fu-ink', muted: '--fu-ink-3', line: '--fu-line', fill: '--fu-fill',
  accent: '--fu-accent', 'accent-text': '--fu-accent-ink', link: '--fu-link', good: '--fu-positive', bad: '--fu-negative'
};

/** The app's colours as plain values: `light-dark()` worked out on an element, since a frame can't see ours. */
function colors(): Record<string, string> {
  let probe = document.createElement('span');
  probe.hidden = true;
  document.body.append(probe);
  let out: Record<string, string> = {};
  for (let [name, v] of Object.entries(COLORS)) {
    probe.style.color = `var(${v})`;
    out[name] = getComputedStyle(probe).color;
  }
  probe.remove();
  return out;
}

const MAX_AT_ONCE = 16;

export function PluginFrame({plugin, screen, title, resource, fill}: {
  plugin: string; screen: string; title: string; resource?: string;
  /** Take the page's height instead of the screen's own. */
  fill?: boolean;
}) {
  let base = `/api/plugins/${encodeURIComponent(plugin)}`;
  let res = useApi<{html: string}>(`${base}/ui/${encodeURIComponent(screen)}`);
  let frame = useRef<HTMLIFrameElement>(null);
  let [height, setHeight] = useState(240);
  let {dark, look} = useTheme();

  let tell = () => frame.current?.contentWindow?.postMessage(
    {fusion: 'about', about: {resource: resource ?? null, dark, colors: colors(), language: navigator.language}}, '*');
  useEffect(() => {
    tell();
  }, [dark, look.accent, resource]);

  useEffect(() => {
    let running = 0;
    let on = async (e: MessageEvent) => {
      let win = frame.current?.contentWindow;
      let m = e.data;
      if (!win || e.source !== win || !m || typeof m !== 'object') {
        return;
      }
      if (m.fusion === 'ready') {
        tell();
      } else if (m.fusion === 'size' && !fill && Number.isFinite(m.height)) {
        setHeight(Math.min(4000, Math.max(80, m.height)));
      } else if (m.fusion === 'open' && typeof m.path === 'string' && /^\/(?![/\\])/.test(m.path)) {
        navigate(m.path);
      } else if (m.fusion === 'call') {
        let answer = (status: number, body: unknown) => win.postMessage({fusion: 'reply', n: m.n, status, body}, '*');
        let method = String(m.method || 'GET').toUpperCase();
        // (only a plain path: the plugin's name goes in front of it, and nothing may take it off again)
        if (typeof m.path !== 'string' || !/^\/api\/[^#\\]*$/.test(m.path) || /(^|\/)\.{1,2}(\/|\?|$)|%2e/i.test(m.path.split('?')[0])) {
          return answer(400, {error: 'That isn’t an address of Fusion’s API.'});
        }
        if (running >= MAX_AT_ONCE) {
          return answer(429, {error: 'Too many calls at once. Wait for some to answer.'});
        }
        running++;
        try {
          let r = await fetch(`${base}/as${m.path}`, {
            method, credentials: 'same-origin',
            headers: {'X-Fusion': '1', ...(m.body === undefined ? {} : {'Content-Type': 'application/json'})},
            body: m.body === undefined || method === 'GET' || method === 'HEAD' ? undefined : JSON.stringify(m.body)
          });
          let json = (r.headers.get('content-type') || '').includes('json');
          answer(r.status, json ? await r.json() : await r.text());
        } catch {
          answer(0, {error: 'Can’t reach Fusion.'});
        } finally {
          running--;
        }
      }
    };
    window.addEventListener('message', on);
    return () => window.removeEventListener('message', on);
  }, [base, fill, dark, resource]);

  if (res.error) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  if (!res.data) {
    return <Loading />;
  }
  return (
    <iframe ref={frame} title={title} srcDoc={res.data.html} sandbox="allow-scripts allow-forms" allow="" referrerPolicy="no-referrer"
      style={{display: 'block', width: '100%', border: 0, colorScheme: dark ? 'dark' : 'light', height: fill ? 'calc(100vh - 220px)' : height, minHeight: fill ? 360 : undefined}} />
  );
}

const THEME_CHANGED = 'fusion:plugin-theme';

/** Wears a plugin's theme, or none (null). */
export async function wearTheme(plugin: string | null) {
  await put('/api/plugins/theme', {plugin});
  if (known) {
    known = {...known, theme: plugin};
    listeners.forEach(l => l(known!));
  }
  window.dispatchEvent(new Event(THEME_CHANGED));
}

/** The style sheet of the plugin whose theme the app wears: Fusion checked it, and it can load nothing. */
export function PluginTheme() {
  let [css, setCss] = useState('');
  useEffect(() => {
    let read = () => get<{css: string | null}>('/api/plugins/theme').then(t => setCss(t.css || ''), () => {});
    read();
    window.addEventListener(THEME_CHANGED, read);
    return () => window.removeEventListener(THEME_CHANGED, read);
  }, []);
  useEffect(() => {
    if (!css) {
      return;
    }
    let tag = document.createElement('style');
    tag.dataset.pluginTheme = '';
    tag.textContent = css;
    document.head.append(tag);
    return () => tag.remove();
  }, [css]);
  return null;
}
