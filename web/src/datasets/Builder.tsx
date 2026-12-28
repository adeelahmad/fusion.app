// Make them: a model writes new examples for a dataset, of a kind said in plain words ("Find things in my library",
// "Check with me first", ...), and you keep the good ones. Simple: pick a kind, say anything it should know, pick how
// many, press Make. Advanced (More options): the model (Settings › AI's, local first, or an Ask endpoint, priced in
// AI spend), how varied, whether it's told about your workflows, and the exact instructions, editable. Nothing goes in
// the dataset until you keep it: kept examples are added at once, as made by Make more with that model.
import {NeedsAI} from '../components/SetUpAI';
import {useEffect, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, useApi} from '../api';
import {plural} from '../format';
import {Btn, Pills} from '../ui/fusion';
import {Answer, argsFrom, Masked} from './Example';
import {callText, check, closest, inputLabel, outputLabel, readable, toolWords} from './readable';

const enc = encodeURIComponent;

type Mode = {id: string; label: string; hint: string; kind: string};
type Model = {id: string; label: string; provider: string; model: string; local: boolean; problem?: string | null};
type Info = {modes: Mode[]; models: Model[]; tools: {name: string; what: string}[]; max: number};
type Made = {rows: {kind: string; input: string; output: string}[]; unread: number; made: string; model: string; ms: number};
type Cand = {kind: string; input: string; output: string; state: '' | 'kept' | 'dropped'};

const VARIETY: [string, string][] = [['0.3', 'Steady'], ['0.8', 'Mixed'], ['1.2', 'Wild']];

export default function Builder({slug, advanced, onChanged}: {slug: string; advanced: boolean; onChanged: () => void}) {
  let info = useApi<Info>('/api/dataset-build');
  let flows = useApi<{flows: {id: string; name?: string}[]}>(advanced ? '/api/flows' : null);
  let [mode, setMode] = useState('tool_calls');
  let [context, setContext] = useState('');
  let [count, setCount] = useState('10');
  let [model, setModel] = useState('main');
  let [variety, setVariety] = useState('0.8');
  let [tellFlows, setTellFlows] = useState(false);
  let [prompt, setPrompt] = useState<string | null>(null);
  let [busy, setBusy] = useState(false);
  let [made, setMade] = useState<{rows: Cand[]; unread: number; made: string; model: string} | null>(null);
  let m = info.data?.models.find(x => x.id === model) || info.data?.models[0];
  let workflows = tellFlows ? (flows.data?.flows || []).map(f => f.name || f.id) : [];
  let ask = {mode, context, count: Number(count), workflows, dataset: slug};
  // the instructions shown follow the choices until you change them by hand
  let [edited, setEdited] = useState(false);
  useEffect(() => {
    if (!advanced || edited || prompt === null) {
      return;
    }
    let live = true;
    post<{prompt: string}>('/api/dataset-build/prompt', ask).then(r => live && setPrompt(r.prompt)).catch(() => {});
    return () => {
      live = false;
    };
  }, [mode, context, count, tellFlows]);
  let showPrompt = async () => {
    try {
      let r = await post<{prompt: string}>('/api/dataset-build/prompt', ask);
      setPrompt(r.prompt);
      setEdited(false);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let make = async () => {
    setBusy(true);
    try {
      let r = await post<Made>('/api/dataset-build/make', {
        ...ask, model, temperature: Number(variety), ...(advanced && edited && prompt ? {prompt} : {})
      });
      setMade({rows: r.rows.map(x => ({...x, state: ''})), unread: r.unread, made: r.made, model: r.model});
    } catch (e: any) {
      ToastQueue.negative(`No examples made: ${e.message}`);
    } finally {
      setBusy(false);
    }
  };
  let keep = async (rows: Cand[]) => {
    if (!made || !rows.length) {
      return;
    }
    try {
      let r = await post<{added: number; already: number}>(`/api/datasets/${enc(slug)}/rows`, {
        rows: rows.map(({kind, input, output}) => ({kind, input, output})), made: made.made, model: made.model, state: 'kept'
      });
      setMade(x => x && {...x, rows: x.rows.map(c => rows.includes(c) ? {...c, state: 'kept'} : c)});
      ToastQueue.positive(r.added ? `Kept ${plural(r.added, 'example')}: they're on Examples now` : 'Those examples are there already', {timeout: 3000});
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(`Not kept: ${e.message}`);
    }
  };
  let modes = info.data?.modes || [];
  let current = modes.find(x => x.id === mode);
  let open = made?.rows.filter(c => !c.state) || [];
  let good = open.filter(c => check(readable(c.output))?.ok !== false);
  return (
    <section className="fu-section" data-attn="medium" aria-label="Make them">
      <div className="fu-sechead"><div>
        <h2 className="fu-h2">Make them</h2>
        <span className="fu-secdesc">A model writes new examples. Nothing goes in until you keep it.</span>
      </div></div>
      <div className="fu-exwho">1. What should it learn?</div>
      <div className="fu-bdtiles" role="radiogroup" aria-label="What should it learn?">
        {modes.map(x => (
          <button key={x.id} type="button" role="radio" aria-checked={x.id === mode} className="fu-bdtile" onClick={() => setMode(x.id)}>
            <b>{x.label}</b><span>{x.hint}</span>
          </button>
        ))}
      </div>
      <label className="fu-exwho" htmlFor="bd-ctx">{mode === 'custom' ? '2. What should the examples teach?' : '2. Anything it should know? (optional)'}</label>
      <textarea id="bd-ctx" className="fu-input fu-area" value={context} onChange={e => setContext(e.target.value)}
        placeholder={mode === 'custom' ? 'Say what someone asks and what a good answer does.' : 'Like: work meetings; people mix Urdu and English and call the release \'the launch\'.'} />
      <div className="fu-exwho">3. How many?</div>
      <div className="fu-exbar">
        <Pills label="How many" value={count} onChange={setCount} options={[['5', '5'], ['10', '10'], ['25', '25']]} />
        <Btn primary disabled={busy || !current || (mode === 'custom' && !context.trim())} onPress={make}>
          {busy ? 'Making…' : `Make ${count} examples`}
        </Btn>
      </div>
      {m?.problem && <NeedsAI tone="negative">{`The model can't be reached: ${m.problem}. Set up AI, or pick another model in More options.`}</NeedsAI>}
      {m && !m.problem && (
        <span className="fu-muted">
          {m.local ? `Made with ${m.model || 'your model'} on this computer: nothing leaves it and it costs nothing.`
              : `Made with ${m.model} at ${m.provider}: it costs money and counts in AI spend and your budgets.${mode === 'like_kept' ? ' It reads up to 12 of your kept examples.' : ''}`}
        </span>
      )}
      {advanced && info.data && (
        <details className="fu-dsctx">
          <summary>More options</summary>
          <div className="fu-dslist" style={{marginTop: 10}}>
            <label className="fu-exsel"><span>Model</span>
              <select className="fu-input" value={model} onChange={e => setModel(e.target.value)}>
                {info.data.models.map(x => <option key={x.id} value={x.id}>{`${x.label}: ${x.model || 'not set'}${x.local ? ' (this computer)' : ''}`}</option>)}
              </select>
            </label>
            <div className="fu-exbar"><span className="fu-muted">Variety</span>
              <Pills small label="Variety" value={variety} onChange={setVariety} options={VARIETY} />
            </div>
            <label className="fu-exsel">
              <input type="checkbox" checked={tellFlows} onChange={e => setTellFlows(e.target.checked)} />
              <span>{`Tell it about your workflows${flows.data ? ` (${flows.data.flows.length})` : ''}`}</span>
            </label>
            <span className="fu-muted">{`It's always told about Fusion's ${info.data.tools.length} tools, except for Something else and More like the ones I kept.`}</span>
            {prompt === null ? (
              <Btn small onPress={showPrompt}>See and change the exact instructions</Btn>
            ) : (
              <>
                <textarea className="fu-input fu-area" style={{minHeight: 220, fontFamily: 'ui-monospace, Menlo, monospace', fontSize: 13}}
                  aria-label="The exact instructions" value={prompt} onChange={e => {
                    setPrompt(e.target.value);
                    setEdited(true);
                  }} />
                <div className="fu-exbar">
                  {edited && <span className="fu-muted">Your changed instructions are used.</span>}
                  {edited && <Btn small onPress={showPrompt}>Go back to the made ones</Btn>}
                  <Btn small quiet onPress={() => {
                    setPrompt(null);
                    setEdited(false);
                  }}>Hide</Btn>
                </div>
              </>
            )}
          </div>
        </details>
      )}
      {made && (
        <div className="fu-dslist" aria-live="polite">
          <div className="fu-exbar">
            <b style={{flex: '1 1 auto'}}>{open.length ? `${plural(made.rows.length, 'new example')}: keep the good ones` : 'All looked at'}</b>
            {open.length > 0 && <Btn small onPress={() => setMade(x => x && {...x, rows: x.rows.map(c => c.state ? c : {...c, state: 'dropped'})})}>Throw all out</Btn>}
            {good.length > 0 && <Btn small primary onPress={() => keep(good)}>{`Keep the ${good.length} good one${good.length === 1 ? '' : 's'}`}</Btn>}
          </div>
          {made.unread > 0 && <span className="fu-muted">{`${plural(made.unread, 'example')} the model wrote couldn't be read and were left out.`}</span>}
          {made.rows.map((c, i) => c.state === 'dropped' ? null : (
            <Candidate key={i} c={c} advanced={advanced} onKeep={() => keep([c])}
              onDrop={() => setMade(x => x && {...x, rows: x.rows.map(y => y === c ? {...y, state: 'dropped'} : y)})}
              onChange={now => setMade(x => x && {...x, rows: x.rows.map(y => y === c ? now : y)})} />
          ))}
        </div>
      )}
    </section>
  );
}

function Candidate({c, advanced, onKeep, onDrop, onChange}: {
  c: Cand; advanced: boolean; onKeep: () => void; onDrop: () => void; onChange: (c: Cand) => void;
}) {
  let [raw, setRaw] = useState(false);
  let rd = readable(c.output);
  let ok = check(rd);
  let steps = rd.kind === 'steps' ? rd.steps.length : rd.kind === 'calls' ? rd.calls.length : 0;
  let near = rd.kind === 'calls' ? rd.calls.find(x => !x.known) : undefined;
  let nearTool = near ? closest(near.tool) : null;
  let useNear = () => {
    if (rd.kind !== 'calls' || !near || !nearTool) {
      return;
    }
    onChange({...c, output: callText(rd.calls.map((x, i) => ({tool: x === near ? nearTool! : x.tool, args: argsFrom(c.output, i)})))});
  };
  return (
    <article className="fu-ex" data-state={c.state === 'kept' ? 'kept' : 'review'} data-warn={ok && !ok.ok ? 'true' : undefined}>
      <div><div className="fu-exwho">{inputLabel(c.kind)}</div><div className="fu-exsay"><Masked text={c.input} /></div></div>
      <div><div className="fu-exwho">{outputLabel(rd, steps)}</div><Answer r={rd} /></div>
      {advanced && raw && <pre className="fu-exraw">{c.output}</pre>}
      <div className="fu-exfoot">
        <span className="fu-exstate">
          {ok && <span style={{color: ok.ok ? 'var(--fu-positive)' : 'var(--fu-notice)'}}>{ok.text}</span>}
          {c.state === 'kept' && <b style={{color: 'var(--fu-positive)'}}>Kept</b>}
        </span>
        {advanced && <Btn quiet small pressed={raw} onPress={() => setRaw(x => !x)}>{raw ? 'Hide raw' : 'Show raw'}</Btn>}
        {!c.state && nearTool && <Btn small primary onPress={useNear}>{`Use ${toolWords(nearTool)}`}</Btn>}
        {!c.state && <Btn small onPress={onDrop}>Throw out</Btn>}
        {!c.state && <Btn small primary={!nearTool} onPress={onKeep}>{ok && !ok.ok ? 'Keep anyway' : 'Keep'}</Btn>}
      </div>
    </article>
  );
}
