// /capture/record - record this computer's cameras, microphones, screens, windows and sound, any of them at once.
// Tick what to record, see and hear it live, press Record. Nothing is turned on until something is ticked or pressed.
import {ReactNode, useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, post, put, qs, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {clock, duration} from '../format';
import {PlacePage} from '../place/parts';
import {navigate} from '../router';
import {Line, LineIcon} from '../shell/icons';
import {Btn, Check, Pills} from '../ui/fusion';
import {isPicture, Kind, Live, Source, SourceSet, tell, titleNow, took, useRecorder} from './recorder';
import './capture.css';
import './recorder.css';

type Allowed = 'yes' | 'no' | 'ask';
interface Choices {sources: Source[]; camera: Allowed; microphone: Allowed; screen: Allowed; notes: string[]; sets: SourceSet[]; last: SourceSet | null}
interface Checked {ok: boolean; say: string[]; hours: number | null}

const GROUPS: {kind: Kind; title: string; icon: LineIcon; none: string}[] = [
  {kind: 'camera', title: 'Cameras', icon: 'video', none: 'No camera found.'},
  {kind: 'microphone', title: 'Microphones', icon: 'mic', none: 'No microphone found.'},
  {kind: 'sound', title: 'Computer sound', icon: 'play', none: ''},
  {kind: 'screen', title: 'Screens', icon: 'picture', none: 'No screen found.'},
  {kind: 'window', title: 'Windows', icon: 'doc', none: 'No open windows.'}
];
const ICON = Object.fromEntries(GROUPS.map(g => [g.kind, g.icon])) as Record<Kind, LineIcon>;
const oops = (e: any) => {
  ToastQueue.negative(e?.message || String(e));
};
const called = (s: {name?: string; app?: string}) => [s.app, s.name].filter(Boolean).join(': ');

function Level({value, name}: {value: number; name: string}) {
  let v = Math.round(Math.min(1, Math.max(0, value)) * 100);
  return <div className="fu-reclevel" role="meter" aria-label={`${name}: sound level`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={v}><i style={{width: `${v}%`}} /></div>;
}

/** One thing being recorded or shown: its picture or its level, and what went wrong with it. */
function Tile({source, live, main, onMain}: {source: Source; live?: Live; main?: boolean; onMain?: () => void}) {
  let name = called(source);
  let bad = live?.lost || live?.error;
  return (
    <li className="fu-rectile" data-main={main || undefined} data-sound={!isPicture(source.kind) || undefined}>
      {isPicture(source.kind) && (
        <div className="fu-recpic">
          {live?.pictures && !bad ? <img src={`/api/recorder/picture${qs({id: source.id, n: live.pictures})}`} alt={`${name}, live`} /> : <span>{bad ? 'Stopped' : live ? 'Starting…' : 'Not on yet'}</span>}
        </div>
      )}
      <div className="fu-recname"><Line name={ICON[source.kind]} size={20} /><b>{name}</b>
        {onMain && <Btn small pressed={main} onPress={onMain} title="The picture the recording opens with">{main ? 'Main picture' : 'Make main'}</Btn>}
      </div>
      {!isPicture(source.kind) && !bad && <Level value={live?.level || 0} name={name} />}
      {bad && <p className="fu-recbad" role="status">{bad}</p>}
      {!!live?.missed && live.missed > 30 && <p className="fu-recbad">This computer can’t keep up: {live.missed} pictures were left out.</p>}
    </li>
  );
}

function Permission({kind, what, where, state, onAsked}: {kind: Kind; what: string; where: string; state: Allowed; onAsked: () => void}) {
  if (state === 'yes') {
    return null;
  }
  return (
    <div className="fu-recask">
      <p>{state === 'ask' ? `Your Mac asks before Fusion can use ${what}.`
        : `Fusion isn’t allowed to use ${what}. Open System Settings › Privacy & Security › ${where}, turn Fusion on, then quit Fusion and open it again.`}</p>
      {state === 'ask' && <Btn small onPress={() => post('/api/recorder/ask', {kind}).then(onAsked, oops)}>Allow…</Btn>}
    </div>
  );
}

export function RecorderPage() {
  let s = useRecorder(true);
  let choices = useApi<Choices>('/api/recorder/choices');
  let c = choices.data;
  let [picked, setPicked] = useState<Source[] | null>(null);
  let [main, setMain] = useState<string | null>(null);
  let [quality, setQuality] = useState<'good' | 'best'>('good');
  let [from, setFrom] = useState('');  // the set these came from
  let [looking, setLooking] = useState(false);
  let [agreed, setAgreed] = useState('');
  let [naming, setNaming] = useState<string | null>(null);
  let [checked, setChecked] = useState<Checked | null>(null);
  let [busy, setBusy] = useState(false);
  let [dropping, setDropping] = useState(false);
  let [allWindows, setAllWindows] = useState(false);
  let going = !!s && s.state !== 'off';
  let here = s?.here !== false;

  // what was ticked last time is ticked again (and nothing is turned on by that)
  useEffect(() => {
    if (c && picked === null) {
      take(c.last, c.sets.some(x => x.name === c!.last?.name) ? c.last!.name : '');
    }
  }, [c]);
  function take(set: SourceSet | null, name: string) {
    let there = new Set(c?.sources.map(x => x.id));
    setPicked((set?.sources || []).filter(x => there.has(x.id)));
    setMain(set?.main ?? null);
    setQuality(set?.quality || 'good');
    setFrom(name);
  }

  let reload = choices.reload;
  // something plugged in, or a window opened: listed within a few seconds
  useEffect(() => {
    if (going || !here) {
      return;
    }
    let t = setInterval(() => !document.hidden && reload(), 5000);
    return () => clearInterval(t);
  }, [going, here, reload]);

  let list = useMemo(() => picked || [], [picked]);
  let ids = list.map(x => x.id).join('\n');
  // the previews stay on while this says so; leaving the page turns them off
  let latest = useRef(list);
  latest.current = list;
  useEffect(() => {
    if (!looking || going || !here) {
      return;
    }
    let ask = () => post('/api/recorder/look', {sources: document.hidden ? [] : latest.current}).then(took, oops);
    void ask();
    let t = setInterval(ask, 5000);
    return () => clearInterval(t);
  }, [looking, going, here, ids]);
  useEffect(() => () => void post('/api/recorder/look', {sources: []}).then(took, () => {}), []);

  useEffect(() => {
    setChecked(null);
    if (!list.length || going || !here) {
      return;
    }
    let stale = false;
    let t = setTimeout(() => post<Checked>('/api/recorder/check', {sources: latest.current, quality}).then(r => !stale && setChecked(r), () => {}), 700);
    return () => {
      stale = true;
      clearTimeout(t);
    };
  }, [ids, quality, going, here]);

  let tick = useCallback((x: Source, on: boolean) => {
    setPicked(p => on ? [...(p || []), x] : (p || []).filter(y => y.id !== x.id));
    setFrom('');
    setLooking(true);
  }, []);

  let pictures = list.filter(x => isPicture(x.kind));
  let lead = pictures.find(x => x.id === main)?.id ?? pictures[0]?.id ?? null;
  let set = (name: string): SourceSet => ({name, sources: list, main: lead, quality});
  let start = async () => {
    setBusy(true);
    try {
      took(await post('/api/recorder/start', {set: set(from), title: titleNow(from), agreed: agreed.split(',').map(x => x.trim()).filter(Boolean)}));
      setLooking(false);
    } catch (e) {
      oops(e);
    } finally {
      setBusy(false);
    }
  };
  let say = (w: Parameters<typeof tell>[0]) => {
    setDropping(false);
    tell(w).catch(oops);
  };

  let body: ReactNode;
  if (choices.error && here) {
    body = <ErrorNote error={choices.error} onRetry={reload} />;
  } else if (!s || (here && !c)) {
    body = <Loading />;
  } else if (!here && !going) {
    body = <p className="fu-capnote">Open Fusion on the computer itself to record with its cameras, microphones and screens. From here you can only see and stop a recording.</p>;
  } else if (going) {
    body = (
      <section aria-label="Recording now" className="fu-recnow">
        <div className="fu-recrow">
          <span className="fu-recdot" data-on={s.state === 'recording' || undefined} aria-hidden />
          <b role="status">{s.state === 'starting' ? 'Starting…' : s.state === 'paused' ? 'Paused' : 'Recording'}</b>
          <span className="fu-rectime">{clock(s.seconds)}</span>
          <span className="fu-recgap" />
          {here && (dropping
            ? <><Btn onPress={() => say('drop')}>Discard it</Btn><Btn onPress={() => setDropping(false)}>Keep going</Btn></>
            : <Btn onPress={() => setDropping(true)}>Discard…</Btn>)}
          {s.state === 'recording' && <Btn onPress={() => say('pause')}>Pause</Btn>}
          {here && s.state === 'paused' && <Btn onPress={() => say('resume')}>Go on</Btn>}
          <Btn primary onPress={() => say('stop')}>Stop and save</Btn>
        </div>
        {s.warning && <p className="fu-recbad" role="alert">{s.warning}</p>}
        <ul className="fu-rectiles">{s.tracks.map(t => <Tile key={t.id} source={{...t, name: t.name || ''}} live={t} />)}</ul>
        <p className="fu-muted">It’s saved to disk as it goes. If one device stops, the others carry on.</p>
      </section>
    );
  } else {
    let live = new Map(s.looks.map(l => [l.id, l]));
    let setNow = c!.sets.find(x => x.name === from);
    body = (
      <>
        {!!c!.sets.length && (
          <div className="fu-recrow" role="group" aria-label="Your sets">
            {c!.sets.map(x => <Btn key={x.name} pressed={x.name === from} onPress={() => {
              take(x, x.name);
              setLooking(true);
            }}>{x.name}</Btn>)}
            {setNow && <button type="button" className="fu-link" onClick={() => del<Choices>(`/api/recorder/sets${qs({name: from})}`).then(r => {
              choices.setData(r);
              setFrom('');
            }, oops)}>Delete “{from}”</button>}
          </div>
        )}
        {!!setNow?.missing?.length && <p className="fu-capnote" data-bad>Not connected now: {setNow.missing.join(', ')}.</p>}
        <div className="fu-recpanel">
          <div className="fu-recpick">
            {GROUPS.map(g => {
              let all = c!.sources.filter(x => x.kind === g.kind);
              let allowed = g.kind === 'camera' ? c!.camera : g.kind === 'microphone' ? c!.microphone : c!.screen;
              let few = g.kind === 'window' && !allWindows ? all.filter((x, i) => i < 5 || list.some(y => y.id === x.id)) : all;
              if (!all.length && (!g.none || g.kind === 'window' || (allowed !== 'yes' && g.kind !== 'screen'))) {
                return g.kind === 'camera' || g.kind === 'microphone' ? (
                  <section key={g.kind}><h2>{g.title}</h2>
                    <Permission kind={g.kind} state={allowed} what={g.kind === 'camera' ? 'the cameras' : 'the microphones'} where={g.kind === 'camera' ? 'Camera' : 'Microphone'} onAsked={reload} /></section>
                ) : null;
              }
              return (
                <section key={g.kind}>
                  <h2>{g.title}</h2>
                  {(g.kind === 'camera' || g.kind === 'microphone') && <Permission kind={g.kind} state={allowed} what={g.kind === 'camera' ? 'the cameras' : 'the microphones'} where={g.kind === 'camera' ? 'Camera' : 'Microphone'} onAsked={reload} />}
                  {g.kind === 'screen' && <Permission kind="screen" state={allowed} what="the screen, its windows and the computer’s sound" where="Screen & System Audio Recording" onAsked={reload} />}
                  {all.length ? <ul>{few.map(x => (
                    <li key={x.id}><Check checked={list.some(y => y.id === x.id)} onChange={v => tick(x, v)}>{called(x)}</Check></li>
                  ))}</ul> : allowed === 'yes' && <p className="fu-muted">{g.none}</p>}
                  {few.length < all.length && <button type="button" className="fu-link" onClick={() => setAllWindows(true)}>Show all {all.length} windows</button>}
                </section>
              );
            })}
            {c!.notes.map(n => <p key={n} className="fu-muted">{n}</p>)}
          </div>
          <div className="fu-recshow">
            {list.length ? (
              <>
                <div className="fu-recrow">
                  <Btn primary disabled={busy} onPress={start}>Record</Btn>
                  <span>Tell everyone you’re recording, and make sure they agree.</span>
                </div>
                <div className="fu-recsay">
                  <p className="fu-muted" role="status">{!checked ? 'Checking the disk and this computer…' : checked.say.length ? '' : `This computer keeps up${checked.hours ? `, with room for about ${checked.hours > 48 ? `${Math.round(checked.hours / 24)} days` : duration(Math.round(checked.hours) * 3600)}` : ''}.`}</p>
                  {checked?.say.map(x => <p key={x} className="fu-recbad">{x}</p>)}
                </div>
                {!looking && <div className="fu-recrow"><Btn onPress={() => setLooking(true)}>Show previews</Btn><span className="fu-muted">Turns on what’s ticked, without recording.</span></div>}
                <ul className="fu-rectiles">{[...pictures, ...list.filter(x => !isPicture(x.kind))].map(x => <Tile key={x.id} source={x} live={live.get(x.id)} main={x.id === lead && pictures.length > 1} onMain={isPicture(x.kind) && pictures.length > 1 ? () => setMain(x.id) : undefined} />)}</ul>
              </>
            ) : <div className="fu-recnone"><Line name="capture" size={34} /><p>Tick what to record: as many cameras, microphones, screens and windows as you like.</p></div>}
            {!!list.length && (
              <div className="fu-recstart">
                {!!pictures.length && <Pills label="Picture size" value={quality} onChange={q => setQuality(q as 'good' | 'best')} options={[['good', 'Up to 1080p'], ['best', 'Full size']]} small />}
                {list.some(x => x.kind === 'screen' || x.kind === 'window' || x.kind === 'sound') && <p className="fu-muted">Protected video, such as films, comes out black.</p>}
                <TextField label="Who agreed? (optional)" value={agreed} onChange={setAgreed} description="Names, with commas between them. Kept with the recording." />
                {naming === null ? (from ? null : <button type="button" className="fu-link" onClick={() => setNaming('')}>Save these as a set</button>) : (
                  <form className="fu-recrow" onSubmit={e => {
                    e.preventDefault();
                    let name = naming!.trim();
                    if (name) {
                      put<Choices>('/api/recorder/sets', set(name)).then(r => {
                        choices.setData(r);
                        setFrom(name);
                        setNaming(null);
                      }, oops);
                    }
                  }}>
                    <TextField label="Name of the set" value={naming} onChange={setNaming} autoFocus placeholder="Meeting" />
                    <Btn type="submit" disabled={!naming.trim()}>Save</Btn>
                    <Btn quiet onPress={() => setNaming(null)}>Cancel</Btn>
                  </form>
                )}
              </div>
            )}
          </div>
        </div>
      </>
    );
  }
  return (
    <PlacePage title="Cameras and screens" lead="Record several cameras, microphones, screens and windows at once. Each keeps its own track, so you can switch between them later.">
      {!!s?.saving.length && <ul className="fu-plainlist">{s.saving.map(x => (
        <li key={x.name} className="fu-capwork">
          <div><b>{x.name || 'Your recording'}</b>{x.error ? <><span data-bad>{x.error}</span>{here && <button type="button" className="fu-link" onClick={() => say('again')}>Try again</button>}</> : <span>Putting it together</span>}</div>
          {!x.error && <progress aria-label={`Putting ${x.name || 'your recording'} together`} max={1} {...(x.far == null ? {} : {value: x.far})} />}
        </li>
      ))}</ul>}
      {!going && s?.said && (s.said.error ? <p className="fu-capnote" data-bad role="alert">{s.said.error}</p>
        : <p className="fu-capnote" role="status">Saved “{s.said.saved}”{s.said.seconds ? `, ${duration(s.said.seconds)}` : ''}. Fusion is reading it now. <button type="button" className="fu-link" onClick={() => navigate('/capture/new')}>Just in</button></p>)}
      {body}
    </PlacePage>
  );
}
