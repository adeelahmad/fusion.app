// A small code editor for the Python node: line numbers, coloured words, Tab to indent, Enter keeping the indent, and
// a way to try the code before it's saved. A plain text box does the typing (so screen readers, undo and phones work as
// they do everywhere); the colours are drawn behind it.
import {KeyboardEvent, useId, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post} from '../api';

const WORDS = new Set(('and as assert async await break class continue def del elif else except finally for from global if import in is lambda '
  + 'nonlocal not or pass raise return try while with yield match case None True False').split(' '));
const TOKEN = /("""[\s\S]*?(?:"""|$)|'''[\s\S]*?(?:'''|$)|"(?:\\.|[^"\\\n])*"?|'(?:\\.|[^'\\\n])*'?)|(#[^\n]*)|(\b\d[\w.]*\b)|([A-Za-z_]\w*)/g;

export const EXAMPLE = `def run(job):
    # job["inputs"]["input"] is what the step before gave; job["resource"] is the file
    text = job["inputs"].get("input") or ""
    return {"words": len(str(text).split())}
`;

/** Python cut into coloured pieces. */
export function pieces(code: string): {text: string; kind: '' | 'str' | 'note' | 'num' | 'word'}[] {
  let out: {text: string; kind: '' | 'str' | 'note' | 'num' | 'word'}[] = [];
  let at = 0;
  for (let m of code.matchAll(TOKEN)) {
    let kind: '' | 'str' | 'note' | 'num' | 'word' = m[1] ? 'str' : m[2] ? 'note' : m[3] ? 'num' : WORDS.has(m[4]) ? 'word' : '';
    if (!kind) {
      continue;
    }
    if (m.index > at) {
      out.push({text: code.slice(at, m.index), kind: ''});
    }
    out.push({text: m[0], kind});
    at = m.index + m[0].length;
  }
  if (at < code.length) {
    out.push({text: code.slice(at), kind: ''});
  }
  return out;
}

/** What a key does to the text and the selection; null: what the browser does. */
export function onKey(key: string, shift: boolean, text: string, a: number, b: number): {text: string; a: number; b: number} | null {
  let start = text.lastIndexOf('\n', a - 1) + 1;
  if (key === 'Enter' && !shift) {
    let line = text.slice(start, a);
    let indent = (line.match(/^[ \t]*/) || [''])[0] + (/:\s*(#.*)?$/.test(line) ? '    ' : '');
    return {text: text.slice(0, a) + '\n' + indent + text.slice(b), a: a + 1 + indent.length, b: a + 1 + indent.length};
  }
  if (key !== 'Tab') {
    return null;
  }
  if (a === b && !shift) {
    let n = 4 - ((a - start) % 4);
    return {text: text.slice(0, a) + ' '.repeat(n) + text.slice(b), a: a + n, b: a + n};
  }
  let lines = text.slice(start, b).split('\n');
  let cut = (l: string) => (l.match(/^ {1,4}|^\t/) || [''])[0].length;
  let first = shift ? -cut(lines[0]) : 4;
  let next = lines.map(l => (shift ? l.slice(cut(l)) : l ? '    ' + l : l)).join('\n');
  return {text: text.slice(0, start) + next + text.slice(b), a: Math.max(start, a + first), b: start + next.length};
}

export function CodeEditor({label, description, value, params, readOnly, onChange}: {
  label: string; params?: Record<string, unknown>; description?: string; value: string; readOnly?: boolean; onChange: (v: string) => void;
}) {
  let id = useId();
  let box = useRef<HTMLTextAreaElement>(null);
  let back = useRef<HTMLDivElement>(null);
  // Esc lets Tab move on once, so nobody using the keyboard is stuck in the box
  let leave = useRef(false);
  let [big, setBig] = useState(false);
  let [trying, setTrying] = useState(false);
  let press = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Escape') {
      leave.current = true;
      return;
    }
    if (readOnly || e.nativeEvent.isComposing || e.metaKey || e.ctrlKey || e.altKey || (e.key === 'Tab' && leave.current)) {
      return;
    }
    if (e.key !== 'Shift') {
      leave.current = false;
    }
    let el = e.currentTarget;
    let done = onKey(e.key, e.shiftKey, value, el.selectionStart, el.selectionEnd);
    if (done) {
      e.preventDefault();
      onChange(done.text);
      requestAnimationFrame(() => box.current?.setSelectionRange(done.a, done.b));
    }
  };
  let lines = value.split('\n').length;
  return (
    <div className="fu-codebox">
      <label htmlFor={id} className={style({font: 'ui', color: 'neutral-subdued'})}>{label}</label>
      <div className="fu-code" data-big={big || undefined}>
        <div className="fu-codeback" ref={back} aria-hidden="true">
          <pre className="fu-codenums">{Array.from({length: lines}, (_, i) => i + 1).join('\n')}</pre>
          <pre className="fu-codetext">{pieces(value).map((p, i) => <span key={i} data-kind={p.kind || undefined}>{p.text}</span>)}{'\n'}</pre>
        </div>
        <textarea id={id} ref={box} value={value} readOnly={readOnly} spellCheck={false} autoCapitalize="off" autoCorrect="off" wrap="off"
          aria-describedby={`${id}-help`} onKeyDown={press} onChange={e => onChange(e.target.value)} onBlur={() => { leave.current = false; }}
          onScroll={e => {
            if (back.current) {
              back.current.style.transform = `translate(${-e.currentTarget.scrollLeft}px, ${-e.currentTarget.scrollTop}px)`;
            }
          }} />
      </div>
      <span id={`${id}-help`} className="fu-sidedoc">{`${description ? `${description} ` : ''}Tab indents. To leave the box with the keyboard, press Esc, then Tab.`}</span>
      <div className={style({display: 'flex', gap: 4, flexWrap: 'wrap'})}>
        {!readOnly && !value.trim() && <ActionButton size="S" onPress={() => onChange(EXAMPLE)}>Start with an example</ActionButton>}
        <ActionButton size="S" isQuiet onPress={() => setBig(!big)}>{big ? 'Smaller box' : 'Taller box'}</ActionButton>
        <ActionButton size="S" isQuiet isDisabled={!value.trim()} onPress={() => setTrying(true)}>Try it</ActionButton>
      </div>
      <DialogContainer onDismiss={() => setTrying(false)}>{trying && <TryDialog code={value} params={params} />}</DialogContainer>
    </div>
  );
}

/** One run outside any workflow, on an input typed here. */
function TryDialog({code, params}: {code: string; params?: Record<string, unknown>}) {
  let named = Array.isArray(params?.inputs) ? params.inputs.map((p: any) => p?.name).filter(Boolean) : [];
  let [input, setInput] = useState('');
  let [out, setOut] = useState<{bad: boolean; text: string} | null>(null);
  let [busy, setBusy] = useState(false);
  let run = async () => {
    setBusy(true);
    setOut(null);
    let given: unknown = input;
    try {
      given = input.trim() ? JSON.parse(input) : null;
    } catch {
      // plain text goes in as text
    }
    try {
      let r = await post('/api/python/run', {code, input: given, params: params ?? {}});
      setOut({bad: false, text: JSON.stringify(r, null, 2)});
    } catch (e: any) {
      setOut({bad: true, text: e.message});
    }
    setBusy(false);
  };
  return (
    <Dialog size="L" isDismissible>
      {() => (
        <>
          <Heading slot="title">Try the code</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
              <TextArea label="Input" description={named.length ? `JSON with this node’s inputs: ${named.join(', ')}.` : 'What the step before would give: text, or JSON. Empty: nothing.'} value={input} onChange={setInput} styles={style({width: 'full'})} />
              <div><Button variant="accent" isPending={busy} onPress={run}>Run</Button></div>
              <div role="status">{out && <pre className={out.bad ? 'fu-jsonview fu-err' : 'fu-jsonview'}>{out.text}</pre>}</div>
            </div>
          </Content>
        </>
      )}
    </Dialog>
  );
}
