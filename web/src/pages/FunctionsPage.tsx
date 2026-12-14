// Functions (Workflows › Functions, ADR-106, ADR-114): AWS Lambda handlers kept as files and run unchanged in a
// sandbox made from AWS's own image for their runtime. Make one from a starter or a deployment package (.zip), edit
// its code and settings, and run it with a test event; flows run it with the "Run a function" node
// (function.invoke), and Step Functions files with flow.states.
import {useEffect, useMemo, useState} from 'react';
import {TableView, TableHeader, Column, TableBody, Row, Cell} from '@react-spectrum/s2/TableView';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import AddIcon from '@react-spectrum/s2/icons/Add';
import PlayIcon from '@react-spectrum/s2/icons/Play';
import StopIcon from '@react-spectrum/s2/icons/StopProcessing';
import DeleteIcon from '@react-spectrum/s2/icons/Delete';
import UploadIcon from '@react-spectrum/s2/icons/UploadToCloud';
import EmptyIllustration from '@react-spectrum/s2/illustrations/linear/NoElements';
import {ApiError, del, post, put, useApi} from '../api';
import {Empty, ErrorNote, Page, PageHeader, Section} from '../components/Page';
import {RunOnPicker} from '../components/RunOn';

interface Runtime {
  id: string;
  language: string;
  image: string;
  digest: string;
  handler_hint: string;
  custom: boolean;
}

interface FunctionView {
  name: string;
  runtime: string;
  handler: string;
  memory_mb: number;
  timeout_s: number;
  env: Record<string, string>;
  net: 'none' | string[];
  run_on: string;
  description: string;
  idle_s: number;
  warm: boolean;
  idle_for_s: number | null;
  error?: string;
  files?: {path: string; size: number; text: string | null}[];
  log?: string;
}

interface List {
  available: boolean;
  runtimes: Runtime[];
  functions: FunctionView[];
}

interface Outcome {
  ok: boolean;
  result?: unknown;
  error?: {errorType: string; errorMessage: string; stackTrace?: string[]};
  logs: string;
  duration_ms?: number;
  cold?: boolean;
}

/** A first handler for each kind of runtime. */
const STARTERS: Record<string, {handler: string; file: string; text: string}> = {
  python: {
    handler: 'app.handler',
    file: 'app.py',
    text: `import json\n\n\ndef handler(event, context):\n    print("got", json.dumps(event))\n    return {"hello": event.get("name", "world"), "request": context.aws_request_id}\n`
  },
  nodejs: {
    handler: 'index.handler',
    file: 'index.mjs',
    text: `export const handler = async (event, context) => {\n  console.log('got', JSON.stringify(event));\n  return {hello: event.name ?? 'world', request: context.awsRequestId};\n};\n`
  },
  ruby: {
    handler: 'function.handler',
    file: 'function.rb',
    text: `def handler(event:, context:)\n  puts "got #{event}"\n  { hello: event['name'] || 'world' }\nend\n`
  },
  provided: {
    handler: 'handler',
    file: 'bootstrap',
    text: `#!/bin/sh\n# A custom runtime: ask Lambda's runtime API for the next event, answer it, repeat.\napi="http://\${AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation"\nwhile true; do\n  event=$(curl -sS -f -D /tmp/h "$api/next") || exit 1\n  id=$(grep -Fi Lambda-Runtime-Aws-Request-Id /tmp/h | tr -d '[:space:]' | cut -d: -f2)\n  curl -sS -X POST "$api/$id/response" -d "{\\"got\\": $event}" > /dev/null\ndone\n`
  }
};

const starterFor = (runtime: string) =>
  STARTERS[runtime.startsWith('python') ? 'python' : runtime.startsWith('nodejs') ? 'nodejs' : runtime.startsWith('ruby') ? 'ruby' : runtime.startsWith('provided') ? 'provided' : 'python'];

const envText = (env: Record<string, string>) => Object.entries(env || {}).map(([k, v]) => `${k}=${v}`).join('\n');
const envOf = (text: string) => Object.fromEntries(text.split('\n').map(l => l.trim()).filter(Boolean).map(l => {
  let i = l.indexOf('=');
  return i < 0 ? [l, ''] : [l.slice(0, i).trim(), l.slice(i + 1)];
}));
const netText = (net: FunctionView['net']) => (Array.isArray(net) ? net.join('\n') : '');
const netOf = (text: string): FunctionView['net'] => {
  let hosts = text.split(/[\s,]+/).map(h => h.trim()).filter(Boolean);
  return hosts.length ? hosts : 'none';
};

export default function FunctionsPage() {
  let list = useApi<List>('/api/functions');
  let [open, setOpen] = useState<string | null>(null);
  let [adding, setAdding] = useState(false);
  let fns = list.data?.functions ?? [];

  useEffect(() => {
    if (!open && fns.length) {
      setOpen(fns[0].name);
    }
  }, [fns, open]);

  return (
    <Page width="full">
      <PageHeader
        title="Functions"
        description="AWS Lambda handlers, run unchanged on your own machines: each in a sandbox made from AWS's own image for its runtime. Flows run them with the Run a function node; Step Functions files call them by name."
        actions={<Button variant="accent" onPress={() => setAdding(true)}><AddIcon /><Text>New function</Text></Button>} />
      {list.error && <ErrorNote error={list.error} onRetry={list.reload} />}
      {list.data && !list.data.available && (
        <InlineAlert variant="notice">
          <Heading>Functions can't run on this machine yet</Heading>
          <Content>This Fusion was built without the sandbox. Build it with --features sandbox, or pick a node that has one under Settings › Sandboxes. You can still make and edit functions.</Content>
        </InlineAlert>
      )}
      {list.data && fns.length === 0 && (
        <Empty title="No functions yet" illustration={<EmptyIllustration />}>
          Make one from a starter, or bring a Lambda deployment package (.zip) you already have.
        </Empty>
      )}
      {fns.length > 0 && (
        <div className={style({display: 'grid', gridTemplateColumns: {default: '1fr', lg: '[list] 320px [editor] 1fr'}, gap: 24, alignItems: 'start'})}>
          <TableView aria-label="Functions" selectionMode="single" selectionStyle="highlight" disallowEmptySelection
            selectedKeys={open ? [open] : []} onSelectionChange={keys => keys !== 'all' && setOpen([...keys][0] as string ?? null)}
            styles={style({minHeight: 240})}>
            <TableHeader>
              <Column isRowHeader>Function</Column>
              <Column width={110}>Runtime</Column>
              <Column width={70}>State</Column>
            </TableHeader>
            <TableBody items={fns}>
              {f => (
                <Row id={f.name}>
                  <Cell>{f.name}</Cell>
                  <Cell>{f.runtime}</Cell>
                  <Cell>{f.error ? <StatusLight variant="negative">Broken</StatusLight> : f.warm ? <StatusLight variant="positive">Warm</StatusLight> : <StatusLight variant="neutral">Idle</StatusLight>}</Cell>
                </Row>
              )}
            </TableBody>
          </TableView>
          {open && list.data && <Editor key={open} name={open} runtimes={list.data.runtimes} onChanged={list.reload} onRemoved={() => {
            setOpen(null);
            list.reload();
          }} />}
        </div>
      )}
      <DialogContainer onDismiss={() => setAdding(false)}>
        {adding && list.data && <NewFunction runtimes={list.data.runtimes} taken={fns.map(f => f.name)} onMade={name => {
          setAdding(false);
          setOpen(name);
          list.reload();
        }} />}
      </DialogContainer>
    </Page>
  );
}

function NewFunction({runtimes, taken, onMade}: {runtimes: Runtime[]; taken: string[]; onMade: (name: string) => void}) {
  let [name, setName] = useState('');
  let [runtime, setRuntime] = useState('python3.12');
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState<string | null>(null);
  let bad = name && !/^[A-Za-z0-9_-]{1,64}$/.test(name) ? 'Letters, digits, - and _ (up to 64)' : taken.includes(name) ? 'There is a function with this name' : null;
  let make = async () => {
    setBusy(true);
    setError(null);
    let s = starterFor(runtime);
    try {
      await put(`/api/functions/${encodeURIComponent(name)}`, {runtime, handler: s.handler, files: {[s.file]: s.text}});
      onMade(name);
    } catch (e) {
      setError(e instanceof ApiError ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog>
      {({close}) => (
        <>
          <Heading slot="title">New function</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
              <TextField label="Name" value={name} onChange={setName} autoFocus isRequired errorMessage={bad ?? undefined} isInvalid={!!bad}
                description="As on Lambda: a Step Functions file can call it by this name or by a Lambda ARN ending in it." />
              <Picker label="Runtime" selectedKey={runtime} onSelectionChange={k => setRuntime(String(k))}>
                {runtimes.filter(r => r.id !== 'java21').map(r => <PickerItem key={r.id} id={r.id}>{`${r.id} · ${r.language}`}</PickerItem>)}
              </Picker>
              <Text>It starts with a small handler you can change. To bring code you have, make the function, then upload its .zip.</Text>
              {error && <InlineAlert variant="negative"><Content>{error}</Content></InlineAlert>}
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={!name || !!bad} onPress={make}>Make it</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function Editor({name, runtimes, onChanged, onRemoved}: {name: string; runtimes: Runtime[]; onChanged: () => void; onRemoved: () => void}) {
  let fn = useApi<FunctionView>(`/api/functions/${encodeURIComponent(name)}`);
  let [draft, setDraft] = useState<FunctionView | null>(null);
  let [envDraft, setEnvDraft] = useState('');
  let [netDraft, setNetDraft] = useState('');
  let [file, setFile] = useState<string | null>(null);
  let [edits, setEdits] = useState<Record<string, string>>({});
  let [saving, setSaving] = useState(false);
  let [event, setEvent] = useState('{\n  "name": "Fusion"\n}');
  let [running, setRunning] = useState(false);
  let [outcome, setOutcome] = useState<Outcome | null>(null);

  useEffect(() => {
    if (fn.data) {
      setDraft(fn.data);
      setEnvDraft(envText(fn.data.env));
      setNetDraft(netText(fn.data.net));
      setEdits({});
      let texts = (fn.data.files ?? []).filter(f => f.text !== null);
      setFile(f => (f && texts.some(t => t.path === f) ? f : texts[0]?.path ?? null));
    }
  }, [fn.data]);

  let rt = useMemo(() => runtimes.find(r => r.id === draft?.runtime), [runtimes, draft?.runtime]);
  let files = fn.data?.files ?? [];
  let current = files.find(f => f.path === file);
  let text = file ? edits[file] ?? current?.text ?? '' : '';
  let dirty = !!draft && !!fn.data && (Object.keys(edits).length > 0 || JSON.stringify({...draft, env: envOf(envDraft), net: netOf(netDraft)}) !== JSON.stringify(fn.data));

  if (fn.error) {
    return <ErrorNote error={fn.error} onRetry={fn.reload} />;
  }
  if (!draft) {
    return null;
  }
  let set = <K extends keyof FunctionView>(k: K, v: FunctionView[K]) => setDraft(d => (d ? {...d, [k]: v} : d));

  let save = async () => {
    setSaving(true);
    try {
      let body = {runtime: draft.runtime, handler: draft.handler, memory_mb: draft.memory_mb, timeout_s: draft.timeout_s,
        env: envOf(envDraft), net: netOf(netDraft), run_on: draft.run_on, description: draft.description, idle_s: draft.idle_s, files: edits};
      let saved = await put<FunctionView>(`/api/functions/${encodeURIComponent(name)}`, body);
      fn.setData(saved);
      ToastQueue.positive('Saved. The next run starts a fresh sandbox with these changes.', {timeout: 4000});
      onChanged();
    } catch (e) {
      ToastQueue.negative(e instanceof ApiError ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  let run = async () => {
    let parsed: unknown;
    try {
      parsed = JSON.parse(event || '{}');
    } catch (e) {
      ToastQueue.negative(`The test event isn't JSON: ${(e as Error).message}`);
      return;
    }
    setRunning(true);
    setOutcome(null);
    try {
      setOutcome(await post<Outcome>(`/api/functions/${encodeURIComponent(name)}/invoke`, parsed));
      onChanged();
    } catch (e) {
      ToastQueue.negative(e instanceof ApiError ? e.message : String(e));
    } finally {
      setRunning(false);
    }
  };

  let upload = async (f: File) => {
    try {
      let res = await fetch(`/api/functions/${encodeURIComponent(name)}/code`, {
        method: 'PUT', body: f, credentials: 'same-origin', headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': 'application/zip'}
      });
      let data = await res.json().catch(() => null);
      if (!res.ok) {
        throw new Error((data && data.error) || res.statusText);
      }
      fn.setData(data);
      ToastQueue.positive(`Unpacked ${data.unpacked} files from ${f.name}.`, {timeout: 4000});
    } catch (e) {
      ToastQueue.negative(`The code wasn't uploaded: ${(e as Error).message}`);
    }
  };

  let stop = async () => {
    await post(`/api/functions/${encodeURIComponent(name)}/stop`).catch(() => null);
    fn.reload();
    onChanged();
  };

  let remove = async () => {
    try {
      await del(`/api/functions/${encodeURIComponent(name)}`);
      onRemoved();
    } catch (e) {
      ToastQueue.negative(e instanceof ApiError ? e.message : String(e));
    }
  };

  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 24, minWidth: 0})}>
      <Section title={name} actions={
        <div className={style({display: 'flex', gap: 8})}>
          {fn.data?.warm && <ActionButton onPress={stop}><StopIcon /><Text>Stop sandbox</Text></ActionButton>}
          <ActionButton onPress={remove}><DeleteIcon /><Text>Remove</Text></ActionButton>
          <Button variant="accent" isDisabled={!dirty} isPending={saving} onPress={save}>Save</Button>
        </div>
      }>
        <div className={style({display: 'grid', gridTemplateColumns: {default: '1fr', md: 'repeat(2, 1fr)'}, gap: 16})}>
          <Picker label="Runtime" selectedKey={draft.runtime} onSelectionChange={k => set('runtime', String(k))}
            description={rt ? `${rt.image}, pinned by digest` : undefined}>
            {runtimes.map(r => <PickerItem key={r.id} id={r.id}>{`${r.id} · ${r.language}`}</PickerItem>)}
          </Picker>
          <TextField label="Handler" value={draft.handler} onChange={v => set('handler', v)} description={rt?.handler_hint} />
          <NumberField label="Memory (MB)" minValue={128} maxValue={10240} step={64} value={draft.memory_mb} onChange={v => set('memory_mb', v)} />
          <NumberField label="Time limit (seconds)" minValue={1} maxValue={900} value={draft.timeout_s} onChange={v => set('timeout_s', v)} />
          <TextArea label="Environment variables" value={envDraft} onChange={setEnvDraft} description="One KEY=value a line." />
          <TextArea label="May reach (HTTPS)" value={netDraft} onChange={setNetDraft}
            description="Domains it may call over HTTPS, one a line (their subdomains too). Empty: no network out." />
          <RunOnPicker value={draft.run_on} onChange={v => set('run_on', v)} description="Where its sandbox runs." />
          <NumberField label="Keep warm for (seconds idle)" minValue={0} maxValue={86400} value={draft.idle_s} onChange={v => set('idle_s', v)}
            description="0: five minutes. A warm sandbox answers without starting again." />
        </div>
      </Section>
      <Section title="Code" actions={
        <label className={style({display: 'flex', alignItems: 'center', gap: 8, cursor: 'pointer', font: 'ui'})}>
          <UploadIcon />
          <span>Upload a .zip</span>
          <input type="file" accept=".zip,application/zip" style={{display: 'none'}} onChange={e => {
            let f = e.target.files?.[0];
            if (f) {
              void upload(f);
            }
            e.target.value = '';
          }} />
        </label>
      }>
        {files.length === 0 ? <Text>No code yet: upload a deployment package (.zip).</Text> : (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
            <Picker label="File" selectedKey={file} onSelectionChange={k => setFile(String(k))}>
              {files.map(f => <PickerItem key={f.path} id={f.path}>{f.text === null ? `${f.path} (${f.size} bytes, not text)` : f.path}</PickerItem>)}
            </Picker>
            {current && current.text !== null && (
              <TextArea aria-label={file ?? 'code'} value={text} onChange={v => file && setEdits(m => ({...m, [file]: v}))}
                UNSAFE_style={{fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace', width: '100%', minHeight: 320}} />
            )}
          </div>
        )}
      </Section>
      <Section title="Test" actions={<Button variant="accent" isPending={running} onPress={run} isDisabled={dirty}><PlayIcon /><Text>{dirty ? 'Save first' : 'Run'}</Text></Button>}>
        <div className={style({display: 'grid', gridTemplateColumns: {default: '1fr', md: 'repeat(2, 1fr)'}, gap: 16})}>
          <TextArea label="Event (JSON)" value={event} onChange={setEvent} UNSAFE_style={{fontFamily: 'ui-monospace, Menlo, monospace', minHeight: 200}} />
          <div className={style({display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0})}>
            {running && <Text>Running… the first run fetches the runtime's image (a few hundred MB) and starts the sandbox.</Text>}
            {outcome?.ok && (
              <>
                <StatusLight variant="positive">{`Returned in ${outcome.duration_ms} ms${outcome.cold ? ' (started the sandbox)' : ''}`}</StatusLight>
                <pre className={style({font: 'code-sm', backgroundColor: 'layer-1', padding: 12, borderRadius: 'default', overflow: 'auto', margin: 0})}>{JSON.stringify(outcome.result, null, 2)}</pre>
              </>
            )}
            {outcome && !outcome.ok && outcome.error && (
              <InlineAlert variant="negative">
                <Heading>{outcome.error.errorType}</Heading>
                <Content>{outcome.error.errorMessage}{outcome.error.stackTrace?.length ? `\n${outcome.error.stackTrace.join('\n')}` : ''}</Content>
              </InlineAlert>
            )}
            {outcome?.logs && (
              <pre className={style({font: 'code-xs', backgroundColor: 'layer-1', padding: 12, borderRadius: 'default', overflow: 'auto', maxHeight: 240, margin: 0})}>{outcome.logs}</pre>
            )}
          </div>
        </div>
      </Section>
    </div>
  );
}
