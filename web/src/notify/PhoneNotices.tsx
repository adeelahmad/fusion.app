// Settings › Notifications › On your phone and watch: turning notices on where you are, or how to on your phone, the
// devices told, and what of. And the same offer, once, when Fusion opens from a phone's Home Screen.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {Link} from '@react-spectrum/s2/Link';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {del, get, post, put, useApi} from '../api';
import {Section} from '../components/Page';
import type {RemoteView} from '../components/RemoteApp';
import {dateTime} from '../format';
import {atHome, canPush, deviceKind, keepTold, notNow, offerHere, onHomeScreen, PushDevice, PushView, thisDevice, turnOff, turnOn} from './push';

const small = style({font: 'body-xs', color: 'neutral-subdued', margin: 0});
const steps = style({font: 'body-sm', margin: 0, paddingStart: 20, display: 'flex', flexDirection: 'column', gap: 4, maxWidth: 520});
const row = style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'});

function wrong(e: any) {
  ToastQueue.negative(e?.message || String(e));
}

/** What to do on an iPhone or iPad that has Fusion open in Safari. */
function AddFirst({kind}: {kind: string}) {
  return (
    <ol className={steps}>
      <li>Tap Share, then Add to Home Screen, and leave Open as Web App on.</li>
      <li>Open Fusion from the Home Screen and sign in.</li>
      <li>{`Tap Tell this ${kind}, then Allow.`}</li>
    </ol>
  );
}

/** How to on a phone, from the computer. */
function FromHere() {
  let remote = useApi<RemoteView>('/api/remote-app');
  let r = remote.data;
  let address = r?.on && r.address.startsWith('https://') ? r.address.replace(/\/$/, '') : '';
  let code = useApi<PushView>(address ? `/api/push?for=${encodeURIComponent(`${address}/settings/notifications`)}` : null);
  if (!r) {
    return remote.error ? <p className={small}>{remote.error.message}</p> : null;
  }
  if (!address) {
    return (
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8, alignItems: 'start'})}>
        <span className={style({font: 'body-sm', maxWidth: 640})}>Your phone needs an address it can open Fusion at. Turn on
          Open Fusion from anywhere, with a sign-in, then come back here for the code to scan.</span>
        <Link href="/settings/account">Sign-in and remote access</Link>
      </div>
    );
  }
  return (
    <div className={style({display: 'flex', gap: 24, flexWrap: 'wrap', alignItems: 'center'})}>
      {code.data?.qr && (
        <div role="img" aria-label={`Code for ${address}`} style={{width: 168, height: 168, background: 'white', padding: 8, borderRadius: 8}}
          dangerouslySetInnerHTML={{__html: code.data.qr.replace('<svg', '<svg width="100%" height="100%"')}} />
      )}
      <ol className={steps}>
        <li>{`Scan this with your phone’s camera, or open ${address.replace('https://', '')}, and sign in.`}</li>
        <li>On an iPhone or iPad: tap Share, then Add to Home Screen, and open Fusion from there.</li>
        <li>Turn notices on when Fusion offers to, or on this page.</li>
        <li>An Apple Watch shows them while your iPhone is locked and you’re wearing it.</li>
      </ol>
      {r.tunnel === 'quick' && (
        <p className={small}>This address is a quick one: when it changes, notices still come, but a tap on one opens nothing until you
          do this again. <Link href="/settings/account">Your own domain</Link> stays.</p>
      )}
    </div>
  );
}

function DeviceRow({d, here, onView}: {d: PushDevice; here: boolean; onView: (v: PushView) => void}) {
  let [busy, setBusy] = useState(false);
  let act = async (f: () => Promise<PushView>) => {
    setBusy(true);
    try {
      onView(await f());
    } catch (e) {
      wrong(e);
    } finally {
      setBusy(false);
    }
  };
  let test = () => act(async () => {
    let v = await post<PushView>(`/api/push/devices/${d.id}/test`);
    if (v.sent) {
      ToastQueue.positive('Sent. It shows there in a few seconds.');
    }
    return v;
  });
  let remove = () => act(async () => {
    if (here) {
      await turnOff();
    }
    return del<PushView>(`/api/push/devices/${d.id}`);
  });
  return (
    <li>
      <div>
        <span className={style({font: 'ui', fontWeight: 'bold'})}>{here ? `${d.name} (this one)` : d.name}</span>
        <span className={small}>{d.problem || (d.told ? `Last told ${dateTime(d.told)}` : `Added ${dateTime(d.added)}, not told of anything yet`)}{` · through ${d.through}`}</span>
      </div>
      <div className={row}>
        {!d.gone && <ActionButton isDisabled={busy} onPress={test} aria-label={`Send a test to ${d.name}`}>Send a test</ActionButton>}
        <ActionButton isDisabled={busy} onPress={remove} aria-label={`Remove ${d.name}`}>Remove</ActionButton>
      </div>
    </li>
  );
}

export function PhoneNotices() {
  let data = useApi<PushView>('/api/push');
  let [changed, setChanged] = useState<PushView | null>(null);
  let [busy, setBusy] = useState(false);
  let [more, setMore] = useState(false);
  let v = changed || data.data;
  if (!v) {
    return data.error ? <Section title="On your phone and watch"><p className={small}>{data.error.message}</p></Section> : null;
  }
  let kind = deviceKind();
  let mobile = kind !== 'computer';
  let mine = v.devices.find(d => d.id === thisDevice() && !d.gone);
  let offer = !mine && !atHome() && canPush();
  let on = async () => {
    setBusy(true);
    try {
      setChanged(await turnOn(v.key));
    } catch (e) {
      wrong(e);
    } finally {
      setBusy(false);
    }
  };
  let kinds = async (chosen: string[]) => {
    let set: Record<string, boolean> = {};
    for (let k of v.kinds) {
      if (k.on !== chosen.includes(k.kind)) {
        set[k.kind] = chosen.includes(k.kind);
      }
    }
    try {
      setChanged(await put<PushView>('/api/push', {kinds: set}));
    } catch (e) {
      wrong(e);
    }
  };
  return (
    <Section title="On your phone and watch" flush
      description="In a few seconds, with Fusion closed there. Free: no app store, no account. What a notice says is locked on this computer for that device, so Apple or Google carry it without reading it.">
      <div className="fu-phonenotices">
        {offer && (
          <Button variant="accent" isPending={busy} onPress={on} styles={style({alignSelf: 'start'})}>{`Tell this ${kind === 'Android phone' ? 'phone' : kind}`}</Button>
        )}
        {!mine && !offer && mobile && (!onHomeScreen()
          ? <AddFirst kind={kind} />
          : <span>This device can’t take notices: it needs iOS or iPadOS 16.4 or later.</span>)}
        {!mobile && <FromHere />}
        {v.devices.length > 0 && (
          <ul className="fu-notekinds" aria-label="Devices told">
            {v.devices.map(d => <DeviceRow key={d.id} d={d} here={d.id === thisDevice()} onView={setChanged} />)}
          </ul>
        )}
        {v.devices.length > 0 && (
          <CheckboxGroup label="What they’re told of" value={v.kinds.filter(k => k.on).map(k => k.kind)} onChange={kinds}
            description="Not during quiet hours, and not what’s off below.">
            {v.kinds.filter(k => more || k.on || k.usual).map(k => <Checkbox key={k.kind} value={k.kind}>{k.label}</Checkbox>)}
          </CheckboxGroup>
        )}
        {v.devices.length > 0 && !more && (
          <ActionButton onPress={() => setMore(true)} styles={style({alignSelf: 'start'})}>More to be told of</ActionButton>
        )}
        <p className={small}>This computer has to be on and awake: email that comes while it’s asleep is told of when it wakes.</p>
      </div>
    </Section>
  );
}

/** Offered once, when Fusion is opened from a phone's Home Screen; also where a changed address is told to Fusion. */
export function PhoneOffer() {
  let [open, setOpen] = useState(offerHere);
  let [busy, setBusy] = useState(false);
  let key = useApi<PushView>(open ? '/api/push' : null);
  useEffect(() => {
    keepTold(() => get<PushView>('/api/push').then(v => v.key)).catch(() => {});
  }, []);
  if (!open || !key.data || window.location.pathname === '/settings/notifications') {
    return null;
  }
  let on = async () => {
    setBusy(true);
    try {
      await turnOn(key.data!.key);
      ToastQueue.positive('Done. Fusion tells this device from now on.');
      setOpen(false);
    } catch (e) {
      wrong(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="fu-phoneoffer" role="region" aria-label="Notices on this device">
      <span>{`Hear about important email on this ${deviceKind() === 'Android phone' ? 'phone' : deviceKind()}?`}</span>
      <div className={row}>
        <Button variant="accent" isPending={busy} onPress={on}>Turn on</Button>
        <Button variant="secondary" onPress={() => { notNow(); setOpen(false); }}>Not now</Button>
      </div>
    </div>
  );
}
