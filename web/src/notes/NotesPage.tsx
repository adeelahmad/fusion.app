// The notes page of one thing (a recording, a collection, a person, a name in the graph): BlockSuite's editor, as a
// page or an endless canvas, kept as you type; @ and # link to anything Fusion knows or put it in the page (Embed.tsx draws
// it there), and what mentions this one is listed under it. The editor (a big piece of code) is loaded the first time a page is opened.
import {useEffect, useRef, useState} from 'react';
import {createPortal} from 'react-dom';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get} from '../api';
import {useEvents} from '../events';
import {navigate} from '../router';
import {Pills, Chip} from '../ui/fusion';
import {MentionedIn} from '../mention/Said';
import {Embed} from './Embed';
import type {EmbedBox, EmbedEvent} from './embedBlock';
import type {Mounted, PageState} from './editor';

interface Page extends PageState {
  updated: number;
  words: number;
}

export function NotesPage({target, title, height = 620, compact = false}: {target: string; title: string; height?: number; compact?: boolean}) {
  let host = useRef<HTMLDivElement>(null);
  let mounted = useRef<Mounted | null>(null);
  let [page, setPage] = useState<Page | null>(null);
  let [mode, setMode] = useState<'page' | 'edgeless'>('page');
  let [status, setStatus] = useState<{ok: boolean; error?: string} | null>(null);
  let [error, setError] = useState<string | null>(null);
  let [embeds, setEmbeds] = useState<EmbedBox[]>([]);

  // what's put in the page is drawn here, in the box its block has for it, so it plays in the app's own player
  useEffect(() => {
    let at = host.current;
    let here = (e: Event) => {
      let {box, gone} = (e as EmbedEvent).detail;
      setEmbeds(l => [...l.filter(x => x.box !== box.box), box]);
      gone(() => setEmbeds(l => l.filter(x => x.box !== box.box)));
    };
    at?.addEventListener('fusion-embed', here);
    return () => at?.removeEventListener('fusion-embed', here);
  }, []);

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
            Type @ to link to anything, or to show a file in the page, # for files and collections, / for other blocks. Drop files or pictures in to attach them.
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
      {embeds.map(b => createPortal(<Embed b={b} />, b.box, b.id))}
      {page && <MentionedIn of={target} />}
    </div>
  );
}
