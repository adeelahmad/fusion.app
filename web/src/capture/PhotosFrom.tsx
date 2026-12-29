// /capture/photos and /capture/google-photos (ADR-151, ADR-195): a photo library out of iCloud Photos or Google Photos into
// plain folders, from Apple's or Google's own download or the Photos app on this Mac, and whether anything is missing.
// Nothing at Apple or Google is ever changed.
import {ReactNode, useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {post, useApi} from '../api';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {ago, plural, size} from '../format';
import {Act, Facts} from '../place/parts';

interface Report {
  of: number; here: number; new: number; twice: number; live: number; before: number; favourites: number; albums: number; undated: number;
  bytes: number; left_hidden: number; left_deleted: number; others: number; as_listed: number; failed: [string, string][]; missing: number;
}
interface Last {
  to: string; app: boolean; paths: string[]; want: {hidden: boolean; deleted: boolean}; library: boolean; ended: number | null; report: Report | null;
  parts_missing: string[]; undated_rows: number; unsure: number; some: boolean; error: string; whole: boolean;
  check: {at: number; right: number; wrong: string[]} | null;
}
interface Work {from: Whose; checking: boolean; looking: boolean; since: number; done: number; of: number; name: string; bytes: number}
type Whose = 'apple' | 'google';
const NAME = {apple: 'Apple', google: 'Google'};
/** Where a missing one can be looked for. */
const SITE = {apple: 'icloud.com/photos', google: 'photos.google.com'};
interface State {mac: boolean; usual: string; last: Last | null; work: Work | null}
interface Seen {
  paths: string[]; pictures: number; videos: number; live: number; others: number; hidden: number; deleted: number; favourites: number;
  albums: number; listed: number; missing: number; parts_missing: string[]; bytes: number; bytes_all: number; free: number | null; apple: boolean; google: boolean; archived: number;
}

const n = (x: number) => x.toLocaleString();

function Working({w, onStop}: {w: Work; onStop: () => void}) {
  let title = w.checking ? 'Checking every file' : w.looking ? 'Looking through your library' : w.of ? 'Bringing your photos over' : 'Getting ready';
  let note = w.looking ? (w.done ? `${n(w.done)} so far` : 'If macOS asks, choose Allow Full Access.') : w.of ? `${n(w.done)} of ${n(w.of)}${w.bytes ? `, ${size(w.bytes)} this time` : ''}` : '';
  return (
    <div className="fu-capwork" role="group" aria-label={title}>
      <div><b>{title}</b><span>{note}</span><Act onPress={onStop}>Stop</Act></div>
      <progress aria-label={title} max={1} {...(w.of ? {value: w.done / w.of} : {})} />
      <p className="fu-muted">{w.checking ? 'Each file is read again and compared with the list made when it came.' : 'You can close this page. If Fusion or the computer stops, it goes on from here the next time Fusion is open.'}</p>
    </div>
  );
}

/** The last import: whether it's all here, and what isn't. */
function Result({l, whose, busy, act}: {l: Last; whose: Whose; busy: boolean; act: (ask: () => Promise<any>) => void}) {
  let r = l.report;
  let again = () => act(() => post('/api/photos/start', {from: whose, app: l.app, paths: l.paths, to: l.to, hidden: l.want.hidden, deleted: l.want.deleted, library: l.library}));
  let whole = !!r && l.whole && !l.error && !l.parts_missing.length && !l.some;
  let checked = l.check && !l.check.wrong.length && r && l.check.at >= (l.ended || 0);
  let wrong: ReactNode[] = [
    l.error && l.error !== 'Stopped.' && l.error,
    !!l.parts_missing.length && `Not all of ${NAME[whose]}’s files are there: ${l.parts_missing.join(', ')}. Download them, put them with the others, then carry on.`,
    l.some && 'The Photos app let Fusion see only some of your photos. In System Settings › Privacy & Security › Photos, choose Full Access for Fusion, then carry on.',
    !!r?.missing && `${plural(r.missing, 'file')} in ${NAME[whose]}’s lists ${r.missing === 1 ? 'wasn’t' : 'weren’t'} in what it sent. Their names are in “Not in the download.txt”: look for them at ${SITE[whose]}.`,
    !!r?.failed.length && `${plural(r.failed.length, 'file')} didn’t come. Carry on to try again.`
  ].filter(Boolean);
  return (
    <>
      <h2 className="fu-photohead">{l.error === 'Stopped.' ? 'Stopped' : !r ? 'It didn’t finish' : whole ? `All ${n(r.here)} are here` : `${n(r.here)} of ${n(r.of)} are here`}</h2>
      {wrong.map((w, i) => <p key={i} className="fu-capnote" data-bad>{w}</p>)}
      {!!r?.failed.length && <ul className="fu-plainlist">{r.failed.slice(0, 20).map(([f, why], i) => <li key={i}>{f}: {why}</li>)}</ul>}
      {r && (
        <Facts rows={[
          ['Folder', <span className="fu-cappath">{l.to}</span>], ['Size', size(r.bytes)], ['Live Photos', r.live ? n(r.live) : ''], ['Edited, with the original kept', r.before ? n(r.before) : ''],
          ['Favourites', r.favourites ? n(r.favourites) : ''], ['Albums', r.albums ? n(r.albums) : ''], ['Same file twice, kept once', r.twice ? n(r.twice) : ''],
          ['Match the checksum Apple listed', r.as_listed ? n(r.as_listed) : ''], ['No date', r.undated ? n(r.undated) : ''], ['Hidden, not brought', r.left_hidden ? n(r.left_hidden) : ''],
          ['Recently deleted, not brought', r.left_deleted ? n(r.left_deleted) : ''], ['Other files', r.others ? n(r.others) : ''],
          ['Album pictures Fusion couldn’t place', l.unsure ? n(l.unsure) : ''],
          ['Checked', l.check ? `${ago(l.check.at / 1000)}, ${l.check.wrong.length ? `${plural(l.check.wrong.length, 'file')} changed or gone` : `all ${n(l.check.right)} files as they came`}` : 'Not yet']
        ]} />
      )}
      {!!l.check?.wrong.length && <ul className="fu-plainlist">{l.check.wrong.slice(0, 20).map(w => <li key={w}>{w}</li>)}</ul>}
      <div className="fu-capmore fu-photoacts">
        {(!whole || !!l.check?.wrong.length) && <Act main disabled={busy} onPress={again}>Carry on</Act>}
        {r && <Act main={whole && !checked} disabled={busy} onPress={() => act(() => post('/api/photos/check', {from: whose}))}>Check every file</Act>}
        {whole && <Act disabled={busy} onPress={again}>Look for new ones</Act>}
        <Act href="/photos">See them in Photos</Act>
      </div>
      {whole && <p className="fu-muted">{checked ? `Before you turn off ${whose === 'apple' ? 'iCloud' : 'Google'} Photos, copy the folder to a second disk. Turning it off, or deleting anything at ${NAME[whose]}, is yours to do: Fusion never does.`
        : `Check every file, then copy the folder to a second disk, before you turn off ${whose === 'apple' ? 'iCloud' : 'Google'} Photos.`}</p>}
    </>
  );
}

function Options({seen, hidden, setHidden, deleted, setDeleted, library, setLibrary, app}: {
  seen: Seen | null; app: boolean; hidden: boolean; setHidden: (v: boolean) => void; deleted: boolean; setDeleted: (v: boolean) => void; library: boolean; setLibrary: (v: boolean) => void;
}) {
  return (
    <div className="fu-photoopts">
      <Switch isSelected={library} onChange={setLibrary}>Read them into your library, with albums as collections</Switch>
      {(app || !!seen?.hidden) && <Switch isSelected={hidden} onChange={setHidden}>{`Bring the hidden ones too${seen ? ` (${n(seen.hidden)})` : ''}, in a folder of their own`}</Switch>}
      {!app && !!seen?.deleted && <Switch isSelected={deleted} onChange={setDeleted}>{`Bring the recently deleted ones too (${n(seen.deleted)})`}</Switch>}
    </div>
  );
}

function Begin({st, whose, act, busy}: {st: State; whose: Whose; busy: boolean; act: (ask: () => Promise<any>) => void}) {
  let [app, setApp] = useState(false);
  let [path, setPath] = useState('');
  let [to, setTo] = useState(st.last?.to || st.usual);
  let [seen, setSeen] = useState<Seen | null>(null);
  let [looking, setLooking] = useState(false);
  let [error, setError] = useState('');
  let [hidden, setHidden] = useState(false);
  let [deleted, setDeleted] = useState(false);
  let [library, setLibrary] = useState(true);
  let look = async (paths: string[]) => {
    setLooking(true);
    setError('');
    setSeen(null);
    try {
      let got = await post<Seen>('/api/photos/look', {from: whose, paths, to});
      if (got.paths.length) {
        setSeen(got);
      } else {
        setError(`There’s nothing called “${whose === 'apple' ? 'iCloud Photos' : 'takeout'}” in Downloads. Paste the folder ${NAME[whose]}’s files are in.`);
      }
    } catch (e: any) {
      setError(e.message);
    } finally {
      setLooking(false);
    }
  };
  let start = () => act(() => post('/api/photos/start', {from: whose, app, paths: seen?.paths || [], to, hidden, deleted, library}));
  let options = <Options {...{seen, app, hidden, setHidden, deleted, setDeleted, library, setLibrary}} />;
  let where = <TextField UNSAFE_style={{width: '100%', maxWidth: 560}} label="Put them in" value={to} onChange={setTo} description="Any folder of yours, on any disk. They stay plain files that open without Fusion." />;
  return (
    <>
      {st.mac && whose === 'apple' && (
        <div className="fu-capmore fu-photoacts" role="group" aria-label="Where from">
          <button type="button" className={`fu-btn${app ? '' : ' fu-on'}`} aria-pressed={!app} onClick={() => setApp(false)}>From Apple’s download</button>
          <button type="button" className={`fu-btn${app ? ' fu-on' : ''}`} aria-pressed={app} onClick={() => setApp(true)}>From the Photos app on this Mac</button>
        </div>
      )}
      {app ? (
        <>
          <p>Fusion asks the Photos app for every picture and video. Originals that are only in iCloud are downloaded first, so it can take days for a large library. When macOS asks, choose <b>Allow Full Access</b>: that’s the only kind that can read them all. Fusion only reads.</p>
          {where}
          {options}
          <Button variant="accent" isDisabled={busy || !to.trim()} onPress={start}>Bring them over</Button>
        </>
      ) : (
        <>
          {whose === 'google' ? (
            <ol className="fu-placesteps">
              <li>Go to <a href="https://takeout.google.com/settings/takeout/custom/photo" target="_blank" rel="noreferrer">takeout.google.com</a>: <b>Google Photos</b> is picked already. Press <b>Next step</b>, keep <b>.zip</b>, choose <b>50 GB</b> files, then <b>Create export</b>.</li>
              <li>Google writes to you when it’s ready, in minutes or a few days. Download every file within 7 days, into one folder. You don’t need to unzip them.</li>
              <li>Show Fusion where they are.</li>
            </ol>
          ) : <ol className="fu-placesteps">
            <li>Go to <a href="https://privacy.apple.com" target="_blank" rel="noreferrer">privacy.apple.com</a>, choose <b>Request a copy of your data</b>, tick only <b>iCloud Photos</b>, and pick the largest file size. This doesn’t work while Advanced Data Protection is on.</li>
            <li>Apple writes to you when it’s ready, which can take a week. Download every file within 14 days, into one folder. You don’t need to unzip them.</li>
            <li>Show Fusion where they are.</li>
          </ol>}
          <form className="fu-photopath" onSubmit={e => {
            e.preventDefault();
            void look([path]);
          }}>
            <TextField UNSAFE_style={{flex: '1 1 320px', maxWidth: 560}} label={`Folder or zip file from ${NAME[whose]}`} value={path} onChange={setPath} placeholder={whose === 'apple' ? '~/Downloads/iCloud Photos' : '~/Downloads/takeout-…-001.zip'} />
            <Button variant="secondary" type="submit" isPending={looking} isDisabled={!path.trim()}>Look inside</Button>
            <Button variant="secondary" isDisabled={looking} onPress={() => look([])}>Find it in Downloads</Button>
          </form>
          <ErrorNote error={error} />
          {seen && (
            <>
              {!(whose === 'apple' ? seen.apple : seen.google) && <p className="fu-capnote" data-bad>Nothing in here says it’s from {NAME[whose]}. Check it’s the right folder: every file in it would be copied.</p>}
              <Facts rows={[
                ['Pictures', n(seen.pictures)], ['Videos', n(seen.videos)], ['Live Photos', seen.live ? n(seen.live) : ''], ['Favourites', seen.favourites ? n(seen.favourites) : ''], ['Archived', seen.archived ? n(seen.archived) : ''], ['Albums', seen.albums ? n(seen.albums) : ''],
                ['Other files', seen.others ? n(seen.others) : ''], ['Size', size(seen.bytes_all)], ['Free on the disk', seen.free == null ? '' : size(seen.free)]
              ]} />
              {!!seen.parts_missing.length && <p className="fu-capnote" data-bad>{`Not all of ${NAME[whose]}’s files are there: ${seen.parts_missing.join(', ')}. You can start, and add them later.`}</p>}
              {where}
              {options}
              <Button variant="accent" isDisabled={busy || !to.trim()} onPress={start}>Bring them over</Button>
            </>
          )}
        </>
      )}
    </>
  );
}

export function PhotosFrom({whose}: {whose: Whose}) {
  let r = useApi<State>(`/api/photos?from=${whose}`);
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  let [other, setOther] = useState(false);
  let st = r.data;
  let working = !!st?.work;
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
  useEffect(() => {
    if (!working) {
      return;
    }
    let t = setInterval(r.reload, 1000);
    return () => clearInterval(t);
  }, [working]);
  return (
    <Page>
      <PageHeader title={`Photos from ${NAME[whose]}`} description={whose === 'apple'
        ? 'Bring your photo library out of iCloud into folders of your own: originals, edits, Live Photos, videos, dates, albums and favourites. Fusion never changes or deletes anything at Apple.'
        : 'Bring everything out of Google Photos into folders of your own: originals, edits, moving photos, videos, dates, places, captions, albums and favourites. Fusion never changes or deletes anything at Google.'} />
      <Section attn="high">
        <div className="fu-photos">
          {r.error && <ErrorNote error={r.error.message} />}
          <ErrorNote error={error} />
          {!st ? !r.error && <Loading /> : st.work && st.work.from !== whose ? <p>{`Fusion is bringing your photos from ${NAME[st.work.from]} now. This one can start when that’s done.`}</p> : st.work ? <Working w={st.work} onStop={() => act(() => post('/api/photos/stop', {from: whose}))} />
            : st.last && !other ? (
              <>
                <Result l={st.last} whose={whose} busy={busy} act={act} />
                <p><Act disabled={busy} onPress={() => setOther(true)}>Bring from somewhere else</Act></p>
              </>
            ) : <Begin st={st} whose={whose} busy={busy} act={act} />}
        </div>
      </Section>
    </Page>
  );
}
