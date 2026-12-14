// Setting up an rclone remote from the app, the whole backend: pick it from a searchable list (the popular ones
// first, grouped by kind), fill in what it needs (the options only the chosen provider has: S3's AWS, Cloudflare R2,
// MinIO, Wasabi... each with its own), answer the questions it asks (an OAuth sign-in, a choice), and it's tested at
// once (reached? how much room?). Editing a remote shows what's set; its secrets stay as they are unless typed anew.
// Used by Storage (Add a remote, Edit) and by Watched folders (a remote folder, a new remote on the way).
import {ReactNode, useEffect, useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {Disclosure, DisclosurePanel, DisclosureTitle} from '@react-spectrum/s2/Disclosure';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ProgressCircle} from '@react-spectrum/s2/ProgressCircle';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {TextField} from '@react-spectrum/s2/TextField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get, patch, post, useApi} from '../api';
import {size} from '../format';

export interface Option {
  name: string; help: string; default: any; required: boolean; password: boolean; sensitive: boolean; advanced: boolean;
  exclusive: boolean; type: string; provider?: string; examples: {value: string; help: string; provider?: string}[];
}
export interface Provider {name: string; description: string; prefix: string; kind?: string; popular?: number | null; options: Option[]}
interface Step {done: boolean; error?: string; state?: string; question?: Option}
interface Detail {name: string; type: string; options: Record<string, any>; secret_set: string[]; store: boolean}
interface Tested {ok: boolean; error?: string; entries?: number; folders?: number; seconds?: number; about?: {total?: number; used?: number; free?: number} | null}

const KIND_ORDER = ['Cloud drives', 'Object storage (buckets)', 'Servers and NAS', 'Built on another remote', 'More'];

/** Does an option (or example) apply to this provider? rclone's rule: "" all, "AWS,Minio" these, "!AWS" all but. */
export function forProvider(rule: string | undefined, provider: string): boolean {
  if (!rule) {
    return true;
  }
  if (!provider) {
    return false;
  }
  let neg = rule.startsWith('!');
  let list = (neg ? rule.slice(1) : rule).split(',').map(s => s.trim().toLowerCase()).filter(Boolean);
  let hit = list.includes(provider.toLowerCase());
  return neg ? !hit : hit;
}

const label = (name: string) => {
  let s = name.replace(/_/g, ' ');
  return s.charAt(0).toUpperCase() + s.slice(1);
};

export function RemoteSetup({edit, onDone, onCancel, onWatch, start}: {
  edit?: string;                       // the remote to edit (else a new one)
  onDone: (name: string) => void;      // set up (and tested)
  onCancel: () => void;
  onWatch?: (name: string) => void;    // "Watch a folder on it" at the end
  start?: string;                      // the backend to start with (new remotes)
}) {
  let provs = useApi<Provider[]>('/api/storage/providers');
  let [kind, setKind] = useState<string | null>(start || null);
  let [name, setName] = useState(edit || '');
  let [vals, setVals] = useState<Record<string, any>>({});
  let [was, setWas] = useState<Detail | null>(null);
  let [step, setStep] = useState<Step | null>(null);
  let [answer, setAnswer] = useState<any>('');
  let [busy, setBusy] = useState('');
  let [error, setError] = useState('');
  let [tested, setTested] = useState<Tested | null>(null);
  let [find, setFind] = useState('');
  let [findAdvanced, setFindAdvanced] = useState('');
  let [made, setMade] = useState<string | null>(edit || null);  // the remote once it exists (then saving edits it)
  let [typed, setTyped] = useState(!!edit);                    // the name was typed (not the one suggested)
  useEffect(() => {
    if (!edit) {
      return;
    }
    get<Detail>(`/api/storage/remotes/${encodeURIComponent(edit)}`).then(d => {
      setWas(d);
      setKind(d.type);
      setVals({...d.options});
    }).catch(e => setError(e.message));
  }, [edit]);
  let p = useMemo(() => provs.data?.find(x => x.name === kind), [provs.data, kind]);
  let provider = String(vals.provider || '');
  let shown = (p?.options || []).filter(o => o.name === 'provider' || forProvider(o.provider, provider));
  let needed = shown.filter(o => o.required && !o.advanced);
  let usual = shown.filter(o => !o.required && !o.advanced);
  let advanced = shown.filter(o => o.advanced);
  let q = findAdvanced.trim().toLowerCase();
  let advancedShown = q ? advanced.filter(o => o.name.includes(q.replace(/ /g, '_')) || o.help.toLowerCase().includes(q)) : advanced;
  let missing = needed.filter(o => !String(vals[o.name] ?? '').trim() && !(was?.secret_set || []).includes(o.name)
    && [undefined, null, ''].includes(o.default));

  let test = async (n: string) => {
    setBusy('Testing it');
    try {
      setTested(await post<Tested>(`/api/storage/remotes/${encodeURIComponent(n)}/test?room=1`));
    } catch (e: any) {
      setTested({ok: false, error: e.message});
    } finally {
      setBusy('');
    }
  };
  let follow = async (fn: () => Promise<Step>) => {
    setBusy(step ? 'Waiting for rclone (finish any sign-in in the browser it opened)' : edit ? 'Saving' : 'Setting it up');
    setError('');
    try {
      let s = await fn();
      if (!s.done) {
        setStep(s);
        setAnswer(s.question?.default ?? '');
        return;
      }
      setStep(null);
      if (s.error) {
        setError(s.error);
        if (!made) {  // (rclone keeps what it set up so far)
          get(`/api/storage/remotes/${encodeURIComponent(name.trim())}`).then(() => setMade(name.trim())).catch(() => null);
        }
        return;
      }
      setMade(name.trim());
      await test(name.trim());
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(b => b.startsWith('Testing') ? b : '');
    }
  };
  let submit = () => {
    if (!kind) {
      return;
    }
    let params: Record<string, any> = {};
    let clear: string[] = [];
    for (let o of p?.options || []) {
      let v = vals[o.name];
      let before = was?.options?.[o.name];
      let empty = v === undefined || v === null || String(v).trim() === '';
      if (!shown.includes(o)) {
        continue;  // another provider's option: left as it is
      }
      if (made) {
        if (empty) {
          if (before !== undefined && before !== '' && !o.sensitive) {
            clear.push(o.name);
          }
          continue;  // a secret left empty is kept
        }
        if (String(v) !== String(before ?? '')) {
          params[o.name] = v;
        }
      } else if (!empty) {
        params[o.name] = v;
      }
    }
    if (made) {
      follow(() => patch<Step>(`/api/storage/remotes/${encodeURIComponent(made)}`, {params, clear}));
    } else {
      follow(() => post<Step>('/api/storage/remotes', {name: name.trim(), type: kind, params}));
    }
  };

  // ---------------------------------------------------------------- the result: reached, and how much room
  if (tested) {
    let room = tested.about;
    return (
      <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
        {tested.ok ? (
          <InlineAlert variant="positive">
            <Heading>{`${name} is ready`}</Heading>
            <Content>
              {`Reached it in ${tested.seconds}s: ${tested.entries} item${tested.entries === 1 ? '' : 's'} at its top`}
              {room?.free != null ? `, ${size(room.free)} free${room.total ? ` of ${size(room.total)}` : ''}` : ''}.
            </Content>
          </InlineAlert>
        ) : (
          <InlineAlert variant="notice">
            <Heading>{`${name} is set up, but it doesn't answer yet`}</Heading>
            <Content><span className={style({overflowWrap: 'anywhere'})}>{tested.error}</span></Content>
          </InlineAlert>
        )}
        <div className={style({display: 'flex', gap: 8, justifyContent: 'end', flexWrap: 'wrap'})}>
          {!tested.ok && <Button variant="secondary" onPress={() => {
            setTested(null);
            if (!was) {
              get<Detail>(`/api/storage/remotes/${encodeURIComponent(name.trim())}`).then(d => {
                setWas(d);
                setVals({...d.options});
              }).catch(() => setWas({name, type: kind || '', options: vals, secret_set: [], store: false}));
            }
          }}>Change its settings</Button>}
          {!tested.ok && <Button variant="secondary" onPress={() => test(name.trim())}>Test again</Button>}
          <Button variant={onWatch && tested.ok ? 'secondary' : 'accent'} onPress={() => onDone(name.trim())}>Done</Button>
          {onWatch && tested.ok && <Button variant="accent" onPress={() => onWatch(name.trim())}>Watch a folder on it</Button>}
        </div>
      </div>
    );
  }

  // ---------------------------------------------------------------- a question the backend asks
  if (step) {
    let qn = step.question;
    return (
      <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
        {step.error && <InlineAlert variant="negative"><Heading>rclone says</Heading><Content>{step.error}</Content></InlineAlert>}
        {qn && <span className={style({font: 'body-sm', whiteSpace: 'pre-wrap'})}>{qn.help}</span>}
        {qn?.name === 'config_token' && (
          <div className="fu-note">
            On a computer with a web browser (and rclone), run this, sign in, and paste what it prints:
            <pre className={style({font: 'code-sm', margin: 0, marginTop: 8, whiteSpace: 'pre-wrap'})}>{`rclone authorize "${kind}"`}</pre>
          </div>
        )}
        {qn && <OptionField o={qn} value={answer} onChange={setAnswer} hideHelp />}
        {busy && <Busy text={busy} />}
        {error && <span className={style({font: 'body-sm', color: 'negative'})}>{error}</span>}
        <div className={style({display: 'flex', gap: 8, justifyContent: 'end'})}>
          <Button variant="secondary" onPress={onCancel}>Cancel</Button>
          <Button variant="accent" isPending={!!busy} onPress={() => follow(() =>
            post<Step>(`/api/storage/remotes/${encodeURIComponent(name.trim())}/continue`, {state: step!.state, result: answer}))}>Continue</Button>
        </div>
      </div>
    );
  }

  // ---------------------------------------------------------------- choosing the backend
  function pick(k: string) {
    setKind(k);
    if (!typed) {
      setName(SUGGEST[k] || k.replace(/[^A-Za-z0-9_.-]/g, ''));
    }
  }
  if (!kind) {
    let all = provs.data || [];
    let f = find.trim().toLowerCase();
    let hits = f ? all.filter(x => x.name.includes(f) || x.description.toLowerCase().includes(f)) : all;
    let popular = f ? [] : all.filter(x => x.popular != null).slice(0, 12);
    let groups = KIND_ORDER.map(k => [k, hits.filter(x => (x.kind || 'More') === k && (f || x.popular == null || !popular.includes(x)))] as const)
      .filter(([, xs]) => xs.length);
    return (
      <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
        <SearchField label="Find a kind of storage" value={find} onChange={setFind} placeholder="Drive, S3, SFTP, NAS, R2, WebDAV…" autoFocus
          styles={style({width: 'full'})} />
        {provs.error && <span className={style({font: 'body-sm', color: 'negative'})}>{provs.error.message}</span>}
        {!provs.data && !provs.error && <Busy text="Asking rclone what it can reach" />}
        {!!popular.length && <ProviderGroup title="Most used" items={popular} onPick={pick} />}
        {groups.map(([k, xs]) => <ProviderGroup key={k} title={k} items={xs as Provider[]} onPick={pick} />)}
        {f && !hits.length && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{`Nothing called “${find}”. rclone's own names work too (s3, sftp, webdav…).`}</span>}
        <div className={style({display: 'flex', justifyContent: 'end'})}>
          <Button variant="secondary" onPress={onCancel}>Cancel</Button>
        </div>
      </div>
    );
  }

  // ---------------------------------------------------------------- its settings
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 2, flexGrow: 1})}>
          <span className={style({font: 'title'})}>{p ? short(p) : kind}</span>
          {p && short(p) !== p.description && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{p.description}</span>}
          <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{`rclone backend: ${kind}`}</span>
        </div>
        {!made && <Button variant="secondary" size="S" onPress={() => {
          setKind(null);
          setVals({});
        }}>Another kind</Button>}
      </div>
      <TextField label="Name" value={name} onChange={v => {
        setName(v);
        setTyped(true);
      }} isDisabled={!!made} isRequired placeholder={kind === 'drive' ? 'gdrive' : kind}
        description={`Used as ${name.trim() || 'name'}:path, such as ${name.trim() || kind}:Recordings`} styles={style({width: 320})} />
      {!p ? <Busy text="Loading its options" /> : (
        <>
          {[...needed, ...usual].length === 0 && !advanced.length && (
            <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Nothing to fill in: rclone asks what it must.</span>
          )}
          {needed.map(o => <OptionField key={o.name} o={o} provider={provider} value={vals[o.name]} kept={was?.secret_set?.includes(o.name)}
            onChange={v => setVals({...vals, [o.name]: v})} />)}
          {usual.map(o => <OptionField key={o.name} o={o} provider={provider} value={vals[o.name]} kept={was?.secret_set?.includes(o.name)}
            onChange={v => setVals({...vals, [o.name]: v})} />)}
          {p.options.some(o => o.name === 'provider') && !provider && (
            <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Choose the provider first: its own settings follow.</span>
          )}
          {!!advanced.length && (
            <Disclosure isQuiet>
              <DisclosureTitle>{`Advanced (${advanced.length})`}</DisclosureTitle>
              <DisclosurePanel>
                <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
                  {advanced.length > 8 && <SearchField aria-label="Find an advanced option" value={findAdvanced} onChange={setFindAdvanced}
                    placeholder="Find an option" styles={style({width: 320})} />}
                  {advancedShown.map(o => <OptionField key={o.name} o={o} provider={provider} value={vals[o.name]} kept={was?.secret_set?.includes(o.name)}
                    onChange={v => setVals({...vals, [o.name]: v})} />)}
                </div>
              </DisclosurePanel>
            </Disclosure>
          )}
          <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
            Leave what you don't know empty: rclone uses its defaults (shown greyed) and asks what it must. A sign-in opens a browser on the computer Fusion runs on.
          </span>
        </>
      )}
      {error && <InlineAlert variant="negative"><Heading>rclone says</Heading><Content><span className={style({overflowWrap: 'anywhere'})}>{error}</span></Content></InlineAlert>}
      {busy && <Busy text={busy} />}
      <div className={style({display: 'flex', gap: 8, justifyContent: 'end', flexWrap: 'wrap'})}>
        <Button variant="secondary" onPress={onCancel}>Cancel</Button>
        <Button variant="accent" isPending={!!busy} isDisabled={!name.trim() || !!missing.length}
          onPress={submit}>{made ? 'Save and test' : 'Add and test'}</Button>
      </div>
      {!!missing.length && <span className={style({font: 'body-xs', color: 'neutral-subdued', textAlign: 'end'})}>{`Still needed: ${missing.map(o => label(o.name)).join(', ')}`}</span>}
    </div>
  );
}

function Busy({text}: {text: string}) {
  return (
    <div className={style({display: 'flex', gap: 8, alignItems: 'center', font: 'body-sm', color: 'neutral-subdued'})}>
      <ProgressCircle isIndeterminate size="S" aria-label={text} />
      <span>{text}…</span>
    </div>
  );
}

function ProviderGroup({title, items, onPick}: {title: string; items: Provider[]; onPick: (name: string) => void}) {
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <span className={style({font: 'heading-xs', color: 'neutral-subdued'})}>{title}</span>
      <div className="fu-provgrid">
        {items.map(x => (
          <button key={x.name} type="button" className="fu-prov" onClick={() => onPick(x.name)}>
            <b>{short(x)}</b>
            <span>{x.name}</span>
          </button>
        ))}
      </div>
    </div>
  );
}

// What people call the common ones (rclone's own descriptions are long: "Amazon S3 Compliant Storage Providers
// including AWS, Alibaba, ..."); the rest: their first words
const NICE: Record<string, string> = {
  drive: 'Google Drive', s3: 'S3 and compatible (AWS, R2, MinIO, Wasabi…)', onedrive: 'Microsoft OneDrive', dropbox: 'Dropbox',
  sftp: 'SFTP (a server over SSH)', smb: 'SMB (a Windows share, a NAS)', webdav: 'WebDAV (Nextcloud, ownCloud…)', b2: 'Backblaze B2',
  box: 'Box', pcloud: 'pCloud', mega: 'MEGA', ftp: 'FTP', azureblob: 'Azure Blob Storage', 'google cloud storage': 'Google Cloud Storage',
  protondrive: 'Proton Drive', local: 'A folder on this computer', crypt: 'Encrypted, over another remote',
  chunker: 'Cut into chunks, over another remote', http: 'A web server (read only)', union: 'Several remotes as one',
  alias: 'A folder of another remote', 'google photos': 'Google Photos', iclouddrive: 'iCloud Drive'
};
export function short(p: Provider): string {
  if (NICE[p.name]) {
    return NICE[p.name];
  }
  let d = p.description.replace(/\s*\(.*$/, '');
  return d.length > 48 ? d.slice(0, d.lastIndexOf(' ', 46)) + '…' : d;
}
const SUGGEST: Record<string, string> = {drive: 'gdrive', local: 'disk', 'google cloud storage': 'gcs', azureblob: 'azure', protondrive: 'proton'};

export function OptionField({o, value, onChange, provider = '', kept, hideHelp}: {
  o: Option; value: any; onChange: (v: any) => void; provider?: string; kept?: boolean; hideHelp?: boolean;
}) {
  let name = label(o.name);
  let lines = (o.help || '').split('\n').filter(Boolean);
  let help: ReactNode = hideHelp ? undefined : lines[0];
  let def = o.default === undefined || o.default === null || o.default === '' ? '' : String(o.default);
  let examples = o.examples.filter(e => forProvider(e.provider, provider));
  if (o.type === 'bool') {
    let on = value === undefined || value === '' ? def === 'true' : value === true || value === 'true';
    return (
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <Checkbox isSelected={on} onChange={onChange}>{name}</Checkbox>
        {help && <span className={style({font: 'body-xs', color: 'neutral-subdued', paddingStart: 24})}>{help}</span>}
      </div>
    );
  }
  if (examples.length && o.exclusive) {
    return (
      <Picker label={name} description={help} value={value ? String(value) : def || null} onChange={k => onChange(String(k))}
        isRequired={o.required} styles={style({width: 'full'})}>
        {examples.map(e => <PickerItem key={e.value} id={e.value}>{e.help ? `${e.value}: ${e.help.split('\n')[0]}` : e.value}</PickerItem>)}
      </Picker>
    );
  }
  if (examples.length) {
    return (
      <ComboBox label={name} description={help} allowsCustomValue inputValue={value ?? ''} onInputChange={onChange} isRequired={o.required}
        placeholder={def} styles={style({width: 'full'})} defaultItems={examples.map(e => ({id: e.value, ...e}))}>
        {(e: any) => <ComboBoxItem id={e.id} textValue={e.value}>{e.help ? `${e.value}: ${e.help.split('\n')[0]}` : e.value}</ComboBoxItem>}
      </ComboBox>
    );
  }
  return <TextField label={name} description={kept ? `Kept as it is: type a new one to change it. ${lines[0] || ''}` : help}
    value={value ?? ''} onChange={onChange} type={o.password || o.sensitive ? 'password' : 'text'}
    placeholder={kept ? '••••••••' : def} isRequired={o.required && !kept} styles={style({width: 'full'})} />;
}
