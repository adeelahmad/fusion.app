// Find anything (Cmd-K or Ctrl-K, anywhere): recordings by title, people, names in the graph, collections, claims and
// the app's pages, as you type; ↑ ↓ to move, Enter to open, Esc to close. The last line searches the transcripts.
import {useEffect, useMemo, useRef, useState} from 'react';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get} from '../api';
import {date as fmtDate} from '../format';
import {navigate} from '../router';

interface Found {
  q: string;
  recordings: {id: number; title: string; dated: number | null}[];
  people: {name: string; auto: number; files: number}[];
  graph: {id: number; name: string; type: string; mentions: number; node: string}[];
  collections: {id: number; name: string}[];
  claims: {id: number; claim: string; media_id: number; t: number | null}[];
  pages?: {target: string; title: string; bit: string; of: {kind: string; name: string} | null}[];
}
interface Row {key: string; group: string; label: string; detail?: string; href: string}

const PAGES: [string, string][] = [
  ['Search', '/search'], ['Collections', '/collections'], ['People', '/people'], ['Graph', '/graph'], ['Graph: same thing?', '/graph?tab=same'],
  ['Graph: groups', '/graph?tab=groups'], ['Graph: claims', '/graph?tab=claims'], ['Graph: history and snapshots', '/graph?tab=history'],
  ['Ask', '/ask'], ['Dashboard', '/dashboard'], ['Watched folders', '/watch'], ['Storage', '/storage'], ['Sandboxes', '/sandboxes'], ['Functions', '/functions'], ['Nodes', '/nodes'],
  ['Settings', '/settings'], ['System', '/system']
];

export function FindAnything() {
  let [open, setOpen] = useState(false);
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setOpen(o => !o);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
  return (
    <DialogContainer onDismiss={() => setOpen(false)}>
      {open && <Finder onClose={() => setOpen(false)} />}
    </DialogContainer>
  );
}

function Finder({onClose}: {onClose: () => void}) {
  let [q, setQ] = useState('');
  let [found, setFound] = useState<Found | null>(null);
  let [at, setAt] = useState(0);
  let list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let text = q.trim();
    if (text.length < 2) {
      setFound(null);
      return;
    }
    let live = true;
    let t = setTimeout(() => {
      get<Found>(`/api/find?q=${encodeURIComponent(text)}`).then(f => live && setFound(f)).catch(() => {});
    }, 150);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [q]);
  let rows = useMemo(() => {
    let out: Row[] = [];
    let text = q.trim().toLowerCase();
    for (let [label, href] of PAGES) {
      if (text && label.toLowerCase().includes(text)) {
        out.push({key: `p${href}`, group: 'Pages', label, href});
      }
    }
    if (found) {
      found.graph.forEach(g => out.push({key: `g${g.node}`, group: 'In the graph', label: g.name, detail: `${g.type} · said ${g.mentions}×`, href: `/graph/node/${g.node}`}));
      found.people.forEach(p => out.push({key: `v${p.name}`, group: 'People', label: p.name, detail: `${p.files} recording${p.files === 1 ? '' : 's'}${p.auto ? ' · not named yet' : ''}`, href: `/people/${encodeURIComponent(p.name)}`}));
      found.recordings.forEach(r => out.push({key: `r${r.id}`, group: 'Recordings', label: r.title, detail: r.dated ? fmtDate(r.dated) : undefined, href: `/file/${r.id}`}));
      found.collections.forEach(c => out.push({key: `c${c.id}`, group: 'Collections', label: c.name, href: `/collections/${c.id}`}));
      found.claims.forEach(c => out.push({key: `k${c.id}`, group: 'Claims', label: c.claim, href: `/file/${c.media_id}?t=${Math.floor(c.t || 0)}`}));
      (found.pages || []).forEach(p => out.push({key: `n${p.target}`, group: 'Notes pages', label: p.title || p.of?.name || p.target,
        detail: p.bit || undefined, href: `/notes/${p.target}`}));
    }
    if (text) {
      out.push({key: 'search', group: 'Transcripts', label: `Search the transcripts for “${q.trim()}”`, href: `/search?q=${encodeURIComponent(q.trim())}`});
    } else {
      PAGES.slice(0, 8).forEach(([label, href]) => out.push({key: `p${href}`, group: 'Pages', label, href}));
    }
    return out;
  }, [found, q]);
  useEffect(() => setAt(0), [rows.length, q]);
  useEffect(() => {
    list.current?.querySelector(`[data-at="${at}"]`)?.scrollIntoView({block: 'nearest'});
  }, [at]);
  let go = (r: Row | undefined) => {
    if (!r) {
      return;
    }
    onClose();
    navigate(r.href);
  };
  return (
    <Dialog size="L" isDismissible>
      <Heading slot="title">Find anything</Heading>
      <Content>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}
          onKeyDown={e => {
            if (e.key === 'ArrowDown') {
              e.preventDefault();
              setAt(x => Math.min(rows.length - 1, x + 1));
            } else if (e.key === 'ArrowUp') {
              e.preventDefault();
              setAt(x => Math.max(0, x - 1));
            } else if (e.key === 'Enter') {
              e.preventDefault();
              go(rows[at]);
            }
          }}>
          <SearchField aria-label="Find" autoFocus value={q} onChange={setQ} placeholder="A recording, a person, a name, a page…" styles={style({width: 'full'})} />
          <div ref={list} role="listbox" aria-label="Found" className={style({display: 'flex', flexDirection: 'column', maxHeight: 420, overflow: 'auto'})}>
            {rows.map((r, i) => (
              <div key={r.key} data-at={i}>
                {(i === 0 || rows[i - 1].group !== r.group) && <div className={groupLabel}>{r.group}</div>}
                <div role="option" aria-selected={i === at} className={rowStyle({isOn: i === at})}
                  onMouseEnter={() => setAt(i)} onClick={() => go(r)}>
                  <span className={style({truncate: true})}>{r.label}</span>
                  {r.detail && <span className={style({font: 'ui-xs', color: 'neutral-subdued', flexShrink: 0})}>{r.detail}</span>}
                </div>
              </div>
            ))}
          </div>
          <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>↑ ↓ to move · Enter to open · Esc to close · Cmd-K or Ctrl-K anywhere</span>
        </div>
      </Content>
    </Dialog>
  );
}

const groupLabel = style({font: 'detail-sm', color: 'neutral-subdued', paddingTop: 8, paddingBottom: 2, paddingX: 8});
const rowStyle = style({
  display: 'flex', justifyContent: 'space-between', gap: 12, alignItems: 'baseline', paddingX: 8, paddingY: 4, borderRadius: 'default',
  cursor: 'pointer', font: 'ui', backgroundColor: {default: 'transparent', isOn: 'gray-100'}, color: 'neutral'
});
