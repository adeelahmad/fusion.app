// Appearance - colour scheme (system / light / dark), accent colour, text size, density and the attention map -
// and the categorical palette used for speakers and chart series. The palette is the validated reference set
// from the data-viz method: eight hues in a fixed order that keeps neighbours apart for colour-blind readers,
// stepped separately for the dark surface. Appearance is kept in this browser (localStorage).
import {createContext, ReactNode, useContext, useEffect, useMemo, useState} from 'react';
import {accentRamp, contrast, S2_BLUES} from './color';
import {keep, kept} from './kept';

export type Theme = 'system' | 'light' | 'dark';
export type TextSize = 'small' | 'default' | 'large' | 'larger' | 'largest';
export type Density = 'comfortable' | 'compact';

export interface Look {
  scheme: Theme;
  /** #rrggbb, or '' for Spectrum's blue */
  accent: string;
  text: TextSize;
  density: Density;
  /** outlines what each part of a page asks of your attention (high, medium, low) */
  map: boolean;
}

export const DEFAULT_LOOK: Look = {scheme: 'system', accent: '', text: 'default', density: 'comfortable', map: false};
export const TEXT_PX: Record<TextSize, number> = {small: 15, default: 16, large: 18, larger: 20, largest: 24};

const KEY = 'look';
const OLD_KEY = 'theme';

function stored(): Look {
  try {
    let raw = kept(KEY);
    if (raw) {
      let v = JSON.parse(raw);
      return {
        scheme: v.scheme === 'light' || v.scheme === 'dark' ? v.scheme : 'system',
        accent: typeof v.accent === 'string' && /^#[0-9a-f]{6}$/i.test(v.accent) ? v.accent.toLowerCase() : '',
        text: v.text in TEXT_PX ? v.text : 'default',
        density: v.density === 'compact' ? 'compact' : 'comfortable',
        map: !!v.map
      };
    }
    let old = kept(OLD_KEY);  // (2.15 and before kept only the scheme)
    return {...DEFAULT_LOOK, scheme: old === 'light' || old === 'dark' ? old : 'system'};
  } catch {
    return DEFAULT_LOOK;
  }
}

function systemDark() {
  return typeof window !== 'undefined' && window.matchMedia?.('(prefers-color-scheme: dark)').matches;
}

const FU_VARS = ['--fu-accent', '--fu-accent-hover', '--fu-accent-ink', '--fu-link', '--fu-accent-tint'];

/** Puts the look on the page: attributes on <html> for the scheme, density and map; the accent as CSS variables
 * (S2's blues, re-tinted, and Fusion's own); the text size as the root font size (S2 and Fusion size in rem). */
export function applyLook(look: Look, dark: boolean) {
  let root = document.documentElement;
  if (look.scheme === 'system') {
    root.removeAttribute('data-color-scheme');
  } else {
    root.setAttribute('data-color-scheme', look.scheme);
  }
  root.setAttribute('data-density', look.density);
  if (look.map) {
    root.setAttribute('data-map', 'on');
  } else {
    root.removeAttribute('data-map');
  }
  root.style.fontSize = look.text === 'default' ? '' : `${TEXT_PX[look.text]}px`;
  let css = root.style;
  if (!look.accent) {
    for (let hex of S2_BLUES) {
      css.removeProperty(`--fu-b-${hex}`);
    }
    FU_VARS.forEach(v => css.removeProperty(v));
    return;
  }
  let ramp = accentRamp(look.accent);
  for (let hex of S2_BLUES) {
    css.setProperty(`--fu-b-${hex}`, ramp[hex]);
  }
  // (the scheme's own values: a light-dark() set from script isn't rewritten for older WebKit as the CSS is)
  let fill = dark ? ramp['4b75ff'] : ramp['3b63fb'];
  css.setProperty('--fu-accent', fill);
  css.setProperty('--fu-accent-hover', dark ? ramp['5681ff'] : ramp['274dea']);
  css.setProperty('--fu-accent-ink', contrast(fill, '#ffffff') >= 4.5 ? '#ffffff' : '#131313');
  css.setProperty('--fu-link', dark ? ramp['6995fe'] : ramp['274dea']);
  css.setProperty('--fu-accent-tint', dark ? ramp['243054'] : ramp['ebefff']);
}

interface ThemeValue {
  theme: Theme;
  setTheme: (t: Theme) => void;
  dark: boolean;
  look: Look;
  setLook: (change: Partial<Look>) => void;
}

const ThemeContext = createContext<ThemeValue>({theme: 'system', setTheme: () => {}, dark: false, look: DEFAULT_LOOK, setLook: () => {}});

export function ThemeProvider({children}: {children: (scheme: 'light' | 'dark' | undefined) => ReactNode}) {
  let [look, setLookState] = useState<Look>(stored);
  let [sysDark, setSysDark] = useState(systemDark);

  useEffect(() => {
    let mq = window.matchMedia?.('(prefers-color-scheme: dark)');
    if (!mq) {
      return;
    }
    let on = () => setSysDark(mq.matches);
    mq.addEventListener('change', on);
    return () => mq.removeEventListener('change', on);
  }, []);

  let dark = look.scheme === 'dark' || (look.scheme === 'system' && sysDark);
  useEffect(() => applyLook(look, dark), [look, dark]);

  let value = useMemo<ThemeValue>(() => {
    let setLook = (change: Partial<Look>) => setLookState(cur => {
      let next = {...cur, ...change};
      // (private mode: it just won't be remembered)
      keep(KEY, JSON.stringify(next)) && keep(OLD_KEY, next.scheme);
      return next;
    });
    return {
      theme: look.scheme,
      setTheme: (t: Theme) => setLook({scheme: t}),
      dark,
      look,
      setLook
    };
  }, [look, dark]);

  return <ThemeContext.Provider value={value}>{children(look.scheme === 'system' ? undefined : look.scheme)}</ThemeContext.Provider>;
}

export function useTheme() {
  return useContext(ThemeContext);
}

const LIGHT = ['#257de0', '#f47230', '#00b894', '#f2a600', '#ee7fac', '#008a17', '#6a4ce2', '#ec4647'];
const DARK = ['#338ced', '#e76624', '#00a888', '#d28e05', '#e24d8b', '#0aac23', '#9887ef', '#eb6263'];
const OTHER = {light: '#8f8f8f', dark: '#6d6d6d'};

export const INK = {
  light: {surface: '#ffffff', primary: '#191919', secondary: '#666666', grid: '#e7e7e7', axis: '#c2c2c2', track: '#d5d5d5'},
  dark: {surface: '#191919', primary: '#efefef', secondary: '#9c9c9c', grid: '#303030', axis: '#474747', track: '#3d3d3d'}
};

export const SEQUENTIAL = ['#cce3fd', '#9dc8f7', '#6aabf1', '#338ced', '#2370cd', '#1757ac', '#0e3d7e'];

/** The colour of categorical slot i (0-based); past eight it is the neutral "other" grey. */
export function slotColor(i: number, dark: boolean) {
  if (i < 0 || i >= LIGHT.length) {
    return dark ? OTHER.dark : OTHER.light;
  }
  return (dark ? DARK : LIGHT)[i];
}

export function usePalette() {
  let {dark} = useTheme();
  return useMemo(() => ({
    dark,
    slot: (i: number) => slotColor(i, dark),
    ink: dark ? INK.dark : INK.light
  }), [dark]);
}

/**
 * Speakers of one recording, in the order they're labelled (S1, S2, ...): each keeps its slot everywhere on
 * the page (waveform, turns, transcript), so colour follows the person, not how much they talk.
 */
/**
 * One colour per person: speakers of a recording named as the same person (the diarizer split one voice in two)
 * share the colour of the first of them. `person` gives a label's person, or nothing while it's unnamed.
 */
export function personSlots(labels: (string | null | undefined)[], person: (label: string) => string | null | undefined): Map<string, number> {
  let bySpeaker = speakerSlots(labels);
  let first = new Map<string, number>();
  let out = new Map<string, number>();
  let n = 0;
  for (let [label] of [...bySpeaker.entries()].sort((a, b) => a[1] - b[1])) {
    let p = personKey(person(label));
    if (p && first.has(p)) {
      out.set(label, first.get(p)!);
      continue;
    }
    if (p) {
      first.set(p, n);
    }
    out.set(label, n++);
  }
  return out;
}

/** How a person's name is compared: "Sameen", " sameen" and "SAMEEN" are the same person on the page. */
export function personKey(name: string | null | undefined) {
  return (name || '').trim().toLocaleLowerCase();
}

export function speakerSlots(labels: (string | null | undefined)[]): Map<string, number> {
  let order = [...new Set(labels.filter((l): l is string => !!l))].sort((a, b) => {
    let na = Number(a.replace(/\D+/g, '')) || 0;
    let nb = Number(b.replace(/\D+/g, '')) || 0;
    return na - nb || a.localeCompare(b);
  });
  return new Map(order.map((l, i) => [l, i]));
}
