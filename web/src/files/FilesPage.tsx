// /files - your folders as they are on this computer (ADR-194): what's in one, as a list or a grid, with what's starred
// and the trash. Files dropped on it go into the folder that's open; dragged onto a folder, they move there.
import {ReactNode, useEffect, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import More from '@react-spectrum/s2/icons/More';
import {del, get, post, qs, useApi} from '../api';
import {addFiles, insideOf, pickFiles} from '../capture/add';
import {DropPage} from '../capture/DropArea';
import {AddTo} from '../collections/AddTo';
import {ErrorNote, Loading} from '../components/Page';
import {useEvents} from '../events';
import {clock, date, dateTime, plural, size} from '../format';
import {keep, kept} from '../kept';
import {Act, CardHead, Facts, Fold, PlacePage} from '../place/parts';
import {navigate, setParams, useLocation} from '../router';
import {Linked} from '../mention/Linked';
import {DetailsPanel} from '../search/DetailsPanel';
import {findHref} from '../search/model';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';
import {Pills} from '../ui/fusion';
import {MoveDialog, NameDialog, SameNameDialog} from './dialogs';
import {LinkDialog, SharedLinks} from './links';
import {About, cardOf, Crumb, empty, Folder, folderHref, hrefOf, iconOf, Item, keyOf, kindOf, move, named, Place, restore, save, star, trash, Trashed} from './model';
import './files.css';

type View = 'list' | 'grid';
const SORTS: [string, string][] = [['name', 'Name'], ['changed', 'Last changed'], ['size', 'Size']];
const DRAG = 'application/x-fusion-files';
/** What's being dragged: a drop may only read its own data once it's let go. */
let held: Item[] = [];

type Verb = 'open' | 'details' | 'download' | 'rename' | 'move' | 'star' | 'collection' | 'link' | 'trash';

/** Takes things dragged from the list: a folder's row, or a step of the path. */
function dropOn(to: Crumb, onOver: (over: boolean) => void) {
  let takes = (e: React.DragEvent) => [...e.dataTransfer.types].includes(DRAG) && !held.some(i => i.path === to.path);
  return {
    onDragOver: (e: React.DragEvent) => {
      if (takes(e)) {
        e.preventDefault();
        onOver(true);
      }
    },
    onDragLeave: () => onOver(false),
    onDrop: (e: React.DragEvent) => {
      onOver(false);
      if (takes(e)) {
        e.preventDefault();
        void move(held, to);
      }
    }
  };
}

function Look({i, big}: {i: Item; big?: boolean}) {
  let [gone, setGone] = useState(false);
  return i.image && !gone ? <img src={i.image} alt="" loading="lazy" draggable={false} onError={() => setGone(true)} />
    : <span className="fu-nothumb" data-kind={i.kind} aria-hidden><Line name={iconOf(i.kind)} size={big ? 40 : 22} /></span>;
}

function ItemMenu({i, act}: {i: Item; act: (v: Verb, i: Item) => void}) {
  return (
    <MenuTrigger>
      <ActionButton isQuiet aria-label={`More for ${i.name}`}><More /></ActionButton>
      <Menu onAction={k => act(k as Verb, i)}>
        <MenuItem id="open"><Text>Open</Text></MenuItem>
        <MenuItem id="details"><Text>Details</Text></MenuItem>
        {(i.path || i.ref?.startsWith('m')) && <MenuItem id="download"><Text>{i.folder ? 'Download as a zip' : 'Download'}</Text></MenuItem>}
        <MenuItem id="star"><Text>{i.starred ? 'Take the star off' : 'Star'}</Text></MenuItem>
        {i.path && <MenuItem id="rename"><Text>Rename…</Text></MenuItem>}
        {i.path && <MenuItem id="move"><Text>Move…</Text></MenuItem>}
        {(i.path || i.ref) && <MenuItem id="link"><Text>Share with a link…</Text></MenuItem>}
        {i.ref && !i.folder && <MenuItem id="collection"><Text>Add to a collection…</Text></MenuItem>}
        {i.path && <MenuItem id="trash"><Text>Move to the trash</Text></MenuItem>}
      </Menu>
    </MenuTrigger>
  );
}

function FileRow({i, view, picked, chosen, drag, onPick, onChoose, act}: {
  i: Item; view: View; picked: boolean; chosen: boolean; drag: () => Item[]; onPick: () => void; onChoose: (range: boolean) => void; act: (v: Verb, i: Item) => void;
}) {
  let [over, setOver] = useState(false);
  let href = hrefOf(i);
  return (
    <li className="fu-filerow" data-current={picked || undefined} data-chosen={chosen || undefined} data-over={over || undefined} draggable={!!i.path}
      onDragStart={e => {
        held = drag();
        e.dataTransfer.setData(DRAG, String(held.length));
        e.dataTransfer.effectAllowed = 'move';
      }} onDragEnd={() => {
        held = [];
      }} {...(i.folder && i.path ? dropOn({name: i.name, path: i.path}, setOver) : {})} onClick={onPick}>
      <label className="fu-filecheck" onClick={e => e.stopPropagation()}>
        <input type="checkbox" checked={chosen} aria-label={`Select ${i.name}`} onChange={e => onChoose((e.nativeEvent as MouseEvent).shiftKey)} />
      </label>
      <span className="fu-filelook"><Look i={i} big={view === 'grid'} /></span>
      <span className="fu-filename">
        <a href={href} draggable={false} onClick={e => {
          e.stopPropagation();
          if (!i.folder && !i.ref) {
            e.preventDefault();
            void save([i]);
          } else {
            go(e, href);
          }
        }}>{i.name}</a>
        <span>{[i.title && i.title !== i.name ? i.title : '', i.in ? `in ${i.in}` : '', i.duration ? clock(i.duration) : ''].filter(Boolean).join(', ')}</span>
      </span>
      <span className="fu-filewhen">{i.changed ? date(i.changed) : ''}</span>
      <span className="fu-filesize">{i.size != null ? size(i.size) : ''}</span>
      <span className="fu-fileacts" onClick={e => e.stopPropagation()}>
        <button type="button" className="fu-star" aria-pressed={i.starred} aria-label={`Star ${i.name}`} onClick={() => act('star', i)}><Line name="star" size={18} /></button>
        <ItemMenu i={i} act={act} />
      </span>
    </li>
  );
}

function Crumbs({trail}: {trail: Crumb[]}) {
  let [over, setOver] = useState('');
  return (
    <nav className="fu-crumbs" aria-label="Where this folder is">
      <ol>
        {trail.map((c, n) => (
          <li key={c.path}>
            <a href={folderHref(c.path)} aria-current={n === trail.length - 1 ? 'page' : undefined} data-over={over === c.path || undefined}
              onClick={e => go(e, folderHref(c.path))} {...(n < trail.length - 1 ? dropOn(c, o => setOver(o ? c.path : '')) : {})}>{c.name}</a>
          </li>
        ))}
      </ol>
    </nav>
  );
}

/** Where it is, its earlier versions, then all Fusion knows about it. */
function Details({i, act, changed}: {i: Item; act: (v: Verb, i: Item) => void; changed: () => void}) {
  let res = useApi<About>(i.path ? `/api/files/one${qs({path: i.path, changed: i.changed})}` : null);
  let a = res.data;
  let card = cardOf(i);
  let [error, setError] = useState('');
  let run = (p: Promise<unknown>) => p.then(() => {
    setError('');
    res.reload();
    changed();
  }).catch(e => setError(e.message));
  return (
    <>
      <CardHead type={kindOf(i)} title={i.name} meta={[i.size != null ? size(i.size) : '', i.changed ? `changed ${dateTime(i.changed)}` : ''].filter(Boolean).join(', ')}>
        <Act icon="go" main {...(i.folder || i.ref ? {href: hrefOf(i)} : {onPress: () => act('download', i)})}>{i.folder || i.ref ? 'Open' : 'Download'}</Act>
        {(i.folder || i.ref?.startsWith('m')) && i.path && <Act icon="down" onPress={() => act('download', i)}>Download</Act>}
        <Act icon="star" onPress={() => act('star', i)}>{i.starred ? 'Take the star off' : 'Star'}</Act>
        <Act icon="share" onPress={() => act('link', i)}>Share</Act>
        {i.path && <Act onPress={() => act('rename', i)}>Rename</Act>}
        {i.path && <Act icon="folder" onPress={() => act('move', i)}>Move</Act>}
        {i.path && <Act icon="trash" onPress={() => act('trash', i)}>Trash</Act>}
      </CardHead>
      <ErrorNote error={res.error || error} />
      {a && <Facts rows={[['Where', a.trail.slice(0, -1).map(c => c.name).join(' › ')], ['Fusion', !i.folder && !i.ref && 'Hasn’t read it yet']]} />}
      {!!a?.versions.length && (
        <Fold id="versions" title="Earlier versions" note={plural(a.versions.length, 'version')} first={['versions']}>
          {() => (
            <ul className="fu-fileversions">
              {a!.versions.map(v => (
                <li key={v.id}>
                  <span><b>{dateTime(v.modified || v.at)}</b><i>{size(v.size)}</i></span>
                  <Act onPress={() => void run(post(`/api/files/versions/${v.id}/restore`))}>Go back to it</Act>
                  <MenuTrigger>
                    <ActionButton isQuiet aria-label={`More for the version of ${dateTime(v.modified || v.at)}`}><More /></ActionButton>
                    <Menu onAction={k => (k === 'save' ? window.location.assign(`/api/files/download${qs({version: v.id})}`) : void run(del(`/api/files/versions/${v.id}`)))}>
                      <MenuItem id="save"><Text>Download</Text></MenuItem>
                      <MenuItem id="delete"><Text>Delete this version for good</Text></MenuItem>
                    </Menu>
                  </MenuTrigger>
                </li>
              ))}
            </ul>
          )}
        </Fold>
      )}
      {!card && a?.ref && <Linked of={a.ref} />}
      {card && <div className="fu-filemore"><DetailsPanel key={card.ref} c={card} /></div>}
    </>
  );
}

function Trash({on}: {on: number}) {
  let res = useApi<{items: Trashed[]; days: number}>(`/api/files/trash?v=${on}`);
  let [ask, setAsk] = useState<Trashed[] | 'all' | null>(null);
  let l = res.data?.items || [];
  return (
    <>
      <div className="fu-filebar">
        <p>{`What's here is deleted for good ${res.data?.days ?? 30} days after it came in.`}</p>
        {l.length > 0 && <Act icon="trash" onPress={() => setAsk('all')}>Empty the trash</Act>}
      </div>
      {res.error && <ErrorNote error={res.error} onRetry={res.reload} />}
      {!res.data && res.loading && <Loading label="Looking in the trash" />}
      {res.data && !l.length && <div className="fu-placeempty"><p>The trash is empty.</p></div>}
      <ul className="fu-files" data-view="list" aria-label="In the trash">
        {l.map(t => (
          <li key={t.id} className="fu-filerow fu-trashed">
            <span className="fu-filelook"><span className="fu-nothumb" data-kind={t.kind} aria-hidden><Line name={iconOf(t.kind)} size={22} /></span></span>
            <span className="fu-filename"><b>{t.name}</b><span>{[t.from ? `was in ${t.from}` : '', t.folder && t.files ? plural(t.files, 'file') : '', t.size != null ? size(t.size) : ''].filter(Boolean).join(', ')}</span></span>
            <span className="fu-filewhen">{`until ${date(t.until)}`}</span>
            <span className="fu-fileacts">
              <Act onPress={() => void restore([t])}>Put back</Act>
              <MenuTrigger>
                <ActionButton isQuiet aria-label={`More for ${t.name}`}><More /></ActionButton>
                <Menu onAction={() => setAsk([t])}><MenuItem id="delete"><Text>Delete for good…</Text></MenuItem></Menu>
              </MenuTrigger>
            </span>
          </li>
        ))}
      </ul>
      <DialogContainer onDismiss={() => setAsk(null)}>
        {ask && (
          <AlertDialog variant="destructive" title={ask === 'all' ? 'Empty the trash?' : `Delete ${named(ask)} for good?`} primaryActionLabel="Delete for good" cancelLabel="Cancel"
            onPrimaryAction={() => void empty(ask === 'all' ? null : ask)}>
            {ask === 'all' ? `${plural(l.length, 'thing')} will be deleted from this computer. This can't be undone.` : 'It will be deleted from this computer. This can\'t be undone.'}
          </AlertDialog>
        )}
      </DialogContainer>
    </>
  );
}

/** The folder that's open, all the parts of it that were asked for. */
function useFolder(url: string | null, parts: number, tick: number) {
  let [got, setGot] = useState<{url: string; folder: Folder} | null>(null);
  let [error, setError] = useState<any>(null);
  useEffect(() => {
    if (!url) {
      return;
    }
    let stop = new AbortController();
    setError(null);
    (async () => {
      let folder = await get<Folder>(url!, stop.signal);
      while (folder.items.length < folder.total && folder.items.length < parts * 500) {
        let more = await get<Folder>(`${url}&from=${folder.items.length}`, stop.signal);
        if (!more.items.length) {
          break;
        }
        folder = {...folder, items: [...folder.items, ...more.items]};
      }
      setGot({url: url!, folder});
    })().catch(e => {
      if (!stop.signal.aborted) {
        setError(e);
      }
    });
    return () => stop.abort();
  }, [url, parts, tick]);
  return {folder: got?.url === url ? got.folder : null, error};
}

export default function FilesPage() {
  let {params} = useLocation();
  let places = useApi<{places: Place[]; away: string[]; days: number}>('/api/files/places');
  let which = params.get('view');
  let special = which === 'starred' || which === 'trash' || which === 'shared' ? which : null;
  let sort = params.get('sort') || kept('files.sort') || 'name';
  let [view, setView] = useState<View>(kept('files.view') === 'grid' ? 'grid' : 'list');
  let [tick, setTick] = useState(0);
  let [parts, setParts] = useState(1);
  let show = params.get('show');
  let asked = params.get('folder') ? {folder: params.get('folder')} : {path: params.get('path') || places.data?.places[0]?.path};
  let url = special || show || (!asked.folder && !asked.path) ? null : `/api/files/in${qs({...asked, sort})}`;
  let {folder, error} = useFolder(url, parts, tick);
  let starred = useApi<{items: Item[]}>(special === 'starred' ? `/api/files/starred?v=${tick}` : null);
  let [picked, setPicked] = useState<string | null>(null);
  let [chosen, setChosen] = useState<Set<string>>(new Set());
  let last = useRef<string | null>(null);
  let [dialog, setDialog] = useState<ReactNode>(null);
  let [showError, setShowError] = useState<any>(null);
  let reload = () => setTick(t => t + 1);
  let here = special || asked.folder || asked.path || '';

  useEffect(() => {
    setChosen(new Set());
    setParts(1);
    setPicked(null);
  }, [here]);
  // `?show=x12`: the folder a file is in, with the file picked
  useEffect(() => {
    if (show) {
      get<About>(`/api/files/one${qs({ref: show})}`).then(a => {
        navigate(folderHref(a.trail[a.trail.length - 2].path), {replace: true});
        setTimeout(() => setPicked(a.path));
      }).catch(setShowError);
    }
  }, [show]);
  let soon = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEvents(ev => {
    if (ev.type === 'files' || ev.type === 'watch.file' || ev.type === 'watch.done' || ev.type === 'resource.added') {
      clearTimeout(soon.current);
      soon.current = setTimeout(reload, 250);
    }
  });
  useEffect(() => () => clearTimeout(soon.current), []);

  let items = (special === 'starred' ? starred.data?.items : special ? [] : folder?.items) || [];
  let selected = items.filter(i => chosen.has(keyOf(i)));
  let current = items.find(i => keyOf(i) === picked) || null;

  let into = (files: File[]) => {
    if (!folder) {
      return;
    }
    let to = folder;
    let names = new Set(to.items.filter(i => !i.folder).map(i => i.name));
    let same = [...new Set(files.filter(f => !insideOf(f) && names.has(f.name)).map(f => f.name))];
    let add = (how?: 'replace') => void addFiles(files, undefined, {folder: to.path, same: how});
    if (same.length) {
      setDialog(<SameNameDialog names={same} folder={to.name} choose={add} />);
    } else {
      add();
    }
  };
  let moveThese = (l: Item[]) => setDialog(<MoveDialog items={l} from={special ? null : folder?.path ?? null} places={places.data?.places || []} move={async to => {
    await move(l, to);
    setChosen(new Set());
  }} />);
  let act = (v: Verb, i: Item) => {
    if (v === 'open') {
      i.folder || i.ref ? navigate(hrefOf(i)) : void save([i]);
    } else if (v === 'details') {
      setPicked(keyOf(i));
    } else if (v === 'download') {
      void save([i]);
    } else if (v === 'star') {
      void star([i], !i.starred);
    } else if (v === 'move') {
      moveThese([i]);
    } else if (v === 'trash') {
      void trash([i]);
    } else if (v === 'link') {
      setDialog(<LinkDialog i={i} />);
    } else if (v === 'collection') {
      setDialog(<AddTo refs={async () => [i.ref!]} title={i.name} />);
    } else {
      setDialog(<NameDialog title={`Rename ${i.name}`} label="Name" was={i.name} does="Rename" save={name => post('/api/files/rename', {path: i.path, name})} />);
    }
  };
  let choose = (i: Item, range: boolean) => {
    let next = new Set(chosen);
    let on = !next.has(keyOf(i));
    let from = range && last.current ? items.findIndex(x => keyOf(x) === last.current) : -1;
    let at = items.indexOf(i);
    for (let x of from < 0 ? [i] : items.slice(Math.min(from, at), Math.max(from, at) + 1)) {
      on ? next.add(keyOf(x)) : next.delete(keyOf(x));
    }
    last.current = keyOf(i);
    setChosen(next);
  };
  let tab = special || (folder ? folder.trail[0].path : '');
  let refs = selected.filter(i => i.ref && !i.folder).map(i => i.ref!);
  let title = special === 'starred' ? 'Starred' : special === 'trash' ? 'Trash' : special === 'shared' ? 'Shared by a link' : folder?.name || 'Files';
  let page = (
    <PlacePage title={title} about={current?.name} onClose={() => setPicked(null)}
      details={current ? <Details key={keyOf(current)} i={current} act={act} changed={reload} /> : null}
      actions={folder && !special ? <>
        <MenuTrigger>
          <ActionButton UNSAFE_className="fu-actmenu"><Text>Add</Text></ActionButton>
          <Menu onAction={k => (k === 'new'
            ? setDialog(<NameDialog title="New folder" label="Name" does="Make it" save={name => post('/api/files/folder', {in: folder!.path, name})} />)
            : pickFiles(into, k === 'folder'))}>
            <MenuItem id="files"><Text>Files…</Text></MenuItem>
            <MenuItem id="folder"><Text>A whole folder…</Text></MenuItem>
            <MenuItem id="new"><Text>New folder…</Text></MenuItem>
          </Menu>
        </MenuTrigger>
        <Act icon="search" href={findHref('', {folder: folder.path})}>Search in here</Act>
      </> : null}>
      <Pills label="Where" small value={tab} onChange={v => navigate(['starred', 'shared', 'trash'].includes(v) ? `/files?view=${v}` : folderHref(v))}
        options={[...(places.data?.places || []).filter(p => p.here).map(p => [p.path, p.name] as [string, string]), ['starred', 'Starred'], ['shared', 'Shared'], ['trash', 'Trash']]} />
      <ErrorNote error={places.error || showError} />
      {!!places.data?.away.length && !special && folder?.root && <p className="fu-filenote">{`Not here now: ${places.data.away.join(', ')}. Folders on cloud drives are in Docs › Everything.`}</p>}
      {special === 'trash' ? <Trash on={tick} /> : special === 'shared' ? <SharedLinks on={tick} /> : (
        <>
          {folder && !special && folder.trail.length > 1 && <Crumbs trail={folder.trail} />}
          <div className="fu-filebar">
            {selected.length ? (
              <div className="fu-filechosen" role="group" aria-label="What to do with these">
                <b aria-live="polite">{`${selected.length} selected`}</b>
                {selected.every(i => i.path) && <Act icon="folder" onPress={() => moveThese(selected)}>Move</Act>}
                <Act icon="star" onPress={() => void star(selected, !selected.every(i => i.starred))}>{selected.every(i => i.starred) ? 'Take the stars off' : 'Star'}</Act>
                <Act icon="down" onPress={() => void save(selected)}>Download</Act>
                {refs.length > 0 && <Act onPress={() => setDialog(<AddTo refs={async () => refs} title={plural(refs.length, 'file')} />)}>Add to a collection</Act>}
                {selected.every(i => i.path) && <Act icon="trash" onPress={() => {
                  void trash(selected);
                  setChosen(new Set());
                }}>Trash</Act>}
                <Act icon="close" onPress={() => setChosen(new Set())}>Clear</Act>
              </div>
            ) : (
              <>
                <Pills label="Show as" small value={view} onChange={v => {
                  keep('files.view', v);
                  setView(v as View);
                }} options={[['list', 'List'], ['grid', 'Grid']]} />
                {!special && <span className="fu-libsort"><label>Order<select value={sort} onChange={e => {
                  keep('files.sort', e.target.value);
                  setParams({sort: e.target.value}, {replace: true});
                }}>{SORTS.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select></label></span>}
                {items.length > 1 && <Act onPress={() => setChosen(new Set(items.map(keyOf)))}>Select all</Act>}
              </>
            )}
          </div>
          <ErrorNote error={error || starred.error} onRetry={reload} />
          {!folder && !special && !error && !showError && <Loading label="Opening the folder" />}
          {special === 'starred' && starred.data && !items.length && <div className="fu-placeempty"><p>Nothing starred yet. Press the star beside a file or folder you use often, and it's here.</p></div>}
          {folder && !special && !items.length && (
            <div className="fu-placeempty"><p>Nothing in this folder yet. Drop files or whole folders here.</p><Act icon="add" onPress={() => pickFiles(into)}>Add files</Act></div>
          )}
          <ul className="fu-files" data-view={view} aria-label={title}>
            {items.map(i => <FileRow key={keyOf(i)} i={i} view={view} picked={keyOf(i) === picked} chosen={chosen.has(keyOf(i))} act={act}
              drag={() => (chosen.has(keyOf(i)) ? selected.filter(x => x.path) : [i])} onPick={() => setPicked(keyOf(i))} onChoose={r => choose(i, r)} />)}
          </ul>
          {folder && !special && folder.items.length < folder.total && (
            <div className="fu-placeempty"><p>{`${folder.items.length} of ${folder.total} shown.`}</p><Act onPress={() => setParts(parts + 1)}>Show more</Act></div>
          )}
          {folder && !special && folder.transcripts > 0 && <p className="fu-filenote">{`${plural(folder.transcripts, 'transcript')} beside the recordings ${folder.transcripts === 1 ? 'isn’t' : 'aren’t'} shown. They go where their recording goes.`}</p>}
        </>
      )}
      <DialogContainer onDismiss={() => setDialog(null)}>{dialog}</DialogContainer>
    </PlacePage>
  );
  return folder && !special ? <DropPage label={`Add to ${folder.name}`} onFiles={into} onError={setShowError}>{page}</DropPage> : page;
}
