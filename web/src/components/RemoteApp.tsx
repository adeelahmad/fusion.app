// Open Fusion from anywhere (ADR-140): the whole app through the Cloudflare tunnel, behind a sign-in. Two ways in,
// either or both: a username and password, or an account you have already (Google, GitHub, or any OpenID Connect
// provider), for the people you list. Saved on its own (remote-app.json; the secrets in secrets.yml).
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Link} from '@react-spectrum/s2/Link';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, put} from '../api';
import {dateTime} from '../format';
import {Line} from './CopyLine';

type Provider = 'google' | 'github' | 'oidc';
interface RemoteForm {
  enabled: boolean;
  password: {enabled: boolean; username: string};
  account: {enabled: boolean; provider: Provider; issuer: string; client_id: string; allowed: string[]};
}
export interface RemoteView {
  settings: RemoteForm;
  password_set: boolean;
  client_secret_set: boolean;
  password_ready: boolean;
  account_ready: boolean;
  shortest_password: number;
  callback: string;
  problem: string;
  sessions: {id: string; who: string; how: string; created: number; used: number; from: string; browser: string}[];
  tunnel: 'off' | 'quick' | 'named';
  on: boolean;
  address: string;
  via_tunnel: boolean;
}

const block = style({display: 'flex', flexDirection: 'column', gap: 12, paddingY: 8});
const row = style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'});
const sub = style({font: 'title', margin: 0});
const note = style({font: 'body-xs', color: 'neutral-subdued', margin: 0});
const HOW: Record<string, string> = {password: 'password', google: 'Google', github: 'GitHub', oidc: 'your provider'};

const copyOf = (f: RemoteForm): RemoteForm => JSON.parse(JSON.stringify(f));

/** Four groups of five letters and digits (about 100 bits), without those that look alike. */
function makePassword() {
  let letters = 'abcdefghjkmnpqrstuvwxyz23456789';
  let out = '';
  while (out.length < 20) {
    // (a byte past the last whole run of letters would favour the first ones)
    let b = crypto.getRandomValues(new Uint8Array(1))[0];
    if (b < 256 - (256 % letters.length)) {
      out += letters[b % letters.length];
    }
  }
  return out.match(/.{5}/g)!.join('-');
}

function Steps({provider, callback}: {provider: Provider; callback: string}) {
  let link = (href: string, text: string) => <Link href={href} target="_blank" rel="noreferrer">{text}</Link>;
  return (
    <ol className={style({font: 'body-sm', margin: 0, paddingStart: 20, display: 'flex', flexDirection: 'column', gap: 4})}>
      {provider === 'google' && <>
        <li>Open {link('https://console.cloud.google.com/auth/clients', 'Google Cloud › Clients')} and create a client of type Web application.</li>
        <li>Add the address below under Authorized redirect URIs.</li>
      </>}
      {provider === 'github' && <>
        <li>Open {link('https://github.com/settings/applications/new', 'GitHub › New OAuth app')}.</li>
        <li>Paste the address below as the Authorization callback URL. Any homepage URL will do.</li>
        <li>Press Generate a new client secret.</li>
      </>}
      {provider === 'oidc' && <>
        <li>Create a web application with your provider (Microsoft, Okta, Keycloak, Cloudflare Access and others).</li>
        <li>Give it the address below as its redirect URI.</li>
      </>}
      <li>Paste the client ID and client secret here.</li>
      {!callback && <li>The address appears here once your domain is set under Remote access.</li>}
    </ol>
  );
}

export function RemoteApp({view: v, onView, onAddress}: {
  view: RemoteView;
  onView: (next: RemoteView) => void;
  /** Turn the tunnel on (a quick one, when none is chosen). */
  onAddress: () => Promise<void>;
}) {
  let [s, setS] = useState<RemoteForm>(() => copyOf(v.settings));
  let [password, setPassword] = useState<string | null>(null);
  let [made, setMade] = useState(false);
  let [secret, setSecret] = useState<string | null>(null);
  let [allowed, setAllowed] = useState(v.settings.account.allowed.join('\n'));
  let [busy, setBusy] = useState('');
  let [problem, setProblem] = useState('');
  let [touched, setTouched] = useState(false);
  let saved = JSON.stringify(v.settings);
  // what's saved may change elsewhere: the form follows until you edit it
  useEffect(() => {
    if (!touched) {
      let f = JSON.parse(saved) as RemoteForm;
      setS(f);
      setAllowed(f.account.allowed.join('\n'));
    }
  }, [saved, touched]);

  let set = (change: Partial<RemoteForm>) => {
    setTouched(true);
    setS(old => ({...old, ...change}));
  };
  let setAccount = (change: Partial<RemoteForm['account']>) => set({account: {...s.account, ...change}});
  let reset = (f: RemoteForm) => {
    setS(copyOf(f));
    setAllowed(f.account.allowed.join('\n'));
    setPassword(null);
    setMade(false);
    setSecret(null);
    setTouched(false);
  };
  let act = async (what: string, run: () => Promise<void>) => {
    setBusy(what);
    setProblem('');
    try {
      await run();
    } catch (e: any) {
      setProblem(e.message);
    } finally {
      setBusy('');
    }
  };
  let save = () => act('save', async () => {
    let body: any = {settings: {...s, account: {...s.account, allowed: allowed.split(/[\n,;]+/).map(x => x.trim()).filter(Boolean)}}};
    if (password) {
      body.password = password;
    }
    if (secret !== null) {
      body.client_secret = secret;
    }
    let next = await put<RemoteView>('/api/remote-app', body);
    onView(next);
    reset(next.settings);
    ToastQueue.positive('The sign-in is saved', {timeout: 3000});
  });
  let signOut = (id?: string) => act(id ?? 'all', async () => onView(await post<RemoteView>('/api/remote-app/signout', id ? {id} : {})));

  let account = s.account;
  let intro = <p className={note}>The whole app, on your phone or another computer, at an https address. Nobody gets past the sign-in page without the password, or an account you allowed.</p>;
  let sessions = v.sessions.length > 0 && (
    <div className={block}>
      <h4 className={style({font: 'title-sm', margin: 0})}>Signed in</h4>
      {v.sessions.map(x => (
        <div key={x.id} className={row}>
          <span className={style({flexGrow: 1})}>
            <strong>{x.who}</strong>
            <span className={note}> with {HOW[x.how] ?? x.how}, {x.browser}, {x.from}, last used {dateTime(x.used)}</span>
          </span>
          {!v.via_tunnel && <Button variant="secondary" size="S" aria-label={`Sign out ${x.who}, ${x.browser}`} isPending={busy === x.id} onPress={() => signOut(x.id)}>Sign out</Button>}
        </div>
      ))}
      {!v.via_tunnel && v.sessions.length > 1 && <div><Button variant="secondary" size="S" isPending={busy === 'all'} onPress={() => signOut()}>Sign everyone out</Button></div>}
    </div>
  );
  if (v.via_tunnel) {
    return (
      <div className={block}>
        <h3 className={sub}>Open Fusion from anywhere</h3>
        <InlineAlert variant="informative">
          <Heading>You’re signed in from elsewhere</Heading>
          <Content>Who may sign in can only be changed on the computer Fusion runs on.</Content>
        </InlineAlert>
        {sessions}
      </div>
    );
  }
  return (
    <div className={block}>
      <h3 className={sub}>Open Fusion from anywhere</h3>
      {intro}
      {v.problem && <InlineAlert variant="notice"><Heading>The sign-in couldn’t be read, so Fusion stays closed</Heading><Content>{v.problem}</Content></InlineAlert>}
      <div className={row}>
        <Switch isSelected={s.enabled} onChange={x => set({enabled: x, ...(x && !s.password.enabled && !account.enabled ? {password: {...s.password, enabled: true}} : {})})}>Open Fusion to the internet, with a sign-in</Switch>
        <StatusLight variant={v.address ? 'positive' : v.on ? 'notice' : 'neutral'}>{v.address ? 'Open' : v.on ? 'Ready, no address yet' : 'Off'}</StatusLight>
      </div>

      {s.enabled && <>
        <Switch isSelected={s.password.enabled} onChange={x => set({password: {...s.password, enabled: x}})}>Username and password</Switch>
        {s.password.enabled && (
          <div className={block}>
            <div className={row}>
              <TextField label="Username" value={s.password.username} onChange={x => set({password: {...s.password, username: x}})} autoComplete="off" styles={style({width: 220})} />
              <TextField label="Password" type={made ? 'text' : 'password'} value={password ?? ''} autoComplete="new-password"
                onChange={x => {
                  setTouched(true);
                  setMade(false);
                  setPassword(x);
                }}
                placeholder={v.password_set ? 'saved (type to change)' : `at least ${v.shortest_password} characters`} styles={style({width: 260})} />
              <ActionButton onPress={() => {
                setTouched(true);
                setMade(true);
                setPassword(makePassword());
              }}>Make one for me</ActionButton>
            </div>
            <span className={note}>{made ? 'Keep it in your password manager now: Fusion never shows it again after you save.' : 'Use one you don’t use anywhere else. Fusion keeps only a one-way hash of it.'}</span>
          </div>
        )}

        <Switch isSelected={account.enabled} onChange={x => setAccount({enabled: x})}>Google, GitHub or another account</Switch>
        {account.enabled && (
          <div className={block}>
            {v.tunnel !== 'named' && <InlineAlert variant="notice"><Heading>This needs your own domain</Heading><Content>The provider must know Fusion’s address beforehand, and a quick tunnel’s changes each time. Choose Your domain under Remote access below. Until then only the password works.</Content></InlineAlert>}
            <Picker label="Sign in with" value={account.provider} onChange={k => setAccount({provider: k as Provider})} styles={style({width: 260})}>
              <PickerItem id="google">Google</PickerItem>
              <PickerItem id="github">GitHub</PickerItem>
              <PickerItem id="oidc">Another provider (OpenID Connect)</PickerItem>
            </Picker>
            <Steps provider={account.provider} callback={v.callback} />
            {v.callback && <Line label="Redirect address" value={v.callback} />}
            {account.provider === 'oidc' && <TextField label="The provider’s address (issuer)" value={account.issuer} onChange={x => setAccount({issuer: x})} placeholder="https://accounts.example.com" styles={style({width: 420, maxWidth: 'full'})} />}
            <div className={row}>
              <TextField label="Client ID" value={account.client_id} onChange={x => setAccount({client_id: x})} autoComplete="off" styles={style({width: 320})} />
              <TextField label="Client secret" type="password" value={secret ?? ''} autoComplete="new-password"
                onChange={x => {
                  setTouched(true);
                  setSecret(x);
                }}
                placeholder={v.client_secret_set ? 'saved (type to change)' : ''} styles={style({width: 260})} />
            </div>
            <TextArea label="Who may come in" value={allowed} onChange={x => {
              setTouched(true);
              setAllowed(x);
            }} description="Their e-mail addresses, one on each line. Everyone else is turned away." styles={style({width: 420, maxWidth: 'full'})} />
          </div>
        )}
      </>}

      {problem && <InlineAlert variant="negative"><Heading>That didn’t work</Heading><Content>{problem}</Content></InlineAlert>}
      <div className={row}>
        <Button variant="accent" onPress={save} isPending={busy === 'save'} isDisabled={!touched}>Save the sign-in</Button>
        {touched && <Button variant="secondary" onPress={() => reset(v.settings)}>Discard</Button>}
        {touched && v.sessions.length > 0 && <span className={note}>A change signs everyone out.</span>}
      </div>

      {v.on && !touched && (v.address
        ? <Line label="Fusion’s address" value={v.address} help="Open it on your phone or another computer and sign in." />
        : (
          <div className={row}>
            {v.tunnel !== 'named' && <Button variant="accent" isPending={busy === 'address'} onPress={() => act('address', onAddress)}>Get an address</Button>}
            <span className={note}>{v.tunnel === 'named'
              ? 'The address is your domain, once it’s connected (see Remote access below).'
              : v.password_ready
                ? 'A free quick tunnel: a new address each time Fusion starts it. For one that stays, choose Your domain below.'
                : 'Choose Your domain below: an account doesn’t work with a quick tunnel.'}</span>
          </div>
        ))}
      {sessions}
    </div>
  );
}
