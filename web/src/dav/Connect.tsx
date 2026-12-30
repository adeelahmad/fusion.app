// Signing in to iCloud, Google, Fastmail or another server, once, for calendars or for contacts (ADR-202): Fusion keeps
// them in step both ways. Used by the Calendar page and the People page, each with its own `service`.
import {useState} from 'react';
import {del, post, qs, useApi} from '../api';
import './connect.css';

export type Service = 'calendars' | 'contacts';
export interface DavAccount {id: string; kind: string; user: string; name: string; error: string; calendars: boolean; contacts: boolean}
interface Offer {mail: string; kind: string; user: string}
type Kind = 'icloud' | 'google' | 'fastmail' | 'other';

/** Google sends the browser back to the computer Fusion runs on. */
const HERE = ['127.0.0.1', 'localhost', '[::1]'].includes(window.location.hostname);
const NAMES: Record<Kind, string> = {icloud: 'iCloud', google: 'Google', fastmail: 'Fastmail', other: 'Another server'};
const WHAT: Record<Service, string> = {calendars: 'calendars', contacts: 'contacts'};

const PASSWORD: Record<'icloud' | 'fastmail', {site: string; steps: string[]}> = {
  icloud: {site: 'https://account.apple.com/account/manage', steps: ['Open your Apple Account, then Sign-In and Security, App-Specific Passwords.', 'Press +, call it Fusion, and copy the password it shows.']},
  fastmail: {site: 'https://app.fastmail.com/settings/security/apps', steps: ['Open Settings, Privacy and Security, then manage app passwords.', 'Make one for calendars and contacts, called Fusion, and copy it.']}
};

export function Connect({service, back, onDone}: {service: Service; /** The page to come back to from Google. */ back: string; onDone: (a: DavAccount) => void}) {
  let known = useApi<{offers: Offer[]; google: boolean}>(`/api/dav${qs({service})}`);
  let [kind, setKind] = useState<Kind | null>(null);
  let [user, setUser] = useState('');
  let [password, setPassword] = useState('');
  let [url, setUrl] = useState('');
  let [id, setId] = useState('');
  let [secret, setSecret] = useState('');
  let [busy, setBusy] = useState('');
  let [error, setError] = useState('');
  let pick = (k: Kind) => {
    setKind(k === kind ? null : k);
    setError('');
  };
  let run = (what: string, f: () => Promise<void>) => {
    if (busy) {
      return;
    }
    setBusy(what);
    setError('');
    f().catch(e => setError(e.message)).finally(() => setBusy(''));
  };
  let signIn = (body: object, what: string) => run(what, async () => onDone((await post<{account: DavAccount}>('/api/dav/accounts', {service, ...body})).account));
  let google = () => run('google', async () => {
    let r = await post<{url: string}>('/api/dav/signin', {service, user: user.trim(), client_id: id.trim(), client_secret: secret.trim(), port: Number(window.location.port) || 80, back});
    window.location.href = r.url;
  });
  let how = kind === 'icloud' || kind === 'fastmail' ? PASSWORD[kind] : null;
  let ready = user.includes('@') || (kind === 'other' && !!user.trim());
  return (
    <div className="fu-dav">
      {(known.data?.offers || []).map(o => (
        <button key={o.mail} type="button" className="fu-davoffer" disabled={!!busy} onClick={() => signIn({kind: o.kind, user: o.user, mail: o.mail}, o.mail)}>
          <b>{`Use ${o.user}`}</b><span>{busy === o.mail ? 'Signing in' : `Your email is here already: bring its ${WHAT[service]} too`}</span>
        </button>
      ))}
      <div className="fu-davkinds" role="group" aria-label="Where they are">
        {(Object.keys(NAMES) as Kind[]).map(k => <button key={k} type="button" className="fu-btn" aria-pressed={kind === k} onClick={() => pick(k)}>{NAMES[k]}</button>)}
      </div>
      {error && <p className="fu-davbad" role="alert">{error}</p>}
      {kind && kind !== 'google' && (
        <form className="fu-paperform" onSubmit={e => {
          e.preventDefault();
          signIn({kind, user: user.trim(), password, url: kind === 'other' ? url.trim() : ''}, kind!);
        }}>
          {how && <ol>{how.steps.map((s, i) => <li key={s}>{i === 0 ? <a href={how!.site} target="_blank" rel="noreferrer">{s}</a> : s}</li>)}</ol>}
          {kind === 'other' && <p>{`Any server that speaks ${service === 'calendars' ? 'CalDAV' : 'CardDAV'}: Nextcloud, Radicale, a NAS, or your email provider’s.`}</p>}
          <label>{kind === 'other' ? 'Email address or user name' : 'Email address'}<input value={user} autoFocus autoComplete="off" spellCheck={false} onChange={e => setUser(e.target.value)} /></label>
          <label>{kind === 'other' ? 'Password' : 'App password'}<input type="password" value={password} autoComplete="off" onChange={e => setPassword(e.target.value)} /></label>
          {kind === 'other' && <label>Its address, if the email address alone doesn’t find it<input value={url} inputMode="url" autoComplete="off" spellCheck={false} placeholder="https://" onChange={e => setUrl(e.target.value)} /></label>}
          <button type="submit" className="fu-btn fu-primary" disabled={!ready || !password || !!busy}>{busy === kind ? 'Signing in' : 'Sign in'}</button>
        </form>
      )}
      {kind === 'google' && (!HERE ? <p>Do this once on the computer Fusion runs on: Google sends you back to that computer.</p> : (
        <form className="fu-paperform" onSubmit={e => {
          e.preventDefault();
          google();
        }}>
          <label>Your Google address<input value={user} autoFocus autoComplete="off" spellCheck={false} onChange={e => setUser(e.target.value)} /></label>
          {known.data?.google ? <p>{`Fusion uses the app you made at Google for another account. Its project needs the ${service === 'calendars' ? 'CalDAV API' : 'CardDAV API'} turned on too.`}</p> : <>
            <p>Google only lets registered apps in, and Fusion has none of its own there, so you make one once. It’s free.</p>
            <ol>
              <li><a href="https://console.cloud.google.com/apis/library" target="_blank" rel="noreferrer">Open Google Cloud</a>, make a project, and turn on the {service === 'calendars' ? 'CalDAV API' : 'CardDAV API'}.</li>
              <li>On the consent screen, choose External, and add your address as a test user.</li>
              <li>Create a client of the type Desktop app, and copy its client id and secret here.</li>
              <li>While the app is in Testing, Google signs you out every 7 days. Publishing it stops that.</li>
            </ol>
            <label>Client id<input value={id} autoComplete="off" spellCheck={false} onChange={e => setId(e.target.value)} /></label>
            <label>Client secret<input type="password" value={secret} autoComplete="off" onChange={e => setSecret(e.target.value)} /></label>
          </>}
          <button type="submit" className="fu-btn fu-primary" disabled={!user.includes('@') || (!known.data?.google && !id.trim()) || !!busy}>Go on to Google</button>
        </form>
      ))}
      <p className="fu-muted">{`The password stays on this computer. What you change here changes there, and the other way round.`}</p>
    </div>
  );
}

/** Stops using an account for one service; at the service everything stays. */
export const disconnect = (id: string, service: Service, /** For contacts: false takes them out of Fusion too. */ keep?: boolean) =>
  del<{lost?: number}>(`/api/dav/accounts/${id}${qs({service, keep: keep === undefined ? null : String(keep)})}`);
