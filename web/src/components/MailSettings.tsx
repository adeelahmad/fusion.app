// Email accounts: inboxes Fusion watches over IMAP, like watched folders. Each new message is taken once (left unread
// unless asked), kept as an .eml file and read by the `email` flow: its headers as facts, its attachments as files of
// their own that go on to their flows, its text for search, and the people in it linked to the people Fusion knows.
// Passwords go to the system's own store (or an owner-only file), never to mail.json.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Disclosure, DisclosurePanel, DisclosureTitle} from '@react-spectrum/s2/Disclosure';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {SignedIn, SignInForm, startSignIn} from './MailSignIn';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {del, get, post, put, useApi} from '../api';

interface MailStatus {
  state: 'starting' | 'watching' | 'retrying' | 'off' | 'no password' | 'not set up';
  checked?: number | null;
  taken?: number;
  last_taken?: number | null;
  skipped?: number;
  parked?: number;
  error?: string | null;
  idle?: boolean;
}

interface MailAccount {
  id: string;
  title: string;
  label: string;
  host: string;
  /** Where mail is sent through. Empty: worked out from the server above. */
  smtp?: string;
  /** The whole mailbox is here: every folder, older mail too, in step with the server (ADR-196). */
  whole?: boolean;
  /** Your name on what you send. */
  from_name?: string;
  /** Words under what you write. */
  signature?: string;
  port: number;
  tls: 'implicit' | 'starttls' | 'none';
  user: string;
  auth: 'password' | 'oauth2';
  mailbox: string;
  folders: string[];
  enabled: boolean;
  backfill: boolean;
  mark_seen: boolean;
  move_to: string | null;
  allow_from: string[];
  require_dmarc: string | null;
  max_message_mb: number;
  poll_minutes: number;
  ca_file: string | null;
  kinds: string[];
  flows: Record<string, boolean>;
  filter: 'relevant' | 'all';
  has_secret: boolean;
  problems: string[];
  status: MailStatus;
}

interface MailView {
  accounts: MailAccount[];
  kinds: string[];
  secret_store: boolean;
}

interface FlowList {
  flows: {id: string; title?: string}[];
}

interface TestResult {
  ok: boolean;
  error?: string;
  idle?: boolean;
}

// The IMAP server for the usual providers, from the address's domain; else imap.<domain>.
const KNOWN: Record<string, string> = {
  'gmail.com': 'imap.gmail.com',
  'googlemail.com': 'imap.gmail.com',
  'outlook.com': 'outlook.office365.com',
  'hotmail.com': 'outlook.office365.com',
  'live.com': 'outlook.office365.com',
  'msn.com': 'outlook.office365.com',
  'icloud.com': 'imap.mail.me.com',
  'me.com': 'imap.mail.me.com',
  'mac.com': 'imap.mail.me.com',
  'yahoo.com': 'imap.mail.yahoo.com',
  'fastmail.com': 'imap.fastmail.com',
  'proton.me': '127.0.0.1',
  'protonmail.com': '127.0.0.1'
};

/** The servers that take a sign-in with their provider. */
const SIGNS_IN: Record<string, 'google' | 'microsoft'> = {'imap.gmail.com': 'google', 'outlook.office365.com': 'microsoft'};

interface Servers {domain: string; provider: string | null; host: string; port: number; tls: MailAccount['tls']; smtp: string; by: 'known' | 'domain' | 'thunderbird' | 'mx' | 'guess'}
const FOUND: Record<Servers['by'], string> = {
  known: 'This is {it}’s server.', domain: '{domain} says this is its server.', thunderbird: 'This is the server Thunderbird’s list has for {domain}.', mx: '{it} takes the email of {domain}, so this is its server.',
  guess: 'Fusion couldn’t find {domain}’s server, so this one is a guess. Your provider’s help pages say which it is.'
};
const domainOf = (address: string) => address.split('@')[1]?.trim().toLowerCase() || '';

export function guessHost(address: string): string {
  let domain = domainOf(address);
  return domain ? KNOWN[domain] || `imap.${domain}` : '';
}

const KIND_LABEL: Record<string, string> = {
  audio: 'Recordings', video: 'Videos', image: 'Pictures', document: 'Documents', email: 'Attached emails',
  webpage: 'Web pages', archive: 'Archives', sequence: 'Picture sequences', mailbox: 'Mailboxes', other: 'Anything else'
};

// The account's own settings (what the API takes back), without what it says of the account.
function settingsOf(a: MailAccount): Record<string, unknown> {
  let {label: _l, has_secret: _h, problems: _p, status: _s, ...rest} = a as MailAccount & {watch_path?: string};
  delete (rest as {watch_path?: string}).watch_path;
  return rest;
}

function statusOf(a: MailAccount): {variant: 'positive' | 'notice' | 'negative' | 'neutral'; text: string} {
  let s = a.status;
  let taken = s.taken ? `, ${s.taken} taken since Fusion started` : '';
  switch (s.state) {
    case 'watching':
      return {variant: 'positive', text: `Watching ${a.mailbox}${a.folders.length ? ` and ${a.folders.length} more` : ''}${s.idle ? '' : ` (looks every ${a.poll_minutes} min)`}${taken}`};
    case 'retrying':
      return {variant: 'negative', text: 'Can’t reach it; trying again'};
    case 'no password':
      return {variant: 'notice', text: 'Needs its password'};
    case 'not set up':
      return {variant: 'notice', text: 'Not set up'};
    case 'off':
      return {variant: 'neutral', text: 'Off'};
    default:
      return {variant: 'neutral', text: 'Starting'};
  }
}

function AddAccount({onAdded}: {onAdded: () => void}) {
  let [user, setUser] = useState('');
  let [secret, setSecret] = useState('');
  let [host, setHost] = useState('');
  let [hostTouched, setHostTouched] = useState(false);
  let [busy, setBusy] = useState(false);
  let [test, setTest] = useState<TestResult | null>(null);
  let [found, setFound] = useState<Servers | null>(null);
  let domain = domainOf(user);
  // "mail.example.com:993" says the port too
  let typed = /^(.+?):(\d{1,5})$/.exec(host.trim());
  let servers = found?.domain === domain ? found : null;
  let shownHost = hostTouched ? host : servers?.host || guessHost(user);
  // a domain Fusion doesn't know is looked up once the address is typed: only the domain is asked about
  let look = async () => {
    if (!domain.includes('.') || KNOWN[domain] || hostTouched || servers) {
      return;
    }
    try {
      setFound(await get<Servers>(`/api/mail/servers?address=${encodeURIComponent(user.trim())}`));
    } catch {
      // the guess stays, and the server can be typed
    }
  };
  let add = async () => {
    setBusy(true);
    setTest(null);
    try {
      let r = await post<{account: MailAccount; test: TestResult | null}>('/api/mail/accounts', {
        user: user.trim(), secret, whole: true, ...(hostTouched && typed ? {host: typed[1], port: Number(typed[2])} : {host: shownHost.trim()}), ...(servers && !hostTouched ? {port: servers.port, tls: servers.tls, smtp: servers.smtp} : {})
      });
      setTest(r.test);
      if (r.test?.ok !== false) {
        ToastQueue.positive(`Watching ${r.account.label}`, {timeout: 2500});
        setUser('');
        setSecret('');
        setHost('');
        setHostTouched(false);
      }
      onAdded();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <form onSubmit={e => { e.preventDefault(); add(); }} className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
        <TextField label="Email address" value={user} onChange={setUser} onBlur={look} autoFocus autoComplete="off" styles={style({width: 260})} />
        <TextField label="Password (an app password)" type="password" value={secret} onChange={setSecret} autoComplete="off" styles={style({width: 220})} />
        <TextField label="Server" value={shownHost} onChange={v => { setHost(v); setHostTouched(true); }} styles={style({width: 220})} />
        <Button type="submit" variant="accent" isPending={busy} isDisabled={!user.includes('@') || !secret || !shownHost}>Watch this inbox</Button>
      </div>
      {servers && !hostTouched && <span className="fu-muted" role="status">{FOUND[servers.by].replace('{it}', servers.provider || domain).replace('{domain}', domain)}</span>}
      <span className="fu-muted">Gmail, iCloud, Outlook and Yahoo need an app password (made in the account’s security settings), not your usual one. Every folder comes in, newest first. Your mail stays on the server too.</span>
      {test && !test.ok && <InlineAlert variant="negative"><Heading>Saved, but it can’t log in yet</Heading><Content>{test.error} Put the password or the server right above and press “Watch this inbox” again.</Content></InlineAlert>}
    </form>
  );
}

function Account({a, kinds, flows, reload}: {a: MailAccount; kinds: string[]; flows: FlowList['flows']; reload: () => void}) {
  let [busy, setBusy] = useState('');
  let [secret, setSecret] = useState('');
  let [allow, setAllow] = useState(a.allow_from.join(', '));
  let call = async (what: string, fn: () => Promise<any>, said?: (r: any) => string) => {
    setBusy(what);
    try {
      let r = await fn();
      if (said) {
        ToastQueue.positive(said(r), {timeout: 2500});
      }
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy('');
    }
  };
  let save = (patch: Partial<MailAccount> & {secret?: string}) => call('save', () => put(`/api/mail/accounts/${a.id}`, patch), () => 'Saved');
  let st = statusOf(a);
  let flowState = (id: string) => (id in a.flows ? (a.flows[id] ? 'on' : 'off') : 'default');
  let setFlow = (id: string, v: string) => {
    let next = {...a.flows};
    if (v === 'default') {
      delete next[id];
    } else {
      next[id] = v === 'on';
    }
    save({flows: next});
  };
  let remove = async () => {
    await call('remove', () => del(`/api/mail/accounts/${a.id}`));
    ToastQueue.neutral(`${a.label} is no longer watched. The mail already taken stays.`, {
      timeout: 8000,
      actionLabel: 'Undo',
      // back as it was set; its password was forgotten, so it asks for it again
      onAction: () => { post('/api/mail/accounts', settingsOf(a)).then(reload, e => ToastQueue.negative(e.message)); },
      shouldCloseOnAction: true
    });
  };
  return (
    <div className="fu-section" data-attn="low" style={{gap: 12}}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap'})}>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
          <strong>{a.label}</strong>
          <span className="fu-muted">{`${a.user} on ${a.host}:${a.port}, ${a.mailbox}`}</span>
        </div>
        <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
          <StatusLight variant={st.variant}>{st.text}</StatusLight>
          <ActionButton size="S" isPending={busy === 'look'} isDisabled={!a.has_secret} onPress={() => call('look', () => post(`/api/mail/accounts/${a.id}/look`), r => r.taken ? `Took ${r.taken} new message${r.taken === 1 ? '' : 's'}` : 'Nothing new')}>Look now</ActionButton>
          <Switch isSelected={a.enabled} onChange={v => save({enabled: v})}>Watch</Switch>
          <ActionButton size="S" isPending={busy === 'remove'} onPress={remove}>Remove</ActionButton>
        </div>
      </div>
      {a.status.error && <InlineAlert variant="negative"><Heading>It can’t read this inbox</Heading><Content>{a.status.error}</Content></InlineAlert>}
      {a.status.error && a.auth === 'oauth2' && SIGNS_IN[a.host] && (
        <div><Button variant="secondary" onPress={() => { startSignIn(SIGNS_IN[a.host], a.user).catch(e => ToastQueue.negative(e.message)); }}>Sign in again</Button></div>
      )}
      {a.problems.length > 0 && <InlineAlert variant="notice"><Heading>Not set up yet</Heading><Content>{a.problems.join('. ')}</Content></InlineAlert>}
      {!a.has_secret && (
        <form onSubmit={e => { e.preventDefault(); save({secret}); setSecret(''); }} className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
          <TextField label="Password (an app password)" type="password" value={secret} onChange={setSecret} autoComplete="off" autoFocus />
          <Button type="submit" variant="accent" isDisabled={!secret}>Save</Button>
        </form>
      )}
      <Switch isSelected={a.whole || false} onChange={v => save({whole: v})}>Every folder, older mail too, in step with the server</Switch>
      {!a.whole && <span className="fu-muted">{`Only new mail in ${a.mailbox} is taken. Turn this on to use this account in Email like in any mail app.`}</span>}
      <You a={a} save={save} />
      <Picker label="Which mail becomes part of your library" value={a.filter || 'relevant'} onChange={k => save({filter: k as MailAccount['filter']})}
        styles={style({width: 360})}>
        <PickerItem id="relevant">Only relevant mail (the rest stays in Email)</PickerItem>
        <PickerItem id="all">All mail</PickerItem>
      </Picker>
      <CheckboxGroup label="Take these attachments (none ticked: all)" orientation="horizontal" value={a.kinds} onChange={v => save({kinds: v})}>
        {kinds.filter(k => k !== 'mailbox' && k !== 'sequence').map(k => <Checkbox key={k} value={k}>{KIND_LABEL[k] || k}</Checkbox>)}
      </CheckboxGroup>
      <Disclosure>
        <DisclosureTitle>Server and password</DisclosureTitle>
        <DisclosurePanel>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
            <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
              <TextField label="Server" defaultValue={a.host} styles={style({width: 260})} onBlur={e => { let v = (e.target as HTMLInputElement).value.trim(); let m = /^(.+?):(\d{1,5})$/.exec(v); if (v && v !== a.host) { save(m ? {host: m[1], port: Number(m[2])} : {host: v}); } }} />
              <Picker label="Security" value={a.tls} onChange={k => save({tls: k as MailAccount['tls']})} styles={style({width: 200})}>
                <PickerItem id="implicit">TLS (usual)</PickerItem>
                <PickerItem id="starttls">STARTTLS</PickerItem>
                <PickerItem id="none">None (this computer only)</PickerItem>
              </Picker>
              <TextField label="Certificate file, PEM (a server of your own)" defaultValue={a.ca_file || ''} onBlur={e => { let v = (e.target as HTMLInputElement).value.trim(); if (v !== (a.ca_file || '')) { save({ca_file: v || null}); } }} styles={style({width: 320})} />
              <NumberField label="Port (0: the usual)" formatOptions={{useGrouping: false}} value={a.port} minValue={0} maxValue={65535} step={1} onChange={v => Number.isFinite(v) && v !== a.port && save({port: v})} />
              <Picker label="Sign in with" value={a.auth} onChange={k => save({auth: k as MailAccount['auth']})} styles={style({width: 200})}>
                <PickerItem id="password">A password</PickerItem>
                <PickerItem id="oauth2">An OAuth2 token</PickerItem>
              </Picker>
              {a.has_secret && (
                <form onSubmit={e => { e.preventDefault(); save({secret}); setSecret(''); }} className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
                  <TextField label="New password" type="password" value={secret} onChange={setSecret} autoComplete="off" />
                  {secret && <Button type="submit" variant="secondary">Save</Button>}
                </form>
              )}
            </div>
            <TextField label="Server to send through (empty: worked out)" description="For what you write, and for sending yourself what Fusion made" placeholder="smtp.example.com:465" defaultValue={a.smtp || ''} styles={style({width: 420})}
              onBlur={e => { let v = (e.target as HTMLInputElement).value.trim(); if (v !== (a.smtp || '')) { save({smtp: v}); } }} />
          </div>
        </DisclosurePanel>
      </Disclosure>
      <Disclosure>
        <DisclosureTitle>Senders, folders and flows</DisclosureTitle>
        <DisclosurePanel>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
            <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap'})}>
              <Switch isSelected={a.backfill} onChange={v => save({backfill: v})}>Take the mail already there</Switch>
              <Switch isSelected={a.mark_seen} onChange={v => save({mark_seen: v})}>Mark taken mail as read</Switch>
            </div>
            <form onSubmit={e => { e.preventDefault(); save({allow_from: allow.split(/[,\s]+/).map(x => x.trim()).filter(Boolean)}); }} className={style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'})}>
              <TextField label="Only from these senders or domains (empty: everyone)" value={allow} onChange={setAllow} styles={style({width: 420})} />
              {allow !== a.allow_from.join(', ') && <Button type="submit" variant="secondary">Save</Button>}
            </form>
            <MoreFolders a={a} save={save} />
            <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
              <TextField label="Folder" defaultValue={a.mailbox} onBlur={e => { let v = (e.target as HTMLInputElement).value.trim(); if (v && v !== a.mailbox) { save({mailbox: v}); } }} />
              <TextField label="Move taken mail to (empty: leave it)" defaultValue={a.move_to || ''} onBlur={e => { let v = (e.target as HTMLInputElement).value.trim(); if (v !== (a.move_to || '')) { save({move_to: v || null}); } }} />
              <NumberField label="Biggest message (MB)" value={a.max_message_mb} minValue={1} step={1} onChange={v => Number.isFinite(v) && v !== a.max_message_mb && save({max_message_mb: v})} />
              <NumberField label="Look every (minutes)" value={a.poll_minutes} minValue={1} maxValue={25} step={1} onChange={v => Number.isFinite(v) && v !== a.poll_minutes && save({poll_minutes: v})} />
            </div>
            <span className="fu-muted">What each workflow does with email from this account</span>
            <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap'})}>
              {flows.map(f => (
                <Picker key={f.id} label={f.title || f.id} value={flowState(f.id)} onChange={k => setFlow(f.id, String(k))} styles={style({width: 200})}>
                  <PickerItem id="default">As the flow says</PickerItem>
                  <PickerItem id="on">Always run</PickerItem>
                  <PickerItem id="off">Never run</PickerItem>
                </Picker>
              ))}
            </div>
          </div>
        </DisclosurePanel>
      </Disclosure>
    </div>
  );
}

export function MailSettings() {
  let res = useApi<MailView>('/api/mail');
  let flows = useApi<FlowList>('/api/flows');
  if (res.error) {
    return <InlineAlert variant="negative"><Heading>Email accounts</Heading><Content>{res.error.message}</Content></InlineAlert>;
  }
  if (!res.data) {
    return null;
  }
  let v = res.data;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16, maxWidth: 900})}>
      {v.accounts.map(a => <Account key={a.id} a={a} kinds={v.kinds} flows={flows.data?.flows || []} reload={res.reload} />)}
      <SignedIn onDone={res.reload} />
      <AddAccount onAdded={res.reload} />
      <SignInForm />
      <span className="fu-muted">{v.secret_store ? 'Passwords are kept in this computer’s own password store.' : 'Passwords are kept in mail-secrets.json in Fusion’s folder, readable by you only.'}</span>
    </div>
  );
}

// Your name and signature, on what you send from this account.
function You({a, save}: {a: MailAccount; save: (patch: Partial<MailAccount>) => void}) {
  let [name, setName] = useState(a.from_name || '');
  let [words, setWords] = useState(a.signature || '');
  let changed = name !== (a.from_name || '') || words !== (a.signature || '');
  return (
    <form onSubmit={e => { e.preventDefault(); save({from_name: name.trim(), signature: words.trim()}); }} className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
      <TextField label="Your name on what you send" value={name} onChange={setName} styles={style({width: 260})} />
      <TextArea label="Signature" value={words} onChange={setWords} styles={style({width: 360})} />
      {changed && <Button type="submit" variant="secondary">Save</Button>}
    </form>
  );
}

interface Folder {name: string; shown: string; special: string | null}
const SPECIAL: Record<string, string> = {sent: 'sent mail', drafts: 'drafts', trash: 'bin', junk: 'spam', all: 'all mail', archive: 'archive', flagged: 'starred'};

// More folders of the account to take mail from, picked from the server's own list once it's asked for.
function MoreFolders({a, save}: {a: MailAccount; save: (patch: Partial<MailAccount>) => void}) {
  let [list, setList] = useState<Folder[] | null>(null);
  let [busy, setBusy] = useState(false);
  let load = async () => {
    setBusy(true);
    try {
      setList((await post<{folders: Folder[]}>(`/api/mail/accounts/${a.id}/folders`)).folders);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let shown: Folder[] = (list || a.folders.map(name => ({name, shown: name, special: null}))).filter(f => f.name !== a.mailbox);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8, alignItems: 'start'})}>
      {shown.length > 0 ? (
        <CheckboxGroup label="Also take mail from these folders" value={a.folders} onChange={v => save({folders: v})}
          description="Add your sent mail to see both sides of a conversation. An email in two folders comes in once.">
          {shown.map(f => <Checkbox key={f.name} value={f.name}>{f.shown + (f.special ? ` (${SPECIAL[f.special] || f.special})` : '')}</Checkbox>)}
        </CheckboxGroup>
      ) : <span className="fu-muted">{list ? 'The account has no other folders.' : `Only ${a.mailbox} is watched.`}</span>}
      {!list && <ActionButton size="S" isPending={busy} isDisabled={!a.has_secret} onPress={load}>{a.folders.length ? 'Change the folders' : 'Watch more folders'}</ActionButton>}
    </div>
  );
}
