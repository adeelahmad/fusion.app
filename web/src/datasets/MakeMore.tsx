// Make more: examples added to a dataset. Made by a model (Builder.tsx: you keep the good ones), written by hand (what someone asks, and a good answer), or, in Advanced,
// brought in from a file (JSON Lines or a JSON list: {kind, input, output}, or the prompt / answer / type names other
// tools use). Rows go into the draft as kept, since you made them; a finished version gets a new draft.
import {useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post} from '../api';
import {plural} from '../format';
import {navigate} from '../router';
import {Btn} from '../ui/fusion';
import {SPLIT_WORDS} from './model';
import {Answer} from './Example';
import Builder from './Builder';
import FromTable from './FromTable';
import {check, readable} from './readable';

const enc = encodeURIComponent;

type Added = {version: number; added: number; already: number};

async function add(slug: string, rows: unknown[], made: 'hand' | 'import'): Promise<Added | null> {
  try {
    let r = await post<Added>(`/api/datasets/${enc(slug)}/rows`, {rows, made});
    ToastQueue.positive(r.added
      ? `Added ${plural(r.added, 'example')}${r.already ? ` (${r.already} were there already)` : ''}`
      : 'Those examples are there already', {timeout: 3500});
    return r;
  } catch (e: any) {
    ToastQueue.negative(`Not added: ${e.message}`);
    return null;
  }
}

/** A file's rows: JSON Lines, or one JSON list. */
export function parseRows(text: string): {rows: unknown[]; bad: number} {
  let t = text.trim();
  if (!t) {
    return {rows: [], bad: 0};
  }
  if (t.startsWith('[')) {
    try {
      let v = JSON.parse(t);
      return Array.isArray(v) ? {rows: v.filter(x => x && typeof x === 'object'), bad: v.filter(x => !x || typeof x !== 'object').length} : {rows: [], bad: 1};
    } catch {
      return {rows: [], bad: 1};
    }
  }
  let rows: unknown[] = [];
  let bad = 0;
  for (let line of t.split('\n')) {
    if (!line.trim()) {
      continue;
    }
    try {
      let v = JSON.parse(line);
      v && typeof v === 'object' && !Array.isArray(v) ? rows.push(v) : bad++;
    } catch {
      bad++;
    }
  }
  return {rows, bad};
}

export default function MakeMore({slug, advanced, onChanged}: {slug: string; advanced: boolean; onChanged: () => void}) {
  return (
    <div className="fu-dslist">
      <Builder slug={slug} advanced={advanced} onChanged={onChanged} />
      <ByHand slug={slug} advanced={advanced} onChanged={onChanged} />
      <FromTable slug={slug} onChanged={onChanged} />
      {advanced && <FromFile slug={slug} onChanged={onChanged} />}
      <section className="fu-section" data-attn="low" aria-label="Other ways">
        <b>Other ways to make examples</b>
        <span className="fu-muted">
          From your recordings and documents: <A href="/make-data">Make data</A>. About a topic: <A href="/datasets/topics">Topics</A>.
          By picking the better of two answers: <A href="/prefer">Better answer?</A>.
        </span>
      </section>
    </div>
  );
}

function A({href, children}: {href: string; children: string}) {
  return <a href={href} onClick={e => {
    if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      navigate(href);
    }
  }}>{children}</a>;
}

function ByHand({slug, advanced, onChanged}: {slug: string; advanced: boolean; onChanged: () => void}) {
  let [input, setInput] = useState('');
  let [output, setOutput] = useState('');
  let [kind, setKind] = useState('pair');
  let [split, setSplit] = useState('');
  let [busy, setBusy] = useState(false);
  let first = useRef<HTMLTextAreaElement>(null);
  let rd = readable(output);
  let ok = output.trim() ? check(rd) : null;
  let submit = async () => {
    if (!input.trim() || !output.trim()) {
      return;
    }
    setBusy(true);
    let r = await add(slug, [{kind: kind.trim() || 'pair', input, output, ...(split ? {split} : {})}], 'hand');
    setBusy(false);
    if (r) {
      setInput('');
      setOutput('');
      first.current?.focus();
      onChanged();
    }
  };
  return (
    <form className="fu-section" data-attn="medium" aria-label="Write one yourself" onSubmit={e => {
      e.preventDefault();
      submit();
    }} onKeyDown={e => {
      if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        submit();
      }
    }}>
      <div className="fu-sechead"><div>
        <h2 className="fu-h2">Write one yourself</h2>
        <span className="fu-secdesc">What someone might say, and what a good answer is. It’s kept straight away.</span>
      </div></div>
      <label className="fu-exwho" htmlFor="mm-in">Someone asks</label>
      <textarea id="mm-in" ref={first} className="fu-input fu-area" rows={2} autoFocus value={input} onChange={e => setInput(e.target.value)}
        placeholder="show me the pictures from the team offsite" />
      <label className="fu-exwho" htmlFor="mm-out">A good answer</label>
      <textarea id="mm-out" className="fu-input fu-area" rows={3} value={output} onChange={e => setOutput(e.target.value)}
        placeholder="What Fusion should say or do" />
      {output.trim() && rd.kind !== 'text' && (
        <div><div className="fu-exwho">It reads as</div><Answer r={rd} />
          {ok && <div style={{marginTop: 6, color: ok.ok ? 'var(--fu-positive)' : 'var(--fu-notice)'}}>{ok.text}</div>}</div>
      )}
      {advanced && (
        <div className="fu-exbar">
          <label className="fu-exsel"><span>Kind</span><input className="fu-input" value={kind} onChange={e => setKind(e.target.value)} /></label>
          <label className="fu-exsel"><span>Part</span>
            <select className="fu-input" value={split} onChange={e => setSplit(e.target.value)}>
              <option value="">Chosen for you</option>
              {Object.entries(SPLIT_WORDS).map(([k, w]) => <option key={k} value={k}>{w}</option>)}
            </select>
          </label>
        </div>
      )}
      <div className="fu-exbar">
        <Btn primary type="submit" disabled={busy || !input.trim() || !output.trim()}>Add it</Btn>
        <span className="fu-muted">Ctrl or ⌘ + Enter adds it too</span>
      </div>
    </form>
  );
}

function FromFile({slug, onChanged}: {slug: string; onChanged: () => void}) {
  let [text, setText] = useState('');
  let [name, setName] = useState('');
  let [busy, setBusy] = useState(false);
  let parsed = parseRows(text);
  return (
    <section className="fu-section" data-attn="medium" aria-label="Bring in a file">
      <div className="fu-sechead"><div>
        <h2 className="fu-h2">Bring in a file</h2>
        <span className="fu-secdesc">JSON Lines or a JSON list, one example each: kind, input and output (prompt, answer and type work too).
          Each goes into the part you name, or one is chosen for it.</span>
      </div></div>
      <div className="fu-exbar">
        <input type="file" accept=".jsonl,.json,.ndjson,application/json" aria-label="Pick a file" onChange={async e => {
          let f = e.target.files?.[0];
          if (f) {
            setName(f.name);
            setText(await f.text());
          }
        }} />
        {name && <span className="fu-muted">{name}</span>}
      </div>
      <textarea className="fu-input fu-area" rows={4} aria-label="Or paste them" placeholder='Or paste them: {"kind": "pair", "input": "…", "output": "…"}'
        value={text} onChange={e => setText(e.target.value)} style={{fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace', fontSize: '.875rem'}} />
      {text.trim() && (
        <span className={parsed.bad ? '' : 'fu-muted'} style={parsed.bad ? {color: 'var(--fu-notice)'} : undefined}>
          {`${plural(parsed.rows.length, 'example')} found${parsed.bad ? `, ${parsed.bad} line${parsed.bad === 1 ? '' : 's'} not read (not JSON objects)` : ''}`}
        </span>
      )}
      <div className="fu-exbar">
        <Btn primary disabled={busy || !parsed.rows.length} onPress={async () => {
          setBusy(true);
          let r = await add(slug, parsed.rows, 'import');
          setBusy(false);
          if (r) {
            setText('');
            setName('');
            onChanged();
          }
        }}>{parsed.rows.length ? `Add ${plural(parsed.rows.length, 'example')}` : 'Add them'}</Btn>
      </div>
    </section>
  );
}
