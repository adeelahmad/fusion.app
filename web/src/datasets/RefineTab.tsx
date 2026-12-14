// Refining a dataset version (ADR-056, ADR-092), from its own page and from a topics run's review: open it in
// OpenRefine (facets, clustering, GREL and Jython) or in Label Studio (a template you pick, change or write), and
// Fusion brings it back as a version of the dataset when you close it there (or, when it can't see that window,
// when you come back to Fusion with something done). Also: a Python script over the rows, and OpenRefine's
// operations replayed. OpenRefine runs in a sandbox Fusion starts (or one you run); Label Studio is the one
// Datasets › Fine-tune runs.
import {useEffect, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import More from '@react-spectrum/s2/icons/More';
import {del, get, post, put, useApi} from '../api';
import {ago} from '../format';
import {RunOnPicker} from '../components/RunOn';
import {useEvents} from '../events';

type Project = {project: number; dataset: string; version: number; rows: number; opened: number; url: string; template?: string};
type Refine = {
  mode: 'sandbox' | 'address'; url: string | null; memory_mb: number; state: string; message: string; running: boolean;
  /** where its VM runs: '' (the default), 'here' or 'node:<id>' (ADR-100) */
  run_on?: string;
  sandbox: boolean; openrefine: string; downloaded: boolean; projects: Project[];
};
type Template = {key: string; name: string; about: string; config: string};
type Studio = {
  mode: 'sandbox' | 'address'; url: string; running: boolean; state: string; message: string; can_run: boolean;
  token_set: boolean; login: {email: string; password: string} | null; templates: Template[]; projects: Project[];
};
export type Back = {
  dataset: string; from: number; version: {version: number; state: string};
  counts: {same: number; changed: number; added: number; removed: number}; masked: number; answered?: number;
};
type Tool = 'openrefine' | 'labelstudio';

const TOOL_NAME: Record<Tool, string> = {openrefine: 'OpenRefine', labelstudio: 'Label Studio'};

const EXAMPLE = `def run(job):
    rows = job['inputs']['input']['rows']
    out = []
    for r in rows:
        r['output'] = r['output'].strip()
        if len(r['output']) < 20:
            r['state'] = 'dropped'
        out.append(r)
    return out
`;

export const said = (b: Back) =>
  `Version ${b.version.version} of ${b.dataset} (a draft): ${b.counts.changed} changed, ${b.counts.added} new, ${b.counts.removed} left out` +
  (b.masked ? `; ${b.masked} new masks put in` : '');

const back = (tool: Tool, p: number) => tool === 'openrefine' ? `/api/refine/projects/${p}/back` : `/api/refine/labelstudio/projects/${p}/back`;
const close = (tool: Tool, p: number) => tool === 'openrefine' ? `/api/refine/projects/${p}` : `/api/refine/labelstudio/projects/${p}`;

/** Whether anything was done in an open project yet (OpenRefine's operations, Label Studio's answers). */
async function worked(tool: Tool, p: number) {
  let r = await get<{operations?: number; answered?: number}>(close(tool, p));
  return (r.operations || 0) + (r.answered || 0) > 0;
}

/** Waits until OpenRefine (or Label Studio) runs, starting Fusion's own when it's set to; false when it can't. */
async function ready(tool: Tool, onState: (s: string) => void): Promise<boolean> {
  let path = tool === 'openrefine' ? '/api/refine' : '/api/refine/labelstudio';
  let start = tool === 'openrefine' ? '/api/refine/start' : '/api/tune/labelstudio/start';
  let s = await get<{running: boolean; mode: string; state: string; message: string}>(path);
  if (s.running) {
    return true;
  }
  if (s.mode !== 'sandbox') {
    ToastQueue.negative(`${TOOL_NAME[tool]} at your address isn’t answering: check it’s running, or switch to Fusion’s own in its settings`, {timeout: 10000});
    return false;
  }
  if (s.state !== 'starting') {
    await post(start);
  }
  onState(`Starting ${TOOL_NAME[tool]} (the first start downloads it: a few minutes)…`);
  for (let i = 0; i < 600; i++) {
    await new Promise(r => setTimeout(r, 2000));
    s = await get(path);
    if (s.running) {
      return true;
    }
    if (s.state === 'failed') {
      ToastQueue.negative(`${TOOL_NAME[tool]} didn’t start: ${s.message}`, {timeout: 12000});
      return false;
    }
  }
  ToastQueue.negative(`${TOOL_NAME[tool]} is taking too long to start`);
  return false;
}

/** An open project watched: brought back when its window closes, or (no window to see) when Fusion gets the focus
 * back and something was done there. */
function useWatch(onBack: (b: Back) => void) {
  let [watching, setWatching] = useState<{tool: Tool; project: number; win: Window | null} | null>(null);
  let [bringing, setBringing] = useState(false);
  let busy = useRef(false);
  let bring = async (tool: Tool, project: number, quiet = false) => {
    if (busy.current) {
      return;
    }
    busy.current = true;
    setBringing(true);
    try {
      let b = await post<Back>(back(tool, project));
      setWatching(null);
      ToastQueue.positive(`Brought back from ${TOOL_NAME[tool]}. ${said(b)}`, {timeout: 9000});
      onBack(b);
    } catch (e: any) {
      if (!quiet) {
        ToastQueue.negative(e.message, {timeout: 10000});
      }
    } finally {
      busy.current = false;
      setBringing(false);
    }
  };
  useEffect(() => {
    if (!watching) {
      return;
    }
    let {tool, project, win} = watching;
    let timer = win ? setInterval(() => {
      if (win.closed) {
        bring(tool, project);
      }
    }, 1200) : null;
    let onFocus = async () => {
      if (win && !win.closed) {
        return;
      }
      try {
        if (win?.closed || await worked(tool, project)) {
          bring(tool, project, true);
        }
      } catch {
        // (not answering now: the buttons still bring it back)
      }
    };
    window.addEventListener('focus', onFocus);
    return () => {
      timer && clearInterval(timer);
      window.removeEventListener('focus', onFocus);
    };
  }, [watching]);
  return {watching, setWatching, bring, bringing};
}

/** Opening a version in OpenRefine or Label Studio, and watching it to bring the changes back. */
function useOpen(slug: string, version: number, onBack: (b: Back) => void) {
  let refine = useApi<Refine>('/api/refine');
  let studio = useApi<Studio>('/api/refine/labelstudio');
  let [busy, setBusy] = useState('');
  let [state, setState] = useState('');
  let reload = () => {
    refine.reload();
    studio.reload();
  };
  let {watching, setWatching, bring, bringing} = useWatch(b => {
    reload();
    onBack(b);
  });
  useEvents(ev => {
    if (ev?.type === 'dataset' && ev.dataset === slug) {
      reload();
    }
  });
  let open = async (tool: Tool, body: any = {}) => {
    // the window opens at once (a browser lets a page open one only straight from a click), then goes to the project
    let win = window.open('about:blank', '_blank');
    setBusy(tool);
    try {
      if (!await ready(tool, setState)) {
        win?.close();
        return;
      }
      setState('');
      let path = tool === 'openrefine' ? '/api/refine/open' : '/api/refine/labelstudio/open';
      let r = await post<{project: number; url: string; rows: number; signed_in?: boolean}>(path, {dataset: slug, version, ...body});
      if (win) {
        win.location.href = r.url;
      } else {
        win = window.open(r.url, '_blank');
      }
      setWatching({tool, project: r.project, win});
      let login = tool === 'labelstudio' && !r.signed_in && studio.data?.login;
      ToastQueue.info(`${r.rows} rows opened in ${TOOL_NAME[tool]}: close it when you’re done, and Fusion brings your changes back` +
        (login ? `. If it asks you to sign in: ${login.email}, password ${login.password}` : ''), {timeout: login ? 20000 : 8000});
      reload();
    } catch (e: any) {
      win?.close();
      ToastQueue.negative(e.message, {timeout: 10000});
    } finally {
      setBusy('');
      setState('');
    }
  };
  return {refine, studio, busy, state, reload, watching, setWatching, bring, bringing, open};
}

/** One open project: where it is, and the buttons to go to it, bring it back or close it. */
function OpenProject({tool, p, live, bringing, onGo, onBring, onClosed}: {
  tool: Tool; p: Project; live: boolean; bringing: boolean; onGo: () => void; onBring: () => void; onClosed: () => void;
}) {
  return (
    <div className="fu-card fu-pad fu-row" role="status" style={{justifyContent: 'space-between', gap: 8, flexWrap: 'wrap'}}>
      <div>
        <b>{`Open in ${TOOL_NAME[tool]}: version ${p.version}`}</b>
        <span className="fu-muted">{` · ${p.rows} rows · opened ${ago(p.opened)}`}</span>
        <div className="fu-muted" style={{fontSize: '.875rem'}}>
          {live ? `Fusion brings your changes back as soon as you close ${TOOL_NAME[tool]}.` : `Bring it back when you’re done there.`}
        </div>
      </div>
      <ButtonGroup>
        <Button size="S" variant="secondary" onPress={onGo}>Go to it</Button>
        <Button size="S" variant="accent" isPending={bringing} onPress={onBring}>Bring it back now</Button>
        <Button size="S" variant="secondary" onPress={async () => {
          try {
            await del(close(tool, p.project));
            ToastQueue.info('Closed: nothing brought back');
            onClosed();
          } catch (e: any) {
            ToastQueue.negative(e.message);
          }
        }}>Close without changes</Button>
      </ButtonGroup>
    </div>
  );
}

/** The dataset's own "Open in Label Studio" (its header): the review screen straight away, other screens in ⋯. */
export function StudioButton({slug, version, onBack}: {slug: string; version: number; onBack: (b: Back) => void}) {
  let o = useOpen(slug, version, onBack);
  let [other, setOther] = useState(false);
  let mine = (o.studio.data?.projects || []).filter(p => p.dataset === slug);
  return (
    <>
      <Button variant="secondary" isPending={o.busy === 'labelstudio'} onPress={() => o.open('labelstudio', {template: 'review'})}>
        <Text>Open in Label Studio</Text>
      </Button>
      <MenuTrigger>
        <ActionButton isQuiet aria-label="More ways to open it in Label Studio"><More /></ActionButton>
        <Menu onAction={() => setOther(true)}>
          <MenuItem id="templates"><Text slot="label">Another labelling screen…</Text><Text slot="description">Pick a template, add labels or write Label Studio’s XML</Text></MenuItem>
        </Menu>
      </MenuTrigger>
      {(o.state || mine.length > 0) && (
        <div style={{flexBasis: '100%'}}>
          {o.state && <div className="fu-muted" role="status">{o.state}</div>}
          {mine.map(p => (
            <OpenProject key={p.project} tool="labelstudio" p={p} bringing={o.bringing}
              live={!!o.watching && o.watching.tool === 'labelstudio' && o.watching.project === p.project}
              onGo={() => o.setWatching({tool: 'labelstudio', project: p.project, win: window.open(p.url, '_blank')})}
              onBring={() => o.bring('labelstudio', p.project)}
              onClosed={() => { o.setWatching(null); o.reload(); }} />
          ))}
        </div>
      )}
      <DialogContainer onDismiss={() => setOther(false)}>
        {other && o.studio.data && <StudioDialog s={o.studio.data} onOpen={body => o.open('labelstudio', body)} />}
      </DialogContainer>
    </>
  );
}

/** The buttons (Open in OpenRefine, Open in Label Studio, more) and, while a project is open, what's happening. */
export function RefineBar({slug, version, onBack, compact}: {
  slug: string; version: number; onBack: (b: Back) => void; compact?: boolean;
}) {
  let {refine, studio, busy, state, reload, watching, setWatching, bring, bringing, open} = useOpen(slug, version, onBack);
  let [dialog, setDialog] = useState<'' | 'labelstudio' | 'python' | 'replay' | 'setup'>('');
  let open_: {tool: Tool; p: Project}[] = [
    ...(refine.data?.projects || []).filter(p => p.dataset === slug).map(p => ({tool: 'openrefine' as Tool, p})),
    ...(studio.data?.projects || []).filter(p => p.dataset === slug).map(p => ({tool: 'labelstudio' as Tool, p}))
  ];
  return (
    <div className="fu-refinebar" aria-label="Refine this version">
      <div className="fu-row" style={{gap: 8, flexWrap: 'wrap'}}>
        <Button variant="secondary" size={compact ? 'S' : 'M'} isPending={busy === 'openrefine'} onPress={() => open('openrefine')}>
          <Text>Open in OpenRefine</Text>
        </Button>
        <Button variant="secondary" size={compact ? 'S' : 'M'} isPending={busy === 'labelstudio'} onPress={() => open('labelstudio', {template: 'review'})}>
          <Text>Open in Label Studio</Text>
        </Button>
        <MenuTrigger>
          <ActionButton size={compact ? 'S' : 'M'} isQuiet aria-label="More ways to refine"><More /></ActionButton>
          <Menu onAction={k => setDialog(k as any)}>
            <MenuItem id="labelstudio"><Text slot="label">Another Label Studio screen…</Text><Text slot="description">Pick a template, add labels or write Label Studio’s XML</Text></MenuItem>
            <MenuItem id="python"><Text slot="label">Fix with Python…</Text><Text slot="description">A script over the rows, in Fusion’s sandbox</Text></MenuItem>
            <MenuItem id="replay"><Text slot="label">Replay OpenRefine operations…</Text><Text slot="description">What you did on another version, done again here</Text></MenuItem>
            <MenuItem id="setup"><Text slot="label">OpenRefine setup…</Text><Text slot="description">Fusion’s own, or one you run</Text></MenuItem>
          </Menu>
        </MenuTrigger>
      </div>
      {state && <div className="fu-muted" role="status">{state}</div>}
      {open_.map(({tool, p}) => (
        <OpenProject key={`${tool}-${p.project}`} tool={tool} p={p} bringing={bringing}
          live={!!watching && watching.tool === tool && watching.project === p.project}
          onGo={() => setWatching({tool, project: p.project, win: window.open(p.url, '_blank')})}
          onBring={() => bring(tool, p.project)}
          onClosed={() => { setWatching(null); reload(); }} />
      ))}
      <DialogContainer onDismiss={() => setDialog('')}>
        {dialog === 'labelstudio' && studio.data && (
          <StudioDialog s={studio.data} onOpen={body => open('labelstudio', body)} />
        )}
        {dialog === 'python' && <PythonDialog slug={slug} version={version} onBack={b => { reload(); onBack(b); }} />}
        {dialog === 'replay' && <ReplayDialog slug={slug} version={version} onBack={b => { reload(); onBack(b); }} />}
        {dialog === 'setup' && refine.data && <SetupDialog s={refine.data} onDone={reload} />}
      </DialogContainer>
    </div>
  );
}

function StudioDialog({s, onOpen}: {s: Studio; onOpen: (body: any) => void}) {
  let [key, setKey] = useState(s.templates[0]?.key || 'review');
  let [labels, setLabels] = useState('');
  let [config, setConfig] = useState(s.templates[0]?.config || '');
  let [edited, setEdited] = useState(false);
  let pick = async (k: string, ls: string) => {
    setKey(k);
    if (!edited) {
      let t = (await get<Studio>(`/api/refine/labelstudio?labels=${encodeURIComponent(ls)}`)).templates.find(x => x.key === k);
      setConfig(t?.config || '');
    }
  };
  let t = s.templates.find(x => x.key === key);
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading>Open in Label Studio</Heading>
          <Content>
            <form id="ls-open" style={{display: 'flex', flexDirection: 'column', gap: 12}} onSubmit={e => {
              e.preventDefault();
              close();
              onOpen({template: key, labels: labels.split(',').map(x => x.trim()).filter(Boolean), config: edited ? config : undefined});
            }}>
              <Picker label="Template" selectedKey={key} onSelectionChange={k => pick(String(k), labels)} autoFocus>
                {s.templates.map(x => <PickerItem key={x.key} id={x.key}>{x.name}</PickerItem>)}
              </Picker>
              {t && <span className="fu-muted">{t.about}</span>}
              {key === 'label' && (
                <TextField label="Labels" value={labels} onChange={v => { setLabels(v); pick(key, v); }}
                  description="Separated by commas: Good, Needs work, Off topic…" />
              )}
              <TextArea label="Labelling screen (Label Studio’s XML)" value={config} onChange={v => { setConfig(v); setEdited(true); }}
                description="Change it as you like. A control named keep (Keep/Drop) keeps or drops a row; fixed_input and fixed_output replace those fields; any other control’s answer goes in data.<its name>."
                UNSAFE_style={{fontFamily: 'var(--fu-mono, monospace)', minHeight: 200}} />
              {edited && <ActionButton isQuiet onPress={() => { setEdited(false); pick(key, labels); }}><Text>Back to the template</Text></ActionButton>}
              {!s.running && <span className="fu-muted">{s.mode === 'sandbox' ? 'Label Studio starts first (the first time it downloads: a few minutes).' : 'Label Studio at your address isn’t answering.'}</span>}
              {s.login && <span className="fu-muted">{`Fusion signs you in. If Label Studio still asks: ${s.login.email}, password ${s.login.password}.`}</span>}
            </form>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" type="submit" form="ls-open" isDisabled={!config.trim()}>Open it</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function PythonDialog({slug, version, onBack}: {slug: string; version: number; onBack: (b: Back) => void}) {
  let [code, setCode] = useState(EXAMPLE);
  let [busy, setBusy] = useState(false);
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading>Fix with Python</Heading>
          <Content>
            <form id="py-run" style={{display: 'flex', flexDirection: 'column', gap: 12}} onSubmit={async e => {
              e.preventDefault();
              setBusy(true);
              try {
                let b = await post<Back>('/api/refine/python', {dataset: slug, version, code});
                ToastQueue.positive(said(b), {timeout: 8000});
                close();
                onBack(b);
              } catch (x: any) {
                ToastQueue.negative(x.message, {timeout: 10000});
              } finally {
                setBusy(false);
              }
            }}>
              <span className="fu-muted">
                A script over version {version}’s rows, run in Fusion’s sandbox (no network, capped). run(job) gets job['inputs']['input']['rows']
                ({'{row, kind, split, state, input, output, data}'}) and returns the rows; keep row so each stays tied to where it came from.
              </span>
              <TextArea label="Script" value={code} onChange={setCode} autoFocus UNSAFE_style={{fontFamily: 'var(--fu-mono, monospace)', minHeight: 220}} />
            </form>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" type="submit" form="py-run" isPending={busy} isDisabled={!code.trim()}>Run it</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function ReplayDialog({slug, version, onBack}: {slug: string; version: number; onBack: (b: Back) => void}) {
  let [ops, setOps] = useState('');
  let [busy, setBusy] = useState(false);
  return (
    <Dialog>
      {({close}) => (
        <>
          <Heading>Replay OpenRefine operations</Heading>
          <Content>
            <form id="replay" onSubmit={async e => {
              e.preventDefault();
              let body: any = {dataset: slug, version};
              let from = Number(ops.trim());
              if (Number.isInteger(from) && from > 0) {
                body.from = from;
              } else {
                try {
                  body.operations = JSON.parse(ops);
                } catch {
                  ToastQueue.negative('Paste OpenRefine’s operations (Undo/Redo › Extract), or the number of a version refined there');
                  return;
                }
              }
              setBusy(true);
              try {
                if (!await ready('openrefine', s => ToastQueue.info(s))) {
                  return;
                }
                let b = await post<Back>('/api/refine/replay', body);
                ToastQueue.positive(said(b), {timeout: 8000});
                close();
                onBack(b);
              } catch (x: any) {
                ToastQueue.negative(x.message, {timeout: 10000});
              } finally {
                setBusy(false);
              }
            }}>
              <TextArea label="Operations, or a version’s number" value={ops} onChange={setOps} autoFocus
                description="OpenRefine’s Undo/Redo › Extract gives the operations as JSON; a version’s number replays what made it." />
            </form>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" type="submit" form="replay" isPending={busy} isDisabled={!ops.trim()}>{`Replay on version ${version}`}</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function SetupDialog({s, onDone}: {s: Refine; onDone: () => void}) {
  let [yours, setYours] = useState(s.mode === 'address' || !s.sandbox);
  let [url, setUrl] = useState(s.mode === 'address' ? s.url || '' : '');
  let [busy, setBusy] = useState('');
  let run = async (what: string, f: () => Promise<any>, ok?: string) => {
    setBusy(what);
    try {
      await f();
      ok && ToastQueue.positive(ok);
      onDone();
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 10000});
    } finally {
      setBusy('');
    }
  };
  return (
    <Dialog>
      {({close}) => (
        <>
          <Heading>OpenRefine setup</Heading>
          <Content>
            <div style={{display: 'flex', flexDirection: 'column', gap: 12}}>
              {!yours ? (
                <p className="fu-muted">
                  {s.state === 'running' ? `OpenRefine ${s.openrefine} is running on this computer only (${s.url}).`
                    : s.state === 'starting' ? s.message
                    : s.state === 'failed' ? `OpenRefine didn’t start: ${s.message}`
                    : 'OpenRefine runs in a sandbox on this computer, with no way out to the internet and no Java to install. ' +
                      (s.downloaded ? `It takes ${Math.round(s.memory_mb / 1024)} GB of memory while it runs.` : 'The first start downloads it (about 150 MB, and Java’s image).')}
                </p>
              ) : null}
              {!yours && s.sandbox && (
                <RunOnPicker value={s.run_on} description="A node's OpenRefine opens here at the same address; it moves the next time it starts."
                  onChange={on => run('run_on', () => put('/api/refine', {mode: 'sandbox', run_on: on}), 'Saved')} />
              )}
              {!yours ? null : (
                <form className="fu-row" onSubmit={e => { e.preventDefault(); run('save', () => put('/api/refine', {url}), 'Saved'); }}>
                  <TextField label="OpenRefine’s address" value={url} onChange={setUrl} autoFocus description="One you run, for example http://127.0.0.1:3333" />
                  <Button type="submit" variant="secondary" isPending={busy === 'save'} isDisabled={!url}>Save</Button>
                </form>
              )}
              <ButtonGroup>
                {!yours && s.state === 'running' && <Button variant="secondary" isPending={busy === 'stop'} onPress={() => run('stop', () => post('/api/refine/stop'), 'Stopped')}>Stop it</Button>}
                {!yours && s.state !== 'running' && <Button variant="secondary" isPending={busy === 'start' || s.state === 'starting'} onPress={() => run('start', () => post('/api/refine/start'), 'Starting')}>Start it now</Button>}
                {s.sandbox && (
                  <Button variant="secondary" onPress={() => {
                    if (yours) {
                      run('mode', () => put('/api/refine', {mode: 'sandbox'}));
                    }
                    setYours(!yours);
                  }}>{yours ? 'Use Fusion’s own OpenRefine' : 'Use one I run'}</Button>
                )}
              </ButtonGroup>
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
