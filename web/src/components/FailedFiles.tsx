// Failed files: the recordings whose last run failed, looked into one by one (the dialog: FailureDialog) and as a
// batch, grouped by why they failed - 0 bytes, an iCloud placeholder (the sound is in the cloud, not on this
// computer), unreadable, gone, no permission, or a later step. Then: checked (their sound probed, their remotes asked:
// a job), tried again, packed as they are into a tar sent to an rclone remote (Archive: a job; nothing is deleted),
// or deleted from their folders after two confirmations (Delete: the first shows what would go, the second asks for
// a typed phrase). The server holds to both steps itself (rust/server/src/triage): one request can't delete.
// Invalid source files (the file itself can't be decoded, or holds 0 bytes: ADR-104) are listed here too, apart from
// real failures: Show picks one kind or both, and they're never counted as failures.
import {useCallback, useEffect, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Link} from '@react-spectrum/s2/Link';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Archive from '@react-spectrum/s2/icons/Archive';
import Delete from '@react-spectrum/s2/icons/Delete';
import Refresh from '@react-spectrum/s2/icons/Refresh';
import Search from '@react-spectrum/s2/icons/Search';
import {get, post, qs, useApi} from '../api';
import {ago, plural, size} from '../format';
import {runInBackground, useJob} from '../jobs';
import {Check, Chip} from '../ui/fusion';
import {JobProgress} from './bits';
import {FailureDialog, REASON_TONE, retry} from './Failure';
import {ErrorNote} from './Page';
import {Pager} from './Pager';

interface Reason {id: string; label: string; help: string; count: number; bytes: number}

interface Item {
  id: number; name: string; path: string; dir: string; remote: string | null; folder: string | null;
  folder_kind: string | null; reason: string; exists: boolean | null; size: number | null; bytes: number;
  icloud: 'dataless' | 'placeholder' | null; placeholder: string | null; readable: boolean | null; fs_error: string | null;
  audio: {ok: boolean; error: string | null} | null; on_remote: {exists: boolean | null; error: string | null} | null;
  status: string; at: number | null; stage: string | null; busy: string | null; transcript: string;
  kind: 'failed' | 'invalid';
}

interface Kind {id: string; label: string; help: string; count: number; bytes: number}

interface Listing {
  total: number; bytes: number; failed: number; invalid?: number; kinds?: Kind[]; checked: number; ids: number[] | null;
  reasons: Reason[]; folders: {path: string | null; kind: string | null; count: number; bytes: number}[];
  items: Item[]; tools: {ffprobe: string | null; ffmpeg: string | null};
}

interface Filter {reason?: string[]; folder?: string; q?: string; kind?: string}

/** What an action takes: these recordings, or every failed one the filters keep (looked at again as it's done). */
export type Target = {ids: number[]} | {all: true; filter: Filter};

interface Planned {id: number; name: string; path: string; remote: string | null; delete: string; target: string | null; size: number | null; folder: string | null; reason: string; icloud: string | null}

interface Plan {
  count: number; bytes: number; files: Planned[]; folders: {path: string | null; count: number; bytes: number}[];
  refused: {id: number; path: string | null; name?: string; why: string}[]; icloud: number; remote: number; gone: number;
  ttl: number; confirm: string | null; phrase: string | null;
}

const SORTS: [string, string][] = [['newest', 'Newest first'], ['oldest', 'Oldest first'], ['largest', 'Largest first'],
  ['smallest', 'Smallest first'], ['name', 'Name'], ['path', 'Path']];

/** What ffprobe or ffmpeg said, short: its first complaint, without "[mov,mp4,... @ 0x...]", the file by its name. */
function said(text: string, it: Item): string {
  let first = text.split(' | ')[0].replace(/\[[^\]]* @ 0x[0-9a-f]+\]\s*/g, '').trim() || text;
  return first.split(it.path).join(it.name);
}

/** Gone: not here (and no iCloud placeholder), or not on its remote any more. */
const gone = (it: Item) => it.remote ? it.on_remote?.exists === false : it.exists === false && !it.placeholder;

/** A row's few words beside its reason: what was found. */
function found(it: Item): string {
  if (it.busy) {
    return it.busy === 'running' ? 'being transcribed again' : 'queued again';
  }
  if (it.icloud === 'placeholder') {
    return 'only its .icloud placeholder is here';
  }
  if (it.icloud === 'dataless') {
    return 'kept in iCloud only';
  }
  if (it.remote && it.on_remote?.exists === false) {
    return 'not on its remote any more';
  }
  if (it.fs_error) {
    return it.fs_error;
  }
  if (it.audio && !it.audio.ok) {
    return it.audio.error ? said(it.audio.error, it) : 'no sound read';
  }
  return it.stage ? `stopped at ${it.stage}` : '';
}

/** The failed recordings and invalid source files; `kind` starts it on one of them ('failed' or 'invalid'). */
export function FailedFiles({onChanged, kind: startKind}: {onChanged?: () => void; kind?: string}) {
  let [kind, setKind] = useState(startKind || 'all');
  let [reasons, setReasons] = useState<string[]>([]);
  let [folder, setFolder] = useState('');  // '' all, '-' in no watched folder
  let [typed, setTyped] = useState('');
  let [q, setQ] = useState('');
  let [sort, setSort] = useState('newest');
  let [page, setPage] = useState(1);
  let [per, setPer] = useState(50);
  let [picked, setPicked] = useState<Set<number>>(new Set());
  let [look, setLook] = useState<number | null>(null);
  let [open, setOpen] = useState<{kind: 'archive' | 'delete'; target: Target; count: number} | null>(null);
  useEffect(() => {
    let t = setTimeout(() => setQ(typed.trim()), 300);
    return () => clearTimeout(t);
  }, [typed]);
  useEffect(() => {  // other filters: the first page, nothing picked
    setPage(1);
    setPicked(new Set());
  }, [reasons.join(','), folder, q, sort, per, kind]);
  useEffect(() => {
    if (startKind) {
      setKind(startKind);
    }
  }, [startKind]);
  let query = {reason: reasons, folder: folder || null, q: q || null, kind: kind === 'all' ? null : kind};
  let res = useApi<Listing>(`/api/triage${qs({...query, sort, limit: per, offset: (page - 1) * per})}`);
  let changed = () => {
    res.reload();
    onChanged?.();
  };
  let check = useJob(() => res.reload());
  let d = res.data;
  let items = d?.items || [];
  let filter: Filter = {reason: reasons.length ? reasons : undefined, folder: folder || undefined, q: q || undefined,
    kind: kind === 'all' ? undefined : kind};
  // the picked ones, else every one the filters keep
  let target: Target = picked.size ? {ids: [...picked]} : {all: true, filter};
  let n = picked.size || d?.total || 0;
  let which = picked.size ? String(picked.size) : `all ${n.toLocaleString()}`;
  let onPage = items.filter(it => picked.has(it.id)).length;
  let pick = (id: number, on: boolean) => setPicked(s => {
    let next = new Set(s);
    if (on) {
      next.add(id);
    } else {
      next.delete(id);
    }
    return next;
  });

  let again = async () => {
    try {
      let ids = picked.size ? [...picked]
        : (await get<Listing>(`/api/triage${qs({...query, ids: 1, limit: 1})}`)).ids || [];
      if (!ids.length) {
        return;
      }
      let msg = await retry({ids});
      if (msg) {
        ToastQueue.positive(msg, {timeout: 4000});
      }
      setPicked(new Set());
      changed();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };

  if (res.error && !d) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  let shownReasons = (d?.reasons || []).filter(r => r.count > 0 || reasons.includes(r.id));
  let noTools = d && !d.tools.ffprobe && !d.tools.ffmpeg;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <span className={style({font: 'body-sm'})}>
        {d ? `${plural(d.failed, 'recording')} failed on the last try${d.invalid ? `; ${plural(d.invalid, 'invalid source file')} (broken files, not failures)` : ''}${d.total !== d.failed + (d.invalid || 0) ? `; ${d.total.toLocaleString()} shown` : ''} (${size(d.bytes)}).` : 'Looking at each file…'}
      </span>
      {!!d?.invalid && (
        <div role="radiogroup" aria-label="Show" className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
          {[{id: 'all', label: 'Both', help: 'Failed recordings and invalid source files.', count: (d.kinds || []).reduce((a, k) => a + k.count, 0)}, ...(d.kinds || [])].map(k => (
            <Check key={k.id} checked={kind === k.id} count={k.count.toLocaleString()} title={k.help}
              onChange={() => setKind(k.id)}>
              {k.label}
            </Check>
          ))}
        </div>
      )}
      {shownReasons.length > 0 && (
        <div role="group" aria-label="Why they failed" className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
          {shownReasons.map(r => (
            <Check key={r.id} checked={reasons.includes(r.id)} count={r.count.toLocaleString()} title={r.help}
              onChange={on => setReasons(rs => on ? [...rs, r.id] : rs.filter(x => x !== r.id))}>
              {r.label}
            </Check>
          ))}
        </div>
      )}
      <div className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
        <SearchField label="Name or path" value={typed} onChange={setTyped} styles={style({width: 240})} />
        <Picker label="Folder" value={folder || 'all'} onChange={k => setFolder(k === 'all' ? '' : String(k))} styles={style({width: 280})}>
          {[<PickerItem key="all" id="all">All folders</PickerItem>,
            ...(d?.folders || []).map(f => (
              <PickerItem key={f.path ?? '-'} id={f.path ?? '-'} textValue={f.path ?? 'In no watched folder'}>
                {`${f.path ?? 'In no watched folder'} (${f.count.toLocaleString()})`}
              </PickerItem>
            ))]}
        </Picker>
        <Picker label="Order" value={sort} onChange={k => setSort(String(k))} styles={style({width: 180})}>
          {SORTS.map(([id, label]) => <PickerItem key={id} id={id}>{label}</PickerItem>)}
        </Picker>
        <ActionButton aria-label="Look again" onPress={res.reload}><Refresh /></ActionButton>
      </div>
      <div role="toolbar" aria-label="What to do with them" className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
        <span className={style({font: 'body-sm', fontWeight: 'bold'})}>{picked.size ? `${picked.size.toLocaleString()} picked:` : `With ${which}:`}</span>
        <ActionButton size="S" isDisabled={!n || check.running || !!noTools} onPress={() => check.start(() => post('/api/triage/check', target))}>
          <Search /><Text>Check their sound</Text>
        </ActionButton>
        <ActionButton size="S" isDisabled={!n} onPress={again}><Refresh /><Text>Try again</Text></ActionButton>
        <ActionButton size="S" isDisabled={!n} onPress={() => setOpen({kind: 'archive', target, count: n})}><Archive /><Text>Archive…</Text></ActionButton>
        <ActionButton size="S" isDisabled={!n} onPress={() => setOpen({kind: 'delete', target, count: n})}><Delete /><Text>Delete…</Text></ActionButton>
        {picked.size > 0 && <ActionButton size="S" isQuiet onPress={() => setPicked(new Set())}>Clear the picks</ActionButton>}
      </div>
      {noTools && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>ffmpeg isn't installed, so their sound can't be checked (System &gt; Tools).</span>}
      <JobProgress job={check} title="Checking their sound" onCancel={check.cancel}
        done={check.result ? `Checked ${plural(check.result.checked, 'file')}: ${check.result.unreadable} with no sound that could be read${check.result.invalid ? `; ${plural(check.result.invalid, 'file')} moved to invalid source files` : ''}` : undefined} />
      <table className="fu-rtable" aria-label="Failed recordings" aria-busy={res.loading || undefined}>
        <colgroup>
          <col style={{width: 52}} />
          <col />
          <col style={{width: 220}} />
          <col style={{width: 220}} />
          <col style={{width: 96}} />
          <col style={{width: 120}} />
        </colgroup>
        <thead>
          <tr>
            <th scope="col" className="fu-rcheck">
              {items.length === 0 && <span className="fu-sr-only">Select</span>}
              {items.length > 0 && (
                <Checkbox aria-label="Pick every recording on this page" isSelected={onPage === items.length}
                  isIndeterminate={onPage > 0 && onPage < items.length}
                  onChange={on => setPicked(s => {
                    let next = new Set(s);
                    items.forEach(it => on ? next.add(it.id) : next.delete(it.id));
                    return next;
                  })} />
              )}
            </th>
            <th scope="col">Recording</th>
            <th scope="col">Why</th>
            <th scope="col">Folder</th>
            <th scope="col">Size</th>
            <th scope="col">When</th>
          </tr>
        </thead>
        <tbody data-loading={res.loading && items.length > 0 || undefined}>
          {!items.length && (
            <tr className="fu-rnone">
              <td colSpan={6}><span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{res.loading ? 'Looking at each file…' : 'None of them is like that.'}</span></td>
            </tr>
          )}
          {items.map(it => {
            let on = picked.has(it.id);
            let r = d?.reasons.find(x => x.id === it.reason);
            return (
              <tr key={it.id} data-selected={on || undefined} onClick={() => setLook(it.id)} tabIndex={0} aria-label={`Look at ${it.name}`}
                onKeyDown={e => { if (e.target === e.currentTarget && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); setLook(it.id); } }}>
                <td className="fu-rcheck" onClick={e => e.stopPropagation()}>
                  <Checkbox aria-label={`Pick ${it.name}`} isSelected={on} onChange={v => pick(it.id, v)} />
                </td>
                <td>
                  <div className={style({display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0})}>
                    <span className={style({font: 'ui', fontWeight: 'bold', overflowWrap: 'anywhere'})}>{it.name}</span>
                    <span className={style({font: 'body-xs', color: 'neutral-subdued', overflowWrap: 'anywhere'})}>{it.remote || it.dir}</span>
                    {it.kind === 'invalid'
                      ? <span className={style({font: 'body-xs', color: 'neutral-subdued', overflowWrap: 'anywhere'})}>{it.status}</span>
                      : <span className={style({font: 'body-xs', color: 'negative', overflowWrap: 'anywhere'})}>{it.status}</span>}
                  </div>
                </td>
                <td>
                  <div className={style({display: 'flex', flexDirection: 'column', gap: 4, alignItems: 'start', minWidth: 0})}>
                    {it.kind === 'invalid' && <Chip title="The file itself is broken; not counted as a failure.">Invalid source file</Chip>}
                    <Chip tone={it.kind === 'invalid' ? undefined : REASON_TONE[it.reason]} title={r?.help}>{r?.label || it.reason}</Chip>
                    {it.busy ? <StatusLight size="S" variant="informative">{found(it)}</StatusLight>
                      : <span className={style({font: 'body-xs', color: 'neutral-subdued', overflowWrap: 'anywhere'})}>{found(it)}</span>}
                  </div>
                </td>
                <td><span className={style({font: 'body-sm', overflowWrap: 'anywhere'})}>{it.folder || '—'}</span></td>
                <td><span className={style({font: 'body-sm'})}>{gone(it) ? '—' : size(it.bytes)}</span></td>
                <td><span className={style({font: 'body-sm'})}>{ago(it.at)}</span></td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {d && <Pager page={page} per={per} total={d.total} onPage={setPage} onPer={setPer} />}
      <DialogContainer onDismiss={() => setLook(null)}>
        {look != null && (
          <FailureDialog id={look} onDone={changed}
            onArchive={() => {
              setLook(null);
              setOpen({kind: 'archive', target: {ids: [look]}, count: 1});
            }}
            onDelete={() => {
              setLook(null);
              setOpen({kind: 'delete', target: {ids: [look]}, count: 1});
            }} />
        )}
      </DialogContainer>
      <DialogContainer onDismiss={() => setOpen(null)}>
        {open?.kind === 'archive' && <ArchiveDialog target={open.target} count={open.count} />}
        {open?.kind === 'delete' && (
          <DeleteDialogs target={open.target} count={open.count} onDone={() => {
            setPicked(new Set());
            changed();
          }} />
        )}
      </DialogContainer>
    </div>
  );
}

interface Dest {remote: string; folder: string}

const destOf = (d: Dest) => `${d.remote}:${d.folder.trim().replace(/^\/+/, '')}`;

/** Where an archive goes: a remote set up here (Storage) and a folder on it. */
function RemoteFolder({value, onChange, isDisabled}: {value: Dest; onChange: (d: Dest) => void; isDisabled?: boolean}) {
  let st = useApi<any>('/api/storage');
  let remotes: string[] = (st.data?.remotes || []).map((r: any) => String(r.name || '')).filter(Boolean);
  useEffect(() => {
    if (!value.remote && remotes.length) {
      onChange({...value, remote: remotes[0]});
    }
  }, [remotes.join('\n')]);
  if (st.data && !st.data.rclone?.path) {
    return <span className={style({font: 'body-sm', color: 'negative'})}>rclone isn't installed: <Link href="/storage/places">Storage</Link> installs it.</span>;
  }
  if (st.data && !remotes.length) {
    return <span className={style({font: 'body-sm', color: 'negative'})}>No remote is set up yet: add one on <Link href="/storage/places">Storage</Link> (a folder on a disk will do).</span>;
  }
  return (
    <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
      <Picker label="To the remote" value={value.remote || null} onChange={k => onChange({...value, remote: String(k)})}
        isDisabled={isDisabled || !remotes.length} placeholder={st.loading ? 'Asking rclone…' : 'Choose one'} styles={style({width: 200})}>
        {remotes.map(r => <PickerItem key={r} id={r}>{r}</PickerItem>)}
      </Picker>
      <TextField label="Folder on it" value={value.folder} onChange={f => onChange({...value, folder: f})} isDisabled={isDisabled} styles={style({flexGrow: 1})} />
    </div>
  );
}

const ARCHIVE_SAYS = 'Packed as they are into one tar file (0-byte ones too; for one iCloud took off this computer, its placeholder; one ' +
  "macOS keeps in iCloud only is downloaded to be packed), with a manifest.json of what was found of each, and sent to the remote with rclone. Nothing is deleted.";

function ArchiveDialog({target, count}: {target: Target; count: number}) {
  let [dest, setDest] = useState<Dest>({remote: '', folder: 'failed-files'});
  let [name, setName] = useState('');
  let [busy, setBusy] = useState(false);
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">{`Archive ${plural(count, 'failed recording')}`}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              <span className={style({font: 'body-sm'})}>{ARCHIVE_SAYS}</span>
              <RemoteFolder value={dest} onChange={setDest} />
              <TextField label="The archive's name" value={name} onChange={setName}
                description="Left empty: failed-files- and the date and time, .tar" styles={style({width: 'full'})} />
              <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                It runs in the background: this closes at once, and its progress and Stop are under Jobs, top right.
              </span>
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!dest.remote} isPending={busy}
              onPress={async () => {
                setBusy(true);
                let id = await runInBackground({
                  title: `Archiving ${plural(count, 'failed recording')}`,
                  request: () => post('/api/triage/archive', {...target, dest: destOf(dest), name: name.trim() || undefined}),
                  done: j => {
                    let r = j.result || {};
                    return `Archived ${r.packed ?? 0} of ${plural(r.count ?? count, 'file')} to ${r.dest}`
                      + (r.not_in_full?.length ? ` (${r.not_in_full.length} not in full: manifest.json says why)` : '');
                  }
                });
                setBusy(false);
                if (id) {
                  close();
                }
              }}>
              Archive
            </Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** "delete 42 files" as typed: as the server takes it (case, spaces and quotes aside). */
function samePhrase(typed: string, wanted: string | null) {
  let norm = (t: string) => t.trim().replace(/^["'“”‘’]+|["'“”‘’]+$/g, '').split(/\s+/).filter(Boolean).join(' ').toLowerCase();
  return !!wanted && norm(typed) === norm(wanted);
}

const WHAT_GOES: Record<string, string> = {
  file: 'the file', 'icloud placeholder': 'its iCloud placeholder (and so the file in iCloud)', remote: 'the file on its remote',
  gone: 'nothing (it is gone): its catalogue entry only'
};

/** Deleting: the first dialog shows what would go (and offers an archive first), the second asks for the phrase;
 * then what was done. Closing either before the end calls the confirmation off. */
function DeleteDialogs({target, count, onDone}: {target: Target; count: number; onDone: () => void}) {
  let [plan, setPlan] = useState<Plan | null>(null);
  let [error, setError] = useState('');
  let [step, setStep] = useState<'review' | 'confirm' | 'done'>('review');
  let [first, setFirst] = useState(false);
  let [dest, setDest] = useState<Dest>({remote: '', folder: 'failed-files'});
  let [typed, setTyped] = useState('');
  let [busy, setBusy] = useState(false);
  let [dead, setDead] = useState(false);  // the confirmation can't be used any more: start again
  let [result, setResult] = useState<any>(null);
  let id = useRef<string | null>(null);

  let prepare = useCallback(async () => {
    setPlan(null);
    setError('');
    setDead(false);
    setTyped('');
    setStep('review');
    try {
      let p = await post<Plan>('/api/triage/delete/prepare', target);
      id.current = p.confirm;
      setPlan(p);
    } catch (e: any) {
      setError(e.message);
    }
  }, [JSON.stringify(target)]);
  useEffect(() => {
    prepare();
  }, [prepare]);
  // closed before the end: the confirmation stops working now (not in a few minutes)
  useEffect(() => () => {
    if (id.current) {
      post('/api/triage/delete/cancel', {confirm: id.current}).catch(() => {});
    }
  }, []);

  let confirm = async () => {
    try {
      let r = await post('/api/triage/delete/confirm', {confirm: plan?.confirm, phrase: typed});
      id.current = null;  // used
      setResult(r);
      setStep('done');
      onDone();
    } catch (e: any) {
      setError(e.message);
      setDead(!/^type /.test(e.message));  // (a phrase typed wrong can be typed again)
    } finally {
      setBusy(false);
    }
  };
  let archive = useJob(job => {
    if (job.status === 'done') {
      confirm();
    } else {
      setBusy(false);
      setDead(true);
      id.current = null;
      setError(job.status === 'cancelled' ? 'The archive was stopped, so nothing was deleted.'
        : `The archive failed, so nothing was deleted: ${job.error || 'no reason given'}`);
    }
  });
  let go = async () => {
    setBusy(true);
    setError('');
    if (!first) {
      await confirm();
      return;
    }
    let started = await archive.start(() => post('/api/triage/archive', {confirm: plan?.confirm, dest: destOf(dest)}));
    if (!started) {
      setBusy(false);
    }
  };

  if (step === 'done' && result) {
    let r = result;
    let left = (r.results || []).filter((x: any) => x.result !== 'deleted' && x.result !== 'gone');
    return (
      <Dialog size="M">
        {({close}) => (
          <>
            <Heading slot="title">{r.deleted ? `Deleted ${plural(r.deleted, 'file')}` : 'Nothing was deleted'}</Heading>
            <Content>
              <div className={style({display: 'flex', flexDirection: 'column', gap: 8, font: 'body-sm'})}>
                {r.archive && <span>{`Archived first: ${r.archive.dest}`}</span>}
                <span>{[`${plural(r.deleted, 'file')} deleted (${size(r.bytes)})`, r.gone && `${r.gone} gone already`, r.kept && `${r.kept} left alone`,
                  r.failed && `${r.failed} couldn't be deleted`].filter(Boolean).join(', ')}.</span>
                <span>{`${plural(r.forgotten, 'recording')} left the catalogue.`}</span>
                {r.catalogue_error && <span className={style({color: 'negative'})}>{`Their catalogue entries stayed: ${r.catalogue_error}`}</span>}
                {left.slice(0, 100).map((x: any) => (
                  <span key={x.id} className={style({overflowWrap: 'anywhere'})}>{`${x.path}: ${x.result}${x.why ? `, ${x.why}` : ''}`}</span>
                ))}
              </div>
            </Content>
            <ButtonGroup>
              <Button variant="accent" onPress={close}>Done</Button>
            </ButtonGroup>
          </>
        )}
      </Dialog>
    );
  }

  if (step === 'confirm' && plan?.confirm) {
    let ok = samePhrase(typed, plan.phrase);
    return (
      <Dialog size="M" isKeyboardDismissDisabled={busy}>
        {({close}) => (
          <>
            <Heading slot="title">Delete them for good?</Heading>
            <Content>
              <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
                <span className={style({font: 'body'})}>
                  {`${plural(plan.count, 'file')} (${size(plan.bytes)}) will be deleted from ${plural(plan.folders.length, 'folder')}, and can't be brought back here.`}
                  {first ? ` First they're archived to ${destOf(dest)}: only what's packed in full is deleted.` : ''}
                </span>
                <TextField label={`To go on, type “${plan.phrase}”`} value={typed} onChange={setTyped} isDisabled={busy} autoFocus
                  styles={style({width: 'full'})} />
                <JobProgress job={archive} title="Archiving first" onCancel={archive.cancel} />
                {error && (
                  <InlineAlert variant="negative">
                    <Heading>Nothing more was deleted</Heading>
                    <Content>{error}</Content>
                  </InlineAlert>
                )}
              </div>
            </Content>
            <ButtonGroup>
              <Button variant="secondary" isDisabled={busy} onPress={close}>Cancel</Button>
              {dead ? <Button variant="secondary" onPress={prepare}>Start again</Button> : (
                <Button variant="negative" isDisabled={!ok || busy} isPending={busy} onPress={go}>
                  {first ? 'Archive, then delete' : 'Delete'}
                </Button>
              )}
            </ButtonGroup>
          </>
        )}
      </Dialog>
    );
  }

  let p = plan;
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{`Delete ${plural(count, 'failed recording')}?`}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              {!p && !error && <span className={style({font: 'body-sm'})}>Looking at each file…</span>}
              {error && <ErrorNote error={error} onRetry={prepare} />}
              {p && p.count > 0 && <>
                <InlineAlert variant="notice">
                  <Heading>{`${plural(p.count, 'file')}, ${size(p.bytes)}, from ${plural(p.folders.length, 'folder')}`}</Heading>
                  <Content>
                    {"They're deleted from their folders for good (not put in the Trash), and their entries leave the catalogue, as Forget does. The transcripts next to them stay."}
                    {p.icloud ? ` ${p.icloud} ${p.icloud === 1 ? 'is' : 'are'} in iCloud: deleting ${p.icloud === 1 ? 'it' : 'them'} here deletes ${p.icloud === 1 ? 'it' : 'them'} from iCloud and your other devices too.` : ''}
                    {p.remote ? ` ${p.remote} ${p.remote === 1 ? 'is' : 'are'} on a remote: deleted there.` : ''}
                    {p.gone ? ` ${p.gone} ${p.gone === 1 ? 'is' : 'are'} gone already: only the catalogue entry goes.` : ''}
                  </Content>
                </InlineAlert>
                <div className={style({display: 'flex', flexDirection: 'column', gap: 2, font: 'body-sm'})}>
                  {p.folders.map(f => <span key={f.path ?? '-'} className={style({overflowWrap: 'anywhere'})}>{`${f.path ?? 'In no watched folder'}: ${plural(f.count, 'file')}, ${size(f.bytes)}`}</span>)}
                </div>
                <div className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'body-xs', maxHeight: 240, overflowY: 'auto',
                  borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200', borderRadius: 'default', padding: 8})}>
                  {p.files.slice(0, 500).map(f => (
                    <span key={f.id} className={style({overflowWrap: 'anywhere'})}>
                      {`${f.target || f.path}${f.size != null ? ` (${size(f.size)})` : ''}: ${WHAT_GOES[f.delete] || f.delete}`}
                    </span>
                  ))}
                  {p.files.length > 500 && <span>{`and ${p.files.length - 500} more`}</span>}
                </div>
              </>}
              {p && p.refused.length > 0 && (
                <div className={style({display: 'flex', flexDirection: 'column', gap: 2, font: 'body-sm'})}>
                  <span className={style({font: 'heading-xs'})}>{`${plural(p.refused.length, 'file')} ${p.count ? 'will be left alone' : "can't be deleted from here"}`}</span>
                  {p.refused.slice(0, 100).map(x => <span key={x.id} className={style({overflowWrap: 'anywhere'})}>{`${x.path || `#${x.id}`}: ${x.why}`}</span>)}
                </div>
              )}
              {p && p.count > 0 && <>
                <Checkbox isSelected={first} onChange={setFirst}>Archive them to a remote first (only what's packed in full is then deleted)</Checkbox>
                {first && <RemoteFolder value={dest} onChange={setDest} />}
              </>}
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="negative" fillStyle="outline" isDisabled={!p?.confirm || (first && !dest.remote)} onPress={() => {
              setError('');
              setStep('confirm');
            }}>Continue…</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
