// /capture/browser: Save to Fusion, the browser extension (ADR-208): adding it, the browsers it's in, and allowing one.
// The extension opens this page with ?ask=, the SHA-256 of a key it made; it gets in only once Allow is pressed here.
import {useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, post, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {ago} from '../format';
import {Act, List, PlacePage, Row, State} from '../place/parts';
import {navigate, useLocation} from '../router';
import {countsChanged} from '../shell/counts';
import {Btn} from '../ui/fusion';
import '../send/send.css';

interface Browser {id: string; name: string; added: number; seen: number}
interface View {browsers: Browser[]}

const ADD = {
  chrome: {name: 'Chrome, Edge, Brave or another like them', page: 'chrome://extensions', steps: ['Turn on Developer mode, at the top right.', 'Press Load unpacked and choose the folder above.']},
  firefox: {name: 'Firefox', page: 'about:debugging#/runtime/this-firefox', steps: ['Press Load Temporary Add-on, open the folder above and choose manifest.json.']}
};
type Kind = keyof typeof ADD;

const oops = (e: any) => ToastQueue.negative(e?.message || String(e));
const copy = (text: string, what: string) => navigator.clipboard.writeText(text).then(() => ToastQueue.positive(`${what} copied`, {timeout: 2000}), oops);

/** The extension's question: the same code is in its own window. */
function Ask({ask, name, onDone}: {ask: string; name: string; onDone: () => void}) {
  let [busy, setBusy] = useState(false);
  let allow = async () => {
    setBusy(true);
    try {
      await post('/api/browsers', {ask, name});
      ToastQueue.positive(`${name} is connected. Go back to your page and press the Fusion button.`, {timeout: 8000});
      countsChanged();
      onDone();
      navigate('/capture/browser', {replace: true});
    } catch (e) {
      oops(e);
      setBusy(false);
    }
  };
  let code = `${ask.slice(0, 4)} ${ask.slice(4, 8)}`.toUpperCase();
  return (
    <div className="fu-sendone">
      <div className="fu-sendwhat">
        <b>Let {name} save things to Fusion?</b>
        <p>The extension’s window showed this code. If it was another one, or you didn’t press its button, don’t allow it.</p>
        <p className="fu-askcode">{code}</p>
        <p>It can add what you save, and see the names of your people, tags and collections to offer them. It can’t open anything in your library.</p>
      </div>
      <div className="fu-sendacts"><Btn primary disabled={busy} onPress={() => void allow()}>Allow</Btn><Btn onPress={() => navigate('/capture/browser', {replace: true})}>Don’t allow</Btn></div>
    </div>
  );
}

function Add() {
  let [kind, setKind] = useState<Kind>(/Firefox\//.test(navigator.userAgent) ? 'firefox' : 'chrome');
  let [made, setMade] = useState<{folder: string; shown: boolean} | null>(null);
  let [busy, setBusy] = useState(false);
  let get = async () => {
    setBusy(true);
    try {
      setMade(await post('/api/browsers/extension', {kind, at: window.location.origin, open: true}));
    } catch (e) {
      oops(e);
    }
    setBusy(false);
  };
  let a = ADD[kind];
  return (
    <section className="fu-placelist">
      <div className="fu-placelisthead"><h2>Add it to a browser</h2></div>
      <div className="fu-sendone">
        <fieldset className="fu-sendpick">
          <legend>Your browser</legend>
          {(Object.keys(ADD) as Kind[]).map(k => (
            <label key={k}><input type="radio" name="browser" checked={kind === k} onChange={() => { setKind(k); setMade(null); }} />{ADD[k].name}</label>
          ))}
        </fieldset>
        {!made ? <div className="fu-sendacts"><Btn primary disabled={busy} onPress={() => void get()}>Get the extension</Btn></div> : (
          <ol className="fu-sendsteps">
            <li>The extension is in this folder: <code>{made.folder}</code> <Act label="Copy the folder" onPress={() => void copy(made!.folder, 'Folder')}>Copy</Act></li>
            <li>Open a new tab and go to <code>{a.page}</code> <Act label="Copy the address" onPress={() => void copy(a.page, 'Address')}>Copy</Act></li>
            {a.steps.map(s => <li key={s}>{s}</li>)}
            <li>Press the Fusion button beside the address box. In Chrome it’s under the puzzle piece, where you can pin it.</li>
          </ol>
        )}
        {kind === 'firefox' && <p className="fu-sendsay">Firefox forgets an extension added this way when it closes. It stays once it’s in Firefox’s own list of add-ons, and it isn’t there yet.</p>}
      </div>
    </section>
  );
}

export function BrowserPage() {
  let {params} = useLocation();
  let view = useApi<View>('/api/browsers');
  let ask = params.get('ask') || '';
  let name = (params.get('name') || 'This browser').slice(0, 60);
  let remove = async (b: Browser) => {
    try {
      await del(`/api/browsers/${b.id}`);
      view.reload();
      countsChanged();
      ToastQueue.info(`${b.name} can’t save to Fusion any more.`, {timeout: 4000});
    } catch (e) {
      oops(e);
    }
  };
  if (/^[0-9a-f]{64}$/.test(ask)) {
    return <PlacePage title="Connect a browser"><Ask ask={ask} name={name} onDone={view.reload} /></PlacePage>;
  }
  return (
    <PlacePage title="Browser" lead="Save a page, what you selected or one part of a page from your browser, with a note, people and tags.">
      {view.error && <ErrorNote error={view.error} onRetry={view.reload} />}
      {!view.data ? <Loading /> : view.data.browsers.length > 0 && (
        <List title="Connected">
          {view.data.browsers.map(b => (
            <Row key={b.id} icon="web" title={b.name} meta={b.seen ? `Last saved ${ago(b.seen)}` : 'Nothing saved yet'}
              end={<><State tone="good">Connected</State><Act label={`Remove ${b.name}`} onPress={() => void remove(b)}>Remove</Act></>} />
          ))}
        </List>
      )}
      <Add />
    </PlacePage>
  );
}
