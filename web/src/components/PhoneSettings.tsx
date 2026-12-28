// The iPhone and iPad app with its keyboard (ADR-139, ADR-142): pairing one, the devices paired, and what each may do:
// open the library, add to it and answer what waits, read the clipboard history. A device pairs by a QR code that works once, for 10 minutes, and reaches this Fusion over
// its Cloudflare tunnel first, then the mesh; it keeps the dictionary itself and asks for the rest.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {del, get, patch, post, useApi} from '../api';

interface Phone {
  id: string;
  name: string;
  model: string;
  /** Seconds since 1970; 0: never. */
  added: number;
  seen: number;
  library: boolean;
  change: boolean;
  clips: boolean;
}

/** What a device may do, each with its own switch. */
const MAY: {key: 'library' | 'change' | 'clips'; label: string}[] = [
  {key: 'library', label: 'Library'},
  {key: 'change', label: 'Add and change'},
  {key: 'clips', label: 'Clipboard history'},
];

interface PhonesView {
  phones: Phone[];
  pairing: {state: 'none' | 'waiting' | 'paired' | 'expired'; phone?: string; url?: string; qr?: string; seconds_left?: number};
  addresses: {kind: 'tunnel' | 'quick' | 'mesh'; url: string}[];
}

const REACH: Record<string, string> = {tunnel: 'your Cloudflare tunnel', quick: 'a quick tunnel', mesh: 'the mesh'};

function seen(at: number): string {
  if (!at) {
    return 'Not used yet';
  }
  let minutes = Math.floor((Date.now() / 1000 - at) / 60);
  if (minutes < 60) {
    return minutes < 2 ? 'Used just now' : `Used ${minutes} minutes ago`;
  }
  return `Last used ${new Date(at * 1000).toLocaleDateString(undefined, {day: 'numeric', month: 'short', year: 'numeric'})}`;
}

function Pairing({view, setView}: {view: PhonesView; setView: (v: PhonesView) => void}) {
  let [busy, setBusy] = useState(false);
  let p = view.pairing;
  let waiting = p.state === 'waiting';
  let [left, setLeft] = useState(p.seconds_left ?? 0);
  useEffect(() => {
    if (!waiting) {
      return;
    }
    let tick = setInterval(() => setLeft(l => Math.max(0, l - 1)), 1000);
    let poll = setInterval(() => {
      get<PhonesView>('/api/phones').then(v => {
        setView(v);
        let name = v.phones.find(x => x.id === v.pairing.phone)?.name;
        if (v.pairing.state === 'paired' && name) {
          ToastQueue.positive(`${name} is paired`, {timeout: 5000});
        }
      }, () => {});
    }, 2000);
    return () => { clearInterval(tick); clearInterval(poll); };
  }, [waiting]);
  let run = async (call: Promise<PhonesView>) => {
    setBusy(true);
    try {
      let v = await call;
      setView(v);
      setLeft(v.pairing.seconds_left ?? 0);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let clock = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')}`;
  return (
    <>
      <div>
        <Button variant="accent" isPending={busy} isDisabled={!view.addresses.length} onPress={() => run(post<PhonesView>('/api/phones/pair', {}))}>
          {waiting ? 'New code' : 'Pair a device'}
        </Button>
      </div>
      {waiting && p.qr && (
        <div className="fu-section" data-attn="high" style={{gap: 12}}>
          <div className={style({display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 12, flexWrap: 'wrap'})}>
            <strong>Scan this with the iPhone or iPad’s camera</strong>
            <ActionButton onPress={() => run(del<PhonesView>('/api/phones/pair'))}>Cancel</ActionButton>
          </div>
          <div className={style({display: 'flex', gap: 24, flexWrap: 'wrap', alignItems: 'center'})}>
            <figure className={style({display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 4, margin: 0})}>
              <div role="img" aria-label="Pairing code" style={{width: 220, height: 220, background: 'white', padding: 8, borderRadius: 8}}
                dangerouslySetInnerHTML={{__html: p.qr.replace('<svg', '<svg width="100%" height="100%"')}} />
              <figcaption className="fu-muted">{`Works once, for ${clock} more`}</figcaption>
            </figure>
            <ol className={style({margin: 0, paddingStart: 20, display: 'flex', flexDirection: 'column', gap: 4, maxWidth: 420})}>
              <li>Put the Fusion app on the device first: connect it to a Mac and run make iphone in Fusion’s folder.</li>
              <li>Point the camera at the code and tap the link. Fusion opens and pairs.</li>
              <li>In the app, open More › Set up to turn on the keyboard.</li>
              <li>It can search and open your library, and add to it. Turn either off beside its name here.</li>
            </ol>
          </div>
          <div>
            <ActionButton onPress={() => navigator.clipboard.writeText(p.url!).then(() => ToastQueue.positive('Pairing link copied', {timeout: 2000}))}>Copy the link instead</ActionButton>
          </div>
        </div>
      )}
      {p.state === 'expired' && <StatusLight variant="notice">The code ran out before a device used it. Press Pair a device for a new one.</StatusLight>}
    </>
  );
}

function PhoneRow({p, setView}: {p: Phone; setView: (v: PhonesView) => void}) {
  let [asking, setAsking] = useState(false);
  let [busy, setBusy] = useState(false);
  let run = async (call: Promise<PhonesView>) => {
    setBusy(true);
    try {
      setView(await call);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className={style({display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap', paddingY: 8, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'})}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <strong>{p.name}</strong>
        <span className="fu-muted">{[p.model !== p.name && p.model, seen(p.seen)].filter(Boolean).join(' · ')}</span>
      </div>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
        {MAY.map(m => (
          <Switch key={m.key} isSelected={p[m.key]} isDisabled={busy}
            onChange={on => run(patch<PhonesView>(`/api/phones/${p.id}`, {[m.key]: on}))}>
            {m.label}
          </Switch>
        ))}
        {asking ? (
          <>
            <Button variant="negative" isPending={busy} onPress={() => run(del<PhonesView>(`/api/phones/${p.id}`))}>{`Unpair ${p.name}`}</Button>
            <ActionButton onPress={() => setAsking(false)}>Cancel</ActionButton>
          </>
        ) : <ActionButton onPress={() => setAsking(true)}>Unpair</ActionButton>}
      </div>
    </div>
  );
}

export function PhoneSettings() {
  let res = useApi<PhonesView>('/api/phones');
  if (res.error) {
    return <InlineAlert variant="negative"><Heading>iPhone and iPad</Heading><Content>{res.error.message}</Content></InlineAlert>;
  }
  let v = res.data;
  if (!v) {
    return null;
  }
  let kinds = v.addresses.map(a => a.kind);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      {kinds.length ? (
        <span className="fu-muted">{`Devices reach this Fusion over ${kinds.map(k => REACH[k]).join(', then ')}.`}</span>
      ) : (
        <InlineAlert variant="notice">
          <Heading>A phone can’t reach this Fusion yet</Heading>
          <Content>Turn on a Cloudflare tunnel in Settings › Sign-in and remote access, or the mesh above, then come back.</Content>
        </InlineAlert>
      )}
      {kinds.length === 1 && kinds[0] === 'quick' && (
        <InlineAlert variant="notice">
          <Heading>A quick tunnel’s address changes</Heading>
          <Content>Each time Fusion starts, a quick tunnel gets a new address, and a paired phone has to pair again. Use a tunnel with your own domain, or the mesh, for one that stays.</Content>
        </InlineAlert>
      )}
      <Pairing view={v} setView={res.setData} />
      {v.phones.length > 0 && (
        <div className={style({display: 'flex', flexDirection: 'column'})}>
          {v.phones.map(p => <PhoneRow key={p.id} p={p} setView={res.setData} />)}
        </div>
      )}
    </div>
  );
}
