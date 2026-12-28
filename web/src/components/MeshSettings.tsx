// The mesh (ADR-080): Fusion is the certificate authority of a private Nebula network for your phones, laptops and
// other Fusion machines. "Add a device" signs the key the device made (Mobile Nebula: Share public key) and shows the
// QR codes to scan; without a key, Fusion makes one and shows it once. Revoking a device is one click, with Undo.
// The tunnel runs inside Fusion while the mesh is on: devices reach this machine's web app at its mesh address (the
// status line says what it's doing and which devices are connected). Fusion runs it by itself (ADR-102): a compute
// node joins this machine's mesh when the two link up, gets renewed certificates, and leaves when revoked; the
// machine relays for two devices that can't reach each other directly. Joining by itself can be turned off here, and
// a node can leave by hand.
// "Add a phone" is one click: the mesh turns on, the phone gets a name, and one QR opens a join page on the phone over
// the home network (once, for 10 minutes) with Mobile Nebula's store links and fusion.yml, the whole site with its key.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Content} from '@react-spectrum/s2/Content';
import {Disclosure, DisclosurePanel, DisclosureTitle} from '@react-spectrum/s2/Disclosure';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {del, get, post, put, useApi} from '../api';

interface MeshDevice {
  id: string;
  name: string;
  kind: 'phone' | 'laptop' | 'fusion';
  address: string;
  address6?: string | null;
  groups: string[];
  this: boolean;
  revoked: number | null;
  expired: boolean;
  days_left: number;
  fingerprints: string[];
}

interface MeshView {
  enabled: boolean;
  port: number;
  public_addresses: string[];
  network: string;
  network6?: string | null;
  ca: {name: string; fingerprints: string[]; not_after: number} | null;
  devices: MeshDevice[];
  blocklist: string[];
  lighthouses: string[];
  kinds: string[];
  tunnel: Tunnel;
  auto_nodes: boolean;
  ipv6: boolean;
  member: {hub: string; address: string; address6?: string | null; joined: number; not_after: number; lighthouses: {address: string; at: string[]}[]} | null;
}

interface Tunnel {
  state: 'running' | 'off' | 'failed' | 'stopped';
  message: string;
  address: string;
  served_ports: number[];
  peers: {name: string; address: string; seen_at: string; since: number; version: number}[];
  relays?: {between: [string, string]; established: boolean}[];
}

interface Joining {
  device: MeshDevice;
  cert_pem: string;
  ca_pem: string;
  cert_qr: string;
  ca_qr: string;
  config: string;
  steps: string[];
  lighthouse: {address: string; reach: string[]};
  private_key_pem?: string;
  private_key_qr?: string;
  private_key_note?: string;
}

const KIND_LABEL: Record<string, string> = {phone: 'Phone', laptop: 'Laptop', fusion: 'Fusion machine'};

function download(name: string, text: string) {
  let url = URL.createObjectURL(new Blob([text], {type: 'text/yaml'}));
  let a = document.createElement('a');
  a.href = url;
  a.download = name;
  a.click();
  URL.revokeObjectURL(url);
}

function Qr({svg, label}: {svg: string; label: string}) {
  return (
    <figure className={style({display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 4, margin: 0})}>
      <div role="img" aria-label={label} style={{width: 220, height: 220, background: 'white', padding: 8, borderRadius: 8}}
        dangerouslySetInnerHTML={{__html: svg.replace('<svg', '<svg width="100%" height="100%"')}} />
      <figcaption className="fu-muted">{label}</figcaption>
    </figure>
  );
}

function JoinPanel({j, onClose}: {j: Joining; onClose: () => void}) {
  let copy = (text: string, what: string) => navigator.clipboard.writeText(text).then(() => ToastQueue.positive(`${what} copied`, {timeout: 2000}));
  return (
    <div className="fu-section" data-attn="high" style={{gap: 12}}>
      <div className={style({display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 12, flexWrap: 'wrap'})}>
        <strong>{`${j.device.name}: ${j.device.address}`}</strong>
        <ActionButton onPress={onClose}>Done</ActionButton>
      </div>
      <ol className={style({margin: 0, paddingStart: 20, display: 'flex', flexDirection: 'column', gap: 4})}>
        {j.steps.map(s => <li key={s}>{s}</li>)}
      </ol>
      {j.private_key_pem && (
        <InlineAlert variant="notice">
          <Heading>Private key</Heading>
          <Content>{j.private_key_note} Copy it to the device now; anyone with it can join as this device.</Content>
        </InlineAlert>
      )}
      <div className={style({display: 'flex', gap: 24, flexWrap: 'wrap'})}>
        {j.device.kind === 'phone' && j.private_key_qr && <Qr svg={j.private_key_qr} label="Private key" />}
        {j.device.kind === 'phone' && <Qr svg={j.cert_qr} label="Certificate" />}
        {j.device.kind === 'phone' && <Qr svg={j.ca_qr} label="CA" />}
      </div>
      <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
        {j.private_key_pem && <Button variant="secondary" onPress={() => copy(j.private_key_pem!, 'Private key')}>Copy private key</Button>}
        <Button variant="secondary" onPress={() => copy(j.cert_pem, 'Certificate')}>Copy certificate</Button>
        <Button variant="secondary" onPress={() => copy(j.ca_pem, 'CA')}>Copy CA</Button>
        <Button variant={j.device.kind === 'phone' ? 'secondary' : 'accent'} onPress={() => download('fusion-mesh.yml', j.config)}>Download Nebula config</Button>
      </div>
    </div>
  );
}

interface PhoneLink {
  state: 'none' | 'waiting' | 'joined' | 'expired' | 'cancelled' | 'joining';
  name?: string;
  url?: string | null;
  qr?: string | null;
  seconds_left?: number;
  device?: string | null;
}

function AddPhone({onJoined}: {onJoined: () => void}) {
  let [link, setLink] = useState<PhoneLink | null>(null);
  let [busy, setBusy] = useState(false);
  let [left, setLeft] = useState(0);
  let waiting = link?.state === 'waiting' || link?.state === 'joining';
  useEffect(() => {
    if (!waiting) {
      return;
    }
    let tick = setInterval(() => setLeft(l => Math.max(0, l - 1)), 1000);
    let poll = setInterval(() => {
      get<PhoneLink>('/api/mesh/phone').then(l => {
        setLink(l);
        if (l.state === 'joined') {
          ToastQueue.positive(`${l.name} joined the mesh`, {timeout: 5000});
          onJoined();
        }
      }, () => {});
    }, 2000);
    return () => { clearInterval(tick); clearInterval(poll); };
  }, [waiting]);
  let start = async () => {
    setBusy(true);
    try {
      let l = await post<PhoneLink>('/api/mesh/phone', {});
      setLink(l);
      setLeft(l.seconds_left ?? 600);
      onJoined();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let cancel = () => del<PhoneLink>('/api/mesh/phone').then(setLink, e => ToastQueue.negative(e.message));
  let clock = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')}`;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
        <Button variant="accent" isPending={busy} onPress={start}>{waiting ? 'New link' : 'Add a phone'}</Button>
        <span className="fu-muted">One QR: the phone gets Mobile Nebula and its Fusion site from it. Turns the mesh on if it's off.</span>
      </div>
      {waiting && link?.qr && (
        <div className="fu-section" data-attn="high" style={{gap: 12}}>
          <div className={style({display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 12, flexWrap: 'wrap'})}>
            <strong>{`Scan this with ${link.name}'s camera`}</strong>
            <ActionButton onPress={cancel}>Cancel</ActionButton>
          </div>
          <div className={style({display: 'flex', gap: 24, flexWrap: 'wrap', alignItems: 'center'})}>
            <Qr svg={link.qr} label={`Works once, for ${clock} more`} />
            <ol className={style({margin: 0, paddingStart: 20, display: 'flex', flexDirection: 'column', gap: 4, maxWidth: 420})}>
              <li>The page that opens links to Mobile Nebula in the App Store and Google Play.</li>
              <li>Tap Download Fusion site on it.</li>
              <li>In Mobile Nebula: tap +, From file, pick fusion.yml, type a name (like Fusion), Save, turn it on and allow the VPN.</li>
            </ol>
          </div>
          <span className="fu-muted">{`The phone must be on the same Wi-Fi as this computer. Link: ${link.url}`}</span>
        </div>
      )}
      {link?.state === 'joined' && <StatusLight variant="positive">{`${link.name} joined. It's in the list below; revoke it there if it wasn't you.`}</StatusLight>}
      {link?.state === 'expired' && <StatusLight variant="notice">The link ran out before the phone downloaded its site. Press Add a phone for a new one.</StatusLight>}
    </div>
  );
}

function AddDevice({onAdded}: {onAdded: (j: Joining) => void}) {
  let [name, setName] = useState('');
  let [kind, setKind] = useState<string>('phone');
  let [key, setKey] = useState('');
  let [busy, setBusy] = useState(false);
  let add = async () => {
    setBusy(true);
    try {
      let j = await post<Joining>('/api/mesh/devices', {name: name.trim() || KIND_LABEL[kind], kind, public_key: key});
      setName('');
      setKey('');
      onAdded(j);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <form onSubmit={e => { e.preventDefault(); add(); }} className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
        <TextField label="Name" placeholder={KIND_LABEL[kind]} value={name} onChange={setName} autoFocus styles={style({width: 224})} />
        <Picker label="Kind" selectedKey={kind} onSelectionChange={k => setKind(String(k))} styles={style({width: 160})}>
          <PickerItem id="phone">Phone</PickerItem>
          <PickerItem id="laptop">Laptop</PickerItem>
          <PickerItem id="fusion">Fusion machine</PickerItem>
        </Picker>
        <Button type="submit" variant="accent" isPending={busy}>Add device</Button>
      </div>
      <TextField label="Its public key (optional)" value={key} onChange={setKey}
        description={kind === 'phone'
          ? 'In Mobile Nebula: add a site, open Certificate, Share public key, and paste it here. Leave empty and Fusion makes a key for it instead (shown once).'
          : 'From nebula-cert keygen on the machine. Leave empty and Fusion makes a key for it (shown once, in its config).'} />
    </form>
  );
}

function DeviceRow({d, onChanged, onShow}: {d: MeshDevice; onChanged: () => void; onShow: (j: Joining) => void}) {
  let [busy, setBusy] = useState<string | null>(null);
  let change = async (what: string, body: object) => {
    setBusy(what);
    try {
      let j = await put<Joining>(`/api/mesh/devices/${d.id}`, body);
      onChanged();
      return j;
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(null);
    }
  };
  let revoke = async () => {
    if (await change('revoke', {revoked: true})) {
      ToastQueue.neutral(`${d.name} can no longer reach your Fusion machines.`, {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => { put(`/api/mesh/devices/${d.id}`, {revoked: false}).then(onChanged, e => ToastQueue.negative(e.message)); }
      });
    }
  };
  let status = d.revoked ? 'Revoked' : d.expired ? 'Expired' : `${d.days_left} days left`;
  return (
    <div className={style({display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap', paddingY: 8, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'})}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <strong>{d.this ? `${d.name} (this machine)` : d.name}</strong>
        <span className="fu-muted">{`${KIND_LABEL[d.kind] ?? d.kind} · ${d.address}${d.address6 ? ` · ${d.address6}` : ''}`}</span>
      </div>
      <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
        <StatusLight variant={d.revoked || d.expired ? 'negative' : d.days_left < 30 ? 'notice' : 'positive'}>{status}</StatusLight>
        {!d.this && !d.revoked && <ActionButton onPress={() => get<Joining>(`/api/mesh/devices/${d.id}`).then(onShow, e => ToastQueue.negative(e.message))}>Show codes</ActionButton>}
        {!d.revoked && <ActionButton isPending={busy === 'renew'} onPress={async () => { let j = await change('renew', {renew: true}); if (j && !d.this) onShow(j); }}>Renew</ActionButton>}
        {!d.this && !d.revoked && <ActionButton isPending={busy === 'revoke'} onPress={revoke}>Revoke</ActionButton>}
        {d.revoked && <ActionButton isPending={busy === 'restore'} onPress={() => change('restore', {revoked: false})}>Restore</ActionButton>}
      </div>
    </div>
  );
}

function TunnelStatus({t}: {t: Tunnel}) {
  if (t.state === 'failed') {
    return <InlineAlert variant="negative"><Heading>The tunnel isn't running</Heading><Content>{t.message}</Content></InlineAlert>;
  }
  if (t.state !== 'running') {
    return null;
  }
  let open = t.served_ports.map(p => `http://${t.address}:${p}`).join(' or ');
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <span>{t.message}{open && ` On a connected device, open ${open}.`}</span>
      <span className="fu-muted">
        {t.peers.length
          ? `Connected: ${t.peers.map(p => `${p.name} (${p.address}, from ${p.seen_at})`).join(', ')}`
          : 'No device is connected right now.'}
      </span>
      {!!t.relays?.length && (
        <span className="fu-muted">
          {`Relaying between ${t.relays.map(r => `${r.between[0]} and ${r.between[1]}${r.established ? '' : ' (starting)'}`).join(', ')}, which can't reach each other directly.`}
        </span>
      )}
    </div>
  );
}

export function MeshSettings() {
  let res = useApi<MeshView>('/api/mesh');
  let [joining, setJoining] = useState<Joining | null>(null);
  let [busy, setBusy] = useState(false);
  let [publicText, setPublicText] = useState<string | null>(null);
  if (res.error) {
    return <InlineAlert variant="negative"><Heading>Mesh</Heading><Content>{res.error.message}</Content></InlineAlert>;
  }
  let m = res.data;
  if (!m) {
    return null;
  }
  let set = async (body: object) => {
    setBusy(true);
    try {
      res.setData(await put<MeshView>('/api/mesh', body));
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let shownPublic = publicText ?? m.public_addresses.join(', ');
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <div className={style({display: 'flex', gap: 16, alignItems: 'center', flexWrap: 'wrap'})}>
        <Switch isSelected={m.enabled} isDisabled={busy} onChange={on => set({enabled: on})}>Take part in the mesh</Switch>
        {m.ca && <span className="fu-muted">{`${m.ca.name} · network ${m.network}${m.network6 ? ` and ${m.network6}` : ''}`}</span>}
      </div>
      <TunnelStatus t={m.tunnel} />
      {m.member ? (
        <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
          <span>{`This machine is on ${m.member.hub}'s mesh as ${m.member.address}${m.member.address6 ? ` (${m.member.address6})` : ''}; Fusion renews its certificate by itself.`}</span>
          <Button variant="secondary" isPending={busy} onPress={() => set({leave: true})}>Leave</Button>
        </div>
      ) : null}
      <Switch isSelected={m.auto_nodes} isDisabled={busy} onChange={on => set({auto_nodes: on})}>
        {m.ca ? 'Fusion machines linked in Nodes join this mesh by themselves' : "Join a linked Fusion machine's mesh by itself"}
      </Switch>
      <Switch isSelected={m.ipv6} isDisabled={busy || (!!m.ca && !m.network6)} onChange={on => set({ipv6: on})}>
        IPv6 addresses inside the mesh too
      </Switch>
      <span className="fu-muted">{m.ca && !m.network6
        ? 'This mesh was made when Fusion had IPv4 only. Reset it to have IPv6: every device then joins again.'
        : 'Each machine’s IPv6 address ends with its IPv4 one. A device gets it with its next certificate; leave this off if a device has IPv6 turned off.'}</span>
      {!m.member && <AddPhone onJoined={res.reload} />}
      {!m.member && (
        <Disclosure>
          <DisclosureTitle>Add a device another way (the key stays on the device)</DisclosureTitle>
          <DisclosurePanel>
            <AddDevice onAdded={j => { setJoining(j); res.reload(); }} />
          </DisclosurePanel>
        </Disclosure>
      )}
      {joining && <JoinPanel j={joining} onClose={() => setJoining(null)} />}
      {m.devices.length > 0 && (
        <div className={style({display: 'flex', flexDirection: 'column'})}>
          {m.devices.map(d => <DeviceRow key={d.id} d={d} onChanged={res.reload} onShow={setJoining} />)}
        </div>
      )}
      <Disclosure>
        <DisclosureTitle>Reaching this machine</DisclosureTitle>
        <DisclosurePanel>
          <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
            <TextField label="Public address" placeholder="home.example.com:4242" value={shownPublic} onChange={setPublicText}
              description={m.lighthouses.length ? `Devices reach this machine at ${m.lighthouses.join(', ')}.` : 'Where devices outside your home reach this machine (a forwarded port or a relay), as host:port.'}
              styles={style({width: 320})} />
            <NumberField label="Port" value={m.port} minValue={1} maxValue={65535} onChange={p => p && p !== m.port && set({port: p})} styles={style({width: 120})} />
            <Button variant="secondary" isPending={busy} isDisabled={publicText === null} onPress={() => set({public_addresses: shownPublic}).then(() => setPublicText(null))}>Save</Button>
          </div>
        </DisclosurePanel>
      </Disclosure>
    </div>
  );
}
