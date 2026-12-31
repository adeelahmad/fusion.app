// System › Backups: encrypted backups to a drive or a cloud drive. One press on a place Fusion found starts them; the
// recovery key is shown once. Each place says how its backups are; and a backup is put back from here - this
// computer's, or another's with its recovery key.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Badge} from '@react-spectrum/s2/Badge';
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
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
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
import {LockedSection} from './LockedSection';
import {VaultSection} from '../components/Vault';
import {GpgHint, GpgKeys} from '../components/GpgKeys';
import type {GpgKey} from '../components/GpgKeys';
import {EnterForm} from '../ui/EnterForm';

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
  last: {name: string; at: number; bytes: number; sent: number; files: number; counts: Record<string, number>; sizes?: Record<string, number>; largest?: {path: string; bytes: number}[]; seconds: number; away?: number; unread?: number} | null;
  error: {at: number; error: string} | null;
  verify: {at: number; ok: boolean; backup: string; pieces: number; checked: number; missing: number; damaged: number; restored?: number | null; full: boolean} | null;
  partial: {at: number; bytes: number; total: number} | null;
  state: 'good' | 'first' | 'waiting' | 'problem';
  say: string;
  next: number | null;
}
interface Status {
  key: {set: boolean; key_id: string | null; passphrase: boolean; kept: boolean; gpg: GpgKey[]};
  machine: string;
  destinations: Place[];
  pending: {backup: string; machine: string; at: number} | null;
  running: string | null;
  read?: number;
  of?: number;
}
interface Suggested {name: string; target: string; kind: 'drive' | 'cloud'; free: number | null; fits: boolean | null; contents: string[]; provider?: string}
interface BackupRow {name: string; made?: number; host?: string; bytes?: number; counts?: Record<string, number>; sizes?: Record<string, number>; contents?: string[]; partial?: boolean}

const CONTENTS: [string, string, string][] = [
  ['catalogue', 'The catalogue', 'Recordings’ details, transcripts, voices, notes, collections, and the search indexes'],
  ['settings', 'Your settings', 'Settings, keys, chats, workflows, paired devices, and models you taught'],
  ['transcripts', 'Transcript files', 'The text and subtitle files next to the recordings'],
  ['recordings', 'Recordings and other files', 'The audio, video, pictures, documents and email themselves (the most space; only new ones are sent)']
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
  let reload = res.reload;
  let live = !!st?.running;
  // (a backup may start by itself: a look now and then, and often while one runs)
  useEffect(() => {
    let timer = setInterval(reload, live ? 2000 : 30000);
    return () => clearInterval(timer);
  }, [live, reload]);
  if (res.error && !st) {
    return <Page><ErrorNote error={res.error} onRetry={res.reload} /></Page>;
  }
  if (!st) {
    return <Loading />;
  }
  let added = (r: Added) => {
    setEditing(null);
    if (r.recovery_key) {
      setRecovery(r.recovery_key);
    }
    // the first backup starts right away; how far it is shows on the place
    post(`/api/backups/places/${r.place.id}/now`).then(reload, reload);
  };
  let some = st.destinations.length > 0;
  return (
    <Page>
      <PageHeader before={<Breadcrumbs><Breadcrumb href="/system">System</Breadcrumb><Breadcrumb>Backups</Breadcrumb></Breadcrumbs>}
        title="Backups"
        description="Pick a place once. Fusion then backs up by itself, sends only what changed, goes on after an interruption, and checks that the backups can be put back. They're encrypted before they leave this computer."
        actions={some ? <Button variant="accent" onPress={() => setEditing('new')}>Add a place</Button> : undefined} />
      {st.pending && <Pending st={st} />}
      {some ? (
        <Section title="Where backups go">
          <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
            {st.destinations.map(d => <PlaceCard key={d.id} d={d} running={st!.running === d.id} read={st!.read} of={st!.of} onEdit={() => setEditing(d)} onChanged={reload} />)}
          </div>
        </Section>
      ) : <Suggestions onAdded={added} onElsewhere={() => setEditing('new')} />}
      {some && <KeySection st={st} onRecovery={r => {
        setRecovery(r);
        reload();
      }} onChanged={reload} />}
      {some && <LockedSection key={st.key.key_id} />}
      {some && <VaultSection />}
      <RestoreSection st={st} onChanged={reload} />
      <BeforeUpdates />
      <DialogContainer onDismiss={() => setEditing(null)}>
        {editing && <PlaceDialog place={editing === 'new' ? null : editing} onAdded={added} onSaved={() => {
          setEditing(null);
          reload();
        }} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setRecovery(null)}>
        {recovery && <RecoveryDialog text={recovery} onKept={reload} />}
      </DialogContainer>
    </Page>
  );
}

/** Whether it reads like a recovery key, however it was typed or pasted. It may still be a passphrase, so both are tried. */
const isKey = (text: string) => /^[a-z0-7]{32}$/i.test(text.replace(/[^a-z0-9]/gi, ''));

interface Added {place: {id: string; name: string}; recovery_key: string | null}

/** The places this computer has now, each a press away from having backups. */
function Suggestions({onAdded, onElsewhere}: {onAdded: (r: Added) => void; onElsewhere: () => void}) {
  let res = useApi<{places: Suggested[]; everything: number; small: number}>('/api/backups/suggested');
  let [busy, setBusy] = useState<string | null>(null);
  let use = async (p: Suggested) => {
    setBusy(p.target);
    try {
      onAdded(await post<Added>('/api/backups/places', {target: p.target, name: p.name, contents: p.contents}));
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(null);
    }
  };
  let d = res.data;
  return (
    <Section title="Where should backups go?"
      description={d?.everything ? `Everything takes about ${size(d.everything)} the first time. After that, only what changed is sent.` : undefined}>
      {res.error && <ErrorNote error={res.error} onRetry={res.reload} />}
      {!d && !res.error && <span className={style({font: 'body', color: 'neutral-subdued'})}>Looking for drives…</span>}
      {d && !d.places.length && <span className={style({font: 'body', color: 'neutral-subdued'})}>No other drive is plugged in, and no cloud drive is set up in Storage. Plug one in and look again, or pick a folder.</span>}
      <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
        {d?.places.map(p => (
          <div key={p.target} className="fu-card fu-pad fu-backup">
            <div className={style({display: 'flex', justifyContent: 'space-between', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
              <div className={style({display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0})}>
                <span className={style({font: 'title-sm'})}>{p.name}</span>
                <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
                  {p.kind === 'cloud' ? 'Cloud drive from Storage' : `${size(p.free || 0)} free${p.fits ? '' : '. Too small for the recordings and other files: everything else goes in'}`}
                </span>
              </div>
              <Button variant="accent" isPending={busy === p.target} isDisabled={!!busy && busy !== p.target} aria-label={`Back up here: ${p.name}`} onPress={() => use(p)}>Back up here</Button>
            </div>
          </div>
        ))}
        <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
          <Button variant="secondary" onPress={onElsewhere}>Pick a folder or remote</Button>
          <Button variant="secondary" fillStyle="outline" isPending={res.loading} onPress={res.reload}>Look again</Button>
        </div>
      </div>
    </Section>
  );
}

interface Copy {id: string; at: number; why: string; bytes: number}

/** The copies Fusion saves by itself before an update, and going back to one. */
function BeforeUpdates() {
  let res = useApi<{copies: Copy[]; keep: number}>('/api/before-updates');
  let copies = res.data?.copies;
  let goBack = async (c: Copy) => {
    try {
      await post(`/api/before-updates/${c.id}/restore`);
      ToastQueue.info('Fusion is restarting with that copy', {timeout: 5000});
      setTimeout(() => window.location.reload(), 5000);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <Section title="Before updates"
      description={`Fusion saves a copy of its databases and settings here by itself before an update changes anything, and keeps the last ${res.data?.keep ?? 3}. Recordings, pictures, documents and other large files aren't in it, nor are passwords and keys: an update leaves those as they are.`}>
      {res.error && <ErrorNote error={res.error} onRetry={res.reload} />}
      {copies && !copies.length && <span className={style({font: 'body', color: 'neutral-subdued'})}>None yet: the first is saved at the next update.</span>}
      <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
        {copies?.map(c => (
          <div key={c.id} className="fu-card fu-pad fu-backup">
            <div className={style({display: 'flex', justifyContent: 'space-between', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
              <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
                <span className={style({font: 'title-sm'})}>{dateTime(c.at)}</span>
                <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{`${c.why === 'update' ? 'Before an update' : 'Before going back to an older copy'}, ${size(c.bytes)}`}</span>
              </div>
              <DialogTrigger>
                <Button variant="secondary" size="S" aria-label={`Go back to this copy, of ${dateTime(c.at)}`}>Go back to this copy</Button>
                <AlertDialog variant="confirmation" title={`Go back to ${dateTime(c.at)}?`} primaryActionLabel="Go back" cancelLabel="Cancel" onPrimaryAction={() => goBack(c)}>
                  Fusion restarts with its databases and settings as they were then. What you did since, such as new transcripts, names and notes, isn't in them. It's saved as a copy first, so you can come back to it here.
                </AlertDialog>
              </DialogTrigger>
            </div>
          </div>
        ))}
      </div>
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

/** The recovery key, and a passphrase for who wants one too. */
function KeySection({st, onRecovery, onChanged}: {st: Status; onRecovery: (r: string) => void; onChanged: () => void}) {
  let set = st.key.passphrase;
  let [pw, setPw] = useState('');
  let [again, setAgain] = useState('');
  let [old, setOld] = useState('');
  let [changing, setChanging] = useState(false);
  let [busy, setBusy] = useState(false);
  let mismatch = again.length > 0 && pw !== again;
  let renew = async () => {
    try {
      let r = await post<{recovery_key: string}>('/api/backups/recovery', {});
      onRecovery(r.recovery_key);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let submit = async () => {
    setBusy(true);
    try {
      await post('/api/backups/passphrase', set ? {passphrase: pw, old, ...(isKey(old) ? {recovery_key: old} : {})} : {passphrase: pw});
      setPw('');
      setAgain('');
      setOld('');
      setChanging(false);
      ToastQueue.positive('Passphrase set: each place gets it with its next backup', {timeout: 5000});
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Section title="Recovery key" description="It opens your backups on any computer if this one is lost or broken. Fusion showed it once and can't show it again; a new one takes its place.">
      <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
        {!st.key.kept && (
          <InlineAlert variant="notice">
            <Heading>Keep your recovery key</Heading>
            <Content>If this computer is lost, nobody can open the backups without it. Get a new one and keep it somewhere safe.</Content>
          </InlineAlert>
        )}
        <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
          {st.key.kept ? (
            <DialogTrigger>
              <Button variant="secondary">Get a new recovery key</Button>
              <AlertDialog variant="confirmation" title="Get a new recovery key?" primaryActionLabel="Get a new key" cancelLabel="Cancel" onPrimaryAction={renew}>
                The one you have stops opening the backups at each place after its next backup.
              </AlertDialog>
            </DialogTrigger>
          ) : <Button variant="accent" onPress={renew}>Get a recovery key</Button>}
          {!changing && <Button variant="secondary" fillStyle="outline" onPress={() => setChanging(true)}>{set ? 'Change the passphrase' : 'Add a passphrase too'}</Button>}
        </div>
        {changing && (
          <Form onSubmit={e => {
            e.preventDefault();
            submit();
          }} styles={style({maxWidth: 420})}>
            {set && <TextField label="Current passphrase or recovery key" type="password" value={old} onChange={setOld} isRequired />}
            <TextField label={set ? 'New passphrase' : 'Passphrase'} type="password" value={pw} onChange={setPw} isRequired
              description="At least 12 characters. Four or five words that don't go together are easy to remember. It opens the backups as the recovery key does." autoComplete="new-password" />
            <TextField label="Again" type="password" value={again} onChange={setAgain} isRequired autoComplete="new-password"
              errorMessage="The two differ" isInvalid={mismatch} />
            <ButtonGroup>
              <Button variant="secondary" onPress={() => setChanging(false)}>Cancel</Button>
              <Button type="submit" variant="accent" isPending={busy} isDisabled={pw.length < 12 || pw !== again || (set && !old)}>
                {set ? 'Change it' : 'Set the passphrase'}
              </Button>
            </ButtonGroup>
          </Form>
        )}
        <GpgKeys keys={st.key.gpg} onChanged={onChanged} />
      </div>
    </Section>
  );
}

function RecoveryDialog({text, onKept}: {text: string; onKept: () => void}) {
  let [kept, setKept] = useState(false);
  let save = () => {
    let a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([`Fusion backups: recovery key\n\n${text}\n\nIn Fusion on any computer: System, Backups, Put a backup back.\nKeep this away from the computer it's for.\n`], {type: 'text/plain'}));
    a.download = 'Fusion recovery key.txt';
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 10000);
  };
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Keep your recovery key</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
              <span>Backups are on. This key opens them on any computer, so keep it away from this one: in a password manager, or printed. It's shown this once.</span>
              <code className="fu-recovery" aria-label="Recovery key">{text}</code>
              <div className={style({display: 'flex', gap: 8})}>
                <ActionButton onPress={() => navigator.clipboard?.writeText(text).then(() => ToastQueue.positive('Copied', {timeout: 2000}))}><Text>Copy</Text></ActionButton>
                <ActionButton onPress={save}><Text>Save as a file</Text></ActionButton>
              </div>
              <Checkbox isSelected={kept} onChange={setKept}>I've kept it somewhere safe</Checkbox>
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="accent" isDisabled={!kept} onPress={() => {
              post('/api/backups/recovery', {kept: true}).then(onKept, onKept);
              close();
            }}>Done</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

const STATE: Record<Place['state'], ['positive' | 'neutral' | 'notice' | 'negative', string]> = {
  good: ['positive', 'Good'],
  first: ['neutral', 'First backup'],
  waiting: ['notice', 'Waiting'],
  problem: ['negative', 'Needs you']
};

function PlaceCard({d, running, read, of, onEdit, onChanged}: {d: Place; running: boolean; read?: number; of?: number; onEdit: () => void; onChanged: () => void}) {
  let job = useJob(() => onChanged());
  let check = useJob(() => onChanged());
  let v = d.verify;
  return (
    <div className="fu-card fu-pad fu-backup">
      <div className={style({display: 'flex', justifyContent: 'space-between', gap: 12, alignItems: 'start', flexWrap: 'wrap'})}>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0})}>
          <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
            <span className={style({font: 'title'})}>{d.name}</span>
            <Badge variant={running ? 'informative' : STATE[d.state][0]}>{running ? 'Backing up' : STATE[d.state][1]}</Badge>
          </div>
          <span className={style({font: 'body'})}>{d.last ? `Last good backup: ${ago(d.last.at)}` : 'No finished backup yet'}</span>
          <span className={style({font: 'body-sm'})}>{running && of ? `${size(read || 0)} of ${size(of)} read` : d.say}</span>
          <code className={style({font: 'code-sm', overflowWrap: 'anywhere'})}>{d.target}</code>
          <span className={style({font: 'body-sm'})}>{d.contents.map((c, i) => i ? (LABEL[c] || c).toLowerCase() : LABEL[c] || c).join(', ')}</span>
          <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{`${when(d.schedule)}. ${keeps(d.keep)}.${d.verify_days ? ` Checked every ${d.verify_days} days.` : ''}`}</span>
        </div>
        <div className={style({display: 'flex', gap: 4, alignItems: 'center', flexWrap: 'wrap'})}>
          <Button variant="secondary" size="S" isPending={job.running || running} onPress={() => job.start(() => post(`/api/backups/places/${d.id}/now`))}>Back up now</Button>
          <Button variant="secondary" size="S" isPending={check.running} isDisabled={!d.last} onPress={() => check.start(() => post(`/api/backups/places/${d.id}/check`, {full: false}))}>Check now</Button>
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
      {running && !job.running && !!of && <ProgressBar aria-label={`Backing up to ${d.name}`} value={read || 0} maxValue={of} />}
      <dl className="fu-backupfacts">
        <dt>Last</dt>
        <dd>{d.last ? `${dateTime(d.last.at)} (${ago(d.last.at)}): ${size(d.last.bytes)} in ${d.last.files.toLocaleString()} files, ${size(d.last.sent)} sent${d.last.unread ? `. ${d.last.unread.toLocaleString()} files couldn't be read` : ''}` : 'Not yet'}</dd>
        {!!d.last?.sizes && Object.values(d.last.sizes).some(Boolean) && (
          <>
            <dt>What takes space</dt>
            <dd>
              {Object.entries(d.last.sizes).filter(([, n]) => n).sort((a, b) => b[1] - a[1]).map(([k, n]) => `${LABEL[k] || k} ${size(n)}`).join(', ')}
              {!!d.last.largest?.length && (
                <details>
                  <summary>Largest files</summary>
                  <ul>{d.last.largest.map(f => <li key={f.path}>{`${size(f.bytes)} ${f.path}`}</li>)}</ul>
                </details>
              )}
            </dd>
          </>
        )}
        <dt>Next</dt>
        <dd>{d.next ? (d.next <= Date.now() / 1000 ? 'Now' : dateTime(d.next)) : 'When you say'}</dd>
        <dt>Checked</dt>
        <dd>{v ? (v.ok ? `${dateTime(v.at)}: fine (${v.checked.toLocaleString()} of its ${v.pieces.toLocaleString()} files read${v.restored ? `, ${v.restored} of yours put back as a test` : ''})` : `${dateTime(v.at)}: ${(v.missing + v.damaged).toLocaleString()} files missing or damaged. The next backup sends them again`) : 'After each backup; a longer check comes within a week'}</dd>
      </dl>
      {d.error && d.state === 'problem' && <InlineAlert variant="negative"><Heading>{`Backups to ${d.name} aren't getting through`}</Heading><Content>{`${d.say} Last tried ${ago(d.error.at)}; Fusion keeps trying.`}</Content></InlineAlert>}
      <JobProgress job={job} title={`Backing up to ${d.name}`} onCancel={job.cancel} done={job.result ? `Backed up: ${size(job.result.sent || 0)} sent` : undefined} />
      <JobProgress job={check} title={`Checking ${d.name}`} onCancel={check.cancel} done="Checked: fine" />
    </div>
  );
}

function PlaceDialog({place, onSaved, onAdded}: {place: Place | null; onSaved: () => void; onAdded: (r: Added) => void}) {
  let [name, setName] = useState(place?.name ?? '');
  let [target, setTarget] = useState(place?.target ?? '');
  let [contents, setContents] = useState<string[]>(place?.contents ?? CONTENTS.map(c => c[0]));
  let [sch, setSch] = useState<Schedule>(place?.schedule ?? {kind: 'daily', hours: 6, at: '02:30', day: 6});
  let [keep, setKeep] = useState<Keep>(place?.keep ?? {last: 7, daily: 7, weekly: 4, monthly: 12});
  let [verifyDays, setVerifyDays] = useState(place?.verify_days ?? 7);
  let [busy, setBusy] = useState(false);
  let save = async (close: () => void) => {
    setBusy(true);
    try {
      let body = {name, target, contents, schedule: sch, keep, verify_days: verifyDays};
      if (place) {
        await patch(`/api/backups/places/${place.id}`, body);
        close();
        onSaved();
      } else {
        let r = await post<Added>('/api/backups/places', body);
        close();
        onAdded(r);
      }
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
            <EnterForm>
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
                description="A part is read back, going round all of it, and some files are put back as a test. 0: never." />
            </EnterForm>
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
  let [machines, setMachines] = useState<{machine: string; host: string; count: number; newest: string | null; key_id: string; gpg: GpgKey[]}[] | null>(null);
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
  let creds = () => ({passphrase: secret, ...(isKey(secret) ? {recovery_key: secret} : {})});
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
    <Section title="Put a backup back" description="The newest, or an older one; all of it or a part. If it's stopped, start it again and it goes on. Files go back now; the catalogue and settings when Fusion restarts (what's here is moved aside, not deleted).">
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
        <TextField label="Recovery key or passphrase" type="password" value={secret} onChange={setSecret}
          description="Only for another computer's backups, or on a new computer." styles={style({maxWidth: 420})} />
        {!list && <GpgHint keys={machines?.find(m => m.machine === machine)?.gpg || []} />}
        <div><Button variant="secondary" isPending={busy} isDisabled={!at} onPress={look}>Show the backups</Button></div>
        {list && (
          <RadioGroup label="Which" value={pick ?? undefined} onChange={v => {
            setPick(v);
            let b = list!.find(x => x.name === v);
            setWhat(b?.contents || CONTENTS.map(c => c[0]));
          }}>
            {list.map(b => (
              <Radio key={b.name} value={b.name}>
                {b.made ? `${dateTime(b.made)} - ${size(b.bytes || 0)}${b.host ? ` from ${b.host}` : ''}${b.counts ? `: ${Object.entries(b.counts).filter(([, n]) => n).map(([k, n]) => `${n.toLocaleString()} ${(LABEL[k] || k).toLowerCase()}`).join(', ')}` : ''}${b.partial ? ' (what was sent so far)' : ''}` : b.name}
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
              done={job.result ? `${job.result.files} files put back${job.result.skipped ? `, ${job.result.skipped} there already` : ''}${job.result.failed ? `, ${job.result.failed} couldn't be: try an older backup for them` : ''}${job.result.pending ? '; the catalogue and settings go in place when Fusion restarts' : ''}` : undefined} />
          </>
        )}
      </div>
    </Section>
  );
}
