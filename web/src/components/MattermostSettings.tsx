// Mattermost (ADR-207): a server you already use, joined to Fusion. Its channels are read into the library as you pick
// them, and a bot there answers your questions. Fusion calls the server: no port is opened, no public address is needed.
// Saved apart from the settings above (mattermost.json; tokens in secrets.yml, beside the AI key).
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {api, del, post, useApi} from '../api';
import {dateTime} from '../format';

type From = 'now' | 'month' | 'all';
interface Person {id: string; username: string; name: string}
interface Read {
  id: string; name: string; team: string; kind: string; files: boolean; from: From; taken: number; last: number; looked: number;
  filling: boolean; error: string | null;
}
interface Server {
  id: string; url: string; name: string; on: boolean; account: Person | null; bot: Person | null; owner: Person | null;
  allowed: Person[]; mentions: boolean; pairing: {code: string; until: number} | null; channels: Read[]; open: boolean;
  live: {account: string; account_error: string; bot: string; bot_error: string; reading: string | null};
}
interface View {servers: Server[]; folder: string; error?: string}
interface Known {id: string; name: string; team: string; kind: string; newest: string; chosen: boolean; files: boolean}

const column = style({display: 'flex', flexDirection: 'column', gap: 16});
const block = style({display: 'flex', flexDirection: 'column', gap: 12, paddingY: 8});
const row = style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'});
const spread = style({display: 'flex', justifyContent: 'space-between', gap: 12, alignItems: 'center', flexWrap: 'wrap'});
const sub = style({font: 'title', margin: 0});
const body = style({font: 'body'});
const note = style({font: 'body-xs', color: 'neutral-subdued', margin: 0});
const wide = style({width: 'full'});

const LIGHTS: Record<string, [string, 'positive' | 'notice' | 'negative' | 'neutral']> = {
  off: ['Connecting…', 'notice'],
  on: ['Connected', 'positive'],
  retrying: ['Can’t reach it: trying again', 'notice'],
  refused: ['Refused', 'negative'],
};
const PAST: Record<From, string> = {now: 'Only what comes from now on', month: 'The last 30 days too', all: 'Everything there'};
const KIND: Record<string, string> = {O: 'Channel', P: 'Private channel', D: 'Direct messages', G: 'Group messages'};

/** Runs a change, says what went wrong under it, and reads the page again. */
function useAct(reload: () => void) {
  let [busy, setBusy] = useState('');
  let [problem, setProblem] = useState('');
  let act = async (what: string, run: () => Promise<unknown>, done?: string) => {
    setBusy(what);
    setProblem('');
    try {
      await run();
      reload();
      if (done) {
        ToastQueue.positive(done, {timeout: 3000});
      }
      return true;
    } catch (e: any) {
      setProblem(e.message);
      return false;
    } finally {
      setBusy('');
    }
  };
  return {busy, problem, act, clear: () => setProblem('')};
}

function Light({state, error}: {state: string; error: string}) {
  let [said, variant] = LIGHTS[state] ?? ['Connecting…', 'notice'];
  return (
    <>
      <StatusLight variant={variant}>{said}</StatusLight>
      {error && <span className={note}>{error}</span>}
    </>
  );
}

function Problem({text}: {text: string}) {
  return text ? <InlineAlert variant="negative"><Heading>That didn’t work</Heading><Content>{text}</Content></InlineAlert> : null;
}

/** How you sign in: the name and password you use there, or an access token. */
function useSignIn() {
  let [way, setWay] = useState<'login' | 'token'>('login');
  let [login, setLogin] = useState('');
  let [password, setPassword] = useState('');
  let [code, setCode] = useState('');
  let [token, setToken] = useState('');
  let ready = way === 'token' ? !!token.trim() : !!login.trim() && !!password;
  let sent = () => way === 'token' ? {token: token.trim()} : {login: login.trim(), password, code: code.trim()};
  let clear = () => {
    setPassword('');
    setCode('');
    setToken('');
  };
  let fields = (
    <>
      <SegmentedControl aria-label="How to sign in" selectedKey={way} onSelectionChange={k => setWay(k as 'login' | 'token')}>
        <SegmentedControlItem id="login">Sign in</SegmentedControlItem>
        <SegmentedControlItem id="token">Access token</SegmentedControlItem>
      </SegmentedControl>
      {way === 'login' ? (
        <>
          <TextField label="Email or username" value={login} onChange={setLogin} autoComplete="off" styles={wide} />
          <TextField label="Password" type="password" value={password} onChange={setPassword} autoComplete="off" styles={wide} />
          <TextField label="Six-digit code" value={code} onChange={setCode} autoComplete="off" description="Only if you sign in with one" styles={wide} />
          <span className={note}>Fusion signs in once and keeps the session, not the password. If your company signs you in another way (Google, SAML), use an access token.</span>
        </>
      ) : (
        <TextField label="Access token" type="password" value={token} onChange={setToken} autoComplete="off" styles={wide}
          description="In Mattermost: Profile › Security › Personal access tokens. If it isn’t there, the server’s administrator turns it on." />
      )}
    </>
  );
  return {fields, ready, sent, clear};
}

function BotHelp() {
  return (
    <span className={note}>
      In Mattermost, open Integrations › Bot Accounts › Add Bot Account, name it (“fusion”, say) and copy the token it shows once. If
      Bot Accounts isn’t there, the server’s administrator turns it on in System Console › Integrations.
    </span>
  );
}

function Connect({reload, first}: {reload: () => void; first: boolean}) {
  let [url, setUrl] = useState('');
  let [bot, setBot] = useState('');
  let me = useSignIn();
  let {busy, problem, act, clear} = useAct(reload);
  return (
    <DialogTrigger onOpenChange={clear}>
      <Button variant={first ? 'accent' : 'secondary'}>{first ? 'Connect Mattermost' : 'Connect another server'}</Button>
      <Dialog size="M">
        {({close}) => (
          <>
            <Heading slot="title">Connect Mattermost</Heading>
            <Content>
              <div className={column}>
                <TextField label="Server address" value={url} onChange={setUrl} placeholder="chat.example.com" autoComplete="off" styles={wide} />
                <h3 className={sub}>To read channels</h3>
                {me.fields}
                <h3 className={sub}>To talk to Fusion there (optional)</h3>
                <TextField label="Bot’s token" type="password" value={bot} onChange={setBot} autoComplete="off" styles={wide} />
                <BotHelp />
                <Problem text={problem} />
              </div>
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isPending={!!busy} isDisabled={!url.trim() || (!me.ready && !bot.trim())} onPress={async () => {
                let sent = {url: url.trim(), ...(me.ready ? me.sent() : {}), ...(bot.trim() ? {bot_token: bot.trim()} : {})};
                if (await act('add', () => post('/api/mattermost', sent), 'Connected')) {
                  me.clear();
                  setBot('');
                  setUrl('');
                  close();
                }
              }}>Connect</Button>
            </ButtonGroup>
          </>
        )}
      </Dialog>
    </DialogTrigger>
  );
}

function SignInAgain({s, reload}: {s: Server; reload: () => void}) {
  let me = useSignIn();
  let {busy, problem, act, clear} = useAct(reload);
  return (
    <DialogTrigger onOpenChange={clear}>
      <Button variant={s.account ? 'secondary' : 'accent'}>{s.account ? 'Sign in again' : 'Sign in to read channels'}</Button>
      <Dialog size="M">
        {({close}) => (
          <>
            <Heading slot="title">{`Sign in to ${s.name}`}</Heading>
            <Content><div className={column}>{me.fields}<Problem text={problem} /></div></Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isPending={!!busy} isDisabled={!me.ready} onPress={async () => {
                if (await act('sign', () => api(`/api/mattermost/${s.id}`, {method: 'PATCH', body: me.sent()}), 'Signed in')) {
                  me.clear();
                  close();
                }
              }}>Sign in</Button>
            </ButtonGroup>
          </>
        )}
      </Dialog>
    </DialogTrigger>
  );
}

/** Every channel you can see there, to tick. What's picked is kept out here: the dialog draws its inside once for each
 *  of its parts, and each would have its own. */
function PickChannels({s, reload}: {s: Server; reload: () => void}) {
  let [open, setOpen] = useState(false);
  let known = useApi<{channels: Known[]}>(open ? `/api/mattermost/${s.id}/channels` : null);
  let [find, setFind] = useState('');
  let [picked, setPicked] = useState<Set<string> | null>(null);
  let [from, setFrom] = useState<From>('month');
  let [files, setFiles] = useState(true);
  let {busy, problem, act, clear} = useAct(reload);
  let all = known.data?.channels ?? [];
  let before = new Set(all.filter(c => c.chosen).map(c => c.id));
  let now = picked ?? before;
  let words = find.toLowerCase().split(/\s+/).filter(Boolean);
  let seen = all.filter(c => words.every(w => `${c.name} ${c.team} ${KIND[c.kind] ?? ''}`.toLowerCase().includes(w)));
  let added = [...now].filter(id => !before.has(id)).length;
  let left = [...before].filter(id => !now.has(id)).length;
  let toggle = (id: string, on: boolean) => {
    let next = new Set(now);
    if (on) {
      next.add(id);
    } else {
      next.delete(id);
    }
    setPicked(next);
  };
  let inside = (close: () => void) => (
    <>
      <Heading slot="title">{`Channels on ${s.name}`}</Heading>
      <Content>
        <div className={column}>
          {known.error ? <Problem text={known.error.message} /> : !known.data ? <span className={note}>Asking the server…</span> : (
            <>
              <SearchField label="Find a channel" value={find} onChange={setFind} styles={wide} />
              <div role="group" aria-label="Channels to read" className={style({display: 'flex', flexDirection: 'column', gap: 8, maxHeight: 320, overflow: 'auto', paddingY: 4})}>
                {seen.map(c => (
                  <Checkbox key={c.id} isSelected={now.has(c.id)} onChange={on => toggle(c.id, on)}>
                    {`${c.name}${c.team ? ` · ${c.team}` : ''}${c.kind !== 'O' ? ` · ${KIND[c.kind] ?? ''}` : ''}`}
                  </Checkbox>
                ))}
                {!seen.length && <span className={note}>{all.length ? 'No channel has that name.' : 'You’re in no channels there yet. Join one in Mattermost first.'}</span>}
              </div>
              {added > 0 && (
                <div className={block}>
                  <Picker label="How far back, for the ones you add" value={from} onChange={k => setFrom(k as From)} styles={wide}>
                    {(Object.keys(PAST) as From[]).map(k => <PickerItem key={k} id={k}>{PAST[k]}</PickerItem>)}
                  </Picker>
                  <Switch isSelected={files} onChange={setFiles}>Take the files sent there too</Switch>
                </div>
              )}
              {left > 0 && <span className={note}>What the ones you take off brought stays in your library.</span>}
              <span className={note}>Only you see what’s read. Other people in a channel aren’t told: check your company’s rules before you copy its messages.</span>
              <Problem text={problem} />
            </>
          )}
        </div>
      </Content>
      <ButtonGroup>
        <Button variant="secondary" onPress={close}>Cancel</Button>
        <Button variant="accent" isPending={!!busy} isDisabled={!added && !left} onPress={async () => {
          let channels = [...now].map(id => before.has(id) ? {id} : {id, from, files});
          if (await act('choose', () => api(`/api/mattermost/${s.id}/channels`, {method: 'PUT', body: {channels}}), added ? 'Reading started' : 'Saved')) {
            close();
          }
        }}>{added ? `Read ${added === 1 ? 'it' : `these ${added}`}` : 'Save'}</Button>
      </ButtonGroup>
    </>
  );
  return (
    <DialogTrigger isOpen={open} onOpenChange={on => {
      setOpen(on);
      setPicked(null);
      setFind('');
      known.setData(undefined);
      clear();
    }}>
      <Button variant={s.channels.length ? 'secondary' : 'accent'}>{s.channels.length ? 'Change channels' : 'Choose channels'}</Button>
      <Dialog size="M">{({close}) => inside(close)}</Dialog>
    </DialogTrigger>
  );
}

function howFar(c: Read): string {
  if (c.error) {
    return c.error;
  }
  if (!c.looked) {
    return 'Waiting for its first look';
  }
  let n = c.taken === 1 ? '1 message' : `${c.taken.toLocaleString()} messages`;
  return c.filling ? `${n} so far, reading its past` : c.taken ? n : 'Nothing said yet';
}

function Channels({s, act, busy, reload}: {s: Server; act: Act; busy: string; reload: () => void}) {
  if (!s.account && !s.bot) {
    return null;
  }
  return (
    <div className={block}>
      <h3 className={sub}>Channels it reads</h3>
      {s.channels.map(c => (
        <div key={c.id} className={spread}>
          <div className={style({display: 'flex', flexDirection: 'column', minWidth: 0})}>
            <span className={body}>{c.name}{c.team && <span className={note}>{` · ${c.team}`}</span>}</span>
            <span className={note}>{howFar(c)}{!c.error && c.last ? ` · last on ${dateTime(c.last / 1000)}` : ''}</span>
          </div>
        </div>
      ))}
      {!s.channels.length && <span className={note}>None yet. Each day of a channel becomes a page in Documents that you can search, ask about and link to; who wrote is matched to your people.</span>}
      <div className={row}>
        <PickChannels s={s} reload={reload} />
        {s.channels.length > 0 && (
          <Button variant="secondary" isPending={busy === 'check'} isDisabled={!s.on}
            onPress={() => act('check', () => post(`/api/mattermost/${s.id}/check`), 'Looking for new messages')}>Look now</Button>
        )}
      </div>
    </div>
  );
}

type Act = (what: string, run: () => Promise<unknown>, done?: string) => Promise<boolean>;

function Talk({s, act, busy}: {s: Server; act: Act; busy: string}) {
  let [token, setToken] = useState('');
  let [who, setWho] = useState('');
  let set = (what: string, change: object, done?: string) => act(what, () => api(`/api/mattermost/${s.id}`, {method: 'PATCH', body: change}), done);
  let addBot = (
    <>
      <div className={row}>
        <TextField label="Bot’s token" type="password" value={token} onChange={setToken} autoComplete="off" styles={style({width: 320, maxWidth: 'full'})} />
        <Button variant="secondary" isPending={busy === 'bot'} isDisabled={!token.trim()} onPress={async () => {
          if (await set('bot', {bot_token: token.trim()}, 'The bot is connected')) {
            setToken('');
          }
        }}>Connect the bot</Button>
      </div>
      <BotHelp />
    </>
  );
  if (!s.bot) {
    return <div className={block}><h3 className={sub}>Talk to Fusion there</h3>{addBot}</div>;
  }
  return (
    <div className={block}>
      <h3 className={sub}>Talk to Fusion there</h3>
      <div className={row}>
        <span className={body}>Bot: <strong>@{s.bot.username}</strong></span>
        {s.on && <Light state={s.live.bot} error={s.live.bot_error} />}
      </div>
      {s.live.bot === 'refused' && addBot}
      {s.owner ? (
        <span className={note}>
          {`Send @${s.bot.username} a direct message as @${s.owner.username} and it answers from your library. Type help there for what else it does.`}
        </span>
      ) : s.pairing ? (
        <span className={body}>
          {'Send this to the bot in a direct message: '}<strong>{s.pairing.code}</strong>
          <span className={note}>{` It works once, for 10 minutes. Whoever sends it becomes the owner.`}</span>
        </span>
      ) : (
        <div className={row}>
          <Button variant="accent" isPending={busy === 'pair'} onPress={() => act('pair', () => post(`/api/mattermost/${s.id}/pair`))}>Show a code</Button>
          <span className={note}>The bot answers nobody until it knows which account is yours.</span>
        </div>
      )}
      {s.allowed.map(p => (
        <div key={p.id} className={spread}>
          <span className={body}>{p.name || p.username} <span className={note}>@{p.username}</span></span>
          <ActionButton size="S" aria-label={`Stop answering ${p.username}`} isDisabled={!!busy} onPress={() => set('who', {disallow: p.id})}>Remove</ActionButton>
        </div>
      ))}
      <div className={row}>
        <TextField label="Someone else it answers" value={who} onChange={setWho} placeholder="username" autoComplete="off" styles={style({width: 240})} />
        <DialogTrigger>
          <Button variant="secondary" isDisabled={!who.trim()} isPending={busy === 'who'}>Add</Button>
          <AlertDialog variant="warning" title={`Answer @${who.trim().replace(/^@/, '')}?`} primaryActionLabel="Answer them" cancelLabel="Cancel"
            onPrimaryAction={async () => {
              if (await set('who', {allow: who.trim().replace(/^@/, '')}, 'It answers them too')) {
                setWho('');
              }
            }}>
            They can ask about everything in your library: recordings, email, documents and people. There’s no way to show them only a part.
          </AlertDialog>
        </DialogTrigger>
      </div>
      <Switch isSelected={s.mentions} isDisabled={busy === 'mentions'} onChange={on => set('mentions', {mentions: on})}>
        {`Answer in channels when you write @${s.bot.username}`}
      </Switch>
      <span className={note}>Everyone in the channel sees the answer. It still answers only you and the people you added, and only in channels the bot was added to.</span>
    </div>
  );
}

function OneServer({s, reload}: {s: Server; reload: () => void}) {
  let {busy, problem, act} = useAct(reload);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8, padding: 16, borderRadius: 'lg', borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'})}>
      <div className={spread}>
        <div className={style({display: 'flex', flexDirection: 'column', minWidth: 0})}>
          <h3 className={sub}>{s.name}</h3>
          <span className={note}>{s.url}{s.account ? ` · signed in as @${s.account.username}` : ''}</span>
        </div>
        <Switch isSelected={s.on} isDisabled={busy === 'on'}
          onChange={on => act('on', () => api(`/api/mattermost/${s.id}`, {method: 'PATCH', body: {on}}))}>Turned on</Switch>
      </div>
      {s.open && (
        <InlineAlert variant="notice">
          <Heading>This server isn’t encrypted</Heading>
          <Content>Its address starts with http://, so anyone on the way can read your messages and sign-in. Use it only on a network you trust.</Content>
        </InlineAlert>
      )}
      {(!s.account || s.live.account === 'refused') && <div><SignInAgain s={s} reload={reload} /></div>}
      {s.on && s.account && s.live.account !== 'on' && <Light state={s.live.account} error={s.live.account_error} />}
      <Problem text={problem} />
      <Channels s={s} act={act} busy={busy} reload={reload} />
      <Talk s={s} act={act} busy={busy} />
      <div>
        <DialogTrigger>
          <Button variant="secondary" fillStyle="outline">Disconnect</Button>
          <AlertDialog variant="destructive" title={`Disconnect ${s.name}?`} primaryActionLabel="Disconnect" cancelLabel="Cancel"
            onPrimaryAction={() => {
              act('remove', () => del(`/api/mattermost/${s.id}`), 'Disconnected');
            }}>
            Fusion stops reading its channels and answering there, and forgets its tokens. What it brought stays in your library.
          </AlertDialog>
        </DialogTrigger>
      </div>
    </div>
  );
}

export function MattermostSettings() {
  let data = useApi<View>('/api/mattermost');
  let v = data.data;
  // while something moves (connecting, a channel's past, a code waiting to be sent) the page looks every 3 seconds
  useEffect(() => {
    let moving = v?.servers.some(s => s.on && ((s.account && ['off', 'retrying'].includes(s.live.account)) || (s.bot && ['off', 'retrying'].includes(s.live.bot)) || s.live.reading || (s.pairing && !s.owner)
      || s.channels.some(c => c.filling || (!c.looked && !c.error))));
    if (!moving) {
      return;
    }
    let t = setTimeout(() => data.reload(), 3000);
    return () => clearTimeout(t);
  }, [v, data]);
  if (!v) {
    return <span className={note}>{data.error ? `The Mattermost settings aren’t available: ${data.error.message}` : 'Loading…'}</span>;
  }
  return (
    <div className={column}>
      {v.error && <InlineAlert variant="notice"><Heading>A settings file couldn’t be read</Heading><Content>{v.error}</Content></InlineAlert>}
      {v.servers.map(s => <OneServer key={s.id} s={s} reload={data.reload} />)}
      {!v.servers.length && (
        <p className={note}>
          Works with your own server or a company’s. Fusion calls the server itself: it opens no port and needs no public address. What the
          bot answers is kept on that server, where its administrators can read it.
        </p>
      )}
      <div><Connect reload={data.reload} first={!v.servers.length} /></div>
    </div>
  );
}
