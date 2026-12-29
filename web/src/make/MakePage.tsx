// /make - make something from your files: a text, a podcast episode, a text read aloud, a translation, music or a picture.
// Each is a built-in workflow run with no file (`make-*`); what came out is listed under it, newest first.
import {useEffect, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, get, post, qs, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {ago, dateTime, duration, language, size} from '../format';
import {Act, CardHead, Facts, List, PlacePage, Row, usePicked} from '../place/parts';
import type {LineIcon} from '../shell/icons';
import {StudioForm, keptLines, linesAsk, linesFrom, type Line} from './StudioForm';
import {Rewrite} from './Rewrite';
import {NO_FILM, VideoForm, filmAsk, type Film} from './VideoForm';
import './make.css';

interface Made {
  id: number; ref: string; kind: string; title: string; name: string; size: number; created: number; by: string;
  model: string; prompt: string; how: Record<string, any> | null; episode: boolean; file: string; here: boolean;
}
interface All {made: Made[]; styles: {id: string; name: string}[]; voices: {id: string; name: string; language: string}[]}
interface Feed {on: boolean; title: string; path: string | null}
interface Pick {ref: string; name: string}
interface Going {run: string; what: string; error?: string}

type What = 'text' | 'episode' | 'speech' | 'studio' | 'translation' | 'picture' | 'clip' | 'rewrite' | 'music';
const WHATS: [What, string, LineIcon][] = [
  ['text', 'Write', 'doc'], ['rewrite', 'Proofread or shorten', 'doc'], ['episode', 'Podcast episode', 'mic'], ['speech', 'Read aloud', 'play'], ['studio', 'Voice studio', 'mic'], ['clip', 'Video', 'play'], ['music', 'Music', 'music'], ['translation', 'Translate', 'web'], ['picture', 'Picture', 'picture']
];
const FROM: [string, string][] = [['0', 'Only what I pick'], ['1', 'The last day'], ['7', 'The last week'], ['31', 'The last month']];
const MUSIC_ONCE = 'The first time, it downloads about 1 GB. A minute of music can take a few minutes to make on an ordinary computer.';
const ENDED = ['done', 'failed', 'cancelled', 'canceled', 'partial', 'error'];
const oops = (e: any) => {
  ToastQueue.negative(e?.message || String(e));
};
const iconOf = (m: Made): LineIcon => (m.kind === 'audio' ? 'music' : m.kind === 'image' ? 'picture' : m.kind === 'video' ? 'play' : 'doc');
const nameOf = (m: Made) => (m.episode ? 'Podcast episode' : m.by === 'make.clip' ? 'Video' : m.by === 'make.music' ? 'Music' : m.how?.lines ? 'Voice studio' : m.by === 'make.speech' ? 'Read aloud' : m.by === 'make.translate' ? 'Translation' : m.by === 'make.image' ? 'Picture' : 'Text');

/** Files, found by their words or names, and the ones picked. */
function Files({picked, set, one}: {picked: Pick[]; set: (p: Pick[]) => void; one?: boolean}) {
  let [text, setText] = useState('');
  let [q, setQ] = useState('');
  useEffect(() => {
    let t = setTimeout(() => setQ(text.trim()), 250);
    return () => clearTimeout(t);
  }, [text]);
  let hits = useApi<{results: {ref: string; name?: string | null; title?: string | null}[]}>(q ? `/api/search/all${qs({q, per: 30})}` : null);
  let seen = new Set(picked.map(p => p.ref));
  let rows = (q && hits.data?.results || []).filter(h => /^[mx]\d+$/.test(h.ref) && !seen.has(h.ref) && !!seen.add(h.ref)).slice(0, 12);
  return (
    <>
      <SearchField label={one ? 'The file' : 'Files to make it from'} description="Type a word in it, or its name" value={text} onChange={setText} />
      {q && hits.data && !rows.length && <p className="fu-makenote">No other file has these words.</p>}
      {rows.length > 0 && (
        <ul className="fu-makefound" aria-label="Files found">
          {rows.map(h => (
            <li key={h.ref}><button type="button" className="fu-btn fu-sm" onClick={() => {
              let p = {ref: h.ref, name: h.title || h.name || h.ref};
              set(one ? [p] : [...picked, p]);
              setText('');
              setQ('');
            }}>{h.title || h.name || h.ref}</button></li>
          ))}
        </ul>
      )}
      {picked.length > 0 && (
        <ul className="fu-makefiles" aria-label="Files picked">
          {picked.map(p => <li key={p.ref}><Act icon="close" onPress={() => set(picked.filter(x => x.ref !== p.ref))}>{p.name}</Act></li>)}
        </ul>
      )}
    </>
  );
}

function Form({all, started, again}: {all: All; started: (g: Going) => void; again: Line[] | null}) {
  let [what, setWhat] = useState<What>(again ? 'studio' : 'text');
  let [lines, setLines] = useState<Line[]>(() => again || keptLines());
  let [film, setFilm] = useState<Film>(NO_FILM);
  let [kind, setKind] = useState('summary');
  let [talk, setTalk] = useState('conversation');
  let [about, setAbout] = useState('');
  let [text, setText] = useState('');
  let [files, setFiles] = useState<Pick[]>([]);
  let [days, setDays] = useState('0');
  let [minutes, setMinutes] = useState(5);
  let [voice, setVoice] = useState('af_heart');
  let [voice2, setVoice2] = useState('am_michael');
  let [to, setTo] = useState('English');
  let [avoid, setAvoid] = useState('');
  let [music, setMusic] = useState('');
  let [seconds, setSeconds] = useState(60);
  let [title, setTitle] = useState('');
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  let refs = files.map(f => f.ref);
  let from = about.trim() || refs.length || days !== '0';
  let ready = what === 'text' || what === 'episode' ? from : what === 'translation' ? !!to.trim() && (text.trim() || refs.length) : what === 'studio' ? linesAsk(lines).length : what === 'clip' ? film.items.length || film.text.trim() : text.trim();
  let ask = (): Record<string, unknown> => {
    let named = title.trim() ? {title: title.trim()} : {};
    let under = music.trim() ? {music: music.trim()} : {};
    switch (what) {
      case 'text':
        return {...named, style: kind, about, files: refs, days: Number(days)};
      case 'episode':
        return {...named, style: talk, about, files: refs, days: Number(days), minutes, voice, voice2, episode: true, ...under};
      case 'speech':
        return {...named, text, voice, voice2, ...under};
      case 'translation':
        return {...named, to, ...(refs.length ? {file: refs[0]} : {text})};
      case 'studio':
        return {...named, lines: linesAsk(lines), ...under};
      case 'clip':
        return {...named, ...filmAsk(film, voice), ...under};
      case 'music':
        return {...named, prompt: text, seconds};
      case 'picture':
        return {...named, prompt: text, avoid};
      case 'rewrite':
        return {};
    }
  };
  let go = async () => {
    setBusy(true);
    setError('');
    try {
      let r = await post<{run: string}>(`/api/flows/make-${what === 'studio' ? 'speech' : what}/runs`, {scope: {by: 'none'}, input: ask()});
      started({run: r.run, what: WHATS.find(w => w[0] === what)![1]});
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  let voices = (label: string, v: string, set: (v: string) => void) => (
    <Picker label={label} value={v} onChange={k => set(String(k))}>
      {all.voices.map(x => <PickerItem key={x.id} id={x.id} textValue={x.name}>{x.language === 'mul' ? x.name : `${x.name}, ${language(x.language)}`}</PickerItem>)}
    </Picker>
  );
  return (
    <section aria-label="What to make">
      <div className="fu-makewhat" role="group" aria-label="What to make">
        {WHATS.map(([id, label]) => (
          <button key={id} type="button" className={`fu-btn${what === id ? ' fu-on' : ''}`} aria-pressed={what === id} onClick={() => {
            setWhat(id);
            setError('');
          }}>{label}</button>
        ))}
      </div>
      {what === 'rewrite' ? <Rewrite /> : <form className="fu-makeform" onSubmit={e => {
        e.preventDefault();
        if (ready && !busy) {
          go();
        }
      }}>
        {what === 'text' && (
          <Picker label="Write a" value={kind} onChange={k => setKind(String(k))}>
            {all.styles.filter(s => s.id !== 'conversation' && s.id !== 'bulletin').map(s => <PickerItem key={s.id} id={s.id}>{s.name}</PickerItem>)}
          </Picker>
        )}
        {what === 'episode' && (
          <Picker label="As a" value={talk} onChange={k => setTalk(String(k))}>
            <PickerItem id="conversation">Conversation for two</PickerItem>
            <PickerItem id="bulletin">Bulletin read by one</PickerItem>
          </Picker>
        )}
        {(what === 'text' || what === 'episode') && (
          <>
            <TextArea label="What it's about" description="In your words. Optional when you pick files." value={about} onChange={setAbout} />
            <Files picked={files} set={setFiles} />
            <Picker label="And everything new from" value={days} onChange={k => setDays(String(k))}>
              {FROM.map(([id, t]) => <PickerItem key={id} id={id}>{t}</PickerItem>)}
            </Picker>
          </>
        )}
        {what === 'speech' && <TextArea label="The text" description="For two voices, start lines with a name and a colon, such as Sam: and Alex:" value={text} onChange={setText} />}
        {what === 'studio' && <StudioForm lines={lines} set={setLines} voices={all.voices} />}
        {what === 'clip' && <VideoForm film={film} set={setFilm} voice={film.text.trim() ? voices('Voice', voice, setVoice) : null} />}
        {what === 'translation' && (
          <>
            {!refs.length && <TextArea label="The text" description="Or find a file below" value={text} onChange={setText} />}
            <Files one picked={files} set={setFiles} />
            <TextField label="Into" value={to} onChange={setTo} />
          </>
        )}
        {what === 'picture' && (
          <>
            <TextArea label="What to draw" value={text} onChange={setText} />
            <TextField label="What to leave out" value={avoid} onChange={setAvoid} />
            <p className="fu-makenote">Drawn by ComfyUI, a free program you start on this computer. To use your own ComfyUI workflow, or one on another computer, open the “Make a picture” workflow and set it there.</p>
          </>
        )}
        {(what === 'episode' || what === 'speech') && (
          <div className="fu-makerow">
            {voices('Voice', voice, setVoice)}
            {(what === 'speech' || talk === 'conversation') && voices('Second voice', voice2, setVoice2)}
            {what === 'episode' && <NumberField label="Minutes" value={minutes} minValue={1} maxValue={60} onChange={setMinutes} />}
          </div>
        )}
        {what === 'music' && (
          <>
            <TextArea label="What it should sound like" description="The instruments, the style, the mood and the pace. Such as: calm piano with soft strings, slow and warm." value={text} onChange={setText} />
            <div className="fu-makerow"><NumberField label="Seconds" value={seconds} minValue={5} maxValue={300} onChange={setSeconds} /></div>
            <p className="fu-makenote">Made on this computer by Google’s Magenta RealTime 2. It plays instruments; it can’t sing words, and Fusion won’t copy a named artist. {MUSIC_ONCE}</p>
          </>
        )}
        {(what === 'episode' || what === 'speech' || what === 'studio' || what === 'clip') && (
          <TextField label="Music under it" description={music.trim() ? `It plays quietly under the words. ${MUSIC_ONCE}` : 'Optional. Say what it should sound like, such as: calm piano'} value={music} onChange={setMusic} />
        )}
        <TextField label="Title" description="Empty: Fusion names it" value={title} onChange={setTitle} />
        <ErrorNote error={error} />
        <div><Button type="submit" variant="accent" isDisabled={!ready} isPending={busy}>Make it</Button></div>
      </form>}
    </section>
  );
}

/** A run still going, looked at every two seconds until it ends. */
function Run({g, done, close}: {g: Going; done: () => void; close: () => void}) {
  let [error, setError] = useState('');
  let ended = useRef(false);
  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    let look = async () => {
      try {
        let {run} = await get<{run: {state: string; error: string | null; counts: Record<string, Record<string, number>>}}>(`/api/flows/runs/${encodeURIComponent(g.run)}`);
        if (!alive) {
          return;
        }
        let failed = Object.values(run.counts || {}).some(c => c.failed);
        if (ENDED.includes(run.state) || failed) {
          if (failed || run.state !== 'done') {
            let items = failed ? await get<{items: {error: string | null; failure: {message?: string} | null}[]}>(`/api/flows/runs/${encodeURIComponent(g.run)}/items${qs({state: 'failed'})}`) : null;
            let f = items?.items[0];
            alive && setError(f?.failure?.message || f?.error || run.error || 'It stopped before it was done.');
          } else if (!ended.current) {
            ended.current = true;
            ToastQueue.positive(`${g.what}: done`, {timeout: 4000});
            done();
          }
          return;
        }
      } catch {
        // (the server may be starting again: looked at once more)
      }
      if (alive) {
        timer = setTimeout(look, 2000);
      }
    };
    look();
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [g.run]);
  return (
    <Row icon="clock" title={g.what} meta={error ? <span className="fu-makenote" data-bad>{error}</span> : 'Being made. You can leave this page.'}
      end={<><Act href={`/workflows/runs/${encodeURIComponent(g.run)}`}>See the steps</Act>{error && <Act icon="close" onPress={close}>Close</Act>}</>} />
  );
}

function Words({m}: {m: Made}) {
  let [text, setText] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    setText(null);
    fetch(m.file).then(r => (r.ok ? r.text() : Promise.reject(new Error('Its file isn’t on this computer any more.')))).then(t => alive && setText(t), e => alive && setText(e.message));
    return () => {
      alive = false;
    };
  }, [m.file]);
  return text == null ? <Loading /> : (
    <>
      <Act icon="clipboard" onPress={() => navigator.clipboard.writeText(text!).then(() => ToastQueue.positive('Copied', {timeout: 2000}), oops)}>Copy</Act>
      <pre className="fu-maketext" style={{margin: '12px 0'}} tabIndex={0} aria-label={m.title}>{text.replace(/^# .*\n+/, '')}</pre>
    </>
  );
}

function Card({m, reload, again}: {m: Made; reload: () => void; again: (l: Line[]) => void}) {
  let [busy, setBusy] = useState(false);
  let send = () => {
    setBusy(true);
    post<{to: string}>(`/api/made/${m.id}/email`).then(r => {
      ToastQueue.positive(`Sent to ${r.to}`, {timeout: 4000});
    }, oops).finally(() => setBusy(false));
  };
  let sources: {ref: string; title: string; cut?: boolean}[] = (m.how?.sources || []).filter((s: any) => s.ref);
  return (
    <>
      <CardHead type={nameOf(m)} title={m.title} meta={`Made ${ago(m.created)}`}>
        <Act main icon="mail" disabled={busy} onPress={send}>{busy ? 'Sending' : 'Email it to me'}</Act>
        {m.how?.lines && <Act icon="mic" onPress={() => again(linesFrom(m.how!.lines))}>Change it in the studio</Act>}
        <Act icon="go" href={`/resource/${m.ref}`}>Open</Act>
        <Act icon="close" onPress={() => {
          if (window.confirm(`Delete “${m.title}” and its file?`)) {
            del(`/api/made/${m.id}`).then(reload, oops);
          }
        }}>Delete</Act>
      </CardHead>
      {m.kind === 'audio' && <audio controls preload="metadata" src={m.file} aria-label={m.title} />}
      {m.kind === 'video' && <video className="fu-makepic" controls preload="metadata" src={m.file} aria-label={m.title} />}
      {m.kind === 'image' && <img className="fu-makepic" src={m.file} alt={m.prompt || m.title} />}
      {m.kind === 'document' && <Words m={m} />}
      <Facts rows={[
        ['Length', m.how?.seconds ? duration(m.how.seconds) : ''], ['Size', size(m.size)], ['Made', dateTime(m.created)], ['Model', m.model],
        ['Asked for', m.by === 'make.music' ? m.prompt : ''], ['Music', m.how?.music?.prompt || ''],
        ['From', sources.length ? <>{sources.map((s, i) => <span key={s.ref}>{i > 0 && ', '}<a href={s.ref[0] === 'm' ? `/file/${s.ref.slice(1)}` : `/resource/${s.ref}`}>{s.title}</a>{s.cut ? ' (only part of it was read)' : ''}</span>)}</> : ''],
        ['Language', m.how?.to || '']
      ]} />
    </>
  );
}

function PodcastFeed() {
  let f = useApi<Feed>('/api/made/podcast');
  let [title, setTitle] = useState<string | null>(null);
  if (!f.data) {
    return null;
  }
  let set = (v: {on?: boolean; title?: string; renew?: boolean}, said?: string) => post('/api/made/podcast', v).then(() => {
    said && ToastQueue.positive(said, {timeout: 3000});
    setTitle(null);
    f.reload();
  }, oops);
  let address = f.data.path ? `${location.origin}${f.data.path}` : '';
  return (
    <section className="fu-makeform" aria-label="Your podcast">
      <Switch isSelected={f.data.on} onChange={on => set({on})}>Your episodes as a podcast</Switch>
      {!f.data.on ? <p className="fu-makenote">Turn it on to get a private address that any podcast app on this computer or your own network can follow.</p> : (
        <>
          <p className="fu-makenote">Add this address in your podcast app (“Follow a show by URL”). Whoever has it can hear your episodes, so keep it to yourself. Your phone needs to reach this computer, on the same network or through your mesh.</p>
          <code className="fu-makefeed">{address}</code>
          <div className="fu-makerow">
            <Act icon="clipboard" onPress={() => navigator.clipboard.writeText(address).then(() => ToastQueue.positive('Copied', {timeout: 2000}), oops)}>Copy the address</Act>
            <Act onPress={() => set({renew: true}, 'New address made. The old one no longer works.')}>Make a new address</Act>
          </div>
          <div className="fu-makerow">
            <TextField label="The podcast's name" value={title ?? f.data.title} onChange={setTitle} />
            <Act disabled={title == null || title === f.data.title} onPress={() => set({title: title!}, 'Saved')}>Save</Act>
          </div>
        </>
      )}
    </section>
  );
}

export default function MakePage() {
  let all = useApi<All>('/api/made');
  let [going, setGoing] = useState<Going[]>([]);
  let rows = all.data?.made || [];
  let p = usePicked(rows, m => m.ref);
  let [again, setAgain] = useState<{n: number; lines: Line[] | null}>({n: 0, lines: null});
  let without = (run: string) => setGoing(g => g.filter(x => x.run !== run));
  return (
    <PlacePage title="Make" lead="Write, read aloud, film, make music, translate and draw, from your own files and on this computer."
      details={p.current && <Card key={p.current.ref} m={p.current} again={lines => {
        setAgain(a => ({n: a.n + 1, lines}));
        p.clear();
        window.scrollTo({top: 0});
      }} reload={() => {
        p.clear();
        all.reload();
      }} />} about={p.current?.title} onClose={p.clear}>
      <ErrorNote error={all.error} onRetry={all.reload} />
      {!all.data ? !all.error && <Loading /> : (
        <>
          <Form key={again.n} again={again.lines} all={all.data} started={g => setGoing(x => [g, ...x])} />
          {going.length > 0 && (
            <List title="Being made">
              {going.map(g => <Run key={g.run} g={g} close={() => without(g.run)} done={() => {
                without(g.run);
                all.reload();
              }} />)}
            </List>
          )}
          <List title="Made by you" empty={rows.length ? undefined : 'Nothing yet. What you make is kept here, with your other files.'}>
            {rows.map(m => (
              <Row key={m.ref} icon={iconOf(m)} title={m.title} current={p.is(m)} onPick={() => p.pick(m)}
                meta={[nameOf(m), m.how?.seconds ? duration(m.how.seconds) : '', ago(m.created), m.here ? '' : 'its file is missing'].filter(Boolean).join(' · ')} />
            ))}
          </List>
          <PodcastFeed />
        </>
      )}
    </PlacePage>
  );
}
