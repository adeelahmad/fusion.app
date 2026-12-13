// System › Backups: encrypted backups of the catalogue, settings, transcript files and recordings to a drive or a
// remote, each place on its own schedule; the passphrase (and the recovery key, shown once); backing up and checking
// now; and putting a backup back - this computer's, or another's with its passphrase.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Breadcrumbs, Breadcrumb} from '@react-spectrum/s2/Breadcrumbs';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Form} from '@react-spectrum/s2/Form';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Radio, RadioGroup} from '@react-spectrum/s2/RadioGroup';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {TimeField} from '@react-spectrum/s2/TimeField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {parseTime, Time} from '@internationalized/date';
import Delete from '@react-spectrum/s2/icons/Delete';
import Edit from '@react-spectrum/s2/icons/Edit';
import {del, patch, post, useApi} from '../api';
import {ago, dateTime, size} from '../format';
import {useJob} from '../jobs';
import {JobProgress} from '../components/bits';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';

type Kind = 'hours' | 'daily' | 'weekly' | 'manual';
interface Schedule {kind: Kind; hours: number; at: string; day: number}
interface Keep {last: number; daily: number; weekly: number; monthly: number}
interface Place {
  id: string;
  name: string;
  target: string;
  contents: string[];
  schedule: Schedule;
  keep: Keep;
  verify_days: number;
  enabled: boolean;
  remote: boolean;
  last: {name: string; at: number; bytes: number; sent: number; files: number; counts: Record<string, number>; seconds: number} | null;
  error: {at: number; error: string} | null;
  verify: {at: number; ok: boolean; backup: string; pieces: number; checked: number; missing: number; damaged: number; full: boolean} | null;
  next: number | null;
}
interface Status {
  ready: string;
  key: {set: boolean; key_id: string | null};
  machine: string;
  destinations: Place[];
  pending: {backup: string; machine: string; at: number} | null;
  running: string | null;
}
interface BackupRow {name: string; made?: number; host?: string; bytes?: number; counts?: Record<string, number>; contents?: string[]}

const CONTENTS: [string, string, string][] = [
  ['catalogue', 'The catalogue', 'Recordings’ details, transcripts, voices, notes, collections, and the search indexes'],
  ['settings', 'Your settings', 'Settings, AI keys, Ask’s and the notifications’ settings, your workflows'],
  ['transcripts', 'Transcript files', 'The text and subtitle files next to the recordings'],
  ['recordings', 'The recordings', 'The audio and video files themselves (the most space; only new ones are sent)']
];
const LABEL: Record<string, string> = Object.fromEntries(CONTENTS.map(([k, l]) => [k, l]));
const DAYS = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];

function when(s: Schedule): string {
  switch (s.kind) {
    case 'hours': return s.hours === 1 ? 'Every hour' : `Every ${s.hours} hours`;
    case 'daily': return `Every day at ${s.at}`;
    case 'weekly': return `Every ${DAYS[s.day]} at ${s.at}`;
    default: return 'Only when you say';
  }
}

function keeps(k: Keep): string {
  let parts = [k.last && `the last ${k.last}`, k.daily && `one a day for ${k.daily} days`, k.weekly && `one a week for ${k.weekly} weeks`,
    k.monthly && `one a month for ${k.monthly} months`].filter(Boolean);
  return parts.length ? `Keeps ${parts.join(', ')}` : 'Keeps the newest';
}

function timeOf(hm: string): Time {
  try {
    return parseTime(hm);
  } catch {
    return parseTime('02:30');
  }
}

export default function BackupsPage() {
  let res = useApi<Status>('/api/backups');
  let [editing, setEditing] = useState<Place | 'new' | null>(null);
  let [recovery, setRecovery] = useState<string | null>(null);
  let st = res.data;
  if (res.error) {
    return <Page><ErrorNote error={res.error} onRetry={res.reload} /></Page>;
  }
  if (!st) {
    return <Loading />;
  }
  return (
    <Page>
      <PageHeader before={<Breadcrumbs><Breadcrumb href="/system">System</Breadcrumb><Breadcrumb>Backups</Breadcrumb></Breadcrumbs>}
        title="Backups"
        description="Encrypted copies of what Fusion keeps - the catalogue, your settings, the transcript files and the recordings - on a drive or a remote, each place on its own schedule. They open only with your passphrase or the recovery key."
        actions={st.key.set && !st.ready ? <Button variant="accent" onPress={() => setEditing('new')}>Add a place</Button> : undefined} />
      {st.pending && <Pending st={st} />}
      {st.ready ? <Install onDone={res.reload} why={st.ready} /> : (
        <>
          <PassphraseSection set={st.key.set} onRecovery={r => {
            setRecovery(r);
            res.reload();
          }} onChanged={res.reload} />
          {st.key.set && (
            <Section title="Where backups go" description={st.destinations.length ? undefined : 'Nowhere yet: add a drive or folder here, or an rclone remote (Storage sets those up).'}>
              <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
                {st.destinations.map(d => <PlaceCard key={d.id} d={d} running={st!.running === d.id} onEdit={() => setEditing(d)} onChanged={res.reload} />)}
              </div>
            </Section>
          )}
          <RestoreSection st={st} onChanged={res.reload} />
        </>
      )}
      <DialogContainer onDismiss={() => setEditing(null)}>
        {editing && <PlaceDialog place={editing === 'new' ? null : editing} onSaved={() => {
          setEditing(null);
          res.reload();
        }} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setRecovery(null)}>
        {recovery && <RecoveryDialog text={recovery} />}
      </DialogContainer>
    </Page>
  );
}

function Install({why, onDone}: {why: string; onDone: () => void}) {
  let job = useJob(() => onDone());
  return (
    <Section title="One thing first" description={`Backups are encrypted with the cryptography library, which isn't here yet (${why}).`}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center'})}>
        <Button variant="accent" isPending={job.running} onPress={() => job.start(() => post('/api/backups/install'))}>Install it</Button>
      </div>
      <JobProgress job={job} title="Installing" />
    </Section>
  );
}

function Pending({st}: {st: Status}) {
  let [busy, setBusy] = useState(false);
  return (
    <InlineAlert variant="notice">
      <Heading>A restored catalogue is waiting</Heading>
      <Content>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <span>{`Backup ${st.pending!.backup} of ${st.pending!.machine} goes in place when Fusion restarts; what's here now is moved aside, not deleted.`}</span>
          <div><Button variant="accent" isPending={busy} onPress={async () => {
            setBusy(true);
            try {
              await post('/api/backups/apply');
              setTimeout(() => window.location.reload(), 5000);
            } catch (e: any) {
              setBusy(false);
              ToastQueue.negative(e.message);
            }
          }}>Restart Fusion now</Button></div>
        </div>
      </Content>
    </InlineAlert>
  );
}

function PassphraseSection({set, onRecovery, onChanged}: {set: boolean; onRecovery: (r: string) => void; onChanged: () => void}) {
  let [pw, setPw] = useState('');
  let [again, setAgain] = useState('');
  let [old, setOld] = useState('');
  let [changing, setChanging] = useState(false);
  let [busy, setBusy] = useState(false);
  let mismatch = again.length > 0 && pw !== again;
  let submit = async () => {
    setBusy(true);
    try {
      let r = await post<{recovery_key?: string}>('/api/backups/passphrase', set ? {passphrase: pw, [old.replace(/[\s-]/g, '').length === 32 ? 'recovery_key' : 'old']: old} : {passphrase: pw});
      setPw('');
      setAgain('');
      setOld('');
      setChanging(false);
      if (r.recovery_key) {
        onRecovery(r.recovery_key);
      } else {
        ToastQueue.positive('Passphrase changed: each place gets it with its next backup', {timeout: 5000});
        onChanged();
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  if (set && !changing) {
    return (
      <Section title="Passphrase" description="Set. It and the recovery key open these backups on any computer; this computer keeps the key, so backups run by themselves.">
        <div><ActionButton onPress={() => setChanging(true)}><Text>Change the passphrase</Text></ActionButton></div>
      </Section>
    );
  }
  return (
    <Section title={set ? 'Change the passphrase' : 'First, a passphrase'}
      description={set ? 'The current passphrase, or the recovery key, then the new one.' : 'It locks the key the backups are encrypted with. You get a recovery key too, shown once: with either, the backups open anywhere; without both, nobody can open them, Fusion included.'}>
      <Form onSubmit={e => {
        e.preventDefault();
        submit();
      }} styles={style({maxWidth: 420})}>
        {set && <TextField label="Current passphrase or recovery key" type="password" value={old} onChange={setOld} isRequired />}
        <TextField label={set ? 'New passphrase' : 'Passphrase'} type="password" value={pw} onChange={setPw} isRequired
          description="At least 8 characters; a few words you won't forget is good." autoComplete="new-password" />
        <TextField label="Again" type="password" value={again} onChange={setAgain} isRequired autoComplete="new-password"
          errorMessage="The two differ" isInvalid={mismatch} />
        <ButtonGroup>
          {set && <Button variant="secondary" onPress={() => setChanging(false)}>Cancel</Button>}
          <Button type="submit" variant="accent" isPending={busy} isDisabled={pw.length < 8 || pw !== again || (set && !old)}>
            {set ? 'Change it' : 'Set the passphrase'}
          </Button>
        </ButtonGroup>
      </Form>
    </Section>
  );
}

function RecoveryDialog({text}: {text: string}) {
  let [kept, setKept] = useState(false);
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Your recovery key</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
              <span>If the passphrase is forgotten, this opens the backups. It's shown this once: write it down or keep it in a password manager, away from this computer.</span>
              <code className="fu-recovery" aria-label="Recovery key">{text}</code>
              <div><ActionButton onPress={() => navigator.clipboard?.writeText(text).then(() => ToastQueue.positive('Copied', {timeout: 2000}))}><Text>Copy</Text></ActionButton></div>
              <Checkbox isSelected={kept} onChange={setKept}>I've kept it somewhere safe</Checkbox>
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="accent" isDisabled={!kept} onPress={close}>Done</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function PlaceCard({d, running, onEdit, onChanged}: {d: Place; running: boolean; onEdit: () => void; onChanged: () => void}) {
  let job = useJob(() => onChanged());
  let check = useJob(() => onChanged());
  let v = d.verify;
  return (
    <div className="fu-card fu-backup">
      <div className={style({display: 'flex', justifyContent: 'space-between', gap: 12, alignItems: 'start', flexWrap: 'wrap'})}>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0})}>
          <span className={style({font: 'title'})}>{d.name}</span>
          <code className={style({font: 'code-sm', overflowWrap: 'anywhere'})}>{d.target}</code>
          <span className={style({font: 'body-sm'})}>{d.contents.map(c => LABEL[c] || c).join(', ')}</span>
          <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{`${when(d.schedule)}. ${keeps(d.keep)}.${d.verify_days ? ` Checked every ${d.verify_days} days.` : ''}`}</span>
        </div>
        <div className={style({display: 'flex', gap: 4, alignItems: 'center', flexWrap: 'wrap'})}>
          <Button variant="secondary" size="S" isPending={job.running || running} onPress={() => job.start(() => post(`/api/backups/places/${d.id}/now`))}>Back up now</Button>
          <Button variant="secondary" size="S" isPending={check.running} isDisabled={!d.last} onPress={() => check.start(() => post(`/api/backups/places/${d.id}/check`, {full: false}))}>Check</Button>
          <ActionButton isQuiet aria-label={`Change ${d.name}`} onPress={onEdit}><Edit /></ActionButton>
          <DialogTrigger>
            <ActionButton isQuiet aria-label={`Stop backing up to ${d.name}`}><Delete /></ActionButton>
            <AlertDialog variant="destructive" title={`Stop backing up to ${d.name}?`} primaryActionLabel="Stop" onPrimaryAction={async () => {
              await del(`/api/backups/places/${d.id}`);
              onChanged();
            }}>The backups already there stay (delete them there yourself if you want); they can still be put back from Put a backup back.</AlertDialog>
          </DialogTrigger>
        </div>
      </div>
      <dl className="fu-backupfacts">
        <dt>Last</dt>
        <dd>{d.last ? `${dateTime(d.last.at)} (${ago(d.last.at)}): ${size(d.last.bytes)} in ${d.last.files.toLocaleString()} files, ${size(d.last.sent)} sent` : 'Not yet'}</dd>
        <dt>Next</dt>
        <dd>{d.next ? (d.next <= Date.now() / 1000 ? 'Now' : dateTime(d.next)) : 'When you say'}</dd>
        <dt>Checked</dt>
        <dd>{v ? (v.ok ? `${dateTime(v.at)}: fine (${v.checked.toLocaleString()} of ${v.pieces.toLocaleString()} pieces opened)` : `${dateTime(v.at)}: ${v.missing} pieces missing, ${v.damaged} damaged; the next backup sends them again`) : 'Not yet'}</dd>
      </dl>
      {d.error && <InlineAlert variant="negative"><Heading>{`The last backup failed (${ago(d.error.at)})`}</Heading><Content>{d.error.error}</Content></InlineAlert>}
      <JobProgress job={job} title={`Backing up to ${d.name}`} onCancel={job.cancel} done={job.result ? `Backed up: ${size(job.result.sent || 0)} sent` : undefined} />
      <JobProgress job={check} title={`Checking ${d.name}`} done="Checked: fine" />
    </div>
  );
}

function PlaceDialog({place, onSaved}: {place: Place | null; onSaved: () => void}) {
  let [name, setName] = useState(place?.name ?? '');
  let [target, setTarget] = useState(place?.target ?? '');
  let [contents, setContents] = useState<string[]>(place?.contents ?? CONTENTS.map(c => c[0]));
  let [sch, setSch] = useState<Schedule>(place?.schedule ?? {kind: 'daily', hours: 6, at: '02:30', day: 6});
  let [keep, setKeep] = useState<Keep>(place?.keep ?? {last: 7, daily: 7, weekly: 4, monthly: 12});
  let [verifyDays, setVerifyDays] = useState(place?.verify_days ?? 30);
  let [busy, setBusy] = useState(false);
  let save = async (close: () => void) => {
    setBusy(true);
    try {
      let body = {name, target, contents, schedule: sch, keep, verify_days: verifyDays};
      if (place) {
        await patch(`/api/backups/places/${place.id}`, body);
      } else {
        await post('/api/backups/places', body);
      }
      close();
      onSaved();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{place ? `Change ${place.name}` : 'Add a place for backups'}</Heading>
          <Content>
            <Form onSubmit={e => e.preventDefault()}>
              <TextField label="Where" value={target} onChange={setTarget} isRequired isDisabled={!!place} autoFocus={!place}
                description="A folder or drive here (/Volumes/Backup/Fusion), or an rclone remote (gdrive:Backups/Fusion; Storage sets them up)." />
              <TextField label="Name" value={name} onChange={setName} placeholder="Backup drive" />
              <CheckboxGroup label="What goes in" value={contents} onChange={setContents} isRequired>
                {CONTENTS.map(([k, l, h]) => <Checkbox key={k} value={k}><span>{l}</span><span className="fu-checkhelp">{h}</span></Checkbox>)}
              </CheckboxGroup>
              <Picker label="When" selectedKey={sch.kind} onSelectionChange={k => setSch(s => ({...s, kind: k as Kind}))}>
                <PickerItem id="hours">Every few hours</PickerItem>
                <PickerItem id="daily">Every day</PickerItem>
                <PickerItem id="weekly">Every week</PickerItem>
                <PickerItem id="manual">Only when I say</PickerItem>
              </Picker>
              {sch.kind === 'hours' && <NumberField label="Every (hours)" minValue={1} maxValue={168} value={sch.hours} onChange={v => setSch(s => ({...s, hours: v}))} />}
              {sch.kind === 'weekly' && (
                <Picker label="On" selectedKey={String(sch.day)} onSelectionChange={k => setSch(s => ({...s, day: Number(k)}))}>
                  {DAYS.map((d, i) => <PickerItem key={d} id={String(i)}>{d}</PickerItem>)}
                </Picker>
              )}
              {(sch.kind === 'daily' || sch.kind === 'weekly') && (
                <TimeField label="At" value={timeOf(sch.at)} onChange={t => t && setSch(s => ({...s, at: `${String(t.hour).padStart(2, '0')}:${String(t.minute).padStart(2, '0')}`}))} />
              )}
              <div className={style({display: 'grid', gridTemplateColumns: ['1fr', '1fr', '1fr', '1fr'], gap: 12})}>
                <NumberField label="Keep the last" minValue={0} maxValue={1000} value={keep.last} onChange={v => setKeep(k => ({...k, last: v}))} />
                <NumberField label="Days" minValue={0} maxValue={1000} value={keep.daily} onChange={v => setKeep(k => ({...k, daily: v}))} />
                <NumberField label="Weeks" minValue={0} maxValue={1000} value={keep.weekly} onChange={v => setKeep(k => ({...k, weekly: v}))} />
                <NumberField label="Months" minValue={0} maxValue={1000} value={keep.monthly} onChange={v => setKeep(k => ({...k, monthly: v}))} />
              </div>
              <NumberField label="Check them every (days)" minValue={0} maxValue={365} value={verifyDays} onChange={setVerifyDays}
                description="Some pieces fetched, opened and matched; every piece there. 0: never." />
            </Form>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={!target.trim() || !contents.length} onPress={() => save(close)}>{place ? 'Save' : 'Add it'}</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function RestoreSection({st, onChanged}: {st: Status; onChanged: () => void}) {
  let places = st.destinations;
  let [chose, setFrom] = useState('');
  let from = chose || places[0]?.id || 'elsewhere';  // (the first place, once there is one, unless you chose)
  let [target, setTarget] = useState('');
  let [machines, setMachines] = useState<{machine: string; host: string; count: number; newest: string | null; key_id: string}[] | null>(null);
  let [machine, setMachine] = useState(st.machine);
  let [secret, setSecret] = useState('');
  let [list, setList] = useState<BackupRow[] | null>(null);
  let [pick, setPick] = useState<string | null>(null);
  let [what, setWhat] = useState<string[]>([]);
  let [where, setWhere] = useState<'back' | 'folder'>('back');
  let [folder, setFolder] = useState('');
  let [overwrite, setOverwrite] = useState(false);
  let [busy, setBusy] = useState(false);
  let job = useJob(() => onChanged());
  let place = places.find(p => p.id === from);
  let at = place ? place.target : target.trim();
  let creds = () => (secret.replace(/[\s-]/g, '').length === 32 && !secret.includes(' ') ? {recovery_key: secret} : {passphrase: secret});
  let look = async () => {
    setBusy(true);
    setList(null);
    setPick(null);
    try {
      let m = await post<{machines: typeof machines; this: string}>('/api/backups/browse', {target: at});
      setMachines(m.machines);
      let who = m.machines?.some(x => x.machine === machine) ? machine : m.machines?.[0]?.machine;
      if (!who) {
        ToastQueue.info('No backups there', {timeout: 4000});
        return;
      }
      setMachine(who);
      let r = await post<{backups: BackupRow[]}>('/api/backups/browse', {target: at, machine: who, ...(secret ? creds() : {})});
      setList(r.backups);
      if (r.backups[0]) {
        setPick(r.backups[0].name);
        setWhat(r.backups[0].contents || CONTENTS.map(c => c[0]));
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let chosen = list?.find(b => b.name === pick);
  let files = what.some(w => w === 'recordings' || w === 'transcripts');
  return (
    <Section title="Put a backup back" description="The newest, or an older one; all of it or a part. Recordings and transcript files go back now; the catalogue and settings when Fusion restarts (what's here is moved aside, not deleted).">
      <div className={style({display: 'flex', flexDirection: 'column', gap: 16, maxWidth: 720})}>
        <div className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
          <Picker label="From" selectedKey={from} onSelectionChange={k => {
            setFrom(String(k));
            setList(null);
            setMachines(null);
          }} styles={style({width: 260})}>
            {[...places.map(p => <PickerItem key={p.id} id={p.id}>{p.name}</PickerItem>),
              <PickerItem key="elsewhere" id="elsewhere">Somewhere else…</PickerItem>]}
          </Picker>
          {from === 'elsewhere' && <TextField label="Where" value={target} onChange={setTarget} placeholder="/Volumes/Backup/Fusion or remote:path" styles={style({width: 320})} />}
        </div>
        {machines && machines.length > 1 && (
          <Picker label="Whose backups" selectedKey={machine} onSelectionChange={k => {
            setMachine(String(k));
            setList(null);
          }} styles={style({width: 360})}>
            {machines.map(m => <PickerItem key={m.machine} id={m.machine}>{`${m.host}${m.machine === st.machine ? ' (this computer)' : ''}: ${m.count} backups`}</PickerItem>)}
          </Picker>
        )}
        <TextField label="Passphrase or recovery key" type="password" value={secret} onChange={setSecret}
          description="Not needed for this computer's own backups (it keeps the key)." styles={style({maxWidth: 420})} />
        <div><Button variant="secondary" isPending={busy} isDisabled={!at} onPress={look}>Show the backups</Button></div>
        {list && (
          <RadioGroup label="Which" value={pick ?? undefined} onChange={v => {
            setPick(v);
            let b = list!.find(x => x.name === v);
            setWhat(b?.contents || CONTENTS.map(c => c[0]));
          }}>
            {list.map(b => (
              <Radio key={b.name} value={b.name}>
                {b.made ? `${dateTime(b.made)} - ${size(b.bytes || 0)}${b.host ? ` from ${b.host}` : ''}${b.counts ? `: ${Object.entries(b.counts).filter(([, n]) => n).map(([k, n]) => `${n.toLocaleString()} ${(LABEL[k] || k).toLowerCase()}`).join(', ')}` : ''}` : b.name}
              </Radio>
            ))}
          </RadioGroup>
        )}
        {chosen && (
          <>
            <CheckboxGroup label="What to put back" value={what} onChange={setWhat}>
              {CONTENTS.filter(([k]) => !chosen.contents || chosen.contents.includes(k)).map(([k, l]) => <Checkbox key={k} value={k}>{l}</Checkbox>)}
            </CheckboxGroup>
            {files && (
              <RadioGroup label="Recordings and transcript files go" value={where} onChange={v => setWhere(v as 'back' | 'folder')}>
                <Radio value="back">Back where they were (ones there already are left as they are)</Radio>
                <Radio value="folder">Into a folder (their folders as they were, inside it)</Radio>
              </RadioGroup>
            )}
            {files && where === 'folder' && <TextField label="Folder" value={folder} onChange={setFolder} placeholder="/Users/me/Restored" styles={style({maxWidth: 420})} />}
            {files && <Switch isSelected={overwrite} onChange={setOverwrite}>Replace files that are there</Switch>}
            <div>
              <Button variant="accent" isPending={job.running} isDisabled={!what.length || (files && where === 'folder' && !folder.trim())}
                onPress={() => job.start(() => post('/api/backups/restore', {target: at, machine, name: pick, what, to: files && where === 'folder' ? folder : '', overwrite, ...(secret ? creds() : {})}))}>
                Put it back
              </Button>
            </div>
            <JobProgress job={job} title="Putting it back" onCancel={job.cancel}
              done={job.result ? `${job.result.files} files put back${job.result.skipped ? `, ${job.result.skipped} there already` : ''}${job.result.pending ? '; the catalogue and settings go in place when Fusion restarts' : ''}` : undefined} />
          </>
        )}
      </div>
    </Section>
  );
}
