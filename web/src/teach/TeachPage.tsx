// /teach - Teach: a pair to judge right here, what Fusion learned from your answers (before and now), and your datasets,
// each with a card: what to check, where it came from, whether there's enough to train on, and what was made with it.
import {ReactNode, useEffect, useRef, useState} from 'react';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, qs, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {decideRows, type Stats} from '../datasets/Examples';
import {Answer, ExampleCard, Masked} from '../datasets/Example';
import type {BuiltinDataset, DatasetSummary, ExportInfo, RowInfo, VersionInfo} from '../datasets/model';
import {FIRST_FLOW} from '../datasets/model';
import {readable} from '../datasets/readable';
import {download} from '../download';
import {useEvents} from '../events';
import {date, plural} from '../format';
import {NewDatasetDialog} from '../pages/DatasetsPage';
import {Loop, Overview, STATE} from '../pages/LearningPage';
import {fetchPairs, Kind, Pair, pickMore, QUESTION, send, Side, Status} from '../pages/SamePage';
import {Act, CardHead, Facts, Fold, List, PlacePage, Row, State, usePicked} from '../place/parts';
import {countsChanged} from '../shell/counts';
import {Line} from '../shell/icons';
import {go} from '../shell/Shell';
import '../datasets/datasets.css';
import './teach.css';

const enc = encodeURIComponent;
const TEACHES: Record<string, string> = {
  face: 'Every answer teaches Fusion to know faces better.',
  voice: 'Every answer teaches Fusion to know voices better.',
  picture: 'Every answer teaches Fusion which pictures belong together.',
  passage: 'Every answer teaches search by meaning.'
};
const link = (href: string, text: ReactNode) => <a className="fu-link" href={href} onClick={e => go(e, href)}>{text}</a>;

// ------------------------------------------------------------------------------------------ judge

function Look({side, n, kind, playing, onPlay}: {side: Side; n: number; kind: Kind; playing: boolean; onPlay: () => void}) {
  if (kind === 'voice') {
    return <button type="button" className="fu-judgeside fu-judgeplay" onClick={onPlay} aria-label={playing ? `Stop voice ${n}` : `Play voice ${n}`}><Line name={playing ? 'pause' : 'play'} size={36} /><span>{`Voice ${n}`}</span></button>;
  }
  if (kind === 'passage') {
    return <blockquote className="fu-judgeside fu-judgetext">{side.text}</blockquote>;
  }
  return side.image ? <img className="fu-judgeside" src={side.image} alt={kind === 'face' ? `Face ${n}` : `Picture ${n}`} /> : <div className="fu-judgeside">No picture</div>;
}

/** One pair at a time, answered in place. The kind with pairs waiting comes first. */
function Judge() {
  let status = useApi<Status>('/api/same');
  let kinds = status.data?.kinds || [];
  let kind = (kinds.find(k => k.answers.waiting > 0) || kinds.find(k => k.prints > 1))?.kind;
  let waiting = kinds.find(k => k.kind === kind)?.answers.waiting || 0;
  let [queue, setQueue] = useState<Pair[] | null>(null);
  let [done, setDone] = useState(0);
  let [playing, setPlaying] = useState(0);
  let [busy, setBusy] = useState(false);
  let audio = useRef<HTMLAudioElement | null>(null);
  let fill = () => kind && fetchPairs(kind).then(setQueue, () => setQueue([]));
  useEffect(() => {
    fill();
  }, [kind]);
  useEffect(() => () => audio.current?.pause(), []);
  if (!kind || !queue) {
    return null;
  }
  let pair = queue[0];
  let play = (n: 1 | 2) => {
    let side = n === 1 ? pair.a : pair.b;
    let a = audio.current ||= new Audio();
    a.pause();
    if (playing === n || !side.audio) {
      return setPlaying(0);
    }
    a.src = `${side.audio}#t=${side.t0 ?? 0},${side.t1 ?? (side.t0 ?? 0) + 8}`;
    a.ontimeupdate = () => side.t1 !== undefined && a.currentTime >= side.t1 && a.pause();
    a.onpause = a.onended = () => setPlaying(p => (p === n ? 0 : p));
    setPlaying(n);
    a.play().catch(e => {
      setPlaying(0);
      ToastQueue.negative(`Can't play it: ${e.message}`);
    });
  };
  let answer = async (said: 'same' | 'not_same' | 'skip') => {
    audio.current?.pause();
    setBusy(true);
    try {
      await send(pair.kind, pair.id, said);
      setDone(d => d + 1);
      setQueue(q => (q || []).slice(1));
      countsChanged();
      if (queue.length === 1) {
        await fill();
      }
    } catch (e: any) {
      ToastQueue.negative(`Your answer wasn't saved: ${e.message}`);
    } finally {
      setBusy(false);
    }
  };
  let more = async () => {
    setBusy(true);
    try {
      await pickMore(kind!);
      await fill();
      status.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="fu-judge" aria-label="Judge a pair">
      <header><h2>{pair ? pair.question || QUESTION[kind] : 'Nothing to judge now'}</h2>
        {pair && <span>{`${done + 1} of ${Math.max(waiting, done + queue.length)}`}</span>}</header>
      {pair ? (
        <>
          <div className="fu-judgepair">
            <Look side={pair.a} n={1} kind={kind} playing={playing === 1} onPlay={() => play(1)} />
            <Look side={pair.b} n={2} kind={kind} playing={playing === 2} onPlay={() => play(2)} />
          </div>
          <div className="fu-judgeacts">
            <Act main disabled={busy} onPress={() => answer('same')}>Same</Act>
            <Act disabled={busy} onPress={() => answer('not_same')}>Not the same</Act>
            <Act disabled={busy} onPress={() => answer('skip')}>Skip</Act>
          </div>
          <p>{TEACHES[kind]} {link(`/same?kind=${kind}`, 'Judge with the keyboard')}</p>
        </>
      ) : (
        <>
          <p>{done ? `${plural(done, 'answer')} saved. ` : ''}Fusion can pick more pairs, the ones it is least sure about first.</p>
          <div className="fu-judgeacts"><Act disabled={busy} onPress={more}>{busy ? 'Picking' : 'Pick 20 pairs'}</Act></div>
        </>
      )}
    </section>
  );
}

// ------------------------------------------------------------------------------------------ what it learned

const KNOWS: Record<string, string> = {face: 'Knowing faces', voice: 'Knowing voices', picture: 'Knowing pictures', agent: 'Your agent', speech: 'Writing down your speech', cheap: 'The cheap model', rank: 'Finding the right passage'};
const share = (x: number) => Math.round(Math.max(0, Math.min(1, x)) * 100);

function Bars({before, now, waits}: {before: number | null; now: number | null; waits: boolean}) {
  if (before == null && now == null) {
    return null;
  }
  let bar = (n: number, main: boolean, label: string) => (
    <div className="fu-gauge" data-main={main || undefined}><span aria-hidden><i style={{width: `${share(n)}%`}} /></span><b><span className="fu-sr-only">{`${label} `}</span>{`${share(n)}%`}</b></div>
  );
  return <div className="fu-gauges">{before != null && bar(before, now == null, now == null ? 'Now' : 'Before')}{now != null && bar(now, true, waits ? 'The new one' : 'Now')}</div>;
}

function Learned({l, reload}: {l: Loop; reload: () => void}) {
  let [busy, setBusy] = useState(false);
  let last = l.last;
  let waits = l.waiting !== null;
  // before: what was in use when the last model was trained; now: what's in use, or the better one that waits for an OK
  let now = waits ? last?.candidate_score ?? null : l.in_use ? l.in_use_score : null;
  let before = waits ? l.in_use_score : l.in_use ? last?.base_score ?? null : l.in_use_score;
  let act = async (what: 'switch' | 'keep') => {
    setBusy(true);
    try {
      await post(`/api/learning/runs/${l.waiting}/${what}`);
      ToastQueue.positive(what === 'switch' ? `${l.title}: the new one is in use` : `${l.title}: what was in use stays`, {timeout: 5000});
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Row title={KNOWS[l.kind] || l.title} href="/learning" end={<Bars before={before} now={now} waits={waits} />}
      meta={<>{l.corrections ? `${plural(l.corrections, 'answer')} from you` : 'No answers yet'}{last && !waits ? `. ${STATE[last.state] || last.state}` : l.next && !waits ? `. Learns ${l.next}` : ''}</>}>
      {waits && <div className="fu-learnask"><State tone="wait">Better: waiting for your OK</State><Act main disabled={busy} onPress={() => act('switch')}>Use it</Act><Act disabled={busy} onPress={() => act('keep')}>Keep the old</Act></div>}
    </Row>
  );
}

// ------------------------------------------------------------------------------------------ a dataset's card

const ENOUGH = 50;
const store = 'dataset.open';
const first = ['check', 'ready'];

function DatasetCard({slug, onChanged}: {slug: string; onChanged: () => void}) {
  let one = useApi<{dataset: DatasetSummary & {versions: VersionInfo[]}}>(`/api/datasets/${enc(slug)}`);
  let d = one.data?.dataset;
  let v = d && (d.versions.find(x => x.state !== 'frozen') || d.versions[0]);
  let base = v ? `/api/datasets/${enc(slug)}/versions/${v.version}` : null;
  let c = v?.counts;
  let rows = useApi<{rows: RowInfo[]}>(base && `${base}/rows${qs({state: c?.review ? 'review' : 'kept', limit: 3})}`);
  let stats = useApi<{stats: Stats}>(base && `${base}/stats`);
  let info = useApi<{version: VersionInfo}>(base);
  let [busy, setBusy] = useState(false);
  if (!d) {
    return one.loading ? <Loading /> : <ErrorNote error={one.error} onRetry={one.reload} />;
  }
  let href = `/datasets/${enc(d.slug)}`;
  let changed = () => {
    one.reload();
    rows.reload();
    onChanged();
  };
  let ask = c?.review ? rows.data?.rows.find(r => r.state === 'review') : undefined;
  let decide = async (r: RowInfo, keep: boolean) => {
    setBusy(true);
    try {
      await decideRows(d.slug, v!.version, [r.digest], keep);
      changed();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let s = stats.data?.stats;
  let exports: ExportInfo[] = info.data?.version.exports || [];
  let test = c?.splits.test || 0;
  let pairs = d.task === 'pair-classification';
  let made = Object.entries(s?.made || {}) as [string, number][];
  const MADE: Record<string, string> = {flow: 'A workflow', build: 'Made for you', hand: 'Written by you', import: 'From a file'};
  return (
    <>
      <CardHead type="Dataset" title={d.title || d.slug} meta={d.description}>
        <Act main icon="teach" href={pairs ? '/learning' : '/datasets/tune'}>Train a model</Act>
        <Act icon="doc" href={href}>Read the examples</Act>
        <Act icon="add" href={`${href}?tab=more`}>Make more</Act>
        {!!c?.kept && <Act icon="share" onPress={() => download(`${base}/jsonl?state=kept`, `${d!.slug}-v${v!.version}.jsonl`)}>Download</Act>}
      </CardHead>
      <div className="fu-folds">
        {!!c?.review && <Fold store={store} first={first} id="check" title="To check" note={c.review}>{() => (ask
          ? <ExampleCard key={ask.digest} slug={d!.slug} r={ask} draft={v!.state !== 'frozen'} busy={busy} onDecide={decide} onSaved={changed} /> : <Loading />)}</Fold>}
        <Fold store={store} first={first} id="ready" title="Ready to train" note={c ? `${Math.min(c.kept, ENOUGH)} of ${ENOUGH} examples` : 'Empty'}>{() => <p>{!c?.kept ? 'Nothing is kept yet.'
          : c.kept < ENOUGH ? `You can train with ${c.kept}, but ${ENOUGH} gives a much better model.` : `${plural(c.kept, 'example')} kept: enough to train a small model.`}</p>}</Fold>
        {!c?.review && !!rows.data?.rows.length && <Fold store={store} first={first} id="examples" title="Examples" note={c?.kept.toLocaleString()}>{() => (
          <div className="fu-dspeek">{rows.data!.rows.map(r => <div key={r.digest}><b><Masked text={r.input} /></b><Answer r={readable(r.output)} /></div>)}{link(href, 'All of them')}</div>)}</Fold>}
        {made.length > 0 && <Fold store={store} first={first} id="from" title="Where it came from" note={made.length === 1 ? MADE[made[0][0]] : plural(made.length, 'way')}>{() => <Facts rows={made.map(([k, n]): [string, ReactNode] => [MADE[k] || k, plural(n, 'example')])} />}</Fold>}
        <Fold store={store} first={first} id="names" title="Names hidden">{() => <p>Names, numbers and addresses are masked when a workflow makes examples from your files. Open {link(href, 'the examples')} to see what was hidden in each.</p>}</Fold>
        <Fold store={store} first={first} id="versions" title="Versions" note={v ? `Version ${v.version}, ${v.state === 'frozen' ? 'finished' : 'being made'}` : 'None yet'}>{() => (
          <ul className="fu-plainlist">{d!.versions.map(x => <li key={x.id}>{link(`${href}?v=${x.version}`, `Version ${x.version}`)}{`, ${plural(x.counts.kept, 'example')}, ${x.frozen ? `finished ${date(x.frozen)}` : 'being made'}`}</li>)}
            {v && v.state !== 'frozen' && !!c?.kept && <li>{link(`${href}?tab=finish`, `Finish version ${v.version}`)}</li>}</ul>)}</Fold>
        <Fold store={store} first={first} id="test" title="Test set" note={test ? `${test} held back` : 'None yet'}>{() => <p>{test ? 'These are never trained on. A new model is scored on them, so you know it learned and did not just remember.' : 'Some examples are held back by themselves once there are enough.'}</p>}</Fold>
        <Fold store={store} first={first} id="formats" title="Formats" note={(d.exporters || []).map(x => x.title).join(', ')}>{() => (
          <>{exports.length ? <ul className="fu-plainlist">{exports.map(x => <li key={x.id}>{`${x.format}, ${plural(x.files.reduce((n, f) => n + f.rows, 0), 'row')}`}</li>)}</ul> : <p>Not exported yet.</p>}<p>{link(`${href}?tab=finish`, 'Export it')}</p></>)}</Fold>
        <Fold store={store} first={first} id="add" title="Add rows with" note="Label Studio, OpenRefine, AI">{() => (
          <ul className="fu-plainlist"><li>{link(`${href}?tab=more`, 'Write one, bring a file or let a model make them')}</li><li>{link(href, 'Label Studio')}, from the dataset’s own page</li><li>{link(`${href}?tab=finish`, 'OpenRefine')}, under Finish and use with Advanced on</li><li>{link('/make-data', 'Questions, dialogues and labels from your files')}</li></ul>)}</Fold>
      </div>
    </>
  );
}

// ------------------------------------------------------------------------------------------ the page

export default function TeachPage() {
  let learned = useApi<Overview>('/api/learning');
  let list = useApi<{datasets: DatasetSummary[]; builtin: BuiltinDataset[]}>('/api/datasets');
  let mine = useApi<{models: {id: string; title: string; facts: number; taught: object | null; work?: {now: string}; score: {of: number; before: number; after: number}}[]}>('/api/mine');
  let [making, setMaking] = useState(false);
  let rows = list.data?.datasets || [];
  let picked = usePicked(rows, d => d.slug);
  useEvents(ev => {
    if (ev?.type === 'dataset') {
      list.reload();
    }
  });
  let loops = (learned.data?.loops || []).filter(l => l.corrections > 0 || l.in_use || l.waiting !== null);
  let starter = list.data?.builtin.find(b => !rows.some(d => d.slug === b.slug));
  let d = picked.current;
  return (
    <PlacePage title="Teach Fusion" lead="Answer a few questions, keep the good examples, and Fusion’s models learn from you." about={d?.title || d?.slug} onClose={picked.clear}
      actions={<Act main icon="add" onPress={() => setMaking(true)}>New dataset</Act>}
      details={d ? <DatasetCard key={d.slug} slug={d.slug} onChanged={list.reload} /> : null}>
      <Judge />
      <List title="Your models" actions={<Act icon="add" href="/models">Make one</Act>}
        empty={mine.data && !mine.data.models.length ? <p>An AI model of your own that knows what people told you and what you wrote, taught on this computer. {link('/models', 'Make one')}</p> : undefined}>
        {(mine.data?.models || []).slice(0, 5).map(m => <Row key={m.id} icon="chip" title={m.title} href={`/models/${m.id}`} meta={m.work?.now || (m.taught ? `Right on ${m.score.after} of ${m.score.of} test questions, ${m.score.before} before` : `${plural(m.facts, 'fact')} to teach it`)} />)}
      </List>
      <ErrorNote error={learned.error || list.error} onRetry={() => {
        learned.reload();
        list.reload();
      }} />
      <List title="What Fusion has learned" note={loops.length ? 'Before and now' : undefined}
        empty={learned.data && !loops.length ? <p>Nothing yet. It learns from your answers above, from lines you correct and from passages you pick. {link('/learning', 'How it learns')}</p> : undefined}>
        {loops.map(l => <Learned key={l.kind} l={l} reload={learned.reload} />)}
      </List>
      <List title="Datasets" note={rows.length ? rows.length : undefined}
        empty={list.data && !rows.length ? <><p>A dataset is a set of examples: something someone asks, and a good answer. Write a few yourself, bring a file, or let Fusion make them from your recordings.</p><Act onPress={() => setMaking(true)}>New dataset</Act></> : undefined}>
        {rows.map(d => {
          let c = d.latest?.counts;
          return <Row key={d.id} icon="data" title={d.title || d.slug} current={picked.is(d)} onPick={() => picked.pick(d)}
            meta={c ? [`${c.kept.toLocaleString()} kept`, c.review ? `${c.review.toLocaleString()} to check` : '', `version ${d.latest!.version}`].filter(Boolean).join(', ') : 'Empty'} />;
        })}
      </List>
      {starter && rows.length > 0 && <p className="fu-muted">{link(`/workflows/${FIRST_FLOW}`, `Make “${starter.title}” from your recordings`)}</p>}
      <DialogContainer onDismiss={() => {
        setMaking(false);
        list.reload();
      }}>{making && <NewDatasetDialog />}</DialogContainer>
    </PlacePage>
  );
}
