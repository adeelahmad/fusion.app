// /share - who may have a file, and a package of only what they may have. The label is the file's own property
// `privacy` (seen and changed on its page too); a file without one never goes in. The package is a zip kept on this
// computer: nothing is sent from here.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, post, qs, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {ago, plural, size} from '../format';
import {Act, List, PlacePage, Row, State} from '../place/parts';
import type {Card} from '../search/model';
import type {LineIcon} from '../shell/icons';
import '../make/make.css';
import './share.css';

interface File {ref: string; kind: string; name: string; title: string; level: string}
interface Pack {name: string; size: number; made: number; path: string; locked?: boolean}
interface All {levels: {id: string; name: string}[]; files: File[]; packages: Pack[]}
interface Look {items: (File & {file: boolean; words: boolean; found: string[]; shows: boolean})[]; people: {name: string; files: number}[]}
interface Done {name: string; size: number; files: number; left_out: (File & {why: string})[]}

const ICON: Record<string, LineIcon> = {audio: 'mic', video: 'play', image: 'picture', webpage: 'web'};
const TONE: Record<string, 'good' | 'wait' | 'off'> = {private: 'off', shareable: 'wait', public: 'good'};
const hrefOf = (ref: string) => (ref.startsWith('m') ? `/file/${ref.slice(1)}` : `/resource/${ref}`);
const oops = (e: any) => {
  ToastQueue.negative(e?.message || String(e));
};

/** The label of some files, with what each word means. */
export function LabelPicker({value, onChange, label = 'Who may have it', none = true}: {value: string; onChange: (v: string) => void; label?: string; none?: boolean}) {
  return (
    <Picker label={label} value={value} onChange={k => onChange(String(k))}>
      {none ? <PickerItem id="none" textValue="Not decided">Not decided</PickerItem> : null}
      <PickerItem id="private">Private</PickerItem>
      <PickerItem id="shareable">People I choose</PickerItem>
      <PickerItem id="public">Anyone</PickerItem>
    </Picker>
  );
}

/** Find files and give them a label. */
function LabelSome({onDone}: {onDone: () => void}) {
  let [text, setText] = useState('');
  let [q, setQ] = useState('');
  let [to, setTo] = useState('shareable');
  useEffect(() => {
    let t = setTimeout(() => setQ(text.trim()), 250);
    return () => clearTimeout(t);
  }, [text]);
  let hits = useApi<{results: Card[]}>(q ? `/api/search/all${qs({q, per: 40})}` : null);
  let seen = new Set<string>();
  let rows = (q && hits.data?.results || []).filter(h => /^[mx]\d+$/.test(h.ref) && !seen.has(h.ref) && !!seen.add(h.ref));
  let label = (refs: string[]) => post('/api/share/label', {files: refs, level: to}).then(() => {
    ToastQueue.positive(`${plural(refs.length, 'file')} labelled`, {timeout: 4000});
    onDone();
  }, oops);
  return (
    <section className="fu-makeform" aria-label="Label files">
      <div className="fu-makerow">
        <SearchField label="Find files to label" description="Type a word in them, or their name" value={text} onChange={setText} />
        <LabelPicker label="Label them" value={to} onChange={setTo} none={false} />
      </div>
      {q && hits.data && !rows.length && <p className="fu-makenote">No file has these words.</p>}
      {rows.length > 0 && (
        <>
          <ul className="fu-makefound" aria-label="Files found">
            {rows.map(h => <li key={h.ref}><button type="button" className="fu-btn fu-sm" onClick={() => label([h.ref])}>{h.title || h.name || h.ref}</button></li>)}
          </ul>
          <div><Act onPress={() => label(rows.map(r => r.ref))}>{`Label all ${rows.length}`}</Act></div>
        </>
      )}
    </section>
  );
}

export default function SharePage() {
  let all = useApi<All>('/api/share');
  let [level, setLevel] = useState('shareable');
  let [title, setTitle] = useState('');
  let [files, setFiles] = useState(true);
  let [words, setWords] = useState(true);
  let [cover, setCover] = useState(true);
  let [names, setNames] = useState(false);
  let [without, setWithout] = useState<string[]>([]);
  let [look, setLook] = useState<Look | null>(null);
  let [busy, setBusy] = useState('');
  let [error, setError] = useState('');
  let [done, setDone] = useState<Done | null>(null);
  let wish = {level, title, files, words, cover, names, without};
  // what was looked at is what's made: a change means looking again
  let changed = <T,>(set: (v: T) => void) => (v: T) => {
    set(v);
    setLook(null);
    setDone(null);
  };
  let run = async (what: 'look' | 'make', w = wish) => {
    setBusy(what);
    setError('');
    try {
      if (what === 'look') {
        setLook(await post<Look>('/api/share/look', w));
      } else {
        setDone(await post<Done>('/api/share/packages', w));
        setLook(null);
        all.reload();
      }
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy('');
    }
  };
  if (!all.data) {
    return all.error ? <ErrorNote error={all.error.message} /> : <Loading />;
  }
  let {files: labelled, packages, levels} = all.data;
  let named = (id: string) => levels.find(l => l.id === id)?.name || id;
  let shows = look?.items.filter(i => i.shows) || [];
  let relabel = (f: File, to: string) => post('/api/share/label', {files: [f.ref], level: to}).then(() => {
    setLook(null);
    all.reload();
  }, oops);
  let open = (p: {name: string}) => `/api/share/packages/${encodeURIComponent(p.name)}`;
  return (
    <PlacePage title="Share" lead="Say who may have a file, then make a package of only those. Nothing leaves this computer until you take it somewhere.">
      <LabelSome onDone={() => {
        setLook(null);
        all.reload();
      }} />
      <section className="fu-makeform" aria-label="Make a package">
        <div className="fu-makerow">
          <Picker label="Who it’s for" value={level} onChange={k => {
            setWithout([]);
            changed(setLevel)(String(k));
          }}>
            <PickerItem id="shareable">People I choose</PickerItem>
            <PickerItem id="public">Anyone</PickerItem>
          </Picker>
          <TextField label="Its name" value={title} onChange={setTitle} />
        </div>
        <p className="fu-makenote">{level === 'public' ? 'Only files labelled Anyone go in.' : 'Files labelled People I choose or Anyone go in.'} Files without a label never do.</p>
        <Switch isSelected={files} onChange={changed(setFiles)}>The files</Switch>
        <Switch isSelected={words} onChange={changed(setWords)}>The words read or heard in them</Switch>
        {words && <Switch isSelected={cover} onChange={changed(setCover)}>Cover phone numbers, addresses, accounts and passwords in the words</Switch>}
        <Switch isSelected={names} onChange={changed(setNames)}>Cover people’s names in the words and titles</Switch>
        <p className="fu-makenote">Pictures, videos and recordings go in without where and when they were taken. Faces and voices stay as they are.</p>
        <ErrorNote error={error} />
        {look && (
          <>
            {look.items.length ? <p className="fu-makenote">{plural(look.items.length, 'file')} would go in.</p> : <p className="fu-makenote">No file has this label yet.</p>}
            {!!look.people.length && <p className="fu-makenote" data-bad>{`In them: ${look.people.slice(0, 12).map(p => p.name).join(', ')}${look.people.length > 12 ? ` and ${look.people.length - 12} more` : ''}. Have they said yes?`}</p>}
            {!!shows.length && <p className="fu-makenote" data-bad>{`${plural(shows.length, 'document')} would go in as it is, with details in it that can’t be covered. Take it out, or share only the words.`}</p>}
            <ul className="fu-sharelist" aria-label="What goes in">
              {look.items.map(i => (
                <li key={i.ref}>
                  <span><b>{i.title || i.name}</b>{` ${[i.file && 'file', i.words && 'words'].filter(Boolean).join(' and ') || 'nothing to share'}${i.found.length ? `. In it: ${i.found.join(', ')}` : ''}`}</span>
                  <Act icon="close" onPress={() => {
                    let next = [...without, i.ref];
                    setWithout(next);
                    run('look', {...wish, without: next});
                  }}>{`Leave out`}</Act>
                </li>
              ))}
            </ul>
          </>
        )}
        {done && (
          <div role="status">
            <p className="fu-makenote">{`${done.name} is ready: ${plural(done.files, 'file')}, ${size(done.size)}.`} <a href={open(done)} download={done.name}>Save it</a></p>
            {done.left_out.map(l => <p key={l.ref} className="fu-makenote" data-bad>{`${l.title || l.name}: ${l.why}`}</p>)}
          </div>
        )}
        <div className="fu-makerow">
          <Button variant={look ? 'secondary' : 'accent'} isPending={busy === 'look'} isDisabled={!files && !words} onPress={() => run('look')}>See what goes in</Button>
          {look && !!look.items.length && <Button variant="accent" isPending={busy === 'make'} onPress={() => run('make')}>Make the package</Button>}
        </div>
      </section>
      <List title="Packages" note={packages.length ? String(packages.length) : ''} empty={packages.length ? undefined : 'None yet. A package is a zip with a page that opens in any browser.'}>
        {packages.map(p => (
          <Row key={p.name} icon="doc" title={p.name} meta={`${size(p.size)}, made ${ago(p.made)}. ${p.locked ? 'It’s locked here. Save it to get one that opens anywhere.' : p.path}`}><div className="fu-shareacts">
            <a className="fu-btn fu-sm" href={open(p)} download={p.name}>Save it</a>
            <Act onPress={() => del(open(p)).then(all.reload, oops)}>Remove</Act>
          </div></Row>
        ))}
      </List>
      <List title="Labelled files" note={labelled.length ? String(labelled.length) : ''} empty={labelled.length ? undefined : 'None yet. Find some above, or set it on a file’s own page under Properties.'}>
        {labelled.slice(0, 300).map(f => (
          <Row key={f.ref} icon={ICON[f.kind] || 'doc'} title={f.title || f.name || f.ref} href={hrefOf(f.ref)} meta={<State tone={TONE[f.level] || 'off'}>{named(f.level)}</State>}><div className="fu-shareacts">{levels.filter(l => l.id !== f.level).map(l => <Act key={l.id} onPress={() => relabel(f, l.id)}>{l.name}</Act>)}<Act icon="close" onPress={() => relabel(f, 'none')}>Take off</Act></div></Row>
        ))}
      </List>
    </PlacePage>
  );
}
