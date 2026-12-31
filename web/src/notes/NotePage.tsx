// A note of your own on its page (/notes/x12): where it is among the others, its icon, what you can do with it, its
// details (the columns of the collections it's in, its home, its tags), the page itself, and the pages inside it. A
// folder (brought from another app) has only the pages inside.
import {Among} from '../pages/file/Among';
import {useEffect, useRef, useState} from 'react';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {MenuItem} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {post, put, useApi} from '../api';
import {asField, type Column} from '../collections/model';
import {ErrorNote, Loading} from '../components/Page';
import {buildQa} from '../datasets/buildqa';
import {useEvents} from '../events';
import {FieldInput} from '../fields/fields';
import {ago, dateTime} from '../format';
import {keep, kept} from '../kept';
import type {Job} from '../make/Rewrite';
import {HomeOf} from '../pages/HomesPage';
import {Act} from '../place/parts';
import {TagsEditor} from '../resources/Tags';
import {navigate, useLocation} from '../router';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {BesidePane} from './Beside';
import {openBeside} from './openBeside';
import {Days} from './Days';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';
import {MenuButton} from '../ui/fusion';
import type {Mounted} from './editor';
import {NoteHistory} from './History';
import {IconPicker} from './IconPicker';
import {type About, change, failed, isFresh, newNote, putBack, settled, UNTITLED, wantsName} from './model';
import {NotesPage} from './NotesPage';
import {Face, NoteMenu, PickNote, useNoteDoing} from './Tree';
import {JOBS, WriteWith} from './WriteWith';

interface In {id: number; name: string; values: Record<string, any>; columns: Column[]}

export function NotePage({target}: {target: string}) {
  let res = useApi<About>(`/api/my-notes/${target}`);
  let page = useRef<Mounted | null>(null);
  let canvas = useRef<(() => void) | null>(null);
  let [picking, setPicking] = useState(false);
  let [dialog, setDialog] = useState<'icon' | 'history' | Job | null>(null);
  let [more, setMore] = useState(() => kept('notes.details') === '1' && window.innerWidth > 640);
  let [wide, setWide] = useState(() => kept('notes.wide') === '1');
  let two = useLocation().params.get('beside');
  let beside = two && /^[mxc][1-9]\d{0,17}$/.test(two) && two !== target ? two : null;
  let of = useApi<{collections: In[]}>(target.startsWith('x') ? `/api/collections/of/${target}` : null);
  let {act, dialogs} = useNoteDoing((n, k) => (k === 'trash' ? navigate(res.data?.above.at(-1)?.href || '/notes') : k === 'collect' ? of.reload() : undefined));
  useEvents(ev => {
    if (ev?.type === 'my-notes') {
      res.reload();
    } else if (ev?.type === 'collections') {
      of.reload();
    }
  });
  let n = res.data;
  useEffect(() => {
    if (n) {
      document.title = `${n.title} · Fusion`;
    }
  }, [n?.title]);
  if (res.error && !n) {
    return <div className="fu-page"><ErrorNote error={res.error} onRetry={res.reload} /><p><a className="fu-link" href="/notes" onClick={e => go(e, '/notes')}>All notes</a></p></div>;
  }
  if (!n) {
    return <div className="fu-page"><Loading /></div>;
  }
  let gone = async () => {
    // (a new note left with nothing in it is as if it was never made)
    if (isFresh(target)) {
      settled(target);
      await post(`/api/my-notes/${target}/leave`).catch(() => {});
    }
  };
  let into = of.data?.collections || [];
  let widen = () => {
    keep('notes.wide', wide ? '0' : '1');
    setWide(!wide);
  };
  let write = (j: Job) => page.current && setDialog(j);
  return (
    <div className="fu-page fu-notepage" data-width="full">
      <div className="fu-notetop">
        <nav aria-label="Where it is" className="fu-notepath">
          <a href="/notes" onClick={e => go(e, '/notes')}>Notes</a>
          {n.above.map(a => <span key={a.ref}><i aria-hidden>/</i><a href={a.href} onClick={e => go(e, a.href)}><Face n={a} size={16} />{a.title}</a></span>)}
          <span aria-current="page"><i aria-hidden>/</i>{n.title}</span>
        </nav>
        <span className="fu-notewhen" title={dateTime(n.changed)}>{`Changed ${ago(n.changed)}`}</span>
        {!n.trashed && (
          <div className="fu-noteactions">
            <button type="button" className="fu-iconbtn fu-notestar" aria-pressed={n.starred} aria-label={n.starred ? 'Unstar' : 'Star'} title={n.starred ? 'Unstar' : 'Star: keep it at the top'} onClick={() => void act(n!, 'star')}>
              <svg viewBox="0 0 20 20" width="20" height="20" aria-hidden><path d="M10 2.6l2.2 4.6 5 .7-3.6 3.5.9 5-4.500-2.400-4.500 2.400.9-5L2.800 7.900l5-.7z" fill={n.starred ? 'currentColor' : 'none'} stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" /></svg>
            </button>
            {!n.folder && <MenuButton small drop align="end" items={[...(['short', 'points', 'proofread'] as Job[]).map((j): [string, string] => [j, JOBS[j].name]), ['qa', 'Questions and answers for a dataset'], ['mindmap', 'Mind map, on its canvas'], ['examples', 'Other examples for a dataset…']]} onPick={k => {
              if (k === 'qa') {
                void page.current?.flush().then(() => buildQa([target]));
              } else if (k === 'mindmap') {
                if (page.current?.mindMap()) {
                  canvas.current?.();
                } else {
                  ToastQueue.neutral('A mind map is drawn from headings and lists. Add a few to this note first.', {timeout: 5000});
                }
              } else if (k === 'examples') {
                navigate(`/make-data?resource=${target.slice(1)}`);
              } else {
                write(k as Job);
              }
            }}>Make from it</MenuButton>}
            {!n.folder && <Act icon="clock" onPress={() => void (page.current?.flush() || Promise.resolve()).then(() => setDialog('history'))}>History</Act>}
            <NoteMenu n={n} act={(x, k) => (k === 'print' ? window.print() : k === 'wide' ? widen() : k === 'beside' ? setPicking(true) : k === 'read' ? navigate(`/resource/${target}?as=file`) : void (page.current?.flush() || Promise.resolve()).then(() => act(x, k)))} size="S"
              extra={n.folder ? null : [<MenuItem key="read" id="read" textValue="What Fusion read in it"><Text>What Fusion read in it</Text></MenuItem>, <MenuItem key="beside" id="beside" textValue="Open another beside it"><Text>Open another beside it…</Text></MenuItem>, <MenuItem key="wide" id="wide" textValue={wide ? 'Standard width' : 'Full width'}><Text>{wide ? 'Standard width' : 'Full width'}</Text></MenuItem>, <MenuItem key="print" id="print" textValue="Print"><Text>Print or save as PDF…</Text></MenuItem>]} />
          </div>
        )}
      </div>
      {n.trashed ? (
        <div className="fu-placeempty"><p>{`“${n.title}” is in the trash. It’s deleted for good 30 days after it was put there.`}</p>
          <Act main onPress={() => void putBack(target).then(ok => ok && res.reload())}>Put it back</Act></div>
      ) : (
        <>
          <div className="fu-notelook">
            <button type="button" className="fu-notebig" data-none={!n.icon || undefined} aria-label={n.icon ? 'Change the icon' : 'Add an icon'} title={n.icon ? 'Change the icon' : 'Add an icon'} onClick={() => setDialog('icon')}>{n.icon || <><Line name="add" size={16} />Icon</>}</button>
            {n.folder ? <h1 className="fu-h1">{n.title}</h1> : <>
              <button type="button" className="fu-notemore" aria-expanded={more} onClick={() => {
                keep('notes.details', more ? '0' : '1');
                setMore(!more);
              }}><span data-shut={!more || undefined}><Line name="down" size={16} width={2.2} /></span>Details</button>
              {!more && into.map(c => <a key={c.id} className="fu-tag" href={`/collections/${c.id}`} onClick={e => go(e, `/collections/${c.id}`)}>{c.name}</a>)}
              {n.template && <span className="fu-tag">{n.template === 'day' ? 'Starts each day’s note' : 'Template'}</span>}
              {n.app && <span className="fu-notewhen">{`From ${APPS[n.app] || n.app}`}</span>}
            </>}
          </div>
          {more && !n.folder && (
            <div className="fu-notedetails">
              {into.map(c => (
                <section key={c.id} aria-label={c.name}>
                  <h2><a href={`/collections/${c.id}`} onClick={e => go(e, `/collections/${c.id}`)}>{c.name}</a></h2>
                  {c.columns.map(col => <label key={col.name}><span>{col.label}</span><FieldInput field={asField(col, c.values[col.name])} onSave={v => void put(`/api/collections/${c.id}/values`, {refs: [target], values: {[col.name]: v}}).then(of.reload, failed)} /></label>)}
                  {!c.columns.length && <p className="fu-muted">No columns yet. Add one from the collection’s table.</p>}
                </section>
              ))}
              <section aria-label="Belongs to">
                <h2>Belongs to</h2>
                <div><span>Home</span><HomeOf target={target} /></div>
                <div><span>Tags</span><TagsEditor target={target} /></div>
                <div><span>Collections</span><Act icon="add" onPress={() => void act(n!, 'collect')}>Add to a collection</Act></div>
              </section>
            </div>
          )}
          {n.day && <Days day={n.day} onWrite={async t => page.current?.write(t, 'end')} />}
          {!n.folder && (
            <div className="fu-notetwo" data-two={!!beside || undefined}>
              <NotesPage target={target} title={n.title === UNTITLED ? '' : n.title} note height="max(420px, calc(100dvh - 250px))" contents={!beside} wide={wide} canvas={canvas} onBeside={openBeside} onReady={m => {
                page.current = m;
                // (made by a press a moment ago: its name is what's typed next; a day's note has its name already)
                if (m && (n.day ? !matchMedia('(pointer: coarse)').matches : wantsName(target))) {
                  setTimeout(() => document.activeElement?.matches('input, textarea, [contenteditable=true]') || m.begin(n.day ? 'end' : undefined), 60);
                }
              }} onGone={gone} />
              {beside && <BesidePane key={beside} of={beside} />}
            </div>
          )}
          {!!n.app && !n.folder && <Among target={target} short />}
          {(n.folder || n.inside.length > 0) && (
            <section className="fu-noteinside" aria-label="Pages inside">
              <h2>Pages inside</h2>
              <ul>{n.inside.map(x => <li key={x.ref}><a href={x.href} onClick={e => go(e, x.href)}><Face n={x} /><b>{x.title}</b><span>{ago(x.changed)}</span></a></li>)}</ul>
              <Act icon="add" onPress={() => void newNote({parent: target})}>New page inside</Act>
            </section>
          )}
        </>
      )}
      {dialogs}
      <DialogContainer onDismiss={() => setPicking(false)}>{picking && <PickNote title="Open beside it" label="Find a note" not={[target]} onPick={(x, close) => {
        close();
        x && openBeside(`/notes/${x.ref}`);
      }} />}</DialogContainer>
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog === 'icon' ? <IconPicker value={n.icon} onPick={icon => void change(target, {icon})} /> : dialog === 'history' ? <NoteHistory target={target} />
          : dialog && page.current ? <WriteWith job={dialog} page={page.current} /> : null}
      </DialogContainer>
    </div>
  );
}
const APPS: Record<string, string> = {notion: 'Notion', trilium: 'Trilium', apple: 'Apple Notes', obsidian: 'Obsidian', markdown: 'a folder of Markdown', folder: 'a folder'};
