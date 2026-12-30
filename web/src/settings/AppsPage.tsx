// /settings/apps: apps that ask the library as if it were an AI model (ADR-211). Each has a key of its own, shown once.
import {useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, post, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {ago} from '../format';
import {Act, List, PlacePage, Row} from '../place/parts';
import {Btn} from '../ui/fusion';
import '../send/send.css';

interface App {id: string; name: string; added: number; seen: number}

const oops = (e: any) => ToastQueue.negative(e?.message || String(e));
const copy = (text: string, what: string) => navigator.clipboard.writeText(text).then(() => ToastQueue.positive(`${what} copied`, {timeout: 2000}), oops);

export function AppsPage() {
  let view = useApi<{apps: App[]}>('/api/app-keys');
  let [name, setName] = useState('');
  let [made, setMade] = useState<{name: string; key: string} | null>(null);
  let [busy, setBusy] = useState(false);
  let address = `${window.location.origin}/library/v1`;
  let make = async () => {
    if (!name.trim() || busy) {
      return;
    }
    setBusy(true);
    try {
      let r = await post<{key: string}>('/api/app-keys', {name: name.trim()});
      setMade({name: name.trim(), key: r.key});
      setName('');
      view.reload();
    } catch (e) {
      oops(e);
    }
    setBusy(false);
  };
  let remove = async (a: App) => {
    try {
      await del(`/api/app-keys/${a.id}`);
      setMade(null);
      view.reload();
      ToastQueue.info(`${a.name} can’t ask your library any more.`, {timeout: 4000});
    } catch (e) {
      oops(e);
    }
  };
  return (
    <PlacePage title="Apps that ask" lead="A chat app or a program that takes an OpenAI-compatible address can ask your library. It gets answers with their sources; it can’t change anything.">
      {view.error && <ErrorNote error={view.error} onRetry={view.reload} />}
      {!view.data ? <Loading /> : view.data.apps.length > 0 && (
        <List title="Apps with a key">
          {view.data.apps.map(a => (
            <Row key={a.id} icon="assistant" title={a.name} meta={a.seen ? `Last asked ${ago(a.seen)}` : 'Hasn’t asked yet'}
              end={<Act label={`Remove ${a.name}`} onPress={() => void remove(a)}>Remove</Act>} />
          ))}
        </List>
      )}
      <section className="fu-placelist">
        <div className="fu-placelisthead"><h2>Connect an app</h2></div>
        {!made ? (
          <form className="fu-sendone" onSubmit={e => {
            e.preventDefault();
            void make();
          }}>
            <label htmlFor="app-name">Which app is it for?</label>
            <input id="app-name" className="fu-input" value={name} onChange={e => setName(e.target.value)} maxLength={60} autoComplete="off" />
            <div className="fu-sendacts"><Btn primary disabled={busy || !name.trim()} onPress={() => void make()}>Make a key</Btn></div>
          </form>
        ) : (
          <div className="fu-sendone">
            <p>In {made.name}, add an OpenAI-compatible provider with these:</p>
            <ol className="fu-sendsteps">
              <li>Address: <code>{address}</code> <Act label="Copy the address" onPress={() => void copy(address, 'Address')}>Copy</Act></li>
              <li>Key: <code>{made.key}</code> <Act label="Copy the key" onPress={() => void copy(made!.key, 'Key')}>Copy</Act></li>
              <li>Model: <code>fusion</code> for a quick answer, <code>fusion-deep</code> for one that’s researched and checked.</li>
            </ol>
            <p>The key is shown this once. Whoever has it can ask about everything in your library.</p>
            <div className="fu-sendacts"><Btn onPress={() => setMade(null)}>Done</Btn></div>
          </div>
        )}
        <p className="fu-sendsay">What an app asks is kept in Chats, like your own questions. The app has to be on this computer, or on a device in your mesh.</p>
      </section>
    </PlacePage>
  );
}
