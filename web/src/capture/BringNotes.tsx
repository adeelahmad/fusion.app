// /capture/notes - Notes from other apps (ADR-176): Trilium's, Notion's and Apple Notes' exports, any folder of Markdown,
// and the Notes app on this Mac. Sent from any device, brought in while you do something else.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {TextField} from '@react-spectrum/s2/TextField';
import {post, useApi} from '../api';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {ago, plural, size} from '../format';
import {Act, Facts} from '../place/parts';
import {filesOf, pickFiles} from './add';
import {dropSent, Sending, sendUp, useSending} from './sendup';

interface Report {
  notes: number; files: number; tables: number; new: number; changed: number; same: number; kept: number; links: number; loose: number;
  bytes: number; failed: [string, string][]; left: [string, string][];
}
interface Work {job: string; app: string | null; asking: boolean; done: number; of: number; name: string; bytes: number}
interface Last {names: string[]; ended: number; error: string; report: Report | null; failed: number; left: number; apps: string[]; folders: string[]; sent: boolean}
interface State {mac: boolean; work: Work | null; waiting: string[][]; stopped: boolean; last: Last | null}
interface Found {app: string; name: string; notes: number; files: number; tables: number; bytes: number; here: number; tops: string[]; left: [string, string][]}
interface Seen {exports: Found[]; free: number | null}

const n = (x: number) => x.toLocaleString();

const FROM: {key: string; title: string; steps: string[]}[] = [
  {key: 'notion', title: 'Notion', steps: [
    'In Notion, open Settings › General and choose Export all workspace content.',
    'Pick Markdown & CSV, everything, with subpages in folders. Notion emails you a link.',
    'Download every zip file. Leave them zipped, and give Fusion all of them together, so links between them work.'
  ]},
  {key: 'trilium', title: 'Trilium', steps: [
    'In Trilium, right-click the root note, or any note, and choose Export.',
    'Pick this note and all of its descendants, as HTML in a ZIP archive. HTML keeps more than Markdown.',
    'Give Fusion the zip file.'
  ]},
  {key: 'apple', title: 'Apple Notes', steps: [
    'Go to privacy.apple.com on any computer or phone, and choose Request a copy of your data. Tick only iCloud Notes.',
    'Apple writes to you when it’s ready, which can take a week. Download the zip file.',
    'Give Fusion the zip file. Locked notes don’t come: unlock them in Notes first.'
  ]},
  {key: 'markdown', title: 'Obsidian and others', steps: ['Zip the folder your notes are in.', 'Give Fusion the zip file. Markdown and HTML notes come, with their folders, links and pictures.']}
];

function Bar({title, note, value, children}: {title: string; note: string; value: number | null; children?: any}) {
  return (
    <div className="fu-capwork" role="group" aria-label={title}>
      <div><b>{title}</b><span>{note}</span>{children}</div>
      <progress aria-label={title} max={1} {...(value == null ? {} : {value})} />
    </div>
  );
}

const sentNote = (s: Sending) => s.state === 'failed' ? s.error : s.state === 'waiting' ? 'Next' : s.state === 'done' ? 'Sent'
  : s.state === 'offline' ? `No connection. ${size(s.sent)} of ${size(s.file.size)} is there: it goes on from here.` : `${size(s.sent)} of ${size(s.file.size)}`;

function Result({l, busy, again}: {l: Last; busy: boolean; again: () => void}) {
  let r = l.report;
  return (
    <>
      <h2 className="fu-photohead">{r ? `${plural(r.notes, 'note')} from ${l.apps.join(' and ')}` : 'It didn’t finish'}</h2>
      {l.error && <p className="fu-capnote" data-bad>{l.error}</p>}
      {r && (
        <Facts rows={[
          ['New', r.new ? n(r.new) : ''], ['Changed since last time', r.changed ? n(r.changed) : ''], ['The same as last time', r.same ? n(r.same) : ''],
          ['You’ve changed them here, so yours stayed', r.kept ? n(r.kept) : ''], ['Files with them', r.files ? n(r.files) : ''], ['Databases', r.tables ? n(r.tables) : ''],
          ['Links between notes', r.links ? n(r.links) : ''], ['Links to notes that weren’t in it', r.loose ? n(r.loose) : ''], ['Size', r.bytes ? size(r.bytes) : ''],
          ['Folder', <span className="fu-cappath">{l.folders.join(', ')}</span>], ['Finished', ago(l.ended / 1000)]
        ]} />
      )}
      {!!r?.failed.length && <><p className="fu-capnote" data-bad>{`${n(l.failed)} didn’t come:`}</p><ul className="fu-plainlist">{r.failed.map(([f, why], i) => <li key={i}>{f}: {why}</li>)}</ul></>}
      {!!r?.left.length && <><p>{`${n(l.left)} couldn’t come:`}</p><ul className="fu-plainlist">{r.left.map(([f, why], i) => <li key={i}>{f}: {why}</li>)}</ul></>}
      <div className="fu-capmore fu-photoacts">
        {(l.error || !!r?.failed.length) && <Act main disabled={busy} onPress={again}>Try again</Act>}
        {r && <Act main={!l.error} href="/resources?tab=all&kind=document">See them in your library</Act>}
        {r && <Act href="/collections">Collections</Act>}
      </div>
      {r && <p className="fu-muted">Fusion is reading them now, so search fills up over the next while. Export again later and give it to Fusion: only what’s new or changed comes.</p>}
    </>
  );
}

function Begin({st, busy, act}: {st: State; busy: boolean; act: (ask: () => Promise<any>) => void}) {
  let sending = useSending();
  let [from, setFrom] = useState('notion');
  let [path, setPath] = useState('');
  let [seen, setSeen] = useState<Seen | null>(null);
  let [paths, setPaths] = useState<string[]>([]);
  let [looking, setLooking] = useState(false);
  let [error, setError] = useState('');
  let [over, setOver] = useState(false);
  let uploads = sending.filter(s => s.state === 'done').map(s => s.upload);
  let whole = !!sending.length && uploads.length === sending.length;
  let look = async (ask: {paths?: string[]; uploads?: string[]}) => {
    setLooking(true);
    setError('');
    setSeen(null);
    try {
      let got = await post<Seen>('/api/import/look', ask);
      setPaths(ask.paths || []);
      setSeen(got);
    } catch (e: any) {
      setError(e.message);
    } finally {
      setLooking(false);
    }
  };
  let key = uploads.join();
  useEffect(() => {
    if (whole) {
      void look({uploads});
    }
  }, [whole, key]);
  let give = (files: File[]) => {
    let ok = files.filter(f => /\.(zip|trilium)$/i.test(f.name));
    setSeen(null);
    setError(ok.length < files.length ? 'Give Fusion the zip files themselves. A folder can be zipped first, or its path pasted below.' : '');
    sendUp(ok);
  };
  let start = () => act(async () => {
    await post('/api/import/start', paths.length ? {paths} : {uploads});
    dropSent();
  });
  let how = FROM.find(f => f.key === from)!;
  return (
    <>
      <div className="fu-capmore fu-photoacts" role="group" aria-label="Which app">
        {FROM.map(f => <button key={f.key} type="button" className={`fu-btn${from === f.key ? ' fu-on' : ''}`} aria-pressed={from === f.key} onClick={() => setFrom(f.key)}>{f.title}</button>)}
      </div>
      <ol className="fu-placesteps">{how.steps.map(s => <li key={s}>{s}</li>)}</ol>
      {from === 'apple' && st.mac && (
        <div className="fu-notesdrop">
          <p>On this Mac, Fusion can also ask the Notes app, with no wait. When macOS asks, allow Fusion to control Notes. This way ticks on checklists, the addresses behind links, and locked and recently deleted notes don’t come. Use one way or the other: both would bring every note twice.</p>
          <Button variant="secondary" isDisabled={busy} onPress={() => act(() => post('/api/import/start', {apple: true}))}>Bring them from the Notes app</Button>
        </div>
      )}
      <div className="fu-notesdrop" data-over={over || undefined}
        onDragOver={e => {
          e.preventDefault();
          setOver(true);
        }}
        onDragLeave={() => setOver(false)}
        onDrop={e => {
          e.preventDefault();
          setOver(false);
          void filesOf(e.dataTransfer).then(give);
        }}>
        <Button variant={seen ? 'secondary' : 'accent'} onPress={() => pickFiles(give)}>Choose the zip files</Button>
        <p className="fu-muted">Or drop them here, from any device. If the connection drops, it goes on from where it was.</p>
      </div>
      {sending.map(s => (
        <Bar key={s.id} title={s.file.name} note={sentNote(s)} value={s.file.size ? s.sent / s.file.size : 1}>
          {s.state === 'failed' && <Act onPress={() => sendUp([s.file])}>Try again</Act>}
          <Act onPress={() => {
            setSeen(null);
            dropSent(s.id);
          }}>Leave it out</Act>
        </Bar>
      ))}
      <form className="fu-photopath" onSubmit={e => {
        e.preventDefault();
        void look({paths: [path.trim()]});
      }}>
        <TextField UNSAFE_style={{flex: '1 1 320px', maxWidth: 560}} label="Or a zip file or folder on the computer Fusion runs on" value={path} onChange={setPath} placeholder="~/Downloads/Notion export" />
        <Button variant="secondary" type="submit" isDisabled={!path.trim() || looking}>Look inside</Button>
      </form>
      {looking && <p role="status" className="fu-muted">Looking inside. A large export takes a minute.</p>}
      <ErrorNote error={error} />
      {seen && (
        <>
          {seen.exports.map((x, i) => (
            <div key={i} className="fu-notesfound">
              <h2 className="fu-photohead">{`${plural(x.notes, 'note')} from ${x.name}`}</h2>
              <Facts rows={[
                ['Files with them', x.files ? n(x.files) : ''], ['Databases', x.tables ? n(x.tables) : ''], ['Size', size(x.bytes)], ['Here already', x.here ? n(x.here) : ''],
                ['At the top', x.tops.slice(0, 8).join(', ') + (x.tops.length > 8 ? `, and ${n(x.tops.length - 8)} more` : '')], ['Free on the disk', seen!.free == null ? '' : size(seen!.free)]
              ]} />
              {!!x.left.length && <><p>{`${n(x.left.length)} can’t come:`}</p><ul className="fu-plainlist">{x.left.slice(0, 20).map(([f, why], j) => <li key={j}>{f}: {why}</li>)}</ul></>}
            </div>
          ))}
          <Button variant="accent" isDisabled={busy} onPress={start}>Bring them over</Button>
        </>
      )}
    </>
  );
}

export function BringNotes() {
  let r = useApi<State>('/api/import');
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  let [other, setOther] = useState(false);
  let sending = useSending();
  let st = r.data;
  let w = st?.work;
  let act = async (ask: () => Promise<any>) => {
    setBusy(true);
    setError('');
    try {
      await ask();
      setOther(false);
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
      r.reload();
    }
  };
  let working = !!w;
  useEffect(() => {
    if (!working) {
      return;
    }
    let t = setInterval(r.reload, 1000);
    return () => clearInterval(t);
  }, [working]);
  let begin = st && <Begin st={st} busy={busy} act={act} />;
  let stopped = !!st && !w && st.stopped && !!st.waiting.length;
  let title = w ? (w.asking ? 'Asking the Notes app' : w.of ? `Bringing your notes in${w.app ? ` from ${w.app}` : ''}` : 'Getting ready') : '';
  return (
    <Page>
      <PageHeader title="Notes from other apps" description="Bring your notes out of Notion, Trilium, Apple Notes or Obsidian, with their folders, dates, tags, links and files. They become plain Markdown files of yours. The other app isn’t changed." />
      <Section attn="high">
        <div className="fu-photos">
          {r.error && <ErrorNote error={r.error.message} />}
          <ErrorNote error={error} />
          {!st && !r.error && <Loading />}
          {w && (
            <>
              <Bar title={title} note={w.of ? `${n(w.done)} of ${n(w.of)}${w.bytes ? `, ${size(w.bytes)}` : ''}` : ''} value={w.of ? w.done / w.of : null}>
                <Act onPress={() => act(() => post('/api/import/stop'))}>Stop</Act>
              </Bar>
              <p className="fu-muted">You can close this page and go on with something else. If Fusion or the computer stops, it goes on from here the next time Fusion is open.</p>
              {st!.waiting.length > 1 && <p>{`Next: ${st!.waiting.slice(1).map(x => x.join(', ')).join('; ')}`}</p>}
            </>
          )}
          {stopped && (
            <>
              <h2 className="fu-photohead">Stopped</h2>
              <p>{`What came is here. Still to come: ${st!.waiting.map(x => x.join(', ')).join('; ')}`}</p>
              <div className="fu-capmore fu-photoacts">
                <Act main disabled={busy} onPress={() => act(() => post('/api/import/start'))}>Carry on</Act>
                <Act disabled={busy} onPress={() => act(() => post('/api/import/stop', {forget: true}))}>Leave the rest</Act>
              </div>
            </>
          )}
          {st && !w && !stopped && (st.last && !other && !sending.length ? (
            <Result l={st.last} busy={busy} again={() => act(() => post('/api/import/start'))} />
          ) : begin)}
          {st && (w || stopped || (st.last && !other && !sending.length)) && (other || sending.length ? (w || stopped) && begin : <p><Act disabled={busy} onPress={() => setOther(true)}>Bring more notes</Act></p>)}
        </div>
      </Section>
    </Page>
  );
}
