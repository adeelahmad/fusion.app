// /people - People: who waits for a name, then everyone Fusion knows, by voice, face or name in the text, each with a
// card of what it knows about them. The full table, with merging several at once, is /people?view=table.
import {ReactNode, useEffect, useMemo, useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {del, post, qs, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {FieldsPanel} from '../fields/fields';
import {clock, date, duration, plural} from '../format';
import {HomeOf} from '../pages/HomesPage';
import {KindOf} from '../pages/KindsPage';
import {MergeDialog, RenameDialog} from '../pages/PeoplePage';
import {Act, CardHead, Facts, Fold, List, PlacePage, Row, usePicked} from '../place/parts';
import {setParams, useLocation} from '../router';
import {Waiting} from '../review/ReviewPage';
import {go} from '../shell/Shell';
import type {Dossier} from '../thing/ThingPage';
import {readProfile} from '../thing/Profile';
import {countsChanged} from '../shell/counts';
import {FaceEditor} from './FaceEditor';
import {FamilyPart} from './Family';
import {PapersLine} from './Papers';
import {HowKnown, PersonRank, rankText, usePeopleGraph} from './PeopleGraph';
import {VoiceSuggestions} from './Suggestions';

interface Voice {id: number; name: string; auto: number; speakers: number; files: number; minutes: number}
export interface Someone {
  key: string; name: string; href: string;
  voice?: Voice; faces?: {n: number; image: string | null}; text?: {id: number; mentions: number; files: number};
}

const hrefOf = (name: string) => `/people/${encodeURIComponent(name)}`;

/** Everyone, however Fusion knows them, as one list: a voice, a face and a name in the text that are one person are one. */
export function useEveryone() {
  let voices = useApi<{voices: Voice[]; unnamed?: {speakers: number; minutes: number}}>('/api/voices');
  let faces = useApi<{people: any[]}>('/api/faces');
  let names = useApi<{nodes: any[]}>('/api/graph?types=Person&limit=500');
  useEffect(() => {
    let again = () => {
      voices.reload();
      faces.reload();
      names.reload();
      countsChanged();
    };
    window.addEventListener('fusion:voices', again);
    return () => window.removeEventListener('fusion:voices', again);
  }, [voices.reload, faces.reload, names.reload]);
  let brief = voices.data?.unnamed;
  let people = useMemo(() => {
    let all = new Map<string, Someone>();
    for (let v of voices.data?.voices || []) {
      all.set(v.name, {key: `v${v.id}`, name: v.name, href: hrefOf(v.name), voice: v});
    }
    for (let f of faces.data?.people || []) {
      let one: Someone = all.get(f.name) || {key: `f${f.name}`, name: f.name, href: hrefOf(f.name)};
      all.set(f.name, {...one, faces: {n: f.pictures ?? f.faces ?? 0, image: f.cover?.image ?? null}});
    }
    for (let e of names.data?.nodes || []) {
      if (e.type !== 'Person' || e.id.startsWith('v') && !e.entity_id) {
        continue;
      }
      let one: Someone = all.get(e.name) || {key: e.id, name: e.name, href: `/graph/node/${e.id}`};
      all.set(e.name, {...one, text: e.mentions ? {id: e.entity_id, mentions: e.mentions, files: e.recs} : one.text});
    }
    return [...all.values()];
  }, [voices.data, faces.data, names.data]);
  return {people, brief, loading: voices.loading && !voices.data, error: voices.error, reload: () => {
    voices.reload();
    faces.reload();
    names.reload();
  }};
}

export function Disc({name, image}: {name: string; image?: string | null}) {
  let [gone, setGone] = useState(false);
  return image && !gone ? <img className="fu-rowdisc" src={image} alt="" loading="lazy" onError={() => setGone(true)} />
    : <span className="fu-rowdisc" aria-hidden>{name.startsWith('Unknown') ? '?' : name.slice(0, 1).toUpperCase()}</span>;
}

const known = (p: Someone) => [p.voice && 'voice', p.faces && (p.faces.n ? plural(p.faces.n, 'picture') : 'face'), p.text && 'name in text'].filter(Boolean).join(', ').replace(/^./, c => c.toUpperCase());
const heard = (p: Someone) => (p.voice ? `${p.voice.minutes < 1 ? 'Under 1' : Math.round(p.voice.minutes)} min in ${p.voice.files}` : p.text ? `Talked about in ${p.text.files}` : '');

function Links({items}: {items: {href: string; label: ReactNode; key?: string}[]}) {
  return <ul className="fu-plainlist">{items.map((i, n) => <li key={i.key || n}><a href={i.href} onClick={e => go(e, i.href)}>{i.label}</a></li>)}</ul>;
}

interface VoiceRule {collection: number; name: string; action: string; scope: string; voice_names: string[]}
const ruleWords = (r: VoiceRule) => `${r.action === 'skip' ? (r.scope === 'file' ? 'Their recordings aren’t transcribed' : 'Their parts are left out') : (r.scope === 'file' ? 'Their recordings are transcribed' : 'Their parts are transcribed')}, by `;

function PersonCard({p, onRename, onMerge, onForget}: {p: Someone; onRename: () => void; onMerge: () => void; onForget: () => void}) {
  let v = p.voice;
  let node = v ? `v${v.id}` : p.text ? `e${p.text.id}` : null;
  let me = useApi<any>(v ? `/api/people/${encodeURIComponent(p.name)}` : null);
  let d = useApi<Dossier>(node ? `/api/graph/node/${node}/dossier?per=5&qper=3` : null);
  let files = useApi<{total: number; items: any[]}>(v ? `/api/people/${encodeURIComponent(p.name)}/resources${qs({limit: 8})}` : null);  // (files are put with a voice: a name only in text has none)
  let rules = useApi<{rules: VoiceRule[]}>(v ? '/api/voice-rules' : null);
  let mine = (rules.data?.rules || []).filter(r => r.voice_names.includes(p.name));
  let graph = usePeopleGraph();
  let g = graph.byName.get(p.name);
  let profile = readProfile(d.data?.entity || undefined);
  let about = [v && `Heard in ${plural(v.files, 'recording')} for ${duration(v.minutes * 60)}`, p.faces?.n && `seen in ${plural(p.faces.n, 'picture')}`, p.text && `talked about in ${plural(p.text.files, 'file')}`].filter(Boolean).join(', ');
  let together: any[] = me.data?.together || [];
  let topics = (d.data?.connections || []).flatMap(c => c.items).filter(i => i.type !== 'Person' && !i.hidden).slice(0, 10);
  let where: any[] = me.data?.recordings || [];
  let store = 'people.open';
  let first = ['who', 'with'];
  let also = (d.data?.aliases || []).map(a => a.alias).filter(a => a !== p.name).slice(0, 3);
  return (
    <>
      <CardHead type="Person" title={p.name} meta={[`${known(p)}`, also.length ? `also called ${also.join(', ')}` : ''].filter(Boolean).join('. ')}>
        <Act main icon="go" href={p.href}>Open</Act>
        <Act icon="assistant" href={`/ask${qs({q: `What do you know about ${p.name}?`})}`}>Ask about them</Act>
        {v && <Act icon="people" onPress={onRename}>{v.auto ? 'Name them' : 'Rename'}</Act>}
        {v && <Act icon="people" onPress={onMerge}>Merge</Act>}
        {v && <Act icon="close" onPress={onForget}>Forget the voice</Act>}
      </CardHead>
      <div className="fu-personabout"><Disc name={p.name} image={p.faces?.image} /><p>{about}{about ? '.' : ''}</p></div>
      {v && !v.auto && <div className="fu-personhome"><PapersLine name={p.name} /><FamilyPart name={p.name} /></div>}
      <div className="fu-folds">
        <Fold store={store} first={first} id="who" title="Who they are" note={g?.cluster?.name}>{() => (
          <>
            {profile ? <p>{profile.text.replace(/\s*\[\d+\]/g, '')}</p> : d.data?.said.length ? <ul className="fu-placesteps">{d.data.said.slice(0, 4).map((s, i) => <li key={i}>{s.text}</li>)}</ul>
              : <p className="fu-muted">Nothing written about them yet. Open their page to have a profile written from what is said.</p>}
          </>)}</Fold>
        {!!v && <Fold store={store} first={first} id="with" title="Talks with" note={together.slice(0, 2).map(t => t.name).join(', ')}>{() => (together.length
          ? <ul className="fu-plainlist">{together.slice(0, 6).map(t => <li key={t.name}><a href={hrefOf(t.name)} onClick={e => go(e, hrefOf(t.name))}>{`${t.name}, ${plural(t.recordings, 'recording')} together`}</a></li>)}</ul>
          : <p className="fu-muted">Alone in every recording so far.</p>)}</Fold>}
        {topics.length > 0 && <Fold store={store} first={first} id="about" title="Talks about" note={topics.length}>{() => (
          <div className="fu-detnames">{topics.map(t => <a key={t.node} href={`/datasets/topic/${encodeURIComponent(t.node)}`} onClick={e => go(e, `/datasets/topic/${encodeURIComponent(t.node)}`)}>{t.name}</a>)}</div>)}</Fold>}
        {where.length > 0 && <Fold store={store} first={first} id="where" title="Where they speak" note={plural(where.length, 'recording')}>{() => (
          <Links items={where.slice(0, 8).map(r => ({key: String(r.id), href: `/file/${r.id}`, label: `${r.name.replace(/\.[^.]+$/, '')}, ${clock(r.seconds)}`}))} />)}</Fold>}
        {!!v && <Fold store={store} first={first} id="voice" title="Voice" note={plural(v.speakers, 'clip')}>{() => (
          <><Facts rows={[['Talks', me.data ? `${Math.round(me.data.stats.talk_share)}% of the time where they are` : ''], ['Lines', me.data?.stats.lines?.toLocaleString()], ['First heard', me.data?.stats.first ? date(me.data.stats.first) : ''], ['Last heard', me.data?.stats.last ? date(me.data.stats.last) : '']]} />
            <VoiceSuggestions name={p.name} onChange={me.reload} /></>)}</Fold>}
        <Fold store={store} first={first} id="faces" title="Faces" note={p.faces ? plural(p.faces.n, 'picture') : 'None yet'}>{() => (p.faces ? <FaceEditor person={p.name} onChanged={() => {}} /> : <p className="fu-muted">No face has their name. Faces are found once you turn on finding people in <a href="/faces" onClick={e => go(e, '/faces')}>Faces</a>.</p>)}</Fold>
        {!!g && <Fold store={store} first={first} id="links" title="Connections" note={g.links ? `Rank ${rankText(g)}` : 'Not linked'}>{() => <><PersonRank name={p.name} /><HowKnown name={p.name} /></>}</Fold>}
        {mine.length > 0 && <Fold store={store} first={first} id="rules" title="Voice rules" note={mine.length}>{() => (
          <ul className="fu-plainlist">{mine.map(r => <li key={r.collection}>{ruleWords(r)}<a href={`/collections/${r.collection}`} onClick={e => go(e, `/collections/${r.collection}`)}>{r.name}</a></li>)}</ul>)}</Fold>}
        {!!d.data?.quotes.items.length && <Fold store={store} first={first} id="words" title="What is said about them" note={d.data.counts.quotes}>{() => <ul className="fu-placesteps">{d.data!.quotes.items.map(q => <li key={q.id}>{`“${q.quote}” `}<a href={`/file/${q.media_id}?t=${Math.floor(q.t || 0)}`} onClick={e => go(e, `/file/${q.media_id}?t=${Math.floor(q.t || 0)}`)}>{q.title}</a></li>)}</ul>}</Fold>}
        {!!files.data?.total && <Fold store={store} first={first} id="files" title="Files about them" note={files.data.total}>{() => <Links items={files.data!.items.map((r: any) => ({key: r.ref, href: `/resource/${r.ref}`, label: r.title || r.name || r.ref}))} />}</Fold>}
        {node && <Fold store={store} first={first} id="fields" title="Your fields">{() => <FieldsPanel target={node!} />}</Fold>}
        {node && <Fold store={store} first={first} id="home" title="Home and kind">{() => <div className="fu-personhome"><HomeOf target={node!} /><KindOf target={node!} name={p.name} /></div>}</Fold>}
      </div>
    </>
  );
}

/** Which other person this one is, then the merge itself (which name to keep). */
function PickMerge({p, people, onDone}: {p: Someone; people: Someone[]; onDone: () => void}) {
  let [other, setOther] = useState<Voice | null>(null);
  let voices = people.filter(x => x.voice && x.name !== p.name);
  if (other) {
    return <MergeDialog people={[p.voice!, other]} onDone={onDone} />;
  }
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">{`Who else is ${p.name}?`}</Heading>
          <Content>
            <ComboBox label="The other name" autoFocus menuTrigger="focus" styles={style({width: 'full'})} description="The two become one person. You pick which name to keep next, and you can undo it."
              onSelectionChange={k => setOther(voices.find(x => x.voice!.id === Number(k))?.voice || null)}>
              {voices.map(x => <ComboBoxItem key={x.key} id={x.voice!.id}>{x.name}</ComboBoxItem>)}
            </ComboBox>
          </Content>
          <ButtonGroup><Button variant="secondary" onPress={close}>Cancel</Button></ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

type Show = 'all' | 'unnamed' | 'voices' | 'faces' | 'text';
const SHOW: Record<Show, {title: string; lead?: string; is: (p: Someone) => boolean; none: string}> = {
  all: {title: 'Everyone', is: p => !p.voice?.auto, none: 'Nobody yet. People show up as recordings are written down, pictures are looked at and email comes in.'},
  unnamed: {title: 'To name', lead: 'Voices heard more than once that have no name yet. Name one and every recording they are in says so.', is: p => !!p.voice?.auto, none: 'Every voice has a name.'},
  voices: {title: 'Voices', lead: 'People Fusion knows by how they sound.', is: p => !!p.voice && !p.voice.auto, none: 'No voices yet.'},
  faces: {title: 'Faces', is: p => !!p.faces, none: 'No faces yet.'},
  text: {title: 'Names in text', lead: 'People talked or written about.', is: p => !!p.text, none: 'No names yet.'}
};
const SORTS: Record<string, [string, (a: Someone, b: Someone) => number]> = {
  heard: ['Most heard first', (a, b) => (b.voice?.minutes || 0) - (a.voice?.minutes || 0) || (b.text?.mentions || 0) - (a.text?.mentions || 0)],
  name: ['By name', (a, b) => a.name.localeCompare(b.name)],
  rank: ['Most linked first', () => 0],
  group: ['By group', () => 0],
  files: ['In most files first', (a, b) => (b.voice?.files || b.text?.files || 0) - (a.voice?.files || a.text?.files || 0)]
};

export default function PeoplePlace() {
  let {params} = useLocation();
  let show = (params.get('show') || 'all') as Show;
  let about = SHOW[show] || SHOW.all;
  let sort = SORTS[params.get('sort') || 'heard'] ? params.get('sort') || 'heard' : 'heard';
  let {people, brief, loading, error, reload} = useEveryone();
  let [q, setQ] = useState('');
  let [most, setMost] = useState(60);
  let graph = usePeopleGraph();
  let group = params.get('group') || '';
  let groupOf = (p: Someone) => graph.byName.get(p.name)?.cluster;
  let place = (p: Someone) => {
    let g = graph.byName.get(p.name);
    return g?.links ? g.place : Infinity;
  };
  let sorted: Record<string, (a: Someone, b: Someone) => number> = {
    rank: (a, b) => (place(a) === place(b) ? a.name.localeCompare(b.name) : place(a) - place(b)),
    group: (a, b) => (groupOf(a)?.name || '\uffff').localeCompare(groupOf(b)?.name || '\uffff') || a.name.localeCompare(b.name)
  };
  let rows = people.filter(about.is).filter(p => p.name.toLowerCase().includes(q.trim().toLowerCase()))
    .filter(p => !group || String(groupOf(p)?.id) === group).sort(sorted[sort] || SORTS[sort][1]);
  let picked = usePicked(rows, p => p.key);
  let [dialog, setDialog] = useState<{what: 'rename' | 'merge' | 'forget'; p: Someone} | null>(null);
  useEffect(() => {
    picked.clear();
    setMost(60);
  }, [show]);
  let p = picked.current;
  return (
    <PlacePage title={about.title} lead={about.lead} about={p?.name} onClose={picked.clear}
      details={p ? <PersonCard key={p.key} p={p} onRename={() => setDialog({what: 'rename', p})} onMerge={() => setDialog({what: 'merge', p})} onForget={() => setDialog({what: 'forget', p})} /> : null}
      actions={<>
        <Act onPress={() => post('/api/voices/regroup').then(r => {
          ToastQueue.positive(`Grouped again: ${r.linked ?? 0} matched, ${r.new ?? 0} new`, {timeout: 5000});
          reload();
        }, e => ToastQueue.negative(e.message))}>Group voices again</Act>
        <Act href="/people?view=table">Show as a table</Act></>}>
      {show === 'all' && <Waiting part="names" title="Who are these?" onAnswered={reload} />}
      <ErrorNote error={error} onRetry={reload} />
      <div className="fu-peoplebar">
        <SearchField aria-label="Find a person" placeholder="Find a person" value={q} onChange={setQ} styles={style({width: 'full'})} />
        <span className="fu-libsort"><label>Order<select value={sort} onChange={e => setParams({sort: e.target.value === 'heard' ? null : e.target.value}, {replace: true})}>
          {Object.entries(SORTS).map(([k, [l]]) => <option key={k} value={k}>{l}</option>)}</select></label>
          {!!graph.data?.clusters.length && <label>Group<select value={group} onChange={e => setParams({group: e.target.value || null}, {replace: true})}>
            <option value="">Everyone</option>{graph.data.clusters.map(c => <option key={c.id} value={c.id}>{`${c.name} (${c.size})`}</option>)}</select></label>}</span>
      </div>
      {loading && <Loading label="Reading your people" />}
      {!loading && (
        <List empty={rows.length ? undefined : <p>{q.trim() ? `Nobody is called “${q.trim()}”.` : about.none}</p>}>
          {rows.slice(0, most).map(p => <Row key={p.key} lead={<Disc name={p.name} image={p.faces?.image} />} title={p.name} meta={known(p)} end={heard(p)} current={picked.is(p)} onPick={() => picked.pick(p)} />)}
        </List>
      )}
      {rows.length > most && <div><Act onPress={() => setMost(most + 100)}>{`Show more (${rows.length - most} left)`}</Act></div>}
      {(show === 'all' || show === 'unnamed') && !!brief?.speakers && <p className="fu-muted">{`${plural(brief.speakers, 'more voice')} spoke too briefly to group.`}</p>}
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog?.what === 'rename' ? <RenameDialog name={dialog.p.name} onDone={reload} />
          : dialog?.what === 'merge' ? <PickMerge p={dialog.p} people={people} onDone={reload} />
            : dialog?.what === 'forget' ? (
              <AlertDialog variant="destructive" title={`Forget ${dialog.p.name}’s voice?`} primaryActionLabel="Forget it" cancelLabel="Keep it"
                onPrimaryAction={() => del(`/api/voices/${encodeURIComponent(dialog!.p.name)}`).then(() => {
                  ToastQueue.neutral(`Forgot ${dialog!.p.name}’s voice. Their recordings stay.`, {timeout: 4000});
                  picked.clear();
                  reload();
                }, e => ToastQueue.negative(e.message))}>
                Their lines lose the name and Fusion no longer knows this voice when it hears it. The recordings and transcripts stay.
              </AlertDialog>
            ) : null}
      </DialogContainer>
    </PlacePage>
  );
}
