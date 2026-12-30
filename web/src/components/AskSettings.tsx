// Ask's settings (ADR-016): the folders on this computer it may read, the web searches in the order they're
// tried, more model endpoints (Ollama here, a second provider) and the fallback model, the defaults a new
// conversation starts from (each conversation then keeps its own), and the index of meanings over the whole
// archive (built when asked). Keys are written, never shown back.
import {useEffect, useState} from 'react';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import ChevronDown from '@react-spectrum/s2/icons/ChevronDown';
import ChevronUp from '@react-spectrum/s2/icons/ChevronUp';
import Delete from '@react-spectrum/s2/icons/Delete';
import {useApi} from '../api';
import {ALL_SEARCH, AskMeaning, AskOptions, buildMeaning, indexName, removeMeaningIndex, saveAskSettings, stopMeaning, testAsk, pickMeaningIndex} from '../ask';
import {plural} from '../format';

const PROVIDERS = ['fusion', 'openai', 'azure', 'anthropic', 'openrouter', 'ollama', 'lmstudio', 'custom'];
const BACKENDS: Record<string, {label: string; about: string}> = {
  searxng: {label: 'SearXNG (your own)', about: 'A SearXNG you run: its address, with json turned on under search: formats: in its settings.yml.'},
  brave: {label: 'Brave Search API', about: 'Needs an API key from api.search.brave.com.'},
  model: {label: 'The model’s own web search', about: 'OpenAI, Anthropic and Gemini models search for themselves (billed by the provider). Other models skip this.'},
  duckduckgo: {label: 'DuckDuckGo', about: 'No key needed. It sometimes asks for a robot check: the next search in the list takes over.'}
};

const row = style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'});
const block = style({display: 'flex', flexDirection: 'column', gap: 12, paddingY: 8});
const sub = style({font: 'title', margin: 0});
const note = style({font: 'body-xs', color: 'neutral-subdued', margin: 0});

// The whole archive's index of meanings (the chat's search by meaning): how much is indexed, built when asked.
function MeaningIndex() {
  let st = useApi<AskMeaning>('/api/ask/meaning');
  let [busy, setBusy] = useState(false);
  let [problem, setProblem] = useState('');
  let b = st.data?.building && typeof st.data.building === 'object' ? st.data.building : null;
  let running = !!b?.running;
  // while it builds, how far it got
  useEffect(() => {
    if (!running) {
      return;
    }
    let t = window.setInterval(st.reload, 1500);
    return () => window.clearInterval(t);
  }, [running, st.reload]);
  let act = async (f: () => Promise<AskMeaning>) => {
    setBusy(true);
    setProblem('');
    try {
      st.setData(await f());
    } catch (e: any) {
      setProblem(e.message);
    } finally {
      setBusy(false);
    }
  };
  let s = st.data;
  return (
    <div className={block}>
      <h3 className={sub}>Search by meaning</h3>
      <p className={note}>The AI (and MCP's search_meaning) can look for passages close in meaning to what it's after, across every recording and every file with text: documents' pages, emails, and text read from scans, pictures and video frames. Recordings are indexed when you ask (the recordings indexed for a collection are already in it). Files are indexed as they come in, and older ones in the background, when the embedding model is a local one; with an AI provider's embeddings, build it here.</p>
      <p className={note}>Each embedding model keeps its own index, side by side. Search uses the one marked "In use" (EmbeddingGemma 2 unless you pick another); the others are kept and stay up to date in the background, and MCP's search_meaning can ask for any of them by name.</p>
      {!s ? <span className={note}>{st.error ? st.error.message : 'Loading…'}</span> : s.problem ? (
        <InlineAlert variant="notice"><Heading>The index can't be used</Heading><Content>{s.problem}</Content></InlineAlert>
      ) : (
        <>
          <span className={style({font: 'body-sm'})}>{`${s.indexed} of ${plural(s.recordings, 'recording')} and ${s.files_indexed ?? 0} of ${plural(s.files ?? 0, 'file')} with text indexed${s.model ? ` (${s.model})` : ''}`}</span>
          {s.costs && <span className={note}>The embeddings come from your AI provider: building sends every transcript and file's text to it, and it may charge for them.</span>}
          {running && b && <ProgressBar label="Indexing" value={b.done} maxValue={Math.max(1, b.total)} valueLabel={`${b.done} of ${b.total}`} styles={style({width: 360})} />}
          {!running && b?.error && <span className={note}>{`The last build stopped: ${b.error}`}</span>}
          {!running && b?.finished && !b.error && <span className={note}>{`${b.stopped ? 'Stopped' : 'Done'}: ${plural(b.indexed - (b.files_indexed ?? 0), 'recording')} and ${plural(b.files_indexed ?? 0, 'file')} indexed now, ${plural(b.passages, 'passage')}.`}</span>}
          <div className={row}>
            {running ? (
              <Button variant="secondary" isPending={busy} onPress={() => act(stopMeaning)}>Stop</Button>
            ) : (
              <>
                <Button variant="secondary" isPending={busy} isDisabled={!s.recordings && !s.files} onPress={() => act(() => buildMeaning(false))}>{s.indexed || s.files_indexed ? 'Bring it up to date' : 'Build the index'}</Button>
                {(s.indexed > 0 || (s.files_indexed ?? 0) > 0) && <Button variant="secondary" isPending={busy} onPress={() => act(() => buildMeaning(true))}>Build it all again</Button>}
              </>
            )}
          </div>
        </>
      )}
      {s && <MeaningIndexes s={s} busy={busy} act={act} reload={st.reload} />}
      {problem && <span className={note}>{problem}</span>}
    </div>
  );
}

// The indexes kept side by side, one per embedding model (ADR-125): which one search uses, add one, remove one.
function MeaningIndexes({s, busy, act, reload}: {s: AskMeaning; busy: boolean; act: (f: () => Promise<AskMeaning>) => Promise<void>; reload: () => void}) {
  let [adding, setAdding] = useState<string>('');
  let indexes = s.indexes ?? [];
  let running = !!(s.building && typeof s.building === 'object' && s.building.running);
  let addable = (s.local ?? []).filter(m => !indexes.some(i => i.model === m));
  let use = async (model: string) => {
    await act(async () => {
      await pickMeaningIndex(model);
      ToastQueue.positive(`Search by meaning now uses ${indexName(model)}.`, {timeout: 5000});
      reload();
      return s;
    });
  };
  return (
    <div className={block}>
      <h4 className={style({font: 'title-sm', margin: 0})}>Indexes</h4>
      {indexes.length === 0 ? <span className={note}>No index yet.</span> : (
        <ul className={style({margin: 0, paddingStart: 0, listStyleType: 'none', display: 'flex', flexDirection: 'column', gap: 8})} aria-label="Indexes of meanings">
          {indexes.map(i => (
            <li key={i.model} className={row}>
              <span className={style({font: 'body-sm', minWidth: 320})}>
                <strong>{indexName(i.model)}</strong>
                {i.in_use && ' · In use'}
                <br />
                <span className={note}>{`${plural(i.recordings, 'recording')}, ${plural(i.files, 'file')}, ${plural(i.passages, 'passage')}${i.media ? `, ${plural(i.media, 'picture, video or sound', 'pictures, videos and sounds')}` : ''}`}</span>
              </span>
              {!i.in_use && !i.model.includes('+') && <Button variant="secondary" isPending={busy} onPress={() => use(i.model)}>Use for search</Button>}
              {!i.in_use && <ActionButton isDisabled={busy || running} aria-label={`Remove the index ${indexName(i.model)}`} onPress={() => act(() => removeMeaningIndex(i.model))}><Delete /></ActionButton>}
            </li>
          ))}
        </ul>
      )}
      {addable.length > 0 && (
        <div className={row}>
          <Picker label="Add an index with" selectedKey={adding || null} onSelectionChange={k => setAdding(String(k ?? ''))} styles={style({width: 360})}>
            {addable.map(m => <PickerItem key={m} id={m}>{indexName(m)}</PickerItem>)}
          </Picker>
          <Button variant="secondary" isPending={busy} isDisabled={!adding || running} onPress={() => act(() => buildMeaning(false, adding))}>Add and build</Button>
        </div>
      )}
    </div>
  );
}

export function AskSettings({onSaved}: {onSaved?: () => void}) {
  let data = useApi<any>('/api/ask/settings');
  let opts = useApi<AskOptions>('/api/ask/options');
  let [s, setS] = useState<any>(null);
  let [brave, setBrave] = useState<string | null>(null);
  let [keys, setKeys] = useState<Record<string, string>>({});
  let [newFolder, setNewFolder] = useState('');
  let [busy, setBusy] = useState('');
  let [tests, setTests] = useState<Record<string, {ok: boolean; message: string}>>({});
  let [problem, setProblem] = useState('');

  useEffect(() => {
    if (data.data) {
      setS(JSON.parse(JSON.stringify(data.data.settings)));
    }
  }, [data.data]);

  if (!s) {
    return <span className={note}>{data.error ? `The settings for Chats aren’t available: ${data.error.message}` : 'Loading the settings for Chats…'}</span>;
  }
  let set = (path: string[], v: any) => setS((old: any) => {
    let next = JSON.parse(JSON.stringify(old));
    let at = next;
    for (let k of path.slice(0, -1)) {
      at = at[k] ??= {};
    }
    at[path[path.length - 1]] = v;
    return next;
  });

  let test = async (key: string, body: {web?: string; endpoint?: string; folder?: string}) => {
    setBusy(key);
    try {
      let r = await testAsk(body);
      setTests(t => ({...t, [key]: r}));
    } catch (e: any) {
      setTests(t => ({...t, [key]: {ok: false, message: e.message}}));
    } finally {
      setBusy('');
    }
  };

  let save = async () => {
    setBusy('save');
    setProblem('');
    try {
      let secrets: any = {endpoint_keys: keys};
      if (brave !== null) {
        secrets.brave_key = brave;
      }
      let r = await saveAskSettings({settings: s, secrets});
      setS(r.settings);
      setBrave(null);
      setKeys({});
      data.reload();
      opts.reload();
      ToastQueue.positive('The settings for Chats are saved', {timeout: 4000});
      onSaved?.();
    } catch (e: any) {
      setProblem(e.message);
    } finally {
      setBusy('');
    }
  };

  let order: string[] = s.web.order;
  let move = (i: number, by: number) => {
    let next = [...order];
    let [x] = next.splice(i, 1);
    next.splice(i + by, 0, x);
    set(['web', 'order'], next);
  };
  let endpoints: any[] = s.models.endpoints || [];
  let allEndpoints = [{id: 'main', label: `Settings › Models${opts.data ? ` (${opts.data.ai.provider} ${opts.data.ai.model})` : ''}`}, ...endpoints];
  let choicePicker = (label: string, path: 'default' | 'fallback', allowNone: boolean) => {
    let c = s.models[path];
    return (
      <div className={row}>
        <Picker label={label} value={c?.endpoint ?? (allowNone ? 'none' : 'main')} styles={style({width: 260})}
          onChange={k => set(['models', path], k === 'none' ? null : {endpoint: String(k), model: c?.model || ''})}>
          {[...(allowNone ? [{id: 'none', label: 'None'}] : []), ...allEndpoints].map(e => <PickerItem key={e.id} id={e.id}>{e.label || e.id}</PickerItem>)}
        </Picker>
        {c && <TextField label="Model" value={c.model || ''} onChange={v => set(['models', path, 'model'], v)} placeholder="the endpoint's own" styles={style({width: 220})} />}
      </div>
    );
  };

  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      {data.data?.problem && <InlineAlert variant="notice"><Heading>The settings file couldn't be read</Heading><Content>{data.data.problem}</Content></InlineAlert>}

      <div className={block}>
        <h3 className={sub}>Folders it may read</h3>
        <p className={note}>Only these, and only to read: searched with ripgrep (hidden files, what .gitignore leaves out, and files that look like keys or passwords are skipped). A question picks among them.</p>
        {(s.folders || []).map((f: any, i: number) => (
          <div key={f.id || i} className={row}>
            <TextField label="Name" value={f.label} onChange={v => set(['folders', String(i), 'label'], v)} styles={style({width: 160})} />
            <TextField label="Folder" value={f.path} onChange={v => set(['folders', String(i), 'path'], v)} styles={style({width: 320})} />
            <Button variant="secondary" size="S" isPending={busy === `f${i}`} onPress={() => test(`f${i}`, {folder: f.path})}>Test</Button>
            <ActionButton aria-label={`Remove ${f.label}`} onPress={() => set(['folders'], s.folders.filter((_: any, j: number) => j !== i))}><Delete /></ActionButton>
            {tests[`f${i}`] && <span className={note}>{tests[`f${i}`].message}</span>}
          </div>
        ))}
        <div className={row}>
          <TextField label="Add a folder" value={newFolder} onChange={setNewFolder} placeholder="/Users/you/Documents/Notes or ~/Notes" styles={style({width: 380})} />
          <Button variant="secondary" isDisabled={!newFolder.trim()} onPress={() => {
            set(['folders'], [...(s.folders || []), {id: '', path: newFolder.trim(), label: ''}]);
            setNewFolder('');
          }}><Add /><span>Add</span></Button>
        </div>
      </div>

      <div className={block}>
        <h3 className={sub}>Web search</h3>
        <p className={note}>Tried in this order: when one fails or finds nothing the next takes over, and one that keeps failing is left alone for a while. Pages are read only from the public web.</p>
        {order.map((name, i) => (
          <div key={name} className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
            <div className={row}>
              <ActionButton size="S" aria-label="Earlier" isDisabled={i === 0} onPress={() => move(i, -1)}><ChevronUp /></ActionButton>
              <ActionButton size="S" aria-label="Later" isDisabled={i === order.length - 1} onPress={() => move(i, 1)}><ChevronDown /></ActionButton>
              <Switch isSelected={!!s.web[name]?.enabled} onChange={v => set(['web', name, 'enabled'], v)}>{BACKENDS[name]?.label || name}</Switch>
              {name === 'searxng' && <TextField aria-label="SearXNG's address" value={s.web.searxng.url || ''} onChange={v => set(['web', 'searxng', 'url'], v)} placeholder="http://localhost:8888" styles={style({width: 260})} />}
              {name === 'brave' && <TextField aria-label="Brave API key" type="password" value={brave ?? ''} onChange={setBrave}
                placeholder={data.data?.secrets?.brave_key ? 'a key is saved (type to change)' : 'API key'} styles={style({width: 260})} />}
              {name !== 'model' && <Button variant="secondary" size="S" isPending={busy === `w${name}`} onPress={() => test(`w${name}`, {web: name})}>Test</Button>}
            </div>
            <span className={note}>{tests[`w${name}`] ? tests[`w${name}`].message : BACKENDS[name]?.about}</span>
          </div>
        ))}
        <TextField label="Hosts on your network pages may still be read from" value={(s.web.allow_hosts || []).join(', ')}
          onChange={v => set(['web', 'allow_hosts'], v.split(',').map((x: string) => x.trim()).filter(Boolean))} placeholder="wiki.home.lan" styles={style({width: 380})} />
      </div>

      <div className={block}>
        <h3 className={sub}>Models</h3>
        <p className={note}>Settings › Models is the main one. Add others here (Ollama on this computer, a second provider); each question picks one, and the fallback takes over when a model can't be reached after its retries.</p>
        {endpoints.map((e: any, i: number) => (
          <div key={e.id || i} className={row}>
            <TextField label="Name" value={e.label} onChange={v => set(['models', 'endpoints', String(i), 'label'], v)} styles={style({width: 140})} />
            <Picker label="Provider" value={e.provider} onChange={k => set(['models', 'endpoints', String(i), 'provider'], String(k))} styles={style({width: 140})}>
              {PROVIDERS.map(p => <PickerItem key={p} id={p}>{p}</PickerItem>)}
            </Picker>
            <TextField label="Server address" value={e.base_url} onChange={v => set(['models', 'endpoints', String(i), 'base_url'], v)} placeholder="the provider's usual" styles={style({width: 240})} />
            <TextField label="Model" value={e.model} onChange={v => set(['models', 'endpoints', String(i), 'model'], v)} styles={style({width: 160})} />
            <TextField label="API key" type="password" value={keys[e.id] ?? ''} onChange={v => setKeys(k => ({...k, [e.id]: v}))}
              placeholder={data.data?.secrets?.endpoint_keys?.[e.id] ? 'saved' : 'if it needs one'} styles={style({width: 150})} />
            {e.id && <Button variant="secondary" size="S" isPending={busy === `e${i}`} onPress={() => test(`e${i}`, {endpoint: e.id})}>Test</Button>}
            <ActionButton aria-label={`Remove ${e.label}`} onPress={() => set(['models', 'endpoints'], endpoints.filter((_: any, j: number) => j !== i))}><Delete /></ActionButton>
            {tests[`e${i}`] && <span className={note}>{tests[`e${i}`].message}</span>}
          </div>
        ))}
        <div>
          <Button variant="secondary" onPress={() => set(['models', 'endpoints'], [...endpoints, {id: '', label: '', provider: 'ollama', base_url: '', model: ''}])}><Add /><span>Add a model endpoint</span></Button>
        </div>
        {choicePicker('Questions start with', 'default', false)}
        {choicePicker('Fallback model', 'fallback', true)}
        <Switch isSelected={!s.models?.untaught} onChange={v => set(['models', 'untaught'], !v)}>Fusion’s own model uses what it was taught to do things for you</Switch>
        <p className={note}>It gets more requests right and can do several things at once. Without it, it answers sooner and does one thing at a time.</p>
      </div>

      <div className={block}>
        <h3 className={sub}>A new conversation starts with</h3>
        <p className={note}>The defaults. Each conversation keeps what it changes for itself (in the conversation's sources and budget), and changing it there doesn't change these.</p>
        <div className={row}>
          <SegmentedControl aria-label="How deep" selectedKey={s.defaults.depth} onSelectionChange={k => set(['defaults', 'depth'], k)}>
            <SegmentedControlItem id="quick">Quick</SegmentedControlItem>
            <SegmentedControlItem id="deep">Deep research</SegmentedControlItem>
            <SegmentedControlItem id="collect">Build a collection</SegmentedControlItem>
          </SegmentedControl>
          <Checkbox isSelected={s.defaults.recordings} onChange={v => set(['defaults', 'recordings'], v)}>Recordings</Checkbox>
          <Checkbox isSelected={!!s.defaults.conversations} onChange={v => set(['defaults', 'conversations'], v)}>Earlier conversations</Checkbox>
          <Checkbox isSelected={s.defaults.web} onChange={v => set(['defaults', 'web'], v)}>The web</Checkbox>
          <Switch isSelected={s.defaults.report} onChange={v => set(['defaults', 'report'], v)}>A report too</Switch>
        </div>
        <div className={row} role="group" aria-label="How the recordings may be searched">
          <span className={note}>The recordings searched</span>
          {([['words', 'by their words'], ['meaning', 'by meaning'], ['graph', 'through the knowledge graph']] as const).map(([k, label]) => (
            <Checkbox key={k} isSelected={(s.defaults.search ?? ALL_SEARCH)[k]} onChange={v => set(['defaults', 'search'], {...ALL_SEARCH, ...(s.defaults.search || {}), [k]: v})}>{label}</Checkbox>
          ))}
        </div>
        {(s.folders || []).some((f: any) => f.id) && (
          <div className={row} role="group" aria-label="Folders a new conversation may read">
            <span className={note}>Folders</span>
            {(s.folders || []).filter((f: any) => f.id).map((f: any) => (
              <Checkbox key={f.id} isSelected={(s.defaults.folders || []).includes(f.id)}
                onChange={v => set(['defaults', 'folders'], v ? [...(s.defaults.folders || []), f.id] : (s.defaults.folders || []).filter((x: string) => x !== f.id))}>
                {f.label || f.path}
              </Checkbox>
            ))}
          </div>
        )}
        <div className={row}>
          <NumberField label="Steps, quick (0: Settings › Models)" value={s.defaults.steps_quick} minValue={0} maxValue={300} onChange={v => set(['defaults', 'steps_quick'], v || 0)} styles={style({width: 200})} />
          <NumberField label="Steps, deep (0: Settings › Models)" value={s.defaults.steps_deep} minValue={0} maxValue={2000} onChange={v => set(['defaults', 'steps_deep'], v || 0)} styles={style({width: 200})} />
          <NumberField label="Steps, a collection (0: 4 × deep)" value={s.defaults.steps_collect ?? 0} minValue={0} maxValue={2000} onChange={v => set(['defaults', 'steps_collect'], v || 0)} styles={style({width: 220})} />
          <NumberField label="Minutes, quick" value={s.defaults.minutes_quick} minValue={1} maxValue={240} onChange={v => set(['defaults', 'minutes_quick'], v || 1)} styles={style({width: 140})} />
          <NumberField label="Minutes, deep" value={s.defaults.minutes_deep} minValue={1} maxValue={240} onChange={v => set(['defaults', 'minutes_deep'], v || 1)} styles={style({width: 140})} />
          <NumberField label="Minutes, a collection" value={s.defaults.minutes_collect ?? 30} minValue={1} maxValue={240} onChange={v => set(['defaults', 'minutes_collect'], v || 1)} styles={style({width: 170})} />
          <NumberField label="Web pages" value={s.defaults.pages} minValue={0} maxValue={100} onChange={v => set(['defaults', 'pages'], v ?? 0)} styles={style({width: 120})} />
        </div>
        <div className={row}>
          <NumberField label="Largest file read (KB)" value={s.files.max_file_kb} minValue={4} maxValue={51200} onChange={v => set(['files', 'max_file_kb'], v || 1024)} styles={style({width: 180})} />
          <NumberField label="Matches per file search" value={s.files.max_results} minValue={1} maxValue={500} onChange={v => set(['files', 'max_results'], v || 60)} styles={style({width: 180})} />
          <NumberField label="Lines per file read" value={s.files.max_read_lines} minValue={20} maxValue={5000} onChange={v => set(['files', 'max_read_lines'], v || 300)} styles={style({width: 160})} />
        </div>
      </div>

      {problem && <InlineAlert variant="negative"><Heading>Not saved</Heading><Content>{problem}</Content></InlineAlert>}
      <div>
        <Button variant="accent" onPress={save} isPending={busy === 'save'}>Save these settings</Button>
      </div>

      <MeaningIndex />
    </div>
  );
}
