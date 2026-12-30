// Picking a login of the person's own password manager for something that signs in, a step of a routine (ADR-217). What
// comes back is where the login is (`login:…#password`), never what's in it.
import {useDeferredValue, useState} from 'react';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {qs, useApi} from '../api';
import {ErrorNote} from '../components/Page';
import {Row, State} from '../place/parts';
import {go} from '../shell/Shell';

export type What = 'username' | 'password' | 'code';

export interface Login {
  /** `login:<manager>/<id>` */
  at: string;
  manager: string;
  name: string;
  user: string;
  sites: string[];
  password: boolean;
  /** Whether it has one-time codes; null: its manager doesn't say. */
  code: boolean | null;
  /** Set to ask for the master password each time, so Fusion leaves it alone. */
  asks: boolean;
}

const WORD: Record<What, string> = {username: 'user name', password: 'password', code: 'one-time code'};

/** `The password of Bakery (nadia)`: what a step says in place of a secret. */
export const loginWords = (l: Login, what: What) => `The ${WORD[what]} of ${l.name || 'a login'}${l.user ? ` (${l.user})` : ''}`;

/** The logins that fit, to look through or to pick from. */
export function LoginList({site, what, onPick}: {
  /** Only logins of this site, when it's known where they'd go. */
  site?: string; what?: What; onPick?: (pointer: string, words: string) => void;
}) {
  let [q, setQ] = useState('');
  let asked = useDeferredValue(q);
  let {data, error, reload} = useApi<{logins: Login[]; locked: string[]}>(`/api/logins${qs({q: asked, site})}`);
  let shown = (data?.logins || []).filter(l => !what || (what === 'code' ? l.code !== false : what === 'username' ? l.user : l.password));
  return (
    <>
      <SearchField aria-label="Find a login" placeholder="A name, user name or site" value={q} onChange={setQ} UNSAFE_style={{width: '100%', maxWidth: 480}} />
      {error && <ErrorNote error={error} onRetry={reload} />}
      {!!data?.locked.length && <p>{`${data.locked.join(' and ')} ${data.locked.length > 1 ? 'are' : 'is'} locked. `}<a href="/settings/passwords" onClick={e => go(e, '/settings/passwords')}>Unlock</a></p>}
      {data && !shown.length && !data.locked.length && <p>{asked ? 'No login has those words.' : site ? `No login is saved for ${site}.` : 'There are no logins to show.'}</p>}
      {!!shown.length && (
        <ul className="fu-loginlist">
          {shown.map(l => (
            <Row key={l.at} title={l.name || l.sites[0] || 'No name'} meta={[l.user, l.sites.join(', '), l.manager].filter(Boolean).join(' · ')}
              onPick={onPick && !l.asks ? () => onPick(`${l.at}#${what || 'password'}`, loginWords(l, what || 'password')) : undefined}
              end={l.asks ? <State tone="off">Asks you each time</State> : l.code ? <State tone="off">Has codes</State> : undefined} />
          ))}
        </ul>
      )}
    </>
  );
}

/** Asks which login a step uses. */
export function LoginPicker({site, what, onPick}: {site?: string; what: What; onPick: (pointer: string, words: string) => void}) {
  return (
    <div className="fu-loginpick">
      <p>{`Pick the login. Fusion keeps where it is, not the ${WORD[what]}, and asks you before it's used.`}</p>
      <LoginList site={site} what={what} onPick={onPick} />
    </div>
  );
}
