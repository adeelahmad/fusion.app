// One example of a dataset as a person reads it: what someone asks, then what Fusion should do (a tool in words, its
// fields, steps) or a good answer, with a plain check ("Fusion can do this"), and Keep / Throw out / Fix it. Fix it
// edits the words and the fields, not JSON; the Advanced view adds the raw text.
import {useEffect, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get, patch} from '../api';
import {navigate} from '../router';
import {clock, stamp} from '../format';
import {Btn, Chip} from '../ui/fusion';
import {maskWords, pieces, RowInfo, shortDigest, SPLIT_WORDS} from './model';
import {argWords, Call, callText, check, closest, inputLabel, kindWords, outputLabel, readable, Readable, TOOL_WORDS, toolWords} from './readable';

const enc = encodeURIComponent;

export function Masked({text}: {text: string}) {
  return <>{pieces(text).map((p, i) => p.mask ? <span key={i} className="fu-mask" title={maskWords(p.text)}>{p.text}</span> : <span key={i}>{p.text}</span>)}</>;
}

/** The answer, readable. */
export function Answer({r}: {r: Readable}) {
  if (r.kind === 'calls' && r.calls.length === 1) {
    return <div className="fu-exdoes" data-tone={r.calls[0].known ? undefined : 'warn'}><CallLine c={r.calls[0]} /></div>;
  }
  if (r.kind === 'calls') {
    return <ol className="fu-exsteps">{r.calls.map((c, i) => <li key={i}><CallLine c={c} /></li>)}</ol>;
  }
  if (r.kind === 'steps') {
    return (
      <div>
        {r.title && <div className="fu-muted" style={{marginBottom: 4}}>{r.title}</div>}
        <ol className="fu-exsteps">{r.steps.map((s, i) => <li key={i}><b>{s.title}</b>{s.detail ? <span className="fu-muted">{` · ${s.detail}`}</span> : null}</li>)}</ol>
      </div>
    );
  }
  if (r.kind === 'ask') {
    return <div className="fu-exdoes" data-tone="warn"><b>{r.title}</b>{r.detail && <span>{r.detail}</span>}</div>;
  }
  if (r.kind === 'fields') {
    return <dl className="fu-exfields">{r.fields.map((f, i) => <div key={i}><dt>{f.label}</dt><dd>{f.value}</dd></div>)}</dl>;
  }
  return <div className="fu-exsay fu-exanswer"><Masked text={r.text} /></div>;
}

function CallLine({c}: {c: Call}) {
  return (
    <>
      <b>{c.title}</b>
      {c.fields.map((f, i) => <span key={i}><span className="fu-muted">{f.label}</span> <Masked text={f.value} /></span>)}
    </>
  );
}

function topicOf(r: RowInfo): string {
  let d = r.data as any;
  return typeof d?.topic_name === 'string' ? d.topic_name : '';
}

// resource names, asked once each
const NAMES = new Map<number, Promise<string>>();

function nameOf(id: number): Promise<string> {
  let p = NAMES.get(id);
  if (!p) {
    p = get<{name?: string; title?: string}>(`/api/resources/${id}`).then(x => x.title || x.name || '').catch(() => '');
    NAMES.set(id, p);
  }
  return p;
}

/** Where a passage is: the recording or file by name, its lines or page, a link to open it there. */
function PassageSource({r}: {r: RowInfo}) {
  let d = r.data as any;
  let ref = typeof d?.ref === 'string' ? d.ref : '';
  let res = Number(d?.resource ?? r.resource ?? 0) || 0;
  let m = /^m(\d+):(\d+)-(\d+)$/.exec(ref);
  let [name, setName] = useState('');
  useEffect(() => {
    let live = true;
    res && nameOf(res).then(n => live && setName(n));
    return () => {
      live = false;
    };
  }, [res]);
  if (!m && !res) {
    return null;
  }
  let t0 = r.source?.t0;
  let t1 = r.source?.t1;
  let timed = m && typeof t0 === 'number';
  let href = m ? `/file/${m[1]}${timed ? `?t=${Math.floor(t0!)}` : ''}` : `/resource/${res}`;
  let what = m ? (name ? `“${name}”` : `recording ${m[1]}`) : (name ? `“${name}”` : `file ${res}`);
  let where = !m ? '' : timed
    ? `, ${clock(t0)}${typeof t1 === 'number' ? `–${clock(t1)}` : ''}`
    : `, lines ${Number(m[2]) + 1}–${Number(m[3]) + 1}`;
  return (
    <div className="fu-exfrom">
      {`From ${what}${where} · `}
      <a className="fu-link" href={href} onClick={e => {
        if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
          e.preventDefault();
          navigate(href);
        }
      }}>{timed ? 'Play it there' : 'Open it'}</a>
    </div>
  );
}

/** Where a row came from, in words. */
export function madeWords(r: RowInfo): string {
  let steps = r.source?.steps || [];
  let model = Object.values(r.source?.models || {})[0];
  let edited = steps.includes('edit') ? ', then fixed by you' : '';
  if (steps.includes('hand')) {
    return `Written by you${edited}`;
  }
  if (steps.includes('import')) {
    return `Brought in from a file${edited}`;
  }
  let build = steps.find(s => s.startsWith('build:'));
  if (build) {
    return `Made by Make more${model ? ` with ${model.replace(/^llm:/, '')}` : ''}${edited}`;
  }
  if (r.source?.media != null) {
    return `From recording ${r.source.media}${r.source.t0 != null ? ` at ${stamp(r.source.t0)}` : ''}${edited}`;
  }
  return `Made by a workflow${model ? ` with ${model.replace(/^llm:/, '')}` : ''}${edited}`;
}

export function ExampleCard({slug, r, draft, advanced, onDecide, onSaved, busy}: {
  slug: string;
  r: RowInfo;
  draft: boolean;
  advanced?: boolean;
  onDecide?: (r: RowInfo, keep: boolean) => void;
  onSaved?: (old: RowInfo, now: RowInfo) => void;
  busy?: boolean;
}) {
  let [fixing, setFixing] = useState(false);
  let [raw, setRaw] = useState(false);
  let rd = readable(r.output);
  let passage = r.kind === 'passage';
  let bare = passage && r.input.trim().split(/\s+/).length < 4;
  let ok = bare ? {ok: false, text: 'Only the topic’s name was found here, not a passage: find the passages again, or throw it out'}
    : passage ? null : check(rd);
  let steps = rd.kind === 'steps' ? rd.steps.length : rd.kind === 'calls' ? rd.calls.length : 0;
  let dpo = r.kind === 'chat_dpo' && typeof (r.data as any)?.rejected === 'string';
  let near = rd.kind === 'calls' ? rd.calls.find(c => !c.known) : undefined;
  let nearTool = near ? closest(near.tool) : null;
  let useNear = async () => {
    if (!near || !nearTool || rd.kind !== 'calls') {
      return;
    }
    let calls = rd.calls.map(c => ({tool: c === near ? nearTool! : c.tool, args: argsFrom(r.output, rd.calls.indexOf(c))}));
    await save(slug, r, {output: callText(calls)}, onSaved);
  };
  return (
    <article className="fu-ex" data-state={r.state} data-warn={ok && !ok.ok ? 'true' : undefined}>
      {fixing ? (
        <FixIt slug={slug} r={r} rd={rd} advanced={advanced} onDone={now => {
          setFixing(false);
          if (now) {
            onSaved?.(r, now);
          }
        }} />
      ) : (
        <>
          {passage ? (
            <div>
              <div className="fu-exwho">What your library says{topicOf(r) ? <> about <b>{topicOf(r)}</b></> : null}</div>
              <div className="fu-exsay fu-expassage"><Masked text={r.input} /></div>
              <PassageSource r={r} />
            </div>
          ) : (
            <div>
              <div className="fu-exwho">{inputLabel(r.kind)}</div>
              <div className="fu-exsay"><Masked text={r.input} /></div>
            </div>
          )}
          {passage ? null : !r.output.trim() ? (
            <div className="fu-muted">No answer yet. Press Fix it to write one, or throw it out.</div>
          ) : dpo ? (
            <div className="fu-exgrid">
              <div><div className="fu-exwho">A better answer</div><div className="fu-exsay fu-exanswer"><Masked text={r.output} /></div></div>
              <div><div className="fu-exwho">A worse answer</div><div className="fu-exsay fu-exanswer fu-muted"><Masked text={(r.data as any).rejected} /></div></div>
            </div>
          ) : (
            <div>
              <div className="fu-exwho">{outputLabel(rd, steps)}</div>
              <Answer r={rd} />
            </div>
          )}
          {r.data?.context && (
            <details className="fu-dsctx">
              <summary>What it was made from</summary>
              <Masked text={r.data.context} />
            </details>
          )}
          {advanced && raw && <pre className="fu-exraw">{r.output}</pre>}
        </>
      )}
      {!fixing && (
        <div className="fu-exfoot">
          <span className="fu-exstate">
            {ok && <span style={{color: ok.ok ? 'var(--fu-positive)' : 'var(--fu-notice)'}}>{ok.text}</span>}
            {r.state === 'kept' && <Chip tone="positive">Kept</Chip>}
            {r.state === 'dropped' && <Chip>Thrown out</Chip>}
            {advanced && <span className="fu-muted">{[kindWords(r.kind), SPLIT_WORDS[r.split] || r.split, madeWords(r)].join(' · ')}</span>}
            {advanced && <span className="fu-mono fu-muted" title={r.digest}>{shortDigest(r.digest)}</span>}
            {advanced && r.source?.media != null && (
              <a className="fu-link" href={`/file/${r.source.media}`} onClick={e => {
                if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
                  e.preventDefault();
                  navigate(`/file/${r.source.media}${r.source.t0 != null ? `?t=${Math.floor(r.source.t0)}` : ''}`);
                }
              }}>Open the recording</a>
            )}
          </span>
          {advanced && <Btn quiet small onPress={() => setRaw(x => !x)} pressed={raw}>{raw ? 'Hide raw' : 'Show raw'}</Btn>}
          {draft && nearTool && <Btn small primary onPress={useNear}>{`Use ${toolWords(nearTool)}`}</Btn>}
          {draft && <Btn small onPress={() => setFixing(true)}>Fix it</Btn>}
          {draft && r.state !== 'dropped' && <Btn small disabled={busy} onPress={() => onDecide?.(r, false)}>Throw out</Btn>}
          {draft && r.state !== 'kept' && <Btn small primary={!nearTool} disabled={busy} onPress={() => onDecide?.(r, true)}>{ok && !ok.ok ? 'Keep anyway' : 'Keep'}</Btn>}
        </div>
      )}
    </article>
  );
}

export function argsFrom(output: string, i: number): Record<string, unknown> {
  try {
    let v = JSON.parse(output);
    let x = Array.isArray(v) ? v[i] : v;
    let fn = x?.function && typeof x.function === 'object' ? x.function : x;
    let a = fn?.arguments ?? fn?.args ?? fn?.parameters ?? fn?.input ?? {};
    return typeof a === 'string' ? JSON.parse(a) : a;
  } catch {
    return {};
  }
}

async function save(slug: string, r: RowInfo, change: {input?: string; output?: string; kind?: string}, onSaved?: (old: RowInfo, now: RowInfo) => void): Promise<RowInfo | null> {
  try {
    let res = await patch<{row: RowInfo}>(`/api/datasets/${enc(slug)}/rows/${enc(r.digest)}`, change);
    ToastQueue.positive('Saved your fix', {timeout: 2500});
    onSaved?.(r, res.row);
    return res.row;
  } catch (e: any) {
    ToastQueue.negative(`Not saved: ${e.message}`);
    return null;
  }
}

/** Fix it: the words someone says, and what Fusion should do as a tool and its fields (or the answer's text). */
function FixIt({slug, r, rd, advanced, onDone}: {slug: string; r: RowInfo; rd: Readable; advanced?: boolean; onDone: (now: RowInfo | null) => void}) {
  let calls = rd.kind === 'calls' ? rd.calls.map((c, i) => ({tool: c.tool, args: argsFrom(r.output, i)})) : null;
  let [input, setInput] = useState(r.input);
  let [output, setOutput] = useState(r.output);
  let [edits, setEdits] = useState(calls);
  let [rawMode, setRawMode] = useState(!calls && rd.kind !== 'text');
  let [busy, setBusy] = useState(false);
  let submit = async () => {
    setBusy(true);
    let out = edits && !rawMode ? callText(edits) : output;
    let change: {input?: string; output?: string} = {};
    if (input !== r.input) {
      change.input = input;
    }
    if (out !== r.output) {
      change.output = out;
    }
    if (!change.input && !change.output) {
      onDone(null);
      return;
    }
    let now = await save(slug, r, change);
    setBusy(false);
    if (now) {
      onDone(now);
    }
  };
  let tools = Object.keys(TOOL_WORDS);
  return (
    <form className="fu-exfix" onSubmit={e => {
      e.preventDefault();
      submit();
    }} onKeyDown={e => {
      if (e.key === 'Escape') {
        onDone(null);
      } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        submit();
      }
    }}>
      <label className="fu-exwho" htmlFor={`in-${r.id}`}>{inputLabel(r.kind)}</label>
      <textarea id={`in-${r.id}`} className="fu-input" rows={2} value={input} autoFocus onChange={e => setInput(e.target.value)} />
      {edits && !rawMode ? (
        <>
          <div className="fu-exwho">{edits.length > 1 ? `Fusion should, in ${edits.length} steps` : 'Fusion should'}</div>
          {edits.map((c, i) => (
            <div key={i} className="fu-excall">
              <label className="fu-exfield">
                <span>Do</span>
                <select className="fu-input" value={c.tool} onChange={e => setEdits(es => es!.map((x, j) => j === i ? {...x, tool: e.target.value} : x))}>
                  {!tools.includes(c.tool) && <option value={c.tool}>{`${toolWords(c.tool)} (Fusion can't do this)`}</option>}
                  {tools.map(t => <option key={t} value={t}>{toolWords(t)}</option>)}
                </select>
              </label>
              {Object.entries(c.args).map(([k, v]) => (
                <label key={k} className="fu-exfield">
                  <span>{argWords(k)}</span>
                  <input className="fu-input" value={typeof v === 'string' ? v : JSON.stringify(v)} onChange={e => {
                    let text = e.target.value;
                    let val: unknown = text;
                    if (typeof v !== 'string') {
                      try {
                        val = JSON.parse(text);
                      } catch {
                        val = text;
                      }
                    }
                    setEdits(es => es!.map((x, j) => j === i ? {...x, args: {...x.args, [k]: val}} : x));
                  }} />
                </label>
              ))}
            </div>
          ))}
        </>
      ) : (
        <>
          <label className="fu-exwho" htmlFor={`out-${r.id}`}>{rd.kind === 'text' ? 'A good answer' : 'The answer, as written'}</label>
          <textarea id={`out-${r.id}`} className="fu-input" rows={rd.kind === 'text' ? 4 : 6} value={output} onChange={e => setOutput(e.target.value)}
            style={rd.kind === 'text' ? undefined : {fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace', fontSize: '.875rem'}} />
        </>
      )}
      <div className="fu-exfoot">
        <span className="fu-exstate fu-muted">Saving puts your fixed example in this one's place.</span>
        {advanced && calls && <Btn quiet small onPress={() => {
          if (!rawMode && edits) {
            setOutput(callText(edits));
          }
          setRawMode(x => !x);
        }}>{rawMode ? 'Edit as fields' : 'Edit the raw text'}</Btn>}
        <Btn small onPress={() => onDone(null)}>Cancel</Btn>
        <Btn small primary type="submit" disabled={busy}>Save</Btn>
      </div>
    </form>
  );
}

export {kindWords};
