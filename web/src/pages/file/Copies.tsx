// Copies made from a recording (ADR-166): "Make a copy" in the page's header (with subtitles, faces and private text
// blurred, split into parts, smaller or another format, its sound repaired), the dialog that asks what's needed, how
// far it is, and the panel that lists what was made: play it, download it, delete it. Each one is a built-in workflow
// run over this file with the choices made here (POST /api/flows/{id}/runs, `params`); the original never changes.
import {useCallback, useEffect, useRef, useState} from 'react';
import type {ReactNode} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import {Slider} from '@react-spectrum/s2/Slider';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Copy from '@react-spectrum/s2/icons/Copy';
import {del, get, post, useApi} from '../../api';
import {download} from '../../download';
import {clock, plural, size} from '../../format';
import type {ItemInfo, RunInfo} from '../../flows/model';
import type {Segment} from '../../api';
import {CutLines, cutParams, NO_CUT, nothingCut, type CutChoice} from './Cut';
import {NO_SPOT, Press, type Spot} from './Press';

const muted = style({font: 'body-sm', color: 'neutral-subdued', margin: 0});
const card = style({display: 'flex', flexDirection: 'column', gap: 8, padding: 12, borderRadius: 'lg', backgroundColor: 'layer-1'});
const column = style({display: 'flex', flexDirection: 'column', gap: 16});
const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});

export type CopyKind = 'subtitles' | 'blur' | 'spotlight' | 'cut' | 'split' | 'convert' | 'larger' | 'repair' | 'script' | 'call';
type Choice = Record<string, string | number | boolean>;
/** What a run is told, by its nodes. */
type Told = Record<string, object>;

/** The workflow each one runs, and what it's called while it works. */
const RUNS: Record<CopyKind, {flow: string; title: string; working: string}> = {
  subtitles: {flow: 'video-subtitles', title: 'A copy with subtitles', working: 'Adding subtitles'},
  blur: {flow: 'video-blur', title: 'A copy to share, with faces and private text blurred', working: 'Blurring'},
  spotlight: {flow: 'video-spotlight', title: 'A copy with something in it blurred, or on its own', working: 'Following it through the video'},
  cut: {flow: 'cut-by-words', title: 'A copy without some of its words', working: 'Cutting'},
  split: {flow: 'split-recording', title: 'Split into parts', working: 'Splitting'},
  convert: {flow: 'video-convert', title: 'A smaller copy, or another format', working: 'Converting'},
  larger: {flow: 'video-larger', title: 'A larger, sharper copy', working: 'Enlarging'},
  script: {flow: 'video-script-subtitles', title: 'A copy with subtitles', working: 'Adding subtitles'},
  call: {flow: 'call-sides', title: 'Who said what in a call', working: 'Telling the two sides apart'},
  repair: {flow: 'audio-restore', title: 'A copy with its sound repaired', working: 'Repairing the sound'},
};

/** The kinds of copy the panel lists (rust/resources/src/read.rs COPIES). */
const KINDS = 'call,converted,cut,enlarged,part,redacted,restored,sound,spotlight,subtitled';

interface Made {
  id: number;
  kind: string;
  key: string;
  t0: number | null;
  t1: number | null;
  mime: string | null;
  size: number | null;
  data: any;
  created: number;
  url: string | null;
}

export interface CopyRun {
  kind: CopyKind;
  run: RunInfo;
  /** from 0 to 1; null while it isn't known */
  share: number | null;
  /** what it waits for, when it can't go on by itself */
  waits?: string | null;
}

const OVER = ['done', 'failed', 'cancelled'];

/** Runs one of the workflows over this file and follows it to its end. */
export function useCopies(fileId: number, onDone: () => void) {
  let [now, setNow] = useState<CopyRun | null>(null);
  let done = useRef(onDone);
  done.current = onDone;
  let run = now?.run.id;
  let kind = now?.kind;
  useEffect(() => {
    if (!run || !kind) {
      return;
    }
    let stop = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let look = async () => {
      try {
        let {run: r} = await get<{run: RunInfo}>(`/api/flows/runs/${encodeURIComponent(run)}`);
        let {items} = await get<{items: ItemInfo[]}>(`/api/flows/runs/${encodeURIComponent(run)}/items?limit=20`);
        if (stop) {
          return;
        }
        if (OVER.includes(r.state)) {
          setNow(null);
          let bad = items.find(i => i.error)?.error || r.error;
          if (r.state === 'cancelled') {
            ToastQueue.neutral('Stopped. Nothing was made.', {timeout: 5000});
          } else if (r.state === 'done' && !bad) {
            ToastQueue.positive('The copy is ready, under Copies', {timeout: 6000});
          } else {
            ToastQueue.negative(`The copy wasn't made: ${bad || 'open Workflows to see why'}`);
          }
          done.current();
          return;
        }
        let share = items.length ? items.reduce((a, i) => a + (i.state === 'done' || i.state === 'cached' ? 1 : i.progress || 0), 0) / items.length : null;
        setNow({kind, run: r, share, waits: items.find(i => i.state === 'blocked')?.error || null});
      } catch {
        // (asked again below: Fusion may be restarting)
      }
      if (!stop) {
        timer = setTimeout(look, 1000);
      }
    };
    look();
    return () => {
      stop = true;
      clearTimeout(timer);
    };
  }, [run, kind]);
  // one still being made when the page is opened again
  useEffect(() => {
    let stop = false;
    Promise.all([get<{runs: RunInfo[]}>('/api/flows/runs?limit=30'), get<{id: number}>(`/api/resources/m${fileId}`)]).then(([d, {id}]) => {
      // (a run names the files it's over by their resource's number)
      let mine = d.runs.find(r => !OVER.includes(r.state) && (r.scope as {ids?: number[]} | null)?.ids?.includes(id)
        && Object.values(RUNS).some(x => x.flow === r.flow));
      let k = mine && (Object.keys(RUNS) as CopyKind[]).find(x => RUNS[x].flow === mine.flow);
      if (!stop && mine && k) {
        setNow(o => o || {kind: k, run: mine, share: null});
      }
    }, () => {});
    return () => {
      stop = true;
    };
  }, [fileId]);
  let start = useCallback(async (k: CopyKind, params: Told = {}) => {
    try {
      let {run: id} = await post<{run: string}>(`/api/flows/${RUNS[k].flow}/runs`, {scope: {by: 'ids', ids: [`m${fileId}`]}, params});
      setNow({kind: k, run: {id} as RunInfo, share: null});
    } catch (e: any) {
      ToastQueue.negative(e?.message || String(e));
    }
  }, [fileId]);
  let cancel = useCallback(() => {
    if (run) {
      post(`/api/flows/runs/${encodeURIComponent(run)}/cancel`).catch(e => ToastQueue.negative(e.message));
    }
  }, [run]);
  return {now, start, cancel};
}

export type Copies = ReturnType<typeof useCopies>;

/** How far the copy being made is. */
export function CopyProgress({copies}: {copies: Copies}) {
  let {now} = copies;
  if (!now) {
    return null;
  }
  return (
    <div role="status" className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', padding: 12, borderRadius: 'lg', backgroundColor: 'layer-1'})}>
      <ProgressBar label={RUNS[now.kind].working} isIndeterminate={now.share == null} value={(now.share || 0) * 100} styles={style({flexGrow: 1, minWidth: 200})} />
      <Button size="S" variant="secondary" onPress={copies.cancel}>Stop</Button>
      {!!now.waits && <p className={muted}>{`It's waiting: ${now.waits}`}</p>}
    </div>
  );
}

/** The header's menu. */
export function CopyMenu({video, stereo, busy, onPick}: {video: boolean; stereo: boolean; busy: boolean; onPick: (k: CopyKind) => void}) {
  let items: [CopyKind, string][] = [
    ...(video ? [['subtitles', 'With subtitles…'], ['blur', 'With faces and private text blurred…'], ['spotlight', 'With something blurred, or on its own…']] as [CopyKind, string][] : []),
    ['cut', 'Without some of its words…'],
    ['split', 'Split into parts…'],
    ...(video ? [['convert', 'Smaller, or another format…'], ['larger', 'Larger and sharper…']] as [CopyKind, string][] : []),
    ['repair', 'With its sound repaired…'],
    ...(stereo ? [['call', 'As text, by the two sides of a call…']] as [CopyKind, string][] : []),
  ];
  return (
    <MenuTrigger>
      <ActionButton isDisabled={busy}><Copy /><Text>Make a copy</Text></ActionButton>
      <Menu onAction={k => onPick(k as CopyKind)}>
        {items.map(([k, label]) => <MenuItem key={k} id={k}><Text>{label}</Text></MenuItem>)}
      </Menu>
    </MenuTrigger>
  );
}

function Pick({label, value, onChange, options, description}: {
  label: string; value: string; onChange: (v: string) => void; options: [string, string][]; description?: string;
}) {
  return (
    <Picker label={label} value={value} onChange={k => onChange(String(k))} description={description} styles={style({width: 320})}>
      {options.map(([k, l]) => <PickerItem key={k} id={k}>{l}</PickerItem>)}
    </Picker>
  );
}

/** What a copy needs to know, asked before it's made. */
export function CopyDialog({kind, translated, original, lines, onCreate}: {
  kind: CopyKind; translated: boolean; original?: string; lines: Segment[]; onCreate: (params: Told, kind: CopyKind) => void;
}) {
  let [spot, setSpot] = useState<Spot>(NO_SPOT);
  let [cut, setCut] = useState<CutChoice>(NO_CUT);
  let [v, setV] = useState<Choice>({
    how: 'picture', words: 'said', size: 'medium', place: 'bottom', names: false, boxed: true,
    faces: true, text: 'private', sound: 'private', hide: 'blur',
    minutes: 20, breaks: 3,
    make: 'same', quality: 'good', mb: 25,
    script: '', left: 'Me', right: 'Them',
    enlarge: 'quick', scale: '2', from: 0, seconds: 10,
  });
  let set = (k: string) => (x: string | number | boolean) => setV(o => ({...o, [k]: x}));
  let s = (k: string) => String(v[k]);
  let params = (): Told => {
    switch (kind) {
      case 'subtitles':
        return {...(v.words === 'script' ? {match: {text: v.script}} : {}),
          subtitles: {how: v.how, words: v.words === 'script' ? 'said' : v.words, size: v.size, place: v.place, names: v.names, boxed: v.boxed}};
      case 'blur':
        return {blur: {faces: v.faces, text: v.text, sound: v.sound, how: v.hide}};
      case 'spotlight':
        return {spotlight: spot};
      case 'cut':
        return cutParams(cut, lines);
      case 'split':
        return {where: {minutes: v.minutes, break_minutes: v.breaks}};
      case 'convert':
        return {convert: v.make === 'sound' ? {keep: 'sound'}
          : v.make === 'fit' ? {max_mb: v.mb}
            : {size: v.make === 'same' ? 'original' : v.make, quality: v.quality}};
      case 'call':
        return {sides: {left: v.left, right: v.right}};
      case 'larger':
        return {larger: v.enlarge === 'detail' ? {how: 'detail', scale: Number(v.scale), start: v.from, seconds: v.seconds} : {how: 'quick', scale: Number(v.scale)}};
      default:
        return {};
    }
  };
  let nothing = kind === 'blur' ? !v.faces && v.text === 'none' && v.sound === 'none'
    : kind === 'spotlight' ? !spot.marks.length
    : kind === 'cut' ? !lines.length || nothingCut(cut)
    : kind === 'subtitles' ? v.words === 'script' && !s('script').trim()
      : kind === 'call' && (!s('left').trim() || s('left').trim() === s('right').trim());
  let body: ReactNode = null;
  if (kind === 'subtitles') {
    body = (
      <>
        <Pick label="Subtitles" value={s('how')} onChange={set('how')} options={[['picture', 'In the picture, seen everywhere'], ['track', 'As a track to switch on and off']]} />
        <Pick label="Words" value={s('words')} onChange={set('words')}
          options={[['said', 'The transcript'], ...(translated ? [['translation', 'The translation'], ['both', 'Both, one under the other']] as [string, string][] : []), ['script', 'My own text']]} />
        {v.words === 'script' && (
          <TextArea label="Your text" value={s('script')} onChange={set('script')} styles={style({width: 'full'})}
            description="A script or a corrected transcript, a line for each subtitle. Fusion finds when each line is said." />
        )}
        {v.how === 'picture' && (
          <>
            <Pick label="Size" value={s('size')} onChange={set('size')} options={[['small', 'Small'], ['medium', 'Medium'], ['large', 'Large']]} />
            <Pick label="Place" value={s('place')} onChange={set('place')} options={[['bottom', 'At the bottom'], ['top', 'At the top']]} />
            <Checkbox isSelected={!!v.boxed} onChange={set('boxed')}>A dark box behind the words</Checkbox>
          </>
        )}
        {v.words !== 'script' && <Checkbox isSelected={!!v.names} onChange={set('names')}>Say who is speaking</Checkbox>}
      </>
    );
  } else if (kind === 'blur') {
    body = (
      <>
        <Checkbox isSelected={!!v.faces} onChange={set('faces')}>Blur every face</Checkbox>
        <Pick label="Text on the screen" value={s('text')} onChange={set('text')}
          options={[['private', 'Blur private text'], ['all', 'Blur all text'], ['none', 'Leave it']]}
          description="Private: emails, phone, card and ID numbers, addresses, passwords, and names in your graph." />
        <Pick label="Sound" value={s('sound')} onChange={set('sound')} options={[['private', 'Silence private words'], ['all', 'No sound at all'], ['none', 'Leave it']]} />
        <Pick label="Hide with" value={s('hide')} onChange={set('hide')} options={[['blur', 'A blur'], ['blocks', 'Blocks'], ['solid', 'A solid box']]} />
        <InlineAlert variant="notice">
          <Heading>Watch it before you share it</Heading>
          <Content>Fusion can miss a face that is turned away, far off or gone in a moment, and text it can't read. The copy leaves out where and when it was filmed.</Content>
        </InlineAlert>
      </>
    );
  } else if (kind === 'spotlight') {
    body = original ? <Press src={original} value={spot} onChange={setSpot} /> : <p className={muted}>This recording has no picture.</p>;
  } else if (kind === 'cut') {
    body = <CutLines lines={lines} value={cut} onChange={setCut} />;
  } else if (kind === 'split') {
    body = (
      <>
        <NumberField label="Parts of about (minutes)" value={Number(v.minutes)} minValue={1} maxValue={600} onChange={set('minutes')} />
        <NumberField label="Always split where nobody speaks for (minutes)" value={Number(v.breaks)} minValue={0} maxValue={600} onChange={set('breaks')}
          description="The break is left out. 0: never." />
        <p className={muted}>Each part starts at a pause, so nobody is cut off, and is named by what it's about.</p>
      </>
    );
  } else if (kind === 'convert') {
    body = (
      <>
        <Pick label="Make" value={s('make')} onChange={set('make')}
          options={[['same', 'An MP4 of the same size, plays everywhere'], ['1080', 'An MP4 of at most 1080p'], ['720', 'An MP4 of at most 720p'], ['480', 'An MP4 of at most 480p'],
            ['fit', 'An MP4 small enough to send'], ['sound', 'Only the sound (M4A)']]} />
        {v.make === 'fit' && <NumberField label="At most (MB)" value={Number(v.mb)} minValue={1} maxValue={100000} onChange={set('mb')} description="Most email takes 25 MB." />}
        {v.make !== 'fit' && v.make !== 'sound' && <Pick label="Quality" value={s('quality')} onChange={set('quality')} options={[['small', 'Smaller file'], ['good', 'Good'], ['best', 'Best']]} />}
      </>
    );
  } else if (kind === 'call') {
    body = (
      <>
        <TextField label="On the left channel" value={s('left')} onChange={set('left')} />
        <TextField label="On the right channel" value={s('right')} onChange={set('right')} />
        <p className={muted}>For a call recorded with each side on its own channel. You get its text with who said each line, taken from the channel, not guessed from the voice.</p>
      </>
    );
  } else if (kind === 'larger') {
    body = (
      <>
        <Pick label="How" value={s('enlarge')} onChange={set('enlarge')} options={[['quick', 'Quick: cleaned and sharpened'], ['detail', 'Detail: every picture redrawn']]}
          description={v.enlarge === 'detail' ? 'Redrawn by a local model, which takes seconds a picture, so it does a stretch at a time. The detail it adds is a guess.' : 'Takes about as long as the video plays.'} />
        <Pick label="Size" value={s('scale')} onChange={set('scale')} options={[['2', '2 times larger'], ['4', '4 times larger']]} description="At most 4K." />
        {v.enlarge === 'detail' && (
          <>
            <NumberField label="From (seconds)" value={Number(v.from)} minValue={0} onChange={set('from')} />
            <NumberField label="For (seconds)" value={Number(v.seconds)} minValue={1} maxValue={36000} onChange={set('seconds')} />
          </>
        )}
      </>
    );
  } else {
    body = <p className={muted}>Background noise, echo and clipping are cleaned with a local model, and the voices are kept at the same level.</p>;
  }
  return (
    <Dialog size={kind === 'spotlight' || kind === 'cut' ? 'L' : 'M'}>
      {({close}) => (
        <>
          <Heading slot="title">{RUNS[kind].title}</Heading>
          <Content>
            <div className={column}>
              {body}
              <p className={muted}>Your original isn't changed.</p>
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={nothing} onPress={() => {
              close();
              onCreate(params(), kind === 'subtitles' && v.words === 'script' ? 'script' : kind);
            }}>Create</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

const TITLE: Record<string, string> = {
  subtitled: 'With subtitles', redacted: 'Blurred, to share', spotlight: 'What you pressed on', converted: 'Converted', sound: 'Only the sound',
  restored: 'Its sound repaired', call: 'Who said what', enlarged: 'Enlarged', cut: 'Cut by its words',
};
const EXT: Record<string, string> = {
  'video/mp4': 'mp4', 'video/webm': 'webm', 'video/quicktime': 'mov', 'video/x-matroska': 'mkv', 'audio/mp4': 'm4a', 'audio/mpeg': 'mp3',
  'audio/wav': 'wav', 'audio/flac': 'flac', 'audio/ogg': 'ogg', 'text/plain': 'txt',
};

function about(m: Made): string {
  let d = m.data || {};
  if (m.kind === 'redacted') {
    return [`${plural(d.faces || 0, 'face')} followed`, `${plural(d.text || 0, 'line')} of text`, `${plural(d.silenced || 0, 'stretch', 'stretches')} silenced`].join(', ');
  }
  if (m.kind === 'spotlight') {
    return `${plural(d.things || 0, 'thing')} ${d.how === 'blur' ? 'blurred' : d.how === 'highlight' ? 'kept bright' : 'kept'}${d.missed ? `, ${plural(d.missed, 'press', 'presses')} found nothing` : ''}`;
  }
  if (m.kind === 'subtitled') {
    return `${plural(d.lines || 0, 'subtitle')}, ${d.how === 'track' ? 'as a track' : 'in the picture'}`;
  }
  if (m.kind === 'call') {
    return Object.entries(d.spoken || {}).map(([who, s]) => `${who} spoke for ${clock(Number(s))}`).join(', ');
  }
  if (m.kind === 'enlarged') {
    return `${d.width} by ${d.height}${d.how === 'detail' ? `, ${clock(d.start || 0)} to ${clock(d.end || 0)}` : ''}`;
  }
  if (m.kind === 'cut') {
    return `${clock(d.seconds || 0)} of ${clock(d.of || 0)}`;
  }
  if (m.kind === 'part') {
    return `${clock(d.start || 0)} to ${d.end == null ? 'the end' : clock(d.end)}`;
  }
  return '';
}

/** The original and the copy at the same moment, one over the other: drag the line to see more of either. */
function BeforeAfter({original, m}: {original: string; m: Made}) {
  let [share, setShare] = useState(50);
  let [playing, setPlaying] = useState(false);
  let [bad, setBad] = useState(false);
  let before = useRef<HTMLVideoElement>(null);
  let after = useRef<HTMLVideoElement>(null);
  let start = Number(m.data?.start) || 0;
  let follow = () => {
    let a = after.current;
    let b = before.current;
    if (a && b && Math.abs(b.currentTime - start - a.currentTime) > 0.12) {
      b.currentTime = a.currentTime + start;
    }
  };
  let play = () => {
    let a = after.current;
    if (!a) {
      return;
    }
    if (a.paused) {
      follow();
      a.play().catch(() => {});
      before.current?.play().catch(() => {});
    } else {
      a.pause();
    }
  };
  let shape = `${Number(m.data?.width) || 16} / ${Number(m.data?.height) || 9}`;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <div className={style({position: 'relative', width: 'full', overflow: 'hidden', borderRadius: 'default'})} style={{aspectRatio: shape, background: '#000'}}>
        <video ref={before} src={original} muted playsInline preload="auto" onLoadedMetadata={follow} onError={() => setBad(true)} aria-label="Before"
          className={style({position: 'absolute', width: 'full', height: 'full'})} style={{inset: 0, objectFit: 'fill'}} />
        <video ref={after} src={m.url || ''} playsInline preload="auto" onTimeUpdate={follow} onSeeked={follow} aria-label="After"
          onPlay={() => setPlaying(true)} onPause={() => {
            setPlaying(false);
            before.current?.pause();
            follow();
          }}
          className={style({position: 'absolute', width: 'full', height: 'full'})} style={{inset: 0, objectFit: 'fill', clipPath: `inset(0 0 0 ${share}%)`}} />
        <div aria-hidden className={style({position: 'absolute', height: 'full'})} style={{top: 0, left: `${share}%`, width: 2, background: '#fff', boxShadow: '0 0 4px #000'}} />
      </div>
      {bad && <p className={muted}>This browser can't play the original, so only the copy shows.</p>}
      <div className={row}>
        <ActionButton size="S" onPress={play}><Text>{playing ? 'Pause' : 'Play both'}</Text></ActionButton>
        <Slider label="Before and after" value={share} onChange={setShare} minValue={0} maxValue={100} formatOptions={{maximumFractionDigits: 0}} styles={style({flexGrow: 1, minWidth: 160})} />
      </div>
    </div>
  );
}

/** A copy that is text, to read here. */
function Words({url}: {url: string}) {
  let [text, setText] = useState('');
  useEffect(() => {
    let stop = false;
    fetch(url).then(r => (r.ok ? r.text() : Promise.reject(new Error(`it couldn't be read (${r.status})`))))
      .then(t => !stop && setText(t), e => !stop && setText(e.message));
    return () => {
      stop = true;
    };
  }, [url]);
  return <pre tabIndex={0} className={style({font: 'body-sm', margin: 0, overflow: 'auto', whiteSpace: 'pre-wrap'})} style={{maxHeight: 360}}>{text || 'Opening…'}</pre>;
}

function CopyCard({m, title, name, original, onDelete}: {m: Made; title: string; name: string; original?: string; onDelete: () => void}) {
  let [open, setOpen] = useState(false);
  let [compare, setCompare] = useState(false);
  let video = !!m.mime?.startsWith('video/');
  let words = !!m.mime?.startsWith('text/');
  let file = `${name} - ${title}.${EXT[m.mime || ''] || 'mp4'}`.replace(/[\\/:*?"<>|]/g, ' ');
  return (
    <section className={card} aria-label={title}>
      <div className={style({display: 'flex', gap: 8, alignItems: 'baseline', justifyContent: 'space-between', flexWrap: 'wrap'})}>
        <span className={style({font: 'title-sm'})}>{title}</span>
        <span className={muted}>{m.size != null ? size(m.size) : ''}</span>
      </div>
      {!!about(m) && <p className={muted}>{about(m)}</p>}
      {open && m.url && (words ? <Words url={m.url} /> : video
        ? <video src={m.url} controls autoPlay className={style({width: 'full', borderRadius: 'default'})} style={{maxHeight: 360, background: '#000'}} />
        : <audio src={m.url} controls autoPlay className={style({width: 'full'})} />)}
      {compare && original && <BeforeAfter original={original} m={m} />}
      <div className={row}>
        {m.kind === 'enlarged' && !!original && (
          <ActionButton size="S" onPress={() => {
            setOpen(false);
            setCompare(o => !o);
          }}><Text>{compare ? 'Close comparison' : 'Compare'}</Text></ActionButton>
        )}
        <ActionButton size="S" onPress={() => setOpen(o => !o)}><Text>{open ? 'Close' : words ? 'Read' : 'Play'}</Text></ActionButton>
        <ActionButton size="S" onPress={() => m.url && download(m.url, file)}><Text>Download</Text></ActionButton>
        <ActionButton size="S" isQuiet onPress={onDelete}><Text>Delete…</Text></ActionButton>
      </div>
      {(m.kind === 'redacted' || m.kind === 'spotlight') && <p className={muted}>Watch it through before you share it: something can be missed.</p>}
    </section>
  );
}

/** Parts of an earlier split stay in the catalogue until deleted: only the newest split is shown. */
function shown(list: Made[]): Made[] {
  let parts = list.filter(m => m.kind === 'part');
  let newest = parts.reduce<Made | null>((a, m) => (!a || m.created > a.created ? m : a), null);
  let of = newest?.data?.of;
  return [
    ...list.filter(m => m.kind !== 'part').sort((a, b) => b.created - a.created),
    ...parts.filter(m => m.data?.of === of).sort((a, b) => (a.t0 || 0) - (b.t0 || 0)),
  ];
}

export function CopiesPanel({fileId, name, original, tick, copies, onMake}: {
  fileId: number; name: string; original?: string; tick: number; copies: Copies; onMake: (k: CopyKind) => void;
}) {
  let made = useApi<{derivatives: Made[]}>(`/api/resources/m${fileId}/derivatives?kind=${KINDS}&limit=500&v=${tick}`);
  let [gone, setGone] = useState<Made | null>(null);
  let titled = (m: Made) => (m.kind === 'part' ? `${m.data?.part || ''} ${m.data?.title || 'Part'}`.trim() : TITLE[m.kind] || 'A copy');
  if (made.error) {
    return <p className={muted}>The copies couldn't be read: {made.error.message}</p>;
  }
  let list = shown((made.data?.derivatives || []).filter(m => m.url));
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <CopyProgress copies={copies} />
      {!list.length && !copies.now && (
        <>
          <p className={muted}>{made.loading && !made.data ? 'Looking…' : 'No copies yet. Add subtitles, blur faces before you share, or split a long meeting: your original never changes.'}</p>
          <div className={row}>
            <Button size="S" variant="secondary" onPress={() => onMake('split')}>Split into parts…</Button>
          </div>
        </>
      )}
      {list.map(m => <CopyCard key={m.id} m={m} title={titled(m)} name={name} original={original} onDelete={() => setGone(m)} />)}
      <DialogContainer onDismiss={() => setGone(null)}>
        {gone && (
          <AlertDialog title={`Delete "${titled(gone)}"?`} variant="destructive" primaryActionLabel="Delete" cancelLabel="Cancel"
            onPrimaryAction={() => {
              let m = gone;
              del<{bytes: number}>(`/api/resources/m${fileId}/derivatives/${m.id}`)
                .then(d => ToastQueue.positive(`Deleted. ${size(d.bytes)} freed.`, {timeout: 4000}), e => ToastQueue.negative(e.message))
                .finally(() => made.reload());
            }}>
            The copy is deleted from the disk. Your original stays, and you can make the copy again.
          </AlertDialog>
        )}
      </DialogContainer>
    </div>
  );
}
