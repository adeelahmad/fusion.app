// Same or not? (ADR-082): two faces, two voices, two pictures or two passages side by side, and one key: are they
// the same? The answers go in a dataset of yours and train an adapter on this computer (search by meaning's for
// passages, a small one per kind for faces, voices and pictures); Fusion uses it only when you pick it. You judge
// blind: no names are shown, and nothing about a person is judged but whether two prints are them.
import {useCallback, useEffect, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import ThumbUp from '@react-spectrum/s2/icons/ThumbUp';
import ThumbDown from '@react-spectrum/s2/icons/ThumbDown';
import Undo from '@react-spectrum/s2/icons/Undo';
import Play from '@react-spectrum/s2/icons/Play';
import {del, get, post, useApi} from '../api';
import {useEvents} from '../events';
import {plural} from '../format';
import {navigate} from '../router';
import {Empty, ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';

export type Kind = 'face' | 'voice' | 'picture' | 'passage';

export type Side = {
  ref: string;
  gone?: boolean;
  title?: string;
  image?: string | null;
  audio?: string;
  t0?: number;
  t1?: number;
  speaker?: string;
  text?: string;
  open?: string;
};
export type Pair = {id: number; kind: Kind; question: string; a: Side; b: Side; why: string; score: number | null; rank?: number};
type Counts = {pairs: number; waiting: number; same: number; not_same: number; skipped: number};
type Measure = {pairs: {auc: number; accuracy: number}; retrieval: {recall_at_1: number; recall_at_5: number; mrr: number; queries: number}};
type Adapter = {name: string; kind: string; base: string; answers: {train: number; test: number; free?: number}; report: {before: Measure; after: Measure; better: boolean}};
type KindInfo = {kind: Kind; question: string; prints: number; answers: Counts; adapter: string | null; adapters: Adapter[]; dataset: string};
export type Status = {kinds: KindInfo[]; least: {each: number; held_out: number}};
type TuneStatus = {answers: {similar: number; not_similar: number; skipped: number; waiting: number; pairs: number}; adapter: string | null; problem: string};

const KINDS: {id: Kind; label: string}[] = [
  {id: 'face', label: 'Faces'},
  {id: 'voice', label: 'Voices'},
  {id: 'picture', label: 'Pictures'},
  {id: 'passage', label: 'Passages'}
];

export const QUESTION: Record<Kind, string> = {
  face: 'Same person?',
  voice: 'Same voice?',
  picture: 'Same kind of picture?',
  passage: 'About the same thing?'
};

const pct = (x: number) => `${Math.round(x * 100)}%`;

function initialKind(): Kind {
  let k = new URLSearchParams(window.location.search).get('kind');
  return KINDS.some(x => x.id === k) ? (k as Kind) : 'face';
}

/// The passages' pairs (search by meaning's fine-tuning, /api/tune) in this page's shape.
function fromTune(p: any): Pair {
  return {
    id: p.id, kind: 'passage', question: QUESTION.passage, why: p.why, score: p.score, rank: p.rank,
    a: {ref: p.a.ref, text: p.a.text, open: openRef(p.a.ref)},
    b: {ref: p.b.ref, text: p.b.text, open: p.b.kind === 'passage' ? openRef(p.b.ref) : undefined}
  };
}

function openRef(ref: string): string | undefined {
  let m = /^m(\d+):(\d+)/.exec(ref);
  if (m) {
    return `/file/${m[1]}?line=${m[2]}`;
  }
  let x = /^x(\d+):/.exec(ref);
  return x ? `/resource/x${x[1]}` : undefined;
}

/** The similarity set the address names (Passages only): the passages you chose, each with its nearest. */
function initialSet(): number | null {
  let n = Number(new URLSearchParams(window.location.search).get('set'));
  return n > 0 ? n : null;
}

type SetInfo = {id: number; name: string; passages: number; closed: number; similar: number; not_similar: number; waiting: number};

export async function fetchPairs(kind: Kind, set: number | null = null): Promise<Pair[]> {
  if (kind === 'passage' && set) {
    // one pair per passage you chose, in the order you chose them; "not similar" brings the next nearest
    let r = await get<{pairs: any[]}>(`/api/tune/sets/${set}/pairs?limit=50`);
    return r.pairs.map(fromTune);
  }
  if (kind === 'passage') {
    let r = await get<{pairs: any[]}>('/api/tune/pairs?state=waiting&limit=50');
    // (newest first there: oldest first here)
    return r.pairs.map(fromTune).reverse();
  }
  let r = await get<{pairs: Pair[]}>(`/api/same/pairs?kind=${kind}&limit=50`);
  return r.pairs.filter(p => !p.a.gone && !p.b.gone);
}

export async function pickMore(kind: Kind, set: number | null = null) {
  if (kind === 'passage' && set) {
    return;
  }
  if (kind === 'passage') {
    await post('/api/tune/pairs', {n: 20});
  } else {
    await post('/api/same/pairs', {kind, n: 20});
  }
}

export async function send(kind: Kind, id: number, answer: 'same' | 'not_same' | 'skip' | 'undo') {
  if (kind === 'passage') {
    let label = answer === 'same' ? 'similar' : answer === 'not_same' ? 'not_similar' : answer;
    return post(`/api/tune/pairs/${id}/label`, {label});
  }
  return post(`/api/same/pairs/${id}/answer`, {answer, via: 'page'});
}

/// One side: a face's crop, a picture, a voice's clip (1 or 2 plays it), a passage.
function SideView({side, kind, n, playing, onPlay}: {side: Side; kind: Kind; n: 1 | 2; playing: boolean; onPlay: () => void}) {
  let box: React.CSSProperties = {flex: '1 1 0', minWidth: 0, display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 8,
    padding: 16, borderRadius: 16, background: 'var(--fu-card, rgba(127,127,127,0.08))'};
  let size = kind === 'face' ? 260 : 380;
  return (
    <div style={box} data-testid={`side-${n}`}>
      {(kind === 'face' || kind === 'picture') && (
        side.image
          ? <img src={side.image} alt={kind === 'face' ? `Face ${n}` : `Picture ${n}`}
            style={{width: '100%', maxWidth: size, height: size, objectFit: kind === 'face' ? 'cover' : 'contain', borderRadius: 12, background: 'rgba(127,127,127,0.15)'}} />
          : <div style={{width: size, maxWidth: '100%', height: size, borderRadius: 12, background: 'rgba(127,127,127,0.15)', display: 'grid', placeItems: 'center'}}>No picture</div>
      )}
      {kind === 'voice' && (
        <div style={{height: 160, display: 'grid', placeItems: 'center'}}>
          <Button variant={playing ? 'accent' : 'secondary'} size="XL" onPress={onPlay} aria-label={`Play voice ${n} (key ${n})`}>
            <Play /><Text>{playing ? 'Playing…' : `Play ${n}`}</Text>
          </Button>
        </div>
      )}
      {kind === 'passage' && (
        <blockquote style={{margin: 0, fontSize: 18, lineHeight: 1.5, maxHeight: 320, overflow: 'auto', whiteSpace: 'pre-wrap'}}>{side.text}</blockquote>
      )}
      <span className="fu-muted" style={{fontSize: 13, textAlign: 'center', overflowWrap: 'anywhere'}}>
        {side.title || side.ref}
        {kind === 'voice' && side.t0 !== undefined && ` · ${Math.floor(side.t0 / 60)}:${String(Math.floor(side.t0 % 60)).padStart(2, '0')}`}
        {side.open && <> · <a href={side.open} onClick={e => { e.preventDefault(); navigate(side.open!); }}>open</a></>}
      </span>
    </div>
  );
}

export default function SamePage() {
  let [kind, setKindState] = useState<Kind>(initialKind);
  let [set, setSet] = useState<number | null>(initialSet);
  let setRef = useRef(set);
  setRef.current = kind === 'passage' ? set : null;
  let setInfo = useApi<{set: SetInfo}>(set ? `/api/tune/sets/${set}` : null);
  let status = useApi<Status>('/api/same');
  let tune = useApi<TuneStatus>('/api/tune');
  let [queue, setQueue] = useState<Pair[]>([]);
  let [loading, setLoading] = useState(true);
  let [problem, setProblem] = useState('');
  let [history, setHistory] = useState<Pair[]>([]);
  let [done, setDone] = useState(0);
  let [playing, setPlaying] = useState<0 | 1 | 2>(0);
  let audio = useRef<HTMLAudioElement | null>(null);
  let filling = useRef(false);

  useEvents(ev => {
    if (ev?.type === 'same' && ev.what !== 'answer') {
      status.reload();
    }
    if (ev?.type === 'tune') {
      tune.reload();
    }
  });

  let stop = () => {
    audio.current?.pause();
    setPlaying(0);
  };

  let setKind = (k: Kind) => {
    setKindState(k);
    setSet(null);
    window.history.replaceState(null, '', `/same?kind=${k}`);
  };

  // the queue: what's waiting, topped up when it runs low
  let fill = useCallback(async (k: Kind, quiet = false) => {
    if (filling.current) {
      return;
    }
    filling.current = true;
    try {
      let got = await fetchPairs(k, setRef.current);
      if (got.length < 5) {
        try {
          await pickMore(k, setRef.current);
          got = await fetchPairs(k, setRef.current);
        } catch (e: any) {
          if (!got.length) {
            setProblem(e.message);
          }
        }
      }
      setQueue(q => {
        let have = new Set(q.map(p => p.id));
        return quiet ? [...q, ...got.filter(p => !have.has(p.id))] : got;
      });
      if (got.length) {
        setProblem('');
      }
    } catch (e: any) {
      setProblem(e.message);
    } finally {
      filling.current = false;
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    setLoading(true);
    setQueue([]);
    setHistory([]);
    setProblem('');
    stop();
    fill(kind);
  }, [kind, set, fill]);

  let pair = queue[0];

  let play = (n: 1 | 2) => {
    let side = n === 1 ? pair?.a : pair?.b;
    if (!side?.audio) {
      return;
    }
    let a = audio.current || (audio.current = new Audio());
    a.pause();
    a.src = `${side.audio}#t=${side.t0 ?? 0},${side.t1 ?? (side.t0 ?? 0) + 8}`;
    a.onpause = () => setPlaying(p => (p === n ? 0 : p));
    a.onended = () => setPlaying(p => (p === n ? 0 : p));
    // a media fragment's end stops it in most browsers; this stops it in the rest
    a.ontimeupdate = () => {
      if (side!.t1 !== undefined && a.currentTime >= side!.t1) {
        a.pause();
      }
    };
    setPlaying(n);
    a.play().catch(e => {
      setPlaying(0);
      ToastQueue.negative(`Can't play it: ${e.message}`);
    });
  };

  let answer = (said: 'same' | 'not_same' | 'skip') => {
    if (!pair) {
      return;
    }
    stop();
    let p = pair;
    setQueue(q => q.slice(1));
    setHistory(h => [...h.slice(-49), p]);
    setDone(d => d + 1);
    let sent = send(p.kind, p.id, said).catch((e: any) => ToastQueue.negative(e.message));
    if (setRef.current) {
      // a set: "not similar" brings that passage's next nearest once the answer is in
      sent.then(() => {
        fill(kind, true);
        setInfo.reload();
      });
    } else if (queue.length <= 5) {
      fill(kind, true);
    }
  };

  let undo = async () => {
    let p = history[history.length - 1];
    if (!p) {
      return;
    }
    stop();
    setHistory(h => h.slice(0, -1));
    setQueue(q => [p, ...q.filter(x => x.id !== p.id)]);
    setDone(d => Math.max(0, d - 1));
    try {
      await send(p.kind, p.id, 'undo');
      if (setRef.current) {
        setInfo.reload();
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };

  // one key each: → or Y the same, ← or N not, Space skips, Z or Backspace undoes, 1 and 2 play the voices
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      let t = e.target as HTMLElement | null;
      if (e.metaKey || e.ctrlKey || e.altKey || (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable))) {
        return;
      }
      let k = e.key.toLowerCase();
      let act: (() => void) | null =
        k === 'arrowright' || k === 'y' || k === 's' ? () => answer('same')
          : k === 'arrowleft' || k === 'n' || k === 'd' ? () => answer('not_same')
          : k === ' ' || k === 'k' ? () => answer('skip')
          : k === 'z' || k === 'backspace' || k === 'u' ? () => undo()
          : k === '1' ? () => play(1)
          : k === '2' ? () => play(2)
          : null;
      if (act) {
        e.preventDefault();
        act();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  let info = status.data?.kinds.find(k => k.kind === kind);
  let counts = kind === 'passage'
    ? tune.data && {same: tune.data.answers.similar, not_same: tune.data.answers.not_similar, skipped: tune.data.answers.skipped}
    : info?.answers;
  return (
    <Page width="wide">
      <PageHeader title="Same or not?"
        description="Two at a time: say whether they’re the same. Your answers make a dataset and teach Fusion what “the same” means to you. You judge blind (no names), on this computer."
        actions={
          <SegmentedControl aria-label="What to judge" selectedKey={kind} onSelectionChange={k => setKind(k as Kind)}>
            {KINDS.map(k => <SegmentedControlItem key={k.id} id={k.id}>{k.label}</SegmentedControlItem>)}
          </SegmentedControl>
        } />
      <ErrorNote error={status.error} onRetry={status.reload} />
      {kind === 'passage' && set && setInfo.data && (
        <SetBar info={setInfo.data.set} onLeave={() => {
          setSet(null);
          window.history.replaceState(null, '', '/same?kind=passage');
        }} />
      )}
      <Section label="Judge" attn="high">
        {loading ? <Loading /> : !pair ? (
          kind === 'passage' && set
            ? <Empty title="Every passage in this set is done">{problem || 'Each found a similar passage, or Fusion has shown you all the near ones it has. Save the answers as a dataset below.'}</Empty>
            : <Empty title="Nothing to judge yet">{problem || 'There are no pairs to ask about.'}</Empty>
        ) : (
          <div style={{display: 'flex', flexDirection: 'column', gap: 16, alignItems: 'stretch'}}>
            <h2 className="fu-h2" style={{textAlign: 'center', margin: 0}}>{pair.question}</h2>
            <div style={{display: 'flex', gap: 16, flexWrap: 'wrap'}}>
              <SideView side={pair.a} kind={kind} n={1} playing={playing === 1} onPlay={() => play(1)} />
              <SideView side={pair.b} kind={kind} n={2} playing={playing === 2} onPlay={() => play(2)} />
            </div>
            <div style={{display: 'flex', gap: 12, justifyContent: 'center', flexWrap: 'wrap'}}>
              <Button variant="secondary" size="XL" onPress={() => answer('not_same')} aria-keyshortcuts="ArrowLeft N">
                <ThumbDown /><Text>Not the same (←)</Text>
              </Button>
              <Button variant="secondary" size="L" fillStyle="outline" onPress={() => answer('skip')} aria-keyshortcuts="Space">
                <Text>Not sure (Space)</Text>
              </Button>
              <Button variant="accent" size="XL" onPress={() => answer('same')} aria-keyshortcuts="ArrowRight Y">
                <ThumbUp /><Text>Same (→)</Text>
              </Button>
            </div>
            <div style={{display: 'flex', gap: 12, justifyContent: 'center', alignItems: 'center'}}>
              <ActionButton isQuiet isDisabled={!history.length} onPress={undo} aria-keyshortcuts="Z Backspace">
                <Undo /><Text>Undo (Z)</Text>
              </ActionButton>
              <span className="fu-muted" style={{fontSize: 13}}>
                {done ? `${plural(done, 'answer')} this time · ` : ''}{plural(queue.length, 'pair')} ready
                {kind === 'voice' && ' · 1 and 2 play the voices'}
                {pair.why === 'hard' && ' · Fusion thinks these are two people'}
                {pair.why === 'uncertain' && ' · Fusion isn’t sure about this one'}
                {pair.why === 'seed' && pair.rank && ` · the ${ordinal(pair.rank)} nearest to the passage you chose`}
              </span>
            </div>
            {/* the next pair's pictures, loaded before they're needed */}
            <div style={{display: 'none'}} aria-hidden>
              {queue.slice(1, 3).flatMap(p => [p.a.image, p.b.image]).filter(Boolean).map(src => <img key={src!} src={src!} alt="" />)}
            </div>
          </div>
        )}
      </Section>
      {kind === 'passage'
        ? <PassagesTrain tune={tune.data} counts={counts} />
        : info && status.data && <Train info={info} least={status.data.least} reload={status.reload} />}
    </Page>
  );
}

function ordinal(n: number) {
  return n === 1 ? '1st' : n === 2 ? '2nd' : n === 3 ? '3rd' : `${n}th`;
}

/** Above the pairs while judging a similarity set: its name and how far it got. */
function SetBar({info, onLeave}: {info: SetInfo; onLeave: () => void}) {
  return (
    <div role="status" style={{display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', padding: '8px 12px'}}>
      <strong>Similarity set: {info.name}</strong>
      <span className="fu-muted">
        {info.closed} of {plural(info.passages, 'passage')} done · {info.similar} similar, {info.not_similar} not
      </span>
      <ActionButton size="S" isQuiet onPress={onLeave}><Text>Judge any passages</Text></ActionButton>
    </div>
  );
}

function PassagesTrain({tune, counts}: {tune?: TuneStatus; counts?: {same: number; not_same: number; skipped: number}}) {
  let [busy, setBusy] = useState(false);
  let save = async () => {
    setBusy(true);
    try {
      let r = await post<{dataset: {dataset: string; added: number; dropped: number; version?: number}}>('/api/tune/dataset');
      let d = r.dataset;
      ToastQueue.positive(`${plural(d.added, 'pair')} added to Similar passages${d.dropped ? `, ${d.dropped} changed since taken out` : ''}`, {
        timeout: 7000, actionLabel: 'Open', onAction: () => navigate(`/datasets/${d.dataset}`), shouldCloseOnAction: true
      });
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 9000});
    } finally {
      setBusy(false);
    }
  };
  return (
    <Section title="Train" attn="low" label="Train"
      description="Passages train search by meaning (Datasets › Fine-tune), with the answers you give in Label Studio there. Save as dataset puts every passage answer in Similar passages, a dataset you can freeze, edit and export to fine-tune any embedding model.">
      <p className="fu-muted">
        {counts ? `${counts.same} about the same thing, ${counts.not_same} not, ${counts.skipped} skipped.` : ''}
        {tune?.adapter ? ` Search by meaning uses ${tune.adapter}.` : ''}
      </p>
      <ButtonGroup>
        <Button variant="secondary" isPending={busy} onPress={save}><Text>Save as dataset</Text></Button>
        <Button variant="secondary" onPress={() => navigate('/datasets/tune')}><Text>Train and choose in Fine-tune</Text></Button>
      </ButtonGroup>
    </Section>
  );
}

function Report({a}: {a: Adapter}) {
  let {before, after} = a.report;
  let row = (label: string, f: (x: Measure) => string) => (
    <tr><td>{label}</td><td>{f(before)}</td><td>{f(after)}</td></tr>
  );
  return (
    <table className="fu-table" style={{maxWidth: 560}}>
      <thead><tr><th>On {plural(a.answers.test, 'answer')} it never saw</th><th>Before</th><th>After</th></tr></thead>
      <tbody>
        {row('Same pairs scored above the rest (AUC)', x => x.pairs.auc.toFixed(3))}
        {row('Right with the best line', x => pct(x.pairs.accuracy))}
        {row('The match found in the top 5', x => pct(x.retrieval.recall_at_5))}
      </tbody>
    </table>
  );
}

function Train({info, least, reload}: {info: KindInfo; least: {each: number; held_out: number}; reload: () => void}) {
  let [busy, setBusy] = useState('');
  let a = info.answers;
  let what = info.kind === 'face' ? 'faces' : info.kind === 'voice' ? 'voices' : 'pictures';
  let act = async (key: string, f: () => Promise<any>, ok: (r: any) => string) => {
    setBusy(key);
    try {
      let r = await f();
      ToastQueue.positive(ok(r), {timeout: 7000});
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 9000});
    } finally {
      setBusy('');
    }
  };
  // faces are grouped as they were found: grouped again through what's in use now
  let use = (name: string | null) => act(name ?? 'none', async () => {
    await post(`/api/same/adapters/${encodeURIComponent(name ?? 'none')}/use`, {kind: info.kind});
    if (info.kind === 'face') {
      await post('/api/faces/regroup').catch(() => null);
    }
  }, () => name ? `${what[0].toUpperCase()}${what.slice(1)} are compared through ${name} now` : `${what[0].toUpperCase()}${what.slice(1)} are compared as the model has them again`);
  return (
    <Section title="Your answers, the dataset and training" attn="low" label="Train"
      description={`Fusion has ${plural(info.prints, info.kind === 'voice' ? 'speaker' : info.kind === 'face' ? 'face print' : 'picture')} to compare. A few dozen answers of each are enough to try; a fifth are kept aside to judge what's trained.`}>
      <p className="fu-muted">
        {a.same} the same, {a.not_same} not, {a.skipped} not sure. Your answers are the <a href={`/datasets/${info.dataset}`} onClick={e => { e.preventDefault(); navigate(`/datasets/${info.dataset}`); }}>{info.dataset}</a> dataset once you train or press “Put in the dataset”.
        {' '}{info.adapter ? <>Fusion compares {what} through <b>{info.adapter}</b>.</> : <>Fusion compares {what} as the model has them.</>}
      </p>
      <ButtonGroup>
        <Button variant="accent" isPending={busy === 'train'} isDisabled={a.same < least.each || a.not_same < least.each}
          onPress={() => act('train', () => post('/api/same/train', {kind: info.kind}), r => `${r.adapter.name} trained: ${r.adapter.report.better ? 'better' : 'not better'} on answers it never saw`)}>
          <Text>{a.same < least.each || a.not_same < least.each ? `Train (needs ${least.each} of each)` : 'Train'}</Text>
        </Button>
        <Button variant="secondary" isPending={busy === 'dataset'} isDisabled={!(a.same + a.not_same)}
          onPress={() => act('dataset', () => post('/api/same/dataset', {kind: info.kind}), r => `${r.dataset.added} new rows in ${r.dataset.dataset}`)}>
          <Text>Put in the dataset</Text>
        </Button>
        {info.adapter && (
          <Button variant="secondary" isPending={busy === 'none'} onPress={() => use(null)}><Text>Compare as the model has them</Text></Button>
        )}
      </ButtonGroup>
      {info.adapters.map(ad => (
        <div key={ad.name} className="fu-card" style={{marginBlock: 12}}>
          <div className="fu-sechead">
            <div>
              <b>{ad.name}</b>{ad.name === info.adapter && ' (in use)'}
              <span className="fu-secdesc"> {plural(ad.answers.train, 'answer')} to learn from{ad.answers.free ? ` and ${ad.answers.free} from names you gave` : ''}, {ad.answers.test} kept aside; {ad.report.better ? 'better' : 'not better'} on those.</span>
            </div>
            <ButtonGroup>
              {ad.name !== info.adapter && (
                <Button variant="accent" isPending={busy === ad.name} onPress={() => use(ad.name)}><Text>Use it</Text></Button>
              )}
              <Button variant="secondary" isPending={busy === `del-${ad.name}`}
                onPress={() => act(`del-${ad.name}`, () => del(`/api/same/adapters/${encodeURIComponent(ad.name)}`), () => `${ad.name} deleted`)}>
                <Text>Delete</Text>
              </Button>
            </ButtonGroup>
          </div>
          <Report a={ad} />
        </div>
      ))}
    </Section>
  );
}
