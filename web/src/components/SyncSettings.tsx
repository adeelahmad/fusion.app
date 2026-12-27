// Sync through iCloud Drive, or another folder that's kept the same on several devices (ADR-143): what of yours goes
// into it, the passphrase it's sealed with, and the devices that share it. Everything is off until it's chosen.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {Content} from '@react-spectrum/s2/Content';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {del, get, post, put, useApi} from '../api';
import {ago, plural, size} from '../format';
import {ErrorNote} from './Page';

interface Choices {
  on: boolean; name: string; folder: string; dictionary: boolean; clips: boolean; clip_pictures: boolean;
  clip_days: number; files: boolean; meaning: boolean; kinds: string[];
}
interface Device {
  id: string; name: string; state: 'ready' | 'waiting' | 'locked' | 'elsewhere' | 'odd'; why: string;
  /** Milliseconds since 1970. */
  at: number; files: number; bytes: number; waiting: number;
}
interface View {
  settings: Choices; kinds: string[]; passphrase: boolean; least: number; icloud: boolean; place: string; problem: string;
  clips_on: boolean;
  status: {running: boolean; last: number; error: string; bytes: number; parts: number; devices: Device[]};
}

const KINDS: Record<string, string> = {recording: 'Recordings', video: 'Videos', picture: 'Pictures', document: 'Documents', page: 'Web pages', email: 'Email'};
const column = style({display: 'flex', flexDirection: 'column', gap: 32});
const tight = style({display: 'flex', flexDirection: 'column', gap: 8});
const under = style({display: 'flex', flexDirection: 'column', gap: 12, paddingStart: 48});
const row = style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'});
const h3 = style({font: 'title', margin: 0});

/** Five groups of four, without letters that look alike: about 98 bits. */
function made(): string {
  let letters = 'abcdefghjkmnpqrstuvwxyz23456789';
  let out = '';
  while (out.length < 20) {
    for (let b of crypto.getRandomValues(new Uint8Array(32))) {
      // (only whole rounds of the alphabet, so each letter is as likely)
      if (b < 248 && out.length < 20) {
        out += letters[b % 31];
      }
    }
  }
  return out.match(/.{4}/g)!.join('-');
}

function Passphrase({view, run, busy}: {view: View; run: (c: Promise<View>, said?: string) => Promise<boolean>; busy: boolean}) {
  let [text, setText] = useState('');
  let [shown, setShown] = useState<string | null>(null);
  let [changing, setChanging] = useState(false);
  let save = async () => {
    if (await run(put<View>('/api/sync/passphrase', {passphrase: text.trim()}), 'Passphrase saved')) {
      setText('');
      setShown(null);
      setChanging(false);
    }
  };
  let show = async () => {
    try {
      setShown((await get<{passphrase: string}>('/api/sync/passphrase')).passphrase);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <div className={tight}>
      <h3 className={h3}>Passphrase</h3>
      <span className="fu-muted">Everything is locked with it before it leaves this computer, so Apple can’t read it. Use the same one on each device, at least {view.least} characters long. If you lose it on all of them, choose a new one: nothing on your computers is lost.</span>
      {view.passphrase && !changing ? (
        <div className={row} style={{alignItems: 'center'}}>
          {shown != null && <code style={{fontSize: '1.0625rem', overflowWrap: 'anywhere'}}>{shown}</code>}
          <ActionButton onPress={() => (shown == null ? show() : setShown(null))}>{shown == null ? 'Show it' : 'Hide it'}</ActionButton>
          <ActionButton onPress={() => setChanging(true)}>Change it</ActionButton>
        </div>
      ) : (
        <>
          {changing && <span className="fu-muted">Change it on your other devices too. Until then they can’t read what this one sends.</span>}
          <form className={row} onSubmit={e => { e.preventDefault(); save(); }}>
            <TextField label={changing ? 'New passphrase' : 'Choose one, or type the one from your other device'} value={text} onChange={setText}
              autoComplete="off" spellCheck="false" styles={style({width: 360, maxWidth: 'full'})} />
            <ActionButton onPress={() => setText(made())}>Make one</ActionButton>
            <Button type="submit" variant="accent" isPending={busy} isDisabled={text.trim().length < view.least}>Save</Button>
            {changing && <ActionButton onPress={() => { setChanging(false); setText(''); }}>Cancel</ActionButton>}
          </form>
        </>
      )}
    </div>
  );
}

const STATES: Record<Device['state'], (d: Device) => {tone: 'positive' | 'notice' | 'neutral' | 'negative'; text: string}> = {
  ready: d => (d.waiting ? {tone: 'notice', text: `${plural(d.waiting, 'part')} still on the way`} : {tone: 'positive', text: 'Up to date'}),
  waiting: () => ({tone: 'notice', text: 'Still on its way from iCloud'}),
  locked: () => ({tone: 'negative', text: 'It has another passphrase. Use the same one on both.'}),
  elsewhere: () => ({tone: 'neutral', text: 'It has another namespace open, so nothing is shared with this one'}),
  odd: d => ({tone: 'negative', text: d.why})
};

function DeviceRow({d, run}: {d: Device; run: (c: Promise<View>, said?: string) => Promise<boolean>}) {
  let s = STATES[d.state](d);
  let name = d.name || 'A device';
  return (
    <li className={style({display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap', paddingY: 8, borderWidth: 0, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'})}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0})}>
        <strong>{name}</strong>
        <StatusLight variant={s.tone} size="S">{s.text}</StatusLight>
        <span className="fu-muted">{[d.at ? `Sent ${ago(d.at / 1000)}` : '', d.files ? `${plural(d.files, 'file')} to search` : '', d.bytes ? size(d.bytes) : ''].filter(Boolean).join(' · ')}</span>
      </div>
      <DialogTrigger>
        <ActionButton aria-label={`Remove ${name}`}>Remove</ActionButton>
        <AlertDialog variant="destructive" title={`Remove ${name}?`} primaryActionLabel="Remove" cancelLabel="Cancel"
          onPrimaryAction={() => run(del<View>(`/api/sync/devices/${d.id}`), `${name} removed`)}>
          What it sent is deleted from the folder, and its files leave this computer’s search. Clips and words that came from it stay. If sync is still on there, it comes back: turn it off there first.
        </AlertDialog>
      </DialogTrigger>
    </li>
  );
}

export function SyncSettings() {
  let res = useApi<View>('/api/sync');
  let [busy, setBusy] = useState(false);
  let [folder, setFolder] = useState<string | null>(null);
  let v = res.data;
  let running = !!v?.status.running;
  let on = !!v?.settings.on;
  let {setData} = res;
  // what the others send comes in while the page is open
  useEffect(() => {
    if (!on) {
      return;
    }
    let poll = setInterval(() => get<View>('/api/sync').then(setData, () => {}), running ? 1500 : 10000);
    return () => clearInterval(poll);
  }, [on, running, setData]);
  let run = async (call: Promise<View>, said?: string) => {
    setBusy(true);
    try {
      setData(await call);
      if (said) {
        ToastQueue.positive(said, {timeout: 4000});
      }
      return true;
    } catch (e: any) {
      ToastQueue.negative(e.message);
      return false;
    } finally {
      setBusy(false);
    }
  };
  if (!v) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  let s = v.settings;
  let change = (c: Partial<Choices>) => run(put<View>('/api/sync', c));
  let nothing = !s.dictionary && !s.clips && !s.files;
  let missing = !v.passphrase ? 'Choose a passphrase below first.' : v.problem || (nothing ? 'Choose what to sync below.' : '');
  let own = folder ?? s.folder;
  return (
    <div className={column} style={{maxWidth: 720}}>
      <div className={tight}>
        <Switch isSelected={s.on} isDisabled={busy || (!s.on && (!v.passphrase || !!v.problem))} onChange={x => change({on: x})}>Sync with your other devices</Switch>
        {missing && <span className="fu-muted">{missing}</span>}
        {s.on && (
          <div className={row} style={{alignItems: 'center'}}>
            {v.status.error
              ? <StatusLight variant="negative">{v.status.error}</StatusLight>
              : <StatusLight variant={running ? 'informative' : 'positive'}>{running ? 'Syncing' : v.status.last ? `Synced ${ago(v.status.last / 1000)}. ${size(v.status.bytes)} from this computer.` : 'On'}</StatusLight>}
            <ActionButton isDisabled={busy || running} onPress={() => run(post<View>('/api/sync/now'))}>Sync now</ActionButton>
          </div>
        )}
      </div>

      <div className={tight}>
        <h3 className={h3}>What to sync</h3>
        <span className="fu-muted">Each device chooses for itself. It sends and takes in only what’s on here.</span>
        <Switch isSelected={s.dictionary} isDisabled={busy} onChange={dictionary => change({dictionary})}>Dictionary and snippets</Switch>
        <Switch isSelected={s.clips} isDisabled={busy} onChange={clips => change({clips})}>Clipboard history</Switch>
        {s.clips && (
          <div className={under}>
            {!v.clips_on && (
              <InlineAlert variant="notice">
                <Heading>The clipboard history is off on this computer</Heading>
                <Content>What you copy on your other devices arrives once it’s on. <a href="/clipboard">Open Clipboard</a></Content>
              </InlineAlert>
            )}
            <Checkbox isSelected={s.clip_pictures} isDisabled={busy} onChange={clip_pictures => change({clip_pictures})}>Pictures too</Checkbox>
            <NumberField label="From the last (days)" minValue={0} maxValue={36500} value={s.clip_days} isDisabled={busy}
              onChange={clip_days => Number.isFinite(clip_days) && clip_days !== s.clip_days && change({clip_days})}
              description={s.clip_days ? 'Older clips stay where they were copied.' : '0: all of them.'} styles={style({width: 280, maxWidth: 'full'})} />
            <span className="fu-muted">What you leave out of the history isn’t synced either. Deleting a clip deletes it on every device.</span>
          </div>
        )}
        <Switch isSelected={s.files} isDisabled={busy} onChange={files => change({files})}>Search index: find your files’ words from any device</Switch>
        {s.files && (
          <div className={under}>
            <span className="fu-muted">Transcripts, document text, names and dates go. The files themselves don’t.</span>
            <CheckboxGroup label="Of these" value={s.kinds} isDisabled={busy} orientation="horizontal" onChange={kinds => change({kinds})}>
              {v.kinds.map(k => <Checkbox key={k} value={k}>{KINDS[k] || k}</Checkbox>)}
            </CheckboxGroup>
            <Checkbox isSelected={s.meaning} isDisabled={busy} onChange={meaning => change({meaning})}>Search by meaning too (takes more room)</Checkbox>
          </div>
        )}
      </div>

      <Passphrase view={v} run={run} busy={busy} />

      <div className={tight}>
        <h3 className={h3}>Where</h3>
        <form className={row} onSubmit={async e => { e.preventDefault(); if (await change({folder: own.trim()})) { setFolder(null); } }}>
          <TextField label="Folder" value={own} onChange={setFolder} placeholder="iCloud Drive" autoComplete="off" spellCheck="false"
            description={s.folder ? 'Empty: iCloud Drive.' : v.icloud ? 'Empty: iCloud Drive, in a folder called Fusion Sync.' : 'iCloud Drive isn’t on here. Any folder that another app keeps the same on your devices works.'}
            styles={style({width: 360, maxWidth: 'full'})} />
          {own.trim() !== s.folder && <Button type="submit" variant="secondary" isPending={busy}>Use this folder</Button>}
        </form>
        <NameField name={s.name} busy={busy} onSave={name => change({name})} />
      </div>

      {s.on && (
        <div className={tight}>
          <h3 className={h3}>Your other devices</h3>
          {v.status.devices.length ? (
            <ul aria-label="Devices" style={{margin: 0, padding: 0, listStyle: 'none'}}>{v.status.devices.map(d => <DeviceRow key={d.id} d={d} run={run} />)}</ul>
          ) : <span className="fu-muted">None yet. Turn sync on in Fusion on another computer with the same Apple account and passphrase. It can take a few minutes to arrive.</span>}
        </div>
      )}

      {(s.on || v.status.parts > 0) && (
        <div>
          <DialogTrigger>
            <Button variant="secondary">Turn off and remove this computer’s files</Button>
            <AlertDialog variant="destructive" title="Remove this computer’s synced files?" primaryActionLabel="Remove" cancelLabel="Cancel"
              onPrimaryAction={() => run(del<View>('/api/sync'), 'Sync is off, and this computer’s files are gone from the folder')}>
              Sync turns off here and what this computer sent is deleted from the folder. Everything on this computer stays. Your other devices can’t search its files any more.
            </AlertDialog>
          </DialogTrigger>
        </div>
      )}
    </div>
  );
}

function NameField({name, busy, onSave}: {name: string; busy: boolean; onSave: (n: string) => Promise<boolean>}) {
  let [text, setText] = useState<string | null>(null);
  let now = text ?? name;
  return (
    <form className={row} onSubmit={async e => { e.preventDefault(); if (await onSave(now)) { setText(null); } }}>
      <TextField label="This computer’s name" value={now} onChange={setText} maxLength={60} autoComplete="off" styles={style({width: 360, maxWidth: 'full'})} />
      {now.trim() !== name && <Button type="submit" variant="secondary" isPending={busy}>Save the name</Button>}
    </form>
  );
}
