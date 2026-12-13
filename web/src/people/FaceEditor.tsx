// A person's or a group's faces, to put right by hand (ADR-091): pick faces (or Select all / Select none) and take
// them away; below, faces to add, from lookalikes or another person's or group's faces by name. The "How alike"
// slider moves live: lookalikes below it hide, and the faces Fusion matched below it show as ones it would drop;
// "Match everything at this" keeps it and matches every face again. Nothing is read off a face but whose it is.
import {useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Slider} from '@react-spectrum/s2/Slider';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, put, qs, useApi} from '../api';
import {plural} from '../format';
import {navigate} from '../router';
import {ErrorNote, Loading, Section} from '../components/Page';

export interface EditablePrint {
  id: number;
  resource: string;
  image: string | null;
  person: string | null;
  how: string | null;
  score: number | null;
  group: number | null;
  good?: boolean;
  similarity?: number;
}

interface Settings {
  recognize: boolean;
  name_at: number;
  learn_at: number;
  group_at: number;
  rules?: number;
}

const pct = (s: number | null | undefined) => (s == null ? '' : `${Math.round(s * 100)}%`);
const bar = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});
const wall: React.CSSProperties = {display: 'flex', flexWrap: 'wrap', gap: 12};
const img: React.CSSProperties = {width: 112, height: 112, borderRadius: 8, objectFit: 'cover', background: 'var(--fu-fill)', display: 'block'};

async function act(fn: () => Promise<unknown>, said: string, undo: (() => Promise<unknown>) | null, reload: () => void) {
  try {
    await fn();
    reload();
    ToastQueue.positive(said, undo ? {
      timeout: 6000, actionLabel: 'Undo', shouldCloseOnAction: true,
      onAction: () => {
        undo().then(reload, (e: any) => ToastQueue.negative(e.message));
      }
    } : {timeout: 4000});
  } catch (e: any) {
    ToastQueue.negative(e.message);
  }
}

/** A face to pick: a press picks it or puts it back; its picture opens from the small link under it. */
function Pick({p, picked, onToggle, note, dim}: {p: EditablePrint; picked: boolean; onToggle: () => void; note: string; dim?: boolean}) {
  return (
    <div data-testid="face-pick" style={{display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 4, width: 120, opacity: dim ? 0.45 : 1}}>
      <button type="button" aria-pressed={picked} aria-label={`${picked ? 'Picked' : 'Pick'}: ${note}`} onClick={onToggle}
        style={{padding: 2, borderRadius: 10, cursor: 'pointer', background: 'none',
          border: picked ? '3px solid var(--fu-accent, #3b63fb)' : '3px solid transparent', position: 'relative'}}>
        {p.image ? <img src={p.image} alt="" style={img} loading="lazy" /> : <div style={img} />}
        {picked && <span aria-hidden style={{position: 'absolute', top: 6, right: 6, background: 'var(--fu-accent, #3b63fb)', color: 'white',
          borderRadius: 999, width: 22, height: 22, fontSize: 14, lineHeight: '22px'}}>✓</span>}
      </button>
      <span className="fu-muted" style={{fontSize: 12, textAlign: 'center'}}>{note}</span>
      <a href={`/resource/${p.resource}`} style={{fontSize: 12}} onClick={e => {
        e.preventDefault();
        navigate(`/resource/${p.resource}`);
      }}>Open picture</a>
    </div>
  );
}

/** Picking faces from a list: the picked ids, Select all, Select none. */
function usePicks(list: EditablePrint[]) {
  let [picked, setPicked] = useState<Set<number>>(new Set());
  let ids = new Set(list.map(p => p.id));
  let mine = [...picked].filter(id => ids.has(id));
  return {
    picked: mine,
    has: (id: number) => picked.has(id),
    toggle: (id: number) => setPicked(s => {
      let n = new Set(s);
      if (n.has(id)) {
        n.delete(id);
      } else {
        n.add(id);
      }
      return n;
    }),
    all: () => setPicked(new Set(list.map(p => p.id))),
    none: () => setPicked(new Set()),
  };
}

function PickBar({count, total, onAll, onNone, children}: {count: number; total: number; onAll: () => void; onNone: () => void; children?: React.ReactNode}) {
  return (
    <div className={bar}>
      <ActionButton size="S" onPress={onAll} isDisabled={!total || count === total}>Select all</ActionButton>
      <ActionButton size="S" onPress={onNone} isDisabled={!count}>Select none</ActionButton>
      <span className="fu-muted" style={{fontSize: 13}}>{count ? `${count} of ${total} picked` : `${plural(total, 'face')}`}</span>
      {children}
    </div>
  );
}

/** A person's faces (`person`) or a group of unnamed lookalikes (`group`), to take faces away from and add to. */
export function FaceEditor({person, group, onChanged}: {person?: string; group?: number; onChanged?: () => void}) {
  let q = person ? {person} : {group};
  let mine = useApi<{prints: EditablePrint[]; tagged?: {resource: string; title?: string | null; source: string}[]}>(`/api/faces/prints${qs({...q, limit: 500})}`);
  let settings = useApi<{settings: Settings}>('/api/faces/settings');
  let s = settings.data?.settings;
  let [bar_, setBar] = useState<number | null>(null);
  let at = bar_ ?? (s ? (person ? s.name_at : s.group_at) : 0.45);
  // lookalikes from a low bar once; the slider then only hides and shows them
  let alike = useApi<{suggestions: EditablePrint[]}>(`/api/faces/suggestions${qs({...q, min: 0.2, limit: 300})}`);
  let [find, setFind] = useState('');
  let [looking, setLooking] = useState('');
  let found = useApi<{prints: EditablePrint[]}>(looking ? `/api/faces/prints${qs({person: looking, limit: 300})}` : null);
  let faces = mine.data?.prints || [];
  let picks = usePicks(faces);
  let shown = useMemo(() => (alike.data?.suggestions || []).filter(p => (p.similarity ?? 0) >= at), [alike.data, at]);
  let more = looking ? (found.data?.prints || []).filter(p => !faces.some(f => f.id === p.id)) : shown;
  let adds = usePicks(more);
  let [busy, setBusy] = useState(false);
  let reload = () => {
    mine.reload();
    alike.reload();
    found.reload();
    picks.none();
    adds.none();
    onChanged?.();
  };
  let who = person ?? 'this group';
  let below = (p: EditablePrint) => !!person && p.how === 'matched' && p.score != null && p.score < at;
  let dropping = faces.filter(below).length;

  let takeAway = () => {
    let ids = picks.picked;
    if (person) {
      let named = faces.filter(f => ids.includes(f.id) && f.how === 'named').map(f => f.id);
      let matched = ids.filter(id => !named.includes(id));
      act(() => post('/api/faces/reject', {prints: ids, name: person}),
        `${plural(ids.length, 'face')} taken away from ${person}: never matched to them again`,
        () => post('/api/faces/unreject', {prints: ids, name: person}).then(async () => {
          if (named.length) {
            await post('/api/faces/name', {prints: named, name: person});
          }
          if (matched.length) {
            // Fusion's matches come back as they were made: matched again
            await post('/api/faces/rematch');
          }
        }), reload);
    } else {
      act(() => post('/api/faces/group', {prints: ids}), `${plural(ids.length, 'face')} taken out of this group`,
        () => post('/api/faces/group', {prints: ids, group}), reload);
    }
  };
  let add = () => {
    let ids = adds.picked;
    let before = more.filter(p => ids.includes(p.id));
    let undo = async () => {
      for (let p of before) {
        if (p.person && p.how === 'named') {
          await post('/api/faces/name', {prints: [p.id], name: p.person});
        } else if (p.group != null) {
          await post('/api/faces/group', {prints: [p.id], group: p.group});
        } else {
          await post('/api/faces/unname', {prints: [p.id]});
        }
      }
    };
    act(() => person ? post('/api/faces/name', {prints: ids, name: person}) : post('/api/faces/group', {prints: ids, group}),
      `${plural(ids.length, 'face')} added to ${who}`, undo, reload);
  };
  let useBar = async () => {
    if (!s) {
      return;
    }
    setBusy(true);
    try {
      await put('/api/faces/settings', person
        ? {name_at: at, learn_at: Math.max(s.learn_at, at)}
        : {group_at: at});
      let r = await post(person ? '/api/faces/rematch' : '/api/faces/regroup');
      ToastQueue.positive(person
        ? `Every face matched again at ${pct(at)}: ${plural(r.changed ?? 0, 'face')} changed`
        : `Grouped again at ${pct(at)}: ${plural(r.groups ?? 0, 'group')}`, {timeout: 6000});
      settings.reload();
      setBar(null);
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };

  if (mine.error) {
    return <ErrorNote error={mine.error} onRetry={mine.reload} />;
  }
  if (!mine.data) {
    return <Loading />;
  }
  let saved = s ? (person ? s.name_at : s.group_at) : at;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 24})}>
      <Section title={person ? `${person}'s faces` : 'Faces in this group'}
        description={person ? 'Pick the faces that aren\'t them and take them away: they are never matched to them again. A "?" is a face Fusion matched; the rest you named.' : 'Pick the faces that aren\'t the same person and take them out of the group.'}>
        <PickBar count={picks.picked.length} total={faces.length} onAll={picks.all} onNone={picks.none}>
          <Button size="S" variant="negative" fillStyle="outline" isDisabled={!picks.picked.length} onPress={takeAway}>
            <Text>{person ? `Not ${person}` : 'Take out of group'}{picks.picked.length ? ` (${picks.picked.length})` : ''}</Text>
          </Button>
        </PickBar>
        {!faces.length && <p className="fu-muted">No faces yet.</p>}
        <div style={{...wall, marginTop: 12}}>
          {faces.map(p => (
            <Pick key={p.id} p={p} picked={picks.has(p.id)} onToggle={() => picks.toggle(p.id)} dim={below(p)}
              note={p.how === 'named' ? 'Named by you' : p.how === 'matched' ? `Matched ? ${pct(p.score)}${below(p) ? ', below the bar' : ''}` : p.good === false ? 'Too rough to match' : 'Unnamed'} />
          ))}
        </div>
        {!!mine.data.tagged?.length && (
          <p className="fu-muted" style={{marginTop: 12}}>
            Also tagged in {plural(mine.data.tagged.length, 'picture')} by their own metadata (an XMP sidecar or Google Takeout).
          </p>
        )}
      </Section>

      <Section title="Add faces" description={looking ? `${looking}'s faces: pick the ones that are ${who} and add them.` : `Faces that look like ${who}, at least as alike as the bar. Pick the ones that are, and add them.`}>
        <div className={style({display: 'flex', gap: 24, flexWrap: 'wrap', alignItems: 'end'})}>
          <Slider label="How alike" minValue={0.2} maxValue={0.9} step={0.01} value={at} onChange={setBar}
            formatOptions={{style: 'percent'}} styles={style({width: 280})} />
          {person && Math.abs(at - saved) > 0.001 && (
            <Button size="S" variant="secondary" isPending={busy} onPress={useBar}>
              <Text>Match everything at {pct(at)}</Text>
            </Button>
          )}
          {!person && Math.abs(at - saved) > 0.001 && (
            <Button size="S" variant="secondary" isPending={busy} onPress={useBar}>
              <Text>Group everything at {pct(at)}</Text>
            </Button>
          )}
          <SearchField label="Or faces of" placeholder="A person's name" value={find} onChange={setFind}
            onSubmit={v => setLooking(v.trim())} onClear={() => setLooking('')} styles={style({width: 240})} />
        </div>
        {person && dropping > 0 && (
          <p className="fu-muted" style={{marginTop: 8}}>
            At {pct(at)}, {plural(dropping, 'face')} Fusion matched to {person} would no longer be theirs (shown faded above).
          </p>
        )}
        <div style={{marginTop: 12}}>
          <PickBar count={adds.picked.length} total={more.length} onAll={adds.all} onNone={adds.none}>
            <Button size="S" variant="accent" isDisabled={!adds.picked.length} onPress={add}>
              <Text>Add to {who}{adds.picked.length ? ` (${adds.picked.length})` : ''}</Text>
            </Button>
          </PickBar>
        </div>
        <ErrorNote error={looking ? found.error : alike.error} onRetry={looking ? found.reload : alike.reload} />
        {(looking ? !found.data && !found.error : !alike.data && !alike.error) && <Loading />}
        {!more.length && (looking ? found.data : alike.data) && (
          <p className="fu-muted">{looking ? `No faces of ${looking} to add.` : `No other face is at least ${pct(at)} alike. Move the bar down to see more.`}</p>
        )}
        <div style={{...wall, marginTop: 12}}>
          {more.map(p => (
            <Pick key={p.id} p={p} picked={adds.has(p.id)} onToggle={() => adds.toggle(p.id)}
              note={`${p.person ? (p.how === 'named' ? p.person : `Taken for ${p.person}`) : 'Nobody yet'}${p.similarity != null ? `, ${pct(p.similarity)} alike` : ''}`} />
          ))}
        </div>
      </Section>
    </div>
  );
}
