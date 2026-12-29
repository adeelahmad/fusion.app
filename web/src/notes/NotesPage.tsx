// The notes page of one thing (a recording, a collection, a person, a name in the graph): BlockSuite's editor, as a
// page or an endless canvas, kept as you type; @ and # link to anything Fusion knows or put it in the page (Embed.tsx draws
// it there), and what mentions this one is listed under it. The editor (a big piece of code) is loaded the first time a page is opened.
import {useEffect, useRef, useState} from 'react';
import {createPortal} from 'react-dom';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {get, post} from '../api';
import {useEvents} from '../events';
import {navigate} from '../router';
import {Pills, Chip} from '../ui/fusion';
import {Linked} from '../mention/Linked';
import {Embed} from './Embed';
import type {EmbedBox, EmbedEvent} from './embedBlock';
import type {Making, Mounted, PageState} from './editor';
import {failed, type Note} from './model';
import {NewCollectionDialog} from '../pages/CollectionsPage';

interface Page extends PageState {
  updated: number;
  words: number;
}

export function NotesPage({target, title, height = 620, compact = false, note = false, onReady, onGone}: {
  target: string; title: string; height?: number | string; compact?: boolean;
  /** A note of your own: the page is the whole of it, and pages made in it go under it. */
  note?: boolean;
  /** The page as it's opened, for what's done with it from outside (AI, the versions). */
  onReady?: (m: Mounted | null) => void;
  /** Closed, and all that was written in it is kept. */
  onGone?: () => void;
}) {
  let host = useRef<HTMLDivElement>(null);
  let mounted = useRef<Mounted | null>(null);
  let [page, setPage] = useState<Page | null>(null);
  let [mode, setMode] = useState<'page' | 'edgeless'>('page');
  let [status, setStatus] = useState<{ok: boolean; error?: string} | null>(null);
  let [error, setError] = useState<string | null>(null);
  let [embeds, setEmbeds] = useState<EmbedBox[]>([]);
  let [again, setAgain] = useState(0);
  let [making, setMaking] = useState<Making | null>(null);
  let left = useRef(onGone);
  left.current = onGone;

  // "/" asked for a page or a collection: made here, then put in the page
  useEffect(() => {
    let at = host.current;
    let make = async (e: Event) => {
      let ask = (e as CustomEvent<Making>).detail;
      if (ask.what === 'collection') {
        setMaking(ask);
        return;
      }
      try {
        let n = await post<Note>('/api/my-notes', note ? {parent: target} : {});
        ask.put(n.href, '');
        await mounted.current?.flush();
        navigate(n.href);
      } catch (err) {
        failed(err);
      }
    };
    at?.addEventListener('fusion-make', make);
    return () => at?.removeEventListener('fusion-make', make);
  }, [target, note]);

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
        let m = await mount(host.current, p, title, (ok, err) => live && setStatus({ok, error: err}), path => navigate(path), () => live && setAgain(n => n + 1), () => live);
        if (!live) {
          void m?.destroy();
          return;
        }
        mounted.current = m;
        onReady?.(m);
      } catch (e: any) {
        if (live) {
          setError(e.message || String(e));
        }
      }
    })();
    return () => {
      live = false;
      let m = mounted.current;
      mounted.current = null;
      onReady?.(null);
      void (m?.destroy() || Promise.resolve()).then(() => left.current?.());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target, again]);

  // a box ticked from To-dos or Home: the open page takes it in, beside whatever is being typed
  useEvents(ev => {
    let m = mounted.current;
    if (ev?.type === 'page' && ev.target === target && m && ev.by !== m.by) {
      if (ev.reopen) {
        setAgain(n => n + 1);
        return;
      }
      get<Page>(`/api/pages/${target}`).then(p => {
        if (mounted.current !== m) {
          return;
        }
        if (p.state && (!page || p.doc_id === page.doc_id)) {
          m.merge(p.state);
        } else if (!m.waiting()) {
          setAgain(n => n + 1);  // (another page now: an older version put back, or its file changed)
        }
      }, () => {});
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
          <span className={(note ? 'fu-notehint ' : '') + style({font: 'ui', color: 'neutral-subdued'})}>
            {note ? 'Type @ to link anything, / to add a list, a table, a file or a page inside.'
              : 'Type @ to link to anything, or to show a file in the page, # for files and collections, / for other blocks. Drop files or pictures in to attach them.'}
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
      <div ref={host} data-note={note || undefined} className={'fusion-notes ' + style({borderRadius: 'xl', borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200',
        backgroundColor: 'base', overflow: 'auto', position: 'relative'})} style={{height}} />
      {embeds.map(b => createPortal(<Embed b={b} />, b.box, b.id))}
      {page && !compact && <Linked of={target} />}
      <DialogContainer onDismiss={() => setMaking(null)}>
        {making && <NewCollectionDialog onMade={c => making?.put(`/collections/${c.id}`, c.name)} />}
      </DialogContainer>
    </div>
  );
}
