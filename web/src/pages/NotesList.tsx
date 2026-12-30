// /notes/all: every note in one list, sorted by when it changed or was made or by its name, narrowed to a tag, a
// collection, the starred ones or an app they came from; several picked are starred, tagged, moved, put in a collection
// or thrown away at once. What's asked for is in the address, so it can be linked to and gone back to.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, get, post, qs} from '../api';
import {AddTo} from '../collections/AddTo';
import {ErrorNote, Loading} from '../components/Page';
import {useEvents} from '../events';
import {ago, dateTime, plural} from '../format';
import {change, failed, newNote, type Note, putBack} from '../notes/model';
import {Face, MoveNotes, NoteMenu, useNoteDoing} from '../notes/Tree';
import {Act, PlacePage} from '../place/parts';
import {setParams, useLocation} from '../router';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';

interface Listed extends Note {where: string; created: number; tags: string[]}
interface Kind {id: string; name: string; notes: number}
interface All {notes: Listed[]; total: number; kinds?: {tags: Kind[]; collections: Kind[]; apps: Kind[]}}

const PER = 100;
const FROM: Record<string, string> = {own: 'Written in Fusion', notion: 'Notion', trilium: 'Trilium', apple: 'Apple Notes', obsidian: 'Obsidian', markdown: 'A folder of Markdown', folder: 'A folder'};
const SORTS: [string, string][] = [['changed', 'Changed'], ['created', 'Made'], ['title', 'Name']];

export function NotesList() {
  let {params} = useLocation();
  let said = (k: string) => params.get(k) || '';
  let [typed, setTyped] = useState(said('q'));
  useEffect(() => {
    let t = setTimeout(() => typed.trim() !== said('q') && setParams({q: typed.trim() || null}, {replace: true}), 200);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [typed]);
  let want = {q: said('q'), sort: said('sort'), back: said('back'), tag: said('tag'), collection: said('collection'), app: said('app'), starred: said('starred')};
  let path = `/api/my-notes/all${qs({...want, limit: PER})}`;
  let [all, setAll] = useState<All | null>(null);
  let [error, setError] = useState<Error | null>(null);
  let [again, setAgain] = useState(0);
  let [ticked, setTicked] = useState<Set<string>>(new Set());
  let [dialog, setDialog] = useState<'move' | 'collect' | 'tag' | null>(null);
  let reload = () => setAgain(n => n + 1);
  // (as many as were shown are asked for again, so the list doesn't jump back to its start)
  let shown = Math.min(500, Math.max(PER, all?.notes.length || 0));
  useEffect(() => {
    setTicked(new Set());
    setAll(null);
  }, [path]);
  useEffect(() => {
    let live = true;
    get<All>(`/api/my-notes/all${qs({...want, limit: shown})}`).then(a => {
      if (live) {
        setAll(a);
        setError(null);
        setTicked(t => new Set([...t].filter(r => a.notes.some(n => n.ref === r))));
      }
    }, e => live && setError(e));
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [path, again]);
  useEvents(ev => {
    if (['my-notes', 'collections', 'tag.added'].includes(ev?.type || '')) {
      reload();
    }
  });
  let more = async () => {
    try {
      let next = await get<All>(`/api/my-notes/all${qs({...want, limit: PER, offset: all!.notes.length})}`);
      setAll(a => a && {...a, notes: [...a.notes, ...next.notes.filter(n => !a.notes.some(x => x.ref === n.ref))]});
    } catch (e) {
      failed(e);
    }
  };
  let {act, dialogs} = useNoteDoing();
  let refs = [...ticked];
  let some = plural(refs.length, 'note');
  let sort = want.sort || 'changed';
  let order = (k: string) => setParams({sort: k === 'changed' ? null : k, back: k === sort && !want.back ? '1' : null}, {replace: true});
  let star = async () => {
    let on = refs.some(r => !all!.notes.find(n => n.ref === r)?.starred);
    for (let r of refs) {
      if (!await change(r, {starred: on})) {
        return;
      }
    }
    ToastQueue.positive(on ? `Starred ${some}` : `Took the star off ${some}`, {timeout: 3000});
  };
  let trash = async () => {
    let gone: string[] = [];
    try {
      for (let r of refs) {
        // (one inside another that's gone already went with it)
        if ((await get<Note>(`/api/my-notes/${r}`)).trashed === null) {
          await del(`/api/my-notes/${r}`);
          gone.push(r);
        }
      }
    } catch (e) {
      failed(e);
    }
    if (gone.length) {
      ToastQueue.neutral(`Moved ${plural(gone.length, 'note')} to the trash`, {timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: async () => {
        for (let r of gone) {
          await putBack(r);
        }
      }});
    }
    reload();
  };
  let pick = (k: string, label: string, any: string, list: Kind[]) => (list.length || said(k) ? (
    <select className="fu-input" aria-label={label} value={said(k)} onChange={e => setParams({[k]: e.target.value || null})}>
      <option value="">{any}</option>
      {said(k) && !list.some(x => x.id === said(k)) && <option value={said(k)}>{said(k)}</option>}
      {list.map(x => <option key={x.id} value={x.id}>{`${k === 'app' ? FROM[x.id] || x.name : x.name} (${x.notes})`}</option>)}
    </select>
  ) : null);
  let kinds = useKinds(all);
  let narrowed = Object.entries(want).some(([k, v]) => v && !['sort', 'back'].includes(k));
  return (
    <PlacePage title="All notes" lead="Every note in one list. Press a heading to sort by it." actions={<Act icon="add" main onPress={() => void newNote()}>New note</Act>}>
      <div className="fu-listtools">
        <input type="search" className="fu-input" aria-label="Find by name" placeholder="Find by name" value={typed} onChange={e => setTyped(e.target.value)} />
        {pick('tag', 'With a tag', 'Any tag', kinds.tags)}
        {pick('collection', 'In a collection', 'Any collection', kinds.collections)}
        {(kinds.apps.length > 1 || want.app) && pick('app', 'Where it’s from', 'From anywhere', kinds.apps)}
        <button type="button" className="fu-btn" aria-pressed={!!want.starred} onClick={() => setParams({starred: want.starred ? null : '1'})}>Starred</button>
        {narrowed && <button type="button" className="fu-btn" onClick={() => {
          setTyped('');
          setParams({q: null, tag: null, collection: null, app: null, starred: null});
        }}>Show all</button>}
      </div>
      <ErrorNote error={error} onRetry={reload} />
      {!all && !error && <Loading />}
      {all && !all.total && <div className="fu-placeempty"><p>{narrowed ? 'No note fits all of that.' : 'Nothing here yet. Write your first note.'}</p></div>}
      {all && !!all.total && (
        <>
          <div className="fu-listbar" role="group" aria-label="With the picked notes" data-on={!!refs.length || undefined}>
            <span role="status">{refs.length ? `${some} picked` : plural(all.total, 'note')}</span>
            {!!refs.length && <>
              <Act onPress={() => void star()}>Star</Act><Act onPress={() => setDialog('tag')}>Tag…</Act><Act onPress={() => setDialog('move')}>Move to…</Act>
              <Act onPress={() => setDialog('collect')}>Add to a collection…</Act><Act icon="trash" onPress={() => void trash()}>Move to the trash</Act><Act onPress={() => setTicked(new Set())}>Pick none</Act>
            </>}
          </div>
          <table className="fu-notelist">
            <thead><tr>
              <th scope="col"><input type="checkbox" aria-label="Pick all that are shown" checked={refs.length === all.notes.length} ref={b => {
                if (b) {
                  b.indeterminate = !!refs.length && refs.length < all!.notes.length;
                }
              }} onChange={e => setTicked(new Set(e.target.checked ? all!.notes.map(n => n.ref) : []))} /></th>
              {[SORTS[2], ['', 'In'], ['', 'Tags'], SORTS[0], SORTS[1]].map(([k, name]) => (
                <th key={name} scope="col" data-col={name.toLowerCase()} aria-sort={k && k === sort ? ((k === 'title') === !want.back ? 'ascending' : 'descending') : undefined}>
                  {k ? <button type="button" onClick={() => order(k)}>{name}{k === sort && <Line name={(k === 'title') === !want.back ? 'up' : 'down'} size={14} width={2.2} />}</button> : name}</th>
              ))}
              <th scope="col"><span className="fu-sr">More</span></th>
            </tr></thead>
            <tbody>{all.notes.map(n => (
              <tr key={n.ref} data-picked={ticked.has(n.ref) || undefined}>
                <td><input type="checkbox" aria-label={`Pick ${n.title}`} checked={ticked.has(n.ref)} onChange={e => {
                  let t = new Set(ticked);
                  e.target.checked ? t.add(n.ref) : t.delete(n.ref);
                  setTicked(t);
                }} /></td>
                <td data-col="name"><a href={n.href} onClick={e => go(e, n.href)}><Face n={n} size={20} /><b>{n.title}</b>{n.starred && <span className="fu-liststar" title="Starred"><Line name="star" size={16} /></span>}</a></td>
                <td data-col="in">{n.where}</td>
                <td data-col="tags">{n.tags.map(t => <button key={t} type="button" className="fu-tag" title={`Only the notes with ${t}`} onClick={() => setParams({tag: t.toLowerCase()})}>{t}</button>)}</td>
                <td data-col="changed" title={dateTime(n.changed)}>{ago(n.changed)}</td>
                <td data-col="made" title={dateTime(n.created)}>{ago(n.created)}</td>
                <td><NoteMenu n={n} act={act} size="S" /></td>
              </tr>
            ))}</tbody>
          </table>
          {all.notes.length < all.total && <p><Act onPress={() => void more()}>{`Show ${Math.min(PER, all.total - all.notes.length)} more`}</Act></p>}
        </>
      )}
      {dialogs}
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog === 'move' ? <MoveNotes notes={refs} title={`Move ${some}`} onDone={reload} /> : dialog === 'collect' ? <AddTo refs={async () => refs} title={some} onDone={reload} />
          : dialog === 'tag' ? <TagNotes refs={refs} title={some} known={kinds.tags.map(t => t.name)} onDone={reload} /> : null}
      </DialogContainer>
    </PlacePage>
  );
}

/** The last answer that said them: a list being read again keeps its filters. */
function useKinds(all: All | null) {
  let [kinds, setKinds] = useState<NonNullable<All['kinds']>>({tags: [], collections: [], apps: []});
  useEffect(() => {
    if (all?.kinds) {
      setKinds(all.kinds);
    }
  }, [all?.kinds]);
  return kinds;
}

function TagNotes({refs, title, known, onDone}: {refs: string[]; title: string; known: string[]; onDone: () => void}) {
  let [text, setText] = useState('');
  let tags = text.split(',').map(t => t.trim()).filter(Boolean);
  return (
    <Dialog size="S">
      {({close}) => {
        let save = async (how: 'add' | 'remove') => {
          try {
            await post('/api/tags/files', {files: refs, [how]: tags});
            close();
            ToastQueue.positive(how === 'add' ? `Tagged ${title}` : `Took ${tags.length === 1 ? 'the tag' : 'the tags'} off ${title}`, {timeout: 3000});
            onDone();
          } catch (e) {
            failed(e);
          }
        };
        return (
          <>
            <Heading slot="title">{`Tag ${title}`}</Heading>
            <Content><form onSubmit={e => {
              e.preventDefault();
              tags.length && void save('add');
            }}>
              <input className="fu-input fu-notefind" aria-label="Tags" placeholder="Garden, to read" list="fu-notetags" value={text} onChange={e => setText(e.target.value)} autoFocus />
              <datalist id="fu-notetags">{known.map(t => <option key={t} value={t} />)}</datalist>
            </form></Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="secondary" isDisabled={!tags.length} onPress={() => void save('remove')}>Take off</Button>
              <Button variant="accent" isDisabled={!tags.length} onPress={() => void save('add')}>Add</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}
