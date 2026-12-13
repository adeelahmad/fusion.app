// Panels side by side and one above the other, as many as the room allows, each with its own tabs: every tab
// is in every panel's strip (as many names as fit, the rest under More), so any panel can show anything. A
// tab picked that another panel shows swaps the two. What each panel shows is remembered (this browser).

import {KeyboardEvent, ReactNode, useEffect, useLayoutEffect, useMemo, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {MenuTrigger, Menu, MenuItem} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import ChevronDown from '@react-spectrum/s2/icons/ChevronDown';
import {keep, kept, nameOf} from '../kept';

export interface PanelTab {
  key: string;
  label: string;
}

const MORE_WIDTH = 96;  // the More button, and a little air
const GAP = 2;

function readSaved(key: string | undefined): string[] {
  if (!key) {
    return [];
  }
  try {
    // (a key named like the app's own, `pytts.file.panels`, is kept as fusion.file.panels: kept.ts)
    let name = nameOf(key);
    let v = JSON.parse((name === key ? window.localStorage.getItem(key) : kept(name)) || '[]');
    return Array.isArray(v) ? v.filter(x => typeof x === 'string') : [];
  } catch {
    return [];
  }
}

function save(key: string | undefined, value: string[]) {
  if (!key) {
    return;
  }
  try {
    let name = nameOf(key);
    if (name === key) {
      window.localStorage.setItem(key, JSON.stringify(value));
    } else if (!keep(name, JSON.stringify(value))) {
      throw new Error('not kept');
    }
  } catch {
    // storage refused (private mode, full): the choice lasts this visit
  }
}

/** n tabs for n panels: the saved or default choices, known and without repeats, then the first ones left. */
function fill(tabs: PanelTab[], n: number, wanted: string[]): string[] {
  let known = new Set(tabs.map(t => t.key));
  let out: string[] = [];
  for (let k of wanted) {
    if (out.length < n && known.has(k) && !out.includes(k)) {
      out.push(k);
    }
  }
  for (let t of tabs) {
    if (out.length >= n) {
      break;
    }
    if (!out.includes(t.key)) {
      out.push(t.key);
    }
  }
  return out;
}

export function PanelDeck({tabs, render, columns, slots, defaults, want, storageKey, label, onShown}: {
  tabs: PanelTab[];
  render: (key: string) => ReactNode;
  columns: number;
  slots: number;
  defaults: string[];
  want?: {key: string; n: number} | null;
  storageKey?: string;
  label: string;
  onShown?: (keys: string[]) => void;
}) {
  let [chosen, setChosen] = useState<string[]>(() => fill(tabs, slots, [...readSaved(storageKey), ...defaults]));
  let refs = useRef<(HTMLElement | null)[]>([]);
  // the number of panels follows the room
  useEffect(() => {
    setChosen(c => (c.length === slots ? c : fill(tabs, slots, [...c, ...readSaved(storageKey), ...defaults])));
  }, [slots]);
  useEffect(() => {
    onShown?.(chosen);
  }, [chosen.join('|')]);
  let pick = (slot: number, key: string, remember = true) => {
    setChosen(c => {
      let next = [...c];
      let other = next.indexOf(key);
      if (other === slot) {
        return c;
      }
      if (other >= 0) {
        next[other] = next[slot];
      }
      next[slot] = key;
      if (remember) {
        save(storageKey, next);
      }
      return next;
    });
  };
  // asked from outside (a link, the Ask button): the panel that shows it, else the first one
  useEffect(() => {
    if (!want || !tabs.some(t => t.key === want.key)) {
      return;
    }
    let slot = chosen.indexOf(want.key);
    if (slot < 0) {
      pick(0, want.key, false);
      slot = 0;
    }
    let i = slot;
    requestAnimationFrame(() => refs.current[i]?.scrollIntoView({block: 'start', behavior: 'smooth'}));
  }, [want?.n, want?.key]);
  let byColumn: number[][] = Array.from({length: Math.max(1, columns)}, () => []);
  chosen.forEach((_, i) => byColumn[i % byColumn.length].push(i));
  return (
    <div className="fu-deck" style={{gridTemplateColumns: `repeat(${byColumn.length}, minmax(0, 1fr))`}} aria-label={label} role="group">
      {byColumn.map((col, c) => (
        <div key={c} className={style({display: 'flex', flexDirection: 'column', gap: 16, minWidth: 0})}>
          {col.map(slot => {
            let key = chosen[slot];
            let tab = tabs.find(t => t.key === key);
            let base = `deck-${slot}`;
            return (
              <section key={slot} ref={el => {
                refs.current[slot] = el;
              }} className="fu-section" data-attn="medium" aria-label={tab?.label} style={{scrollMarginTop: 80}}>
                <TabStrip tabs={tabs} selected={key} onSelect={k => pick(slot, k)} idBase={base} label={`${label}: panel ${slot + 1}`} />
                <div role="tabpanel" id={`${base}-panel`} aria-labelledby={`${base}-tab-${key}`} className={style({paddingTop: 16, minWidth: 0})}>
                  {render(key)}
                </div>
              </section>
            );
          })}
        </div>
      ))}
    </div>
  );
}

/** A row of tabs: as many names as fit its width, the rest (and only those) under More. */
export function TabStrip({tabs, selected, onSelect, idBase, label}: {
  tabs: PanelTab[];
  selected: string;
  onSelect: (key: string) => void;
  idBase: string;
  label: string;
}) {
  let wrap = useRef<HTMLDivElement>(null);
  let measure = useRef<HTMLDivElement>(null);
  let list = useRef<HTMLDivElement>(null);
  let [width, setWidth] = useState(0);
  let [sizes, setSizes] = useState<number[]>([]);
  let labels = tabs.map(t => t.label).join('|');
  useLayoutEffect(() => {
    let el = wrap.current;
    if (!el) {
      return;
    }
    setWidth(el.getBoundingClientRect().width);
    let ro = new ResizeObserver(([e]) => setWidth(e.contentRect.width));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  useLayoutEffect(() => {
    let m = measure.current;
    if (!m) {
      return;
    }
    let read = () => setSizes([...m.children].map(c => Math.ceil((c as HTMLElement).getBoundingClientRect().width)));
    read();
    document.fonts?.ready.then(read).catch(() => {});
  }, [labels]);
  let visible = useMemo(() => {
    let all = tabs.map((_, i) => i);
    if (!width || sizes.length !== tabs.length) {
      return all;
    }
    let total = sizes.reduce((a, b) => a + b + GAP, 0);
    if (total <= width) {
      return all;
    }
    let room = width - MORE_WIDTH;
    let used = 0;
    let shown: number[] = [];
    for (let i = 0; i < tabs.length; i++) {
      if (used + sizes[i] + GAP > room) {
        break;
      }
      used += sizes[i] + GAP;
      shown.push(i);
    }
    let sel = tabs.findIndex(t => t.key === selected);
    if (sel >= 0 && !shown.includes(sel)) {
      while (shown.length && used + sizes[sel] + GAP > room) {
        let last = shown.pop()!;
        used -= sizes[last] + GAP;
      }
      shown.push(sel);
    }
    return shown;
  }, [width, sizes, tabs, selected]);
  let hidden = tabs.filter((_, i) => !visible.includes(i));
  let onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    let keys = visible.map(i => tabs[i].key);
    let at = keys.indexOf(selected);
    let to = e.key === 'ArrowRight' ? at + 1 : e.key === 'ArrowLeft' ? at - 1 : e.key === 'Home' ? 0 : e.key === 'End' ? keys.length - 1 : null;
    if (to == null || !keys.length) {
      return;
    }
    e.preventDefault();
    let k = keys[(to + keys.length) % keys.length];
    onSelect(k);
    requestAnimationFrame(() => list.current?.querySelector<HTMLElement>(`[data-key="${CSS.escape(k)}"]`)?.focus());
  };
  return (
    <div className="fu-tabstrip" ref={wrap}>
      <div role="tablist" aria-label={label} ref={list} onKeyDown={onKey}
        className={style({display: 'flex', gap: 2, minWidth: 0, flexShrink: 1, overflow: 'hidden'})}>
        {visible.map(i => {
          let t = tabs[i];
          let on = t.key === selected;
          return (
            <button key={t.key} type="button" role="tab" className="fu-tab" id={`${idBase}-tab-${t.key}`} data-key={t.key}
              aria-selected={on} aria-controls={`${idBase}-panel`} tabIndex={on ? 0 : -1} onClick={() => onSelect(t.key)}>
              {t.label}
            </button>
          );
        })}
      </div>
      {hidden.length > 0 && (
        <MenuTrigger>
          <ActionButton isQuiet size="S" aria-label={`More: ${hidden.map(t => t.label).join(', ')}`} styles={style({marginStart: 'auto', alignSelf: 'center'})}>
            <Text>More</Text>
            <ChevronDown />
          </ActionButton>
          <Menu onAction={k => onSelect(String(k))}>
            {hidden.map(t => <MenuItem key={t.key} id={t.key}>{t.label}</MenuItem>)}
          </Menu>
        </MenuTrigger>
      )}
      <div className="fu-tabmeasure" aria-hidden>
        <div className="fu-tabmeasure-row" ref={measure}>
          {tabs.map(t => <span key={t.key} className="fu-tab">{t.label}</span>)}
        </div>
      </div>
    </div>
  );
}
