// Webhooks (ADR-062): a call to POST /hooks/<id> with the hook's token starts its workflow, or lets the items waiting
// at its hook.wait steps go on. Here: the hooks (of one workflow, or all), making one (its token shown at once, kept
// in the system's secret store), its address on this computer and through the Cloudflare tunnel when that's connected,
// a ready curl line, on/off, a new token, a test call, and the last calls with what came of each.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {ActionMenu} from '@react-spectrum/s2/ActionMenu';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {MenuItem} from '@react-spectrum/s2/Menu';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Radio, RadioGroup} from '@react-spectrum/s2/RadioGroup';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import Copy from '@react-spectrum/s2/icons/Copy';
import {del, get, patch, post, useApi} from '../api';
import {ago, dateTime, plural} from '../format';
import {navigate} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {flowName, FlowSummary, Hook} from './model';
import './flows.css';

interface McpView {
  quick?: {state: string; url: string};
  named?: {state: string; hostname: string};
}

/** The tunnel's address when one is connected (the MCP server hands /hooks/… on to Fusion). */
export function useTunnelBase(): string | null {
  let mcp = useApi<McpView>('/api/mcp');
  let up = (s?: string) => s === 'running' || s === 'connected';
  let d = mcp.data;
  if (d?.named && up(d.named.state) && d.named.hostname) {
    return `https://${d.named.hostname}`;
  }
  if (d?.quick && up(d.quick.state) && d.quick.url) {
    return d.quick.url.replace(/\/+$/, '');
  }
  return null;
}

async function copy(text: string, what: string) {
  try {
    await navigator.clipboard.writeText(text);
    ToastQueue.positive(`${what} copied`, {timeout: 2000});
  } catch {
    ToastQueue.negative('Copying was refused: select the text and copy it yourself');
  }
}

function curlLine(url: string, token: string, action: Hook['action']): string {
  let body = action === 'start' ? `'{"ids": ["x1"]}'`
    : action === 'event' ? `'{"name": "invoice.paid", "resource": "x1", "data": {"amount": 12}}'` : `'{"note": "done upstream"}'`;
  return `curl -X POST ${url} -H "Authorization: Bearer ${token}" -H "Content-Type: application/json" -d ${body}`;
}

/** The hooks of one workflow (`flow`), or of all of them. */
export function HooksPanel({flows, flow}: {flows: FlowSummary[]; flow?: string}) {
  let list = useApi<{hooks: Hook[]}>(`/api/hooks${flow ? `?flow=${encodeURIComponent(flow)}` : ''}`);
  let tunnel = useTunnelBase();
  let [making, setMaking] = useState(false);
  let [shown, setShown] = useState<{hook: Hook; token: string} | null>(null);
  let hooks = list.data?.hooks || [];
  let nameOf = (id: string) => flowName(flows.find(f => f.id === id) || {id});
  return (
    <section className="fu-section" data-attn="medium" aria-label="Webhooks">
      <div className="fu-sechead">
        <div><h2 className="fu-h2">Webhooks</h2>
          <span className="fu-secdesc">
            {'Another program calls a hook’s address with its token: the workflow starts, or a run waiting at a “Wait for a webhook” step goes on. '}
            {tunnel ? `Reachable from the internet through your Cloudflare tunnel (${tunnel}).` : 'On this computer only until the Cloudflare tunnel is connected (Settings › Sign-in and remote access).'}
          </span></div>
        <div className="fu-secactions">
          <Button variant="secondary" onPress={() => setMaking(true)} isDisabled={!flows.length}><Add /><span>New webhook</span></Button>
        </div>
      </div>
      <ErrorNote error={list.error} onRetry={list.reload} />
      {!list.data ? <Loading /> : !hooks.length ? (
        <span className="fu-muted">{flow ? 'None for this workflow yet.' : 'None yet. Make one here or on a workflow’s page.'}</span>
      ) : (
        <div className="fu-hooks">
          {hooks.map(h => <HookRow key={h.id} h={h} tunnel={tunnel} flowLabel={flow ? null : nameOf(h.flow)} onChanged={list.reload}
            onToken={token => setShown({hook: h, token})} />)}
        </div>
      )}
      <DialogContainer onDismiss={() => setMaking(false)}>
        {making && <NewHookDialog flows={flows} flow={flow} onMade={(hook, token) => {
          list.reload();
          setShown({hook, token});
        }} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setShown(null)}>
        {shown && <TokenDialog hook={shown.hook} token={shown.token} tunnel={tunnel} />}
      </DialogContainer>
    </section>
  );
}

function HookRow({h, tunnel, flowLabel, onChanged, onToken}: {h: Hook; tunnel: string | null; flowLabel: string | null; onChanged: () => void;
  onToken: (t: string) => void}) {
  let [open, setOpen] = useState(false);
  let [limiting, setLimiting] = useState(false);
  let local = `${window.location.origin}${h.path}`;
  let act = async (k: string) => {
    if (k === 'limit') {
      setLimiting(true);
      return;
    }
    try {
      if (k === 'on' || k === 'off') {
        await patch(`/api/hooks/${h.id}`, {enabled: k === 'on'});
        ToastQueue.positive(k === 'on' ? 'The hook is on' : 'The hook is off: calls get 403 until you turn it on', {timeout: 3000});
      } else if (k === 'token') {
        onToken((await get<{token: string}>(`/api/hooks/${h.id}/token`)).token);
      } else if (k === 'rotate') {
        let r = await post<{token: string}>(`/api/hooks/${h.id}/token`);
        onToken(r.token);
        ToastQueue.positive('A new token: the old one no longer works', {timeout: 3500});
      } else if (k === 'test') {
        let r = await post<{message?: string; run?: string}>(`/api/hooks/${h.id}/test`, {});
        ToastQueue.positive(r.message || 'Called', {timeout: 3500, ...(r.run ? {actionLabel: 'Open the run', onAction: () => navigate(`/workflows/runs/${r.run}`)} : {})});
      } else if (k === 'delete') {
        let was = h;
        await del(`/api/hooks/${h.id}`);
        ToastQueue.neutral(`Webhook ${was.title || was.id} deleted: calls to it get 401`, {timeout: 5000});
      }
    } catch (e: any) {
      ToastQueue.negative(e?.message || String(e), {timeout: 6000});
    }
    onChanged();
  };
  return (
    <div className="fu-card fu-hookrow" data-off={h.enabled ? undefined : ''}>
      <div style={{minWidth: 0, flex: 1}}>
        <div className="fu-flowname">
          <b>{h.title || h.id}</b>
          <span className="fu-status" data-tone={h.enabled ? 'good' : undefined}>{h.enabled ? 'On' : 'Off'}</span>
          <span className="fu-status" data-tone="info">{h.action === 'start' ? 'Starts a run' : h.action === 'event' ? 'Sends an event' : 'Resumes waiting runs'}</span>
          {flowLabel && <span className="fu-mono">{flowLabel}</span>}
        </div>
        <div className="fu-hookurl">
          <code>{`POST ${tunnel ? `${tunnel}${h.path}` : local}`}</code>
          <ActionButton size="S" isQuiet aria-label="Copy the address" onPress={() => copy(tunnel ? `${tunnel}${h.path}` : local, 'The address')}><Copy /></ActionButton>
        </div>
        <div className="fu-flowmeta">
          <span>{`Made ${ago(h.created)}`}</span>
          <span>{h.per_minute ? `At most ${plural(h.per_minute, 'call')} a minute` : 'No limit on calls'}</span>
          {h.action === 'resume' && <span>{`Its id for a “Wait for a webhook” step: ${h.id}`}</span>}
          {h.last ? <span>{`Last call ${ago(h.last.at)}: ${h.last.status} ${h.last.message}`}</span> : <span>Never called</span>}
          {h.recent.length > 0 && <button type="button" className="fu-link" onClick={() => setOpen(!open)}>{open ? 'Hide the calls' : `The last ${plural(h.recent.length, 'call')}`}</button>}
        </div>
        {open && (
          <table className="fu-items" aria-label="The last calls">
            <thead><tr><th>When</th><th>From</th><th>Answer</th><th>What came of it</th><th>Body</th></tr></thead>
            <tbody>
              {[...h.recent].reverse().map((c, i) => (
                <tr key={i} data-state={c.status < 300 ? 'done' : 'failed'}>
                  <td title={dateTime(c.at)}>{ago(c.at)}</td>
                  <td>{c.via === 'tunnel' ? 'The tunnel' : c.via === 'test' ? 'A test' : 'This computer'}</td>
                  <td className="fu-mono">{c.status}</td>
                  <td>{c.message}{c.run && <> · <a href={`/workflows/runs/${c.run}`} onClick={e => {
                    e.preventDefault();
                    navigate(`/workflows/runs/${c.run}`);
                  }}>the run</a></>}</td>
                  <td><code className="fu-peek">{c.peek || `${c.bytes} bytes`}</code></td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
      <ActionMenu isQuiet aria-label={`More for ${h.title || h.id}`} align="end" onAction={k => act(String(k))}>
        <MenuItem id="test">Call it now (a test)</MenuItem>
        <MenuItem id="token">Show the token and curl line</MenuItem>
        <MenuItem id="rotate">New token</MenuItem>
        <MenuItem id="limit">Limit how often it’s called</MenuItem>
        <MenuItem id={h.enabled ? 'off' : 'on'}>{h.enabled ? 'Turn off' : 'Turn on'}</MenuItem>
        <MenuItem id="delete">Delete</MenuItem>
      </ActionMenu>
      <DialogContainer onDismiss={() => setLimiting(false)}>{limiting && <LimitDialog h={h} onSaved={onChanged} />}</DialogContainer>
    </div>
  );
}

function LimitField({value, onChange}: {value: number; onChange: (n: number) => void}) {
  return <NumberField label="Most calls a minute" value={value} onChange={v => onChange(Number.isNaN(v) ? 0 : v)} minValue={0} maxValue={100000} step={1}
    description="More than that are refused (429) and told when to try again. 0: no limit." />;
}

function LimitDialog({h, onSaved}: {h: Hook; onSaved: () => void}) {
  let [n, setN] = useState(h.per_minute ?? 0);
  let [busy, setBusy] = useState(false);
  return (
    <Dialog size="S">
      {({close}) => (
        <form onSubmit={async e => {
          e.preventDefault();
          setBusy(true);
          try {
            await patch(`/api/hooks/${h.id}`, {per_minute: n});
            close();
            onSaved();
          } catch (err: any) {
            ToastQueue.negative(err?.message || String(err), {timeout: 6000});
          } finally {
            setBusy(false);
          }
        }}>
          <Heading slot="title">{`Limit ${h.title || h.id}`}</Heading>
          <Content><LimitField value={n} onChange={setN} /></Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" type="submit" isPending={busy}>Save</Button>
          </ButtonGroup>
        </form>
      )}
    </Dialog>
  );
}

function NewHookDialog({flows, flow, onMade}: {flows: FlowSummary[]; flow?: string; onMade: (h: Hook, token: string) => void}) {
  let [which, setWhich] = useState(flow || flows.find(f => !f.builtin)?.id || flows[0]?.id || '');
  let [title, setTitle] = useState('');
  let [action, setAction] = useState<'start' | 'resume' | 'event'>('start');
  let [most, setMost] = useState(60);
  let [busy, setBusy] = useState(false);
  return (
    <Dialog size="M">
      {({close}) => (
        <form onSubmit={async e => {
          e.preventDefault();
          setBusy(true);
          try {
            let r = await post<{hook: Hook; token: string}>('/api/hooks', {flow: which, title: title.trim(), action, per_minute: most});
            close();
            onMade(r.hook, r.token);
          } catch (err: any) {
            ToastQueue.negative(err?.message || String(err), {timeout: 6000});
          } finally {
            setBusy(false);
          }
        }}>
          <Heading slot="title">New webhook</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
              {!flow && (
                <Picker label="Workflow" value={which} onChange={k => setWhich(String(k))}>
                  {flows.map(f => <PickerItem key={f.id} id={f.id}>{flowName(f)}</PickerItem>)}
                </Picker>
              )}
              <TextField label="Name" autoFocus value={title} onChange={setTitle} description="So you know it in the list, as “From the scanner”. Optional." />
              <RadioGroup label="A call" value={action} onChange={v => setAction(v as 'start' | 'resume' | 'event')}>
                <Radio value="start">Starts a run of the workflow (over the files the call names, else over everything it takes)</Radio>
                <Radio value="resume">Lets runs waiting at its “Wait for a webhook” step go on</Radio>
                <Radio value="event">Sends an event (its name, files and data from the call) that workflows start on, wait for or stop on</Radio>
              </RadioGroup>
              <LimitField value={most} onChange={setMost} />
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" type="submit" isPending={busy} isDisabled={!which}>Make it</Button>
          </ButtonGroup>
        </form>
      )}
    </Dialog>
  );
}

function TokenDialog({hook, token, tunnel}: {hook: Hook; token: string; tunnel: string | null}) {
  let local = `${window.location.origin}${hook.path}`;
  let url = tunnel ? `${tunnel}${hook.path}` : local;
  let curl = curlLine(url, token, hook.action);
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{`Webhook ${hook.title || hook.id}`}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              <p className="fu-muted" style={{margin: 0}}>
                The token is kept in your system’s secret store. Anyone with it can call this hook: give it only to the program that calls. GitHub-style
                signatures work too: set the token as the webhook’s secret (X-Hub-Signature-256).
              </p>
              <Field label="Address" value={url} />
              {tunnel && <Field label="On this computer" value={local} />}
              <Field label="Token" value={token} />
              <Field label="Try it" value={curl} />
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="accent" onPress={close}>Done</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function Field({label, value}: {label: string; value: string}) {
  return (
    <div className="fu-hookfield">
      <span className="fu-muted">{label}</span>
      <code>{value}</code>
      <ActionButton size="S" isQuiet aria-label={`Copy: ${label}`} onPress={() => copy(value, label)}><Copy /></ActionButton>
    </div>
  );
}
