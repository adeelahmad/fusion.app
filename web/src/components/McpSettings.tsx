// MCP and remote access: the MCP server (read-only tools over the recordings, for AI assistants) on this computer,
// its token, and the tunnel that makes it reachable from elsewhere: a quick tunnel started by hand, or your own
// Cloudflare tunnel and hostname, kept connected while fusion runs. The app itself is behind it only when you
// open it, with a sign-in (RemoteApp.tsx). Either tunnel is connected by Fusion itself or by cloudflared (which ends with Fusion).
// Saved apart from the settings above (mcp.json; the tokens in secrets.yml, beside the AI key).
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Copy from '@react-spectrum/s2/icons/Copy';
import {get, post, put, useApi} from '../api';
import {date, dateTime} from '../format';
import {copy, Line} from './CopyLine';
import {RemoteApp, type RemoteView} from './RemoteApp';

type Mode = 'off' | 'quick' | 'named';
type Connector = 'builtin' | 'cloudflared';
interface McpForm {
  enabled: boolean;
  port: number;
  tunnel: Mode;
  connector: Connector;
  named: {account_id: string; zone: string; hostname: string};
}
interface McpView {
  settings: McpForm;
  cloudflare_token: boolean;
  problem: string;
  local: string;
  server: {state: string; error: string};
  quick: {state: string; url: string; endpoint: string; error: string; since: number; locations: string[]};
  named: {state: string; reason: string; tunnel_id: string; locations: string[]; since: number; hostname: string; endpoint: string};
  cloudflared: string;
  tools: string[];
  // OAuth (ADR-077): apps waiting for your answer, and those you allowed
  oauth: null | {
    // scope: "fusion.read", with " fusion.datasets" when the app may make datasets (ADR-127) and " fusion.actions"
    // when it may do things (ADR-223)
    requests: {id: string; client: string; client_id: string; redirect: string; at: number; scope?: string}[];
    // allowed, and the page the app opened hasn't gone on yet
    finishing?: {id: string; client: string; at: number}[];
    apps: {id: string; client: string; client_id: string; created: number; used: number; expires: number; scope?: string}[];
  };
}

/** The connection may make datasets (fusion.datasets, ADR-127). */
const makesDatasets = (scope?: string) => (scope ?? '').split(' ').includes('fusion.datasets');
/** The connection may do what Fusion's pages do (fusion.actions, ADR-223). */
const doesThings = (scope?: string) => (scope ?? '').split(' ').includes('fusion.actions');

const block = style({display: 'flex', flexDirection: 'column', gap: 12, paddingY: 8});
const row = style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'});
const sub = style({font: 'title', margin: 0});
const note = style({font: 'body-xs', color: 'neutral-subdued', margin: 0});
const MOVING = ['starting', 'setting up', 'connecting', 'reconnecting'];

function light(state: string): 'positive' | 'notice' | 'negative' | 'neutral' {
  if (state === 'running' || state === 'connected') {
    return 'positive';
  }
  if (MOVING.includes(state)) {
    return 'notice';
  }
  return state === 'error' ? 'negative' : 'neutral';
}

export function McpSettings() {
  let data = useApi<McpView>('/api/mcp');
  let v = data.data;
  let remote = useApi<RemoteView>('/api/remote-app');
  let app = remote.data;
  let [s, setS] = useState<McpForm | null>(null);
  let [cfToken, setCfToken] = useState<string | null>(null);
  let [token, setToken] = useState<string | null>(null);
  let [renew, setRenew] = useState(false);
  let [busy, setBusy] = useState('');
  let [problem, setProblem] = useState('');

  useEffect(() => {
    if (v && !s) {
      setS(JSON.parse(JSON.stringify(v.settings)));
    }
  }, [v, s]);
  // while something is on its way the page looks again soon; while a tunnel is up, now and then
  useEffect(() => {
    if (!v) {
      return;
    }
    let moving = MOVING.includes(v.quick.state) || MOVING.includes(v.named.state);
    let on = v.quick.state === 'running' || v.named.state !== 'off';
    let waiting = (v.oauth?.requests.length ?? 0) + (v.oauth?.finishing?.length ?? 0) > 0;
    if (!moving && !on && !waiting) {
      return;
    }
    let t = setTimeout(() => {
      data.reload();
      remote.reload();
    }, moving || waiting ? 1500 : on ? 5000 : 10000);
    return () => clearTimeout(t);
  }, [v, data, remote]);

  if (!v || !s) {
    return <span className={note}>{data.error ? `The MCP server's settings aren't available: ${data.error.message}` : 'Loading…'}</span>;
  }
  let saved = v.settings;
  let dirty = JSON.stringify(s) !== JSON.stringify(saved) || cfToken !== null;
  let set = (change: Partial<McpForm>) => setS(old => old && {...old, ...change});
  let setNamed = (change: Partial<McpForm['named']>) => setS(old => old && {...old, named: {...old.named, ...change}});

  let act = async (what: string, run: () => Promise<McpView>) => {
    setBusy(what);
    setProblem('');
    try {
      let next = await run();
      data.setData(next);
      return next;
    } catch (e: any) {
      setProblem(e.message);
    } finally {
      setBusy('');
    }
  };
  let save = () => act('save', async () => {
    let body: any = {settings: s};
    if (cfToken !== null) {
      body.cloudflare_api_token = cfToken;
    }
    let next = await put<McpView>('/api/mcp/settings', body);
    setS(JSON.parse(JSON.stringify(next.settings)));
    setCfToken(null);
    ToastQueue.positive('The MCP settings are saved', {timeout: 3000});
    return next;
  });
  // Open Fusion's own Get an address: a quick tunnel, unless your domain is chosen
  let getAddress = async () => {
    if (saved.tunnel !== 'quick') {
      let next = await put<McpView>('/api/mcp/settings', {settings: {...saved, tunnel: 'quick'}});
      data.setData(next);
      set({tunnel: 'quick'});
    }
    data.setData(await post<McpView>('/api/mcp/quick/start'));
    remote.reload();
  };
  let serves = saved.enabled || !!app?.on;
  let showToken = async () => {
    try {
      setToken((await get<{token: string}>('/api/mcp/token')).token);
    } catch (e: any) {
      setProblem(e.message);
    }
  };
  let newToken = async () => {
    try {
      setToken((await post<{token: string}>('/api/mcp/token')).token);
      setRenew(false);
      ToastQueue.positive('A new token: clients with the old one must be given this one', {timeout: 5000});
    } catch (e: any) {
      setProblem(e.message);
    }
  };

  let endpoint = saved.tunnel === 'quick' && v.quick.endpoint ? v.quick.endpoint
    : saved.tunnel === 'named' && v.named.state === 'connected' ? v.named.endpoint : v.local;
  let shownToken = token ?? '<the MCP token>';

  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      {v.problem && <InlineAlert variant="notice"><Heading>A settings file couldn't be read</Heading><Content>{v.problem}</Content></InlineAlert>}

      {app && <RemoteApp view={app} onView={next => {
        remote.setData(next);
        data.reload();
      }} onAddress={getAddress} />}

      <div className={block}>
        <h3 className={sub}>MCP server</h3>
        <p className={note}>AI assistants that speak MCP (Claude, Cursor, VS Code…) can search your transcripts, read recordings and ask the graph through it. With the token they can also do what you do in Fusion: add a to-do, draft an email, tidy photos. What deletes, sends, shares or costs money waits for your yes on the Approvals page, and every dataset example they add waits for your review. It listens on this computer only; every request must carry its token.</p>
        <div className={row}>
          <Switch isSelected={s.enabled} onChange={x => set({enabled: x})}>Turn on the MCP server</Switch>
          <NumberField label="Port" value={s.port} minValue={1} maxValue={65535} onChange={x => set({port: x || 8769})} styles={style({width: 120})} />
          <StatusLight variant={light(v.server.state)}>{v.server.state === 'running' ? 'Running' : v.server.state === 'error' ? 'Not running' : 'Off'}</StatusLight>
        </div>
        {v.server.error && <span className={note}>{v.server.error}</span>}
        <Line label="On this computer" value={v.local} />
        <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
          <span className={style({font: 'detail-sm', color: 'neutral-subdued'})}>Token (Authorization: Bearer …)</span>
          <div className={row}>
            <code className={style({font: 'code-xs', overflowWrap: 'anywhere', flexGrow: 1, backgroundColor: 'layer-1', padding: 8, borderRadius: 'default'})}>{token ?? '••••••••••••••••••••••••••••••••'}</code>
            {token === null
              ? <Button variant="secondary" size="S" onPress={showToken}>Show</Button>
              : <Button variant="secondary" size="S" onPress={() => setToken(null)}>Hide</Button>}
            <ActionButton size="S" aria-label="Copy the token" onPress={async () => copy(token ?? (await get<{token: string}>('/api/mcp/token')).token)}><Copy /></ActionButton>
            <Button variant="secondary" size="S" onPress={() => setRenew(true)}>New token</Button>
          </div>
          {renew && (
            <InlineAlert variant="notice">
              <Heading>Make a new token?</Heading>
              <Content>
                <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
                  <span>The old one stops working at once: every client using it needs the new one.</span>
                  <div className={row}>
                    <Button variant="negative" size="S" onPress={newToken}>Make a new token</Button>
                    <Button variant="secondary" size="S" onPress={() => setRenew(false)}>Cancel</Button>
                  </div>
                </div>
              </Content>
            </InlineAlert>
          )}
        </div>
      </div>

      <div className={block}>
        <h3 className={sub}>Remote access</h3>
        <p className={note}>A Cloudflare tunnel makes the MCP server reachable over HTTPS from anywhere, and Fusion itself when you open it above. Anyone with the address and the token, or an app you allowed, can read your archive through it, and do things in Fusion if you let it.</p>
        <SegmentedControl aria-label="Remote access" selectedKey={s.tunnel} onSelectionChange={k => set({tunnel: k as Mode})}>
          <SegmentedControlItem id="off">Off</SegmentedControlItem>
          <SegmentedControlItem id="quick">Quick tunnel</SegmentedControlItem>
          <SegmentedControlItem id="named">Your domain</SegmentedControlItem>
        </SegmentedControl>

        {s.tunnel !== 'off' && (
          <div className={block}>
            <Picker label="Connected by" value={s.connector} onChange={k => set({connector: k as Connector})} styles={style({width: 240})}>
              <PickerItem id="builtin">Fusion itself</PickerItem>
              <PickerItem id="cloudflared">cloudflared{v.cloudflared ? '' : ' (not installed)'}</PickerItem>
            </Picker>
            <span className={note}>
              {s.connector === 'builtin'
                ? 'Fusion connects to Cloudflare itself: nothing else to install.'
                : v.cloudflared
                  ? `cloudflared: ${v.cloudflared}. Fusion starts it, and it ends when Fusion ends.`
                  : 'cloudflared isn’t installed (or isn’t on PATH): install it from Cloudflare, or let Fusion connect by itself.'}
            </span>
          </div>
        )}

        {s.tunnel === 'quick' && (
          <div className={block}>
            <p className={note}>A random https://….trycloudflare.com address, no Cloudflare account needed. You start it here; it stops when you stop it or Fusion stops, and the address is new each time.</p>
            {saved.tunnel !== 'quick' || !serves
              ? <span className={note}>Save to use it.</span>
              : (
                <div className={row}>
                  {v.quick.state === 'running' || v.quick.state === 'starting' || v.quick.state === 'reconnecting'
                    ? <Button variant="secondary" isPending={busy === 'quick'} onPress={() => act('quick', () => post<McpView>('/api/mcp/quick/stop'))}>Stop the quick tunnel</Button>
                    : <Button variant="accent" isPending={busy === 'quick'} isDisabled={v.server.state !== 'running'} onPress={() => act('quick', () => post<McpView>('/api/mcp/quick/start'))}>Start a quick tunnel</Button>}
                  <StatusLight variant={light(v.quick.state)}>
                    {{off: 'Off', starting: 'Starting…', running: 'Running', reconnecting: 'Reconnecting…', error: 'Not running'}[v.quick.state] ?? v.quick.state}
                    {v.quick.locations?.length ? ` (${v.quick.locations.join(', ')})` : ''}
                  </StatusLight>
                </div>
              )}
            {v.quick.error && <span className={note}>{v.quick.error}</span>}
            {v.quick.url && <Line label="Its address" value={v.quick.url} />}
            {v.quick.endpoint && saved.enabled && <Line label="The MCP endpoint" value={v.quick.endpoint} help="Give clients this, with the token." />}
          </div>
        )}

        {s.tunnel === 'named' && (
          <div className={block}>
            <p className={note}>Your Cloudflare account and a domain in it: Fusion makes (or finds again) the tunnel fusion-mcp (one set up before as pytts-mcp is kept), sends the hostname to Fusion’s own port for it (nothing else on this computer) and points the hostname’s DNS record at the tunnel. It stays connected while fusion runs. The API token needs Account › Cloudflare Tunnel › Edit, and for the domain Zone › DNS › Edit and Zone › Zone › Read.</p>
            <div className={row}>
              <TextField label="Account ID" value={s.named.account_id} onChange={x => setNamed({account_id: x})} placeholder="32 letters and digits" styles={style({width: 300})} />
              <TextField label="Domain" value={s.named.zone} onChange={x => setNamed({zone: x})} placeholder="example.com" styles={style({width: 200})} />
              <TextField label="Hostname" value={s.named.hostname} onChange={x => setNamed({hostname: x})} placeholder="fusion.example.com" styles={style({width: 220})} />
            </div>
            <div className={row}>
              <TextField label="Cloudflare API token" type="password" value={cfToken ?? ''} onChange={setCfToken}
                placeholder={v.cloudflare_token ? 'a token is saved (type to change)' : 'API token'} styles={style({width: 300})} />
              {v.cloudflare_token && cfToken === null && <Button variant="secondary" size="S" onPress={() => setCfToken('')}>Remove the saved token</Button>}
            </div>
            <span className={note}>The token is kept in secrets.yml (readable by you only) and never shown again.</span>
            {saved.tunnel === 'named' && serves && (
              <div className={row}>
                <StatusLight variant={light(v.named.state)}>
                  {{off: 'Off', 'setting up': 'Setting up…', connecting: 'Connecting…', connected: 'Connected', reconnecting: 'Reconnecting…', error: 'Not connected'}[v.named.state] ?? v.named.state}
                  {v.named.locations.length ? ` (${v.named.locations.join(', ')})` : ''}
                </StatusLight>
                <Button variant="secondary" size="S" isPending={busy === 'retry'} onPress={() => act('retry', () => post<McpView>('/api/mcp/named/retry'))}>Try again now</Button>
              </div>
            )}
            {v.named.reason && <span className={note}>{v.named.reason}</span>}
            {v.named.endpoint && saved.enabled && saved.tunnel === 'named' && <Line label="The MCP endpoint" value={v.named.endpoint} help="Give clients this, with the token." />}
          </div>
        )}
      </div>

      {v.oauth && (v.oauth.requests.length > 0 || (v.oauth.finishing?.length ?? 0) > 0 || v.oauth.apps.length > 0) && (
        <div className={block}>
          <h3 className={sub}>Apps signed in with OAuth</h3>
          {v.oauth.requests.map(r => (
            <InlineAlert key={r.id} variant="informative">
              <Heading>{r.client} asks to connect</Heading>
              <Content>
                <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
                  <span>It returns to {r.redirect}. Allowing it lets it search and read what’s in Fusion until you disconnect it here.</span>
                  {makesDatasets(r.scope) && <span>It also asks to make datasets: create them, add and change examples, and start, freeze and export versions. Every example it adds or changes waits for your review on the Datasets page.</span>}
                  {doesThings(r.scope) && <span>It also asks to do things in Fusion for you: add a to-do, draft an email, tidy photos. What deletes, sends, shares or costs money waits for your yes on the Approvals page.</span>}
                  <div className={row}>
                    <Button variant="accent" size="S" autoFocus isPending={busy === r.id} onPress={() => act(r.id, () => post<McpView>('/api/mcp/oauth/answer', {request: r.id, allow: true}))}>Allow</Button>
                    <Button variant="secondary" size="S" onPress={() => act(r.id, () => post<McpView>('/api/mcp/oauth/answer', {request: r.id, allow: false}))}>Deny</Button>
                  </div>
                </div>
              </Content>
            </InlineAlert>
          ))}
          {v.oauth.finishing?.map(f => (
            <span key={f.id} role="status">
              <strong>{f.client}</strong>
              <span className={note}> is allowed, and not connected yet. Go back to the page it opened: it goes on by itself. If it doesn’t, press Continue there.</span>
            </span>
          ))}
          {v.oauth.apps.map(a => (
            <div key={a.id} className={row}>
              <span className={style({flexGrow: 1})}>
                <strong>{a.client}</strong>
                <span className={note}> connected {date(a.created)}, last used {dateTime(a.used)}{makesDatasets(a.scope) ? ', can make datasets' : doesThings(a.scope) ? '' : ', reads only'}</span>
              </span>
              <Switch isSelected={doesThings(a.scope)} isDisabled={busy === `act-${a.id}`} aria-label={`${a.client} can do things in Fusion`}
                onChange={on => act(`act-${a.id}`, () => post<McpView>('/api/mcp/oauth/act', {id: a.id, on}))}>Can do things in Fusion</Switch>
              <Button variant="secondary" size="S" isPending={busy === a.id} onPress={() => act(a.id, () => post<McpView>('/api/mcp/oauth/disconnect', {id: a.id}))}>Disconnect</Button>
            </div>
          ))}
          {v.oauth.apps.length > 0 && <p className={note}>An app that can do things adds, changes and tidies for you, and each step is kept with its name. What deletes, sends, shares or costs money waits for your yes on the Approvals page. The app may have to list its tools again to see the change.</p>}
        </div>
      )}

      {problem && <InlineAlert variant="negative"><Heading>That didn’t work</Heading><Content>{problem}</Content></InlineAlert>}
      <div className={row}>
        <Button variant="accent" onPress={save} isPending={busy === 'save'} isDisabled={!dirty}>Save the MCP settings</Button>
        {dirty && <Button variant="secondary" onPress={() => {
          setS(JSON.parse(JSON.stringify(saved)));
          setCfToken(null);
        }}>Discard</Button>}
      </div>

      {saved.enabled && (
        <div className={block}>
          <h3 className={sub}>Connecting a client</h3>
          <Line label="ChatGPT and other apps that sign in (OAuth)" value={endpoint}
            help="Give them only this address. They open a Fusion page; press Allow here (or paste the token on that page). Needs remote access for apps on the web." />
          <Line label="Claude Code" value={`claude mcp add --transport http fusion ${endpoint} --header "Authorization: Bearer ${shownToken}"`} />
          <Line label="Other clients (JSON)" value={JSON.stringify({mcpServers: {fusion: {type: 'http', url: endpoint, headers: {Authorization: `Bearer ${shownToken}`}}}})}
            help={`Tools: ${v.tools.join(', ')}.`} />
        </div>
      )}
    </div>
  );
}
