// The notes page of one thing (a recording, a collection, a person, a name in the graph): BlockSuite's editor, as a
// page or an endless canvas, kept as you type; @ and # link to other things, and the pages that link here are listed
// under it. The editor (a big piece of code) is loaded the first time a page is opened.
import {useEffect, useRef, useState} from 'react';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get} from '../api';
import {useEvents} from '../events';
import {navigate} from '../router';
import {Pills, Chip} from '../ui/fusion';
import type {Mounted, PageState} from './editor';

interface Page extends PageState {
  updated: number;
  words: number;
  linked_from: {ref: string; kind: string; name: string; href: string | null; page_title: string}[];
}

export function NotesPage({target, title, height = 620, compact = false}: {target: string; title: string; height?: number; compact?: boolean}) {
  let host = useRef<HTMLDivElement>(null);
  let mounted = useRef<Mounted | null>(null);
  let [page, setPage] = useState<Page | null>(null);
  let [mode, setMode] = useState<'page' | 'edgeless'>('page');
  let [status, setStatus] = useState<{ok: boolean; error?: string} | null>(null);
  let [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    setPage(null);
    setError(null);
    (async () => {
      try {
        let p = await get<Page>(`/api/pages/${target}`);
        let {mount} = await import('./editor');
        if (!live || !host.current) {
          return;
        }
        setPage(p);
        setMode(p.mode);
        mounted.current = mount(host.current, p, title, (ok, err) => live && setStatus({ok, error: err}), path => navigate(path));
      } catch (e: any) {
        if (live) {
          setError(e.message || String(e));
        }
      }
    })();
    return () => {
      live = false;
      mounted.current?.destroy();
      mounted.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target]);

  // a box ticked from To-dos or Home: the open page takes it in, beside whatever is being typed
  useEvents(ev => {
    if (ev?.type === 'page' && ev.target === target && mounted.current) {
      get<Page>(`/api/pages/${target}`).then(p => p.state && mounted.current?.merge(p.state), () => {});
    }
  });

  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0})}>
      <div className={style({display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap'})}>
        <Pills label="View" value={mode} onChange={m => {
          setMode(m as 'page' | 'edgeless');
          mounted.current?.setMode(m as 'page' | 'edgeless');
        }} options={[['page', 'Page'], ['edgeless', 'Canvas']]} />
        {!compact && (
          <span className={style({font: 'ui', color: 'neutral-subdued'})}>
            Type @ for people and names, # for recordings and collections, / for other blocks. Drop files or pictures in to attach them.
          </span>
        )}
        <span className={style({flexGrow: 1})} />
        {compact && <a className={'fu-link ' + style({font: 'ui'})} href={`/notes/${target}`} onClick={e => {
          e.preventDefault();
          mounted.current?.flush();
          navigate(`/notes/${target}`);
        }}>Open full size</a>}
        {status && (status.ok
          ? <Chip tone="positive">✓ Saved</Chip>
          : <Chip tone="negative">{`Couldn’t save: ${status.error}`}</Chip>)}
      </div>
      {error && <p className={style({font: 'body', color: 'negative', margin: 0})}>{error}</p>}
      {!page && !error && <p className={style({font: 'body', color: 'neutral-subdued', margin: 0})}>Opening the page…</p>}
      <div ref={host} className={'fusion-notes ' + style({borderRadius: 'xl', borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200',
        backgroundColor: 'base', overflow: 'auto', position: 'relative'})} style={{height}} />
      {page && page.linked_from.length > 0 && (
        <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center', font: 'ui'})}>
          <span className={style({fontWeight: 'bold', color: 'neutral-subdued'})}>Linked from</span>
          {page.linked_from.map(l => (
            <button key={l.ref} type="button" className={linkChip} onClick={() => l.href && navigate(l.href)}>
              {l.page_title || l.name}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

const linkChip = style({
  font: 'ui', fontWeight: 'medium', paddingX: 12, minHeight: 32, borderRadius: 'full', borderWidth: 1, borderStyle: 'solid',
  borderColor: 'gray-300', backgroundColor: 'base', color: 'neutral', cursor: 'pointer'
});
