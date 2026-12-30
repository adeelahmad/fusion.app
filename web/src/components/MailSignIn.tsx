// Signing in to an email account with Google or Microsoft, with an app the person registered there (Fusion ships
// none): the form that opens the provider's page, and the way back from it (/capture/email?state=&code=).
import {useEffect, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Disclosure, DisclosurePanel, DisclosureTitle} from '@react-spectrum/s2/Disclosure';
import {Content, Heading} from '@react-spectrum/s2/Dialog';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Link} from '@react-spectrum/s2/Link';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {TextField} from '@react-spectrum/s2/TextField';
import {post} from '../api';
import {navigate} from '../router';

type Provider = 'google' | 'microsoft';
/** Whether this page is on the computer Fusion runs on: the provider sends the browser back there. */
const HERE = ['127.0.0.1', 'localhost', '[::1]'].includes(location.hostname);

export function startSignIn(provider: Provider, user: string, app?: {client_id: string; client_secret: string}) {
  // (opened before the answer comes: a window opened later is blocked)
  let page = window.open('', '_blank');
  return post<{url: string}>('/api/mail/signin', {provider, user, ...app, port: Number(location.port) || 80}).then(r => {
    if (page) {
      page.location.href = r.url;
    } else {
      location.href = r.url;
    }
  }, e => {
    page?.close();
    throw e;
  });
}

/** The browser is back from the provider: the sign-in finished, and said how it went. */
export function SignedIn({onDone}: {onDone: () => void}) {
  let [said, setSaid] = useState<{ok: boolean; text: string} | null>(null);
  let once = useRef(false);
  useEffect(() => {
    let q = new URLSearchParams(location.search);
    let [state, code, error] = [q.get('state'), q.get('code'), q.get('error')];
    if (once.current || !state) {
      return;
    }
    once.current = true;
    // (the code works once: it doesn't stay in the address)
    history.replaceState(history.state, '', location.pathname);
    if (error || !code) {
      setSaid({ok: false, text: error === 'access_denied' ? 'You closed the sign-in, or your account’s administrator doesn’t allow it.' : q.get('error_description') || error || 'It came back without a code.'});
      return;
    }
    // (calendars and contacts sign in through the same page: back to the one it was for)
    if (state.startsWith('dav-')) {
      post<{back: string}>('/api/dav/signin/done', {state, code}).then(r => navigate(r.back, {replace: true}), e => setSaid({ok: false, text: e.message}));
      return;
    }
    post<{account: {label: string}; test: {ok: boolean; error?: string} | null}>('/api/mail/signin/done', {state, code}).then(r => {
      setSaid(r.test?.ok === false ? {ok: false, text: `Signed in, but the mailbox didn’t open: ${r.test.error}`} : {ok: true, text: `Watching ${r.account.label}. You can close this window.`});
      onDone();
    }, e => setSaid({ok: false, text: e.message}));
  }, []);
  return said && (
    <InlineAlert variant={said.ok ? 'positive' : 'negative'}>
      <Heading>{said.ok ? 'Signed in' : 'Not signed in'}</Heading><Content>{said.text}</Content>
    </InlineAlert>
  );
}

const STEPS: Record<Provider, {site: string; steps: string[]}> = {
  google: {site: 'https://console.cloud.google.com/auth/clients', steps: [
    'Make a project, then turn on the Gmail API for it.',
    'On the consent screen, choose External, and add your address as a test user.',
    'Create a client of the type Desktop app, and copy its client id and secret here.',
    'While the app is in Testing, Google signs you out every 7 days. Publishing it stops that; Google then warns that it hasn’t checked the app, which is yours.'
  ]},
  microsoft: {site: 'https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade', steps: [
    'Register an app for “any organisation and personal Microsoft accounts”.',
    'Under Authentication, add the platform “Mobile and desktop applications” with the address http://localhost/capture/email, and allow public client flows.',
    'Copy its application (client) id here. It needs no secret.'
  ]}
};

export function SignInForm() {
  let [provider, setProvider] = useState<Provider>('google');
  let [user, setUser] = useState('');
  let [id, setId] = useState('');
  let [secret, setSecret] = useState('');
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  let how = STEPS[provider];
  return (
    <Disclosure isQuiet>
      <DisclosureTitle>Sign in with Google or Microsoft, without an app password</DisclosureTitle>
      <DisclosurePanel>
        {!HERE ? <p>Open Fusion on the computer it runs on to do this: Google and Microsoft send you back to that computer.</p> : (
          <form className={style({display: 'flex', flexDirection: 'column', gap: 12})} onSubmit={e => {
            e.preventDefault();
            setBusy(true);
            setError('');
            startSignIn(provider, user.trim(), {client_id: id.trim(), client_secret: secret.trim()}).catch(x => setError(x.message)).finally(() => setBusy(false));
          }}>
            <p style={{margin: 0}}>They only let registered apps sign in, and Fusion has none of its own there, so you register one once. It’s free. An app password is quicker where your account allows one.</p>
            <Picker label="Sign in with" value={provider} onChange={k => setProvider(k as Provider)} styles={style({width: 200})}>
              <PickerItem id="google">Google</PickerItem>
              <PickerItem id="microsoft">Microsoft</PickerItem>
            </Picker>
            <ol style={{margin: 0, paddingInlineStart: 20, lineHeight: 1.5}}>
              <li><Link href={how.site} target="_blank">{provider === 'google' ? 'Open Google Cloud' : 'Open Microsoft Entra'}</Link></li>
              {how.steps.map(s => <li key={s}>{s}</li>)}
            </ol>
            <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
              <TextField label="Email address" value={user} onChange={setUser} autoComplete="off" styles={style({width: 260})} />
              <TextField label="Client id" value={id} onChange={setId} autoComplete="off" styles={style({width: 300})} />
              {provider === 'google' && <TextField label="Client secret" type="password" value={secret} onChange={setSecret} autoComplete="off" styles={style({width: 220})} />}
              <Button type="submit" variant="accent" isPending={busy} isDisabled={!user.includes('@') || !id.trim()}>Sign in</Button>
            </div>
            {error && <InlineAlert variant="negative"><Heading>It didn’t start</Heading><Content>{error}</Content></InlineAlert>}
          </form>
        )}
      </DisclosurePanel>
    </Disclosure>
  );
}
