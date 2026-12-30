// Settings › Passwords (ADR-217): the password manager the person already has, connected, unlocked and locked; what
// waits for their yes; what may sign in without asking; and what was used. No password is ever shown here.
import {FormEvent, useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, get, post, put, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {ago, dateTime} from '../format';
import {List, PlacePage, Row, State} from '../place/parts';
import {LoginList} from './LoginPicker';
import './logins.css';

type Kind = 'keepass' | 'bitwarden' | '1password';

interface Manager {id: string; kind: Kind; name: string; path: string; key_file: string | null; open: boolean}
interface Ask {id: number; needs: 'unlock' | 'allow'; asker_name: string; manager: string; manager_name: string; login_name: string; user: string; place: string; is_app: boolean; since: number}
interface Allowed {id: number; asker_name: string; login_name: string; user: string; place: string; since: number; last: number | null}
interface Used {at: number; asker_name: string; login_name: string; what: string; place: string; ok: boolean; why: string | null}
interface Passwords {managers: Manager[]; asks: Ask[]; allowed: Allowed[]; used: Used[]; minutes: number; found: {bitwarden: string[]; '1password': string[]}}

const MINUTES = [1, 5, 15, 30, 60, 240];
const WHAT: Record<string, string> = {username: 'user name', password: 'password', code: 'one-time code'};
/** A place as it's kept (`https://bakery.example`, `app:com.example.Bread`), as people say it. */
const place = (p: string) => p.replace(/^(https?:\/\/|app:)/, '');
const oops = (e: unknown) => ToastQueue.negative(e instanceof Error ? e.message : String(e), {timeout: 8000});

function Unlock({m, onDone}: {m: Manager; onDone: (p: Passwords) => void}) {
  let [master, setMaster] = useState('');
  let [busy, setBusy] = useState(false);
  let own = m.kind === '1password';
  let unlock = async (e?: FormEvent) => {
    e?.preventDefault();
    setBusy(true);
    let given = master;
    setMaster('');
    try {
      onDone(await post<Passwords>(`/api/logins/managers/${m.id}/unlock`, {master: given}));
    } catch (err) {
      oops(err);
    } finally {
      setBusy(false);
    }
  };
  if (own) {
    return <div className="fu-loginunlock"><Button variant="accent" isPending={busy} onPress={() => unlock()}>Unlock in 1Password</Button></div>;
  }
  return (
    <form className="fu-loginunlock" onSubmit={unlock} autoComplete="off">
      <TextField type="password" aria-label={`Master password of ${m.name}`} placeholder="Master password" value={master} onChange={setMaster} autoComplete="off" isDisabled={busy} />
      <Button variant="accent" type="submit" isPending={busy} isDisabled={!master && !m.key_file}>Unlock</Button>
    </form>
  );
}

function Connect({found, onDone}: {found: Passwords['found']; onDone: (p: Passwords) => void}) {
  let [kind, setKind] = useState<Kind | null>(null);
  let [path, setPath] = useState('');
  let [key, setKey] = useState('');
  let [files, setFiles] = useState<string[] | null>(null);
  let [accounts, setAccounts] = useState<{account_uuid: string; email: string}[]>([]);
  let [busy, setBusy] = useState('');
  let pick = (k: Kind) => {
    setKind(k);
    setPath(k === 'keepass' ? '' : found[k][0] || '');
    setAccounts([]);
  };
  let connect = async (e?: FormEvent, account?: string) => {
    e?.preventDefault();
    setBusy('connect');
    try {
      let got = await post<Passwords & {accounts?: {account_uuid: string; email: string}[]}>('/api/logins/managers', {kind, path, key_file: key, account});
      if (got.accounts) {
        setAccounts(got.accounts);
      } else {
        setKind(null);
        setKey('');
        onDone(got);
      }
    } catch (err) {
      oops(err);
    } finally {
      setBusy('');
    }
  };
  let look = async () => {
    setBusy('look');
    try {
      let got = (await get<{files: string[]}>('/api/logins/files')).files;
      setFiles(got);
      if (got.length) {
        setPath(got[0]);
      }
    } catch (err) {
      oops(err);
    } finally {
      setBusy('');
    }
  };
  return (
    <List title="Connect a password manager" note="Fusion only reads from it">
      <Row icon="doc" title="KeePass file" meta="The .kdbx file of KeePass, KeePassXC, Strongbox or KeePassDX. It stays where it is."
        end={<Button aria-label="Connect a KeePass file" variant="secondary" onPress={() => pick('keepass')}>Connect</Button>}>
        {kind === 'keepass' && (
          <form className="fu-loginform" onSubmit={connect}>
            <TextField label="Where the file is" value={path} onChange={setPath} placeholder="~/Documents/Passwords.kdbx" autoFocus />
            <TextField label="Key file, if you use one" value={key} onChange={setKey} />
            {files && files.length > 1 && files.map(f => <button key={f} type="button" className={`fu-btn fu-sm${f === path ? ' fu-on' : ''}`} aria-pressed={f === path} onClick={() => setPath(f)}>{f}</button>)}
            {files && !files.length && <p>No .kdbx file was found. Type where it is.</p>}
            <div className="fu-placeacts">
              <Button variant="accent" type="submit" isPending={busy === 'connect'} isDisabled={!path.trim()}>Connect</Button>
              <Button variant="secondary" isPending={busy === 'look'} onPress={look}>Look for it on this computer</Button>
            </div>
          </form>
        )}
      </Row>
      {(['bitwarden', '1password'] as const).map(k => {
        let name = k === 'bitwarden' ? 'Bitwarden' : '1Password';
        let program = k === 'bitwarden' ? 'bw' : 'op';
        return (
          <Row key={k} icon="lock" title={name}
            meta={k === 'bitwarden' ? 'Through Bitwarden’s own program, bw. Your own server works too.' : 'Through 1Password’s own program, op. 1Password asks for your fingerprint or password itself.'}
            end={<Button aria-label={`Connect ${name}`} variant="secondary" onPress={() => pick(k)}>Connect</Button>}>
            {kind === k && (
              <form className="fu-loginform" onSubmit={connect}>
                {!found[k].length && (k === 'bitwarden'
                  ? <p>Bitwarden’s program isn’t on this computer yet. <a href="https://bitwarden.com/help/cli/" target="_blank" rel="noreferrer">Get it from Bitwarden</a>, run <code>bw login</code> once in a terminal, then press Connect.</p>
                  : <p>1Password’s program isn’t on this computer yet. <a href="https://developer.1password.com/docs/cli/get-started/" target="_blank" rel="noreferrer">Get it from 1Password</a>, turn on Integrate with 1Password CLI in the app’s Settings › Developer, then press Connect.</p>)}
                <TextField label={`The program Fusion runs (${program})`} value={path} onChange={setPath} placeholder={`/opt/homebrew/bin/${program}`} description="Your logins go through this one, so check that it's the one you installed." />
                {!!accounts.length && <div className="fu-placeacts" role="group" aria-label="Which account">{accounts.map(a => <button key={a.account_uuid} type="button" className="fu-btn" onClick={() => connect(undefined, a.account_uuid)}>{a.email || a.account_uuid}</button>)}</div>}
                {!accounts.length && <div className="fu-placeacts"><Button variant="accent" type="submit" isPending={busy === 'connect'} isDisabled={!path.trim()}>Connect</Button></div>}
              </form>
            )}
          </Row>
        );
      })}
    </List>
  );
}

export default function PasswordsPage() {
  let res = useApi<Passwords>('/api/logins/state');
  let [busy, setBusy] = useState('');
  let {data: st, setData, reload} = res;
  // what waits is looked at while the page is open; the rest when it changes
  let waiting = st?.asks.map(a => a.id).join() ?? '';
  let open = st?.managers.filter(m => m.open).length ?? 0;
  useEffect(() => {
    if (!st) {
      return;
    }
    let t = setInterval(() => {
      if (!document.hidden) {
        get<{asks: Ask[]}>('/api/logins/asks').then(a => a.asks.map(x => x.id).join() !== waiting && reload(), () => {});
      }
    }, 2000);
    // (locked by itself meanwhile: shown within half a minute)
    let slow = open ? setInterval(() => !document.hidden && reload(), 30000) : 0;
    return () => {
      clearInterval(t);
      clearInterval(slow);
    };
  }, [!st, waiting, open, reload]);
  if (!st) {
    return res.error ? <ErrorNote error={res.error} onRetry={reload} /> : <Loading label="Looking for your password managers" />;
  }
  let act = async (what: string, call: () => Promise<Passwords>, said?: string) => {
    setBusy(what);
    try {
      setData(await call());
      if (said) {
        ToastQueue.positive(said, {timeout: 5000});
      }
    } catch (e) {
      oops(e);
      reload();
    } finally {
      setBusy('');
    }
  };
  let say = (a: Ask, answer: 'once' | 'always' | 'no') => act(`ask${a.id}`, () => post<Passwords>(`/api/logins/asks/${a.id}`, {answer}));

  return (
    <PlacePage title="Passwords"
      lead="Routines and helpers can sign in with logins from the password manager you already use. Fusion fills them in where they belong, after you say yes. It never keeps, shows or sends a password. Routines are still being built, so nothing uses a login yet."
      actions={open > 0 && <Button variant="secondary" isPending={busy === 'lock'} onPress={() => act('lock', () => post<Passwords>('/api/logins/lock'), 'Locked')}>Lock now</Button>}>

      {!!st.asks.length && (
        <List title="Waiting for you">
          {st.asks.map(a => {
            let m = st!.managers.find(x => x.id === a.manager);
            return a.needs === 'unlock' ? (
              <Row key={a.id} icon="lock" title={`Unlock ${a.manager_name}`} meta={`${a.asker_name} wants to sign in at ${a.place}`}
                end={<Button variant="secondary" isPending={busy === `ask${a.id}`} onPress={() => say(a, 'no')}>No</Button>}>
                {m && <Unlock m={m} onDone={setData} />}
              </Row>
            ) : (
              <Row key={a.id} icon="lock" title={`Let ${a.asker_name} sign in at ${a.place}?`}
                meta={<>{`With ${a.login_name}${a.user ? ` (${a.user})` : ''}.`}{a.is_app && ' This is an app, so Fusion can’t check that the login belongs there. Say yes only if you know it does.'}</>}>
                <div className="fu-placeacts">
                  <Button variant="accent" isPending={busy === `ask${a.id}`} onPress={() => say(a, 'once')}>This time</Button>
                  <Button variant="secondary" onPress={() => say(a, 'always')}>{`Always for ${a.asker_name}`}</Button>
                  <Button variant="secondary" onPress={() => say(a, 'no')}>No</Button>
                </div>
              </Row>
            );
          })}
        </List>
      )}

      {!!st.managers.length && (
        <List title="Your password managers" note={open ? 'Unlocked in memory only' : undefined}>
          {st.managers.map(m => (
            <Row key={m.id} icon={m.kind === 'keepass' ? 'doc' : 'lock'} title={m.name} meta={m.path}
              end={<div className="fu-loginend">
                <State tone={m.open ? 'good' : 'off'}>{m.open ? 'Unlocked' : 'Locked'}</State>
                {m.open && <Button aria-label={`Lock ${m.name}`} variant="secondary" onPress={() => act(m.id, () => post<Passwords>('/api/logins/lock', {id: m.id}))}>Lock</Button>}
                <Button aria-label={`Remove ${m.name}`} variant="secondary" isPending={busy === m.id} onPress={() => act(m.id, () => del<Passwords>(`/api/logins/managers/${m.id}`), `${m.name} is removed from Fusion. It stays as it was.`)}>Remove</Button>
              </div>}>
              {!m.open && !st!.asks.some(a => a.manager === m.id && a.needs === 'unlock') && <Unlock m={m} onDone={setData} />}
            </Row>
          ))}
          <Row icon="clock" title="Lock when it isn’t used" meta="It also locks when this computer sleeps, and when Fusion is paused or closed"
            end={(
              <div className="fu-loginend"><Picker aria-label="Lock when it isn’t used for" selectedKey={String(st.minutes)} onSelectionChange={k => act('minutes', () => put<Passwords>('/api/logins/settings', {minutes: Number(k)}))}>
                {[...new Set([...MINUTES, st.minutes])].sort((a, b) => a - b).map(n => <PickerItem key={n} id={String(n)}>{n === 1 ? '1 minute' : n < 60 ? `${n} minutes` : n === 60 ? '1 hour' : `${n / 60} hours`}</PickerItem>)}
              </Picker></div>
            )} />
        </List>
      )}

      {open > 0 && <section className="fu-placelist"><div className="fu-placelisthead"><h2>Look up a login</h2><span>Names and sites only</span></div><LoginList key={open} /></section>}

      <Connect found={st.found} onDone={setData} />

      {(!!st.managers.length || !!st.allowed.length) && (
        <List title="May sign in without asking" empty={!st.allowed.length ? 'Nothing. Choose Always when something asks, and it’s listed here.' : undefined}>
          {st.allowed.map(a => (
            <Row key={a.id} title={a.asker_name} meta={[`${a.login_name}${a.user ? ` (${a.user})` : ''} at ${place(a.place)}`, a.last ? `last used ${ago(a.last)}` : 'not used yet'].join(' · ')}
              end={<Button aria-label={`Remove ${a.asker_name} at ${place(a.place)}`} variant="secondary" onPress={() => act(`allowed${a.id}`, () => del<Passwords>(`/api/logins/allowed/${a.id}`), `${a.asker_name} asks again from now on`)}>Remove</Button>} />
          ))}
        </List>
      )}

      {!!st.used.length && (
        <List title="Used lately" note="Kept on this computer" actions={<Button variant="secondary" onPress={() => act('used', () => del<Passwords>('/api/logins/used'), 'The list is cleared')}>Clear</Button>}>
          {st.used.map((u, i) => (
            <Row key={`${u.at}-${i}`} title={u.asker_name} meta={<>{[u.login_name && `The ${WHAT[u.what] || 'login'} of ${u.login_name}`, u.place, dateTime(u.at)].filter(Boolean).join(' · ')}{u.why && <><br />{u.why}</>}</>}
              end={<State tone={u.ok ? 'good' : 'bad'}>{u.ok ? 'Filled in' : 'Not filled in'}</State>} />
          ))}
        </List>
      )}

      <p className="fu-loginnote">Apple Passwords and the passwords saved in a browser can’t be connected: they give other apps no way to ask for a login.</p>
    </PlacePage>
  );
}
