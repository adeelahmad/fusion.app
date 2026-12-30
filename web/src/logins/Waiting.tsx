// What a password manager waits for: its master password, or a yes to a login (ADR-217). On the Passwords page, and where a
// task signs in.
import {FormEvent, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post} from '../api';
import {List, Row} from '../place/parts';
import './logins.css';

export type Kind = 'keepass' | 'bitwarden' | '1password';
export interface Manager {id: string; kind: Kind; name: string; path: string; key_file: string | null; open: boolean}
export interface Ask {id: number; needs: 'unlock' | 'allow'; asker_name: string; manager: string; manager_name: string; login_name: string; user: string; place: string; is_app: boolean; since: number}

export const oops = (e: unknown) => ToastQueue.negative(e instanceof Error ? e.message : String(e), {timeout: 8000});

/** `T` is what `/api/logins/…` answers with: how everything stands now. */
export function Unlock<T>({m, onDone}: {m: Manager; onDone: (p: T) => void}) {
  let [master, setMaster] = useState('');
  let [busy, setBusy] = useState(false);
  let own = m.kind === '1password';
  let unlock = async (e?: FormEvent) => {
    e?.preventDefault();
    setBusy(true);
    let given = master;
    setMaster('');
    try {
      onDone(await post<T>(`/api/logins/managers/${m.id}/unlock`, {master: given}));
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

export function Waiting<T>({asks, managers, onDone, onFail}: {asks: Ask[]; managers: Manager[]; onDone: (p: T) => void; onFail: () => void}) {
  let [busy, setBusy] = useState(0);
  let say = async (a: Ask, answer: 'once' | 'always' | 'no') => {
    setBusy(a.id);
    try {
      onDone(await post<T>(`/api/logins/asks/${a.id}`, {answer}));
    } catch (e) {
      oops(e);
      onFail();
    } finally {
      setBusy(0);
    }
  };
  if (!asks.length) {
    return null;
  }
  return (
    <List title="Waiting for you">
      {asks.map(a => {
        let m = managers.find(x => x.id === a.manager);
        return a.needs === 'unlock' ? (
          <Row key={a.id} icon="lock" title={`Unlock ${a.manager_name}`} meta={`${a.asker_name} wants to sign in at ${a.place}`}
            end={<Button variant="secondary" isPending={busy === a.id} onPress={() => say(a, 'no')}>No</Button>}>
            {m && <Unlock m={m} onDone={onDone} />}
          </Row>
        ) : (
          <Row key={a.id} icon="lock" title={`Let ${a.asker_name} sign in at ${a.place}?`}
            meta={<>{`With ${a.login_name}${a.user ? ` (${a.user})` : ''}.`}{a.is_app && ' This is an app, so Fusion can’t check that the login belongs there. Say yes only if you know it does.'}</>}>
            <div className="fu-placeacts">
              <Button variant="accent" isPending={busy === a.id} onPress={() => say(a, 'once')}>This time</Button>
              <Button variant="secondary" onPress={() => say(a, 'always')}>{`Always for ${a.asker_name}`}</Button>
              <Button variant="secondary" onPress={() => say(a, 'no')}>No</Button>
            </div>
          </Row>
        );
      })}
    </List>
  );
}
