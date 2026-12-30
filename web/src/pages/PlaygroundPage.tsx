// Playground (ADR-090): ask up to three models the same thing side by side, with the same system prompt and the same
// chat so far, to compare them before you pick one for a flow or a fine-tune. Each model keeps its own reply in its
// own column; the next question goes to all of them with each one's own history. Calls are counted in AI spend as
// "playground".
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, useApi} from '../api';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';

type Model = {id: string; label: string; provider: string; model: string; local: boolean; problem: string};
type Turn = {role: 'user' | 'assistant'; content: string; ms?: number; tokens?: {in: number; out: number}; error?: string};
type Reply = {text: string; model: string; endpoint: string; ms: number; tokens: {in: number; out: number}};

export default function PlaygroundPage() {
  let info = useApi<{models: Model[]; max: number}>('/api/playground');
  let [picked, setPicked] = useState<string[]>(['main']);
  let [system, setSystem] = useState('');
  let [prompt, setPrompt] = useState('');
  let [temperature, setTemperature] = useState(0.7);
  let [maxTokens, setMaxTokens] = useState(1024);
  let [chats, setChats] = useState<Record<string, Turn[]>>({});
  let [busy, setBusy] = useState<string[]>([]);

  if (info.error) {
    return <Page><PageHeader title="Playground" /><ErrorNote error={info.error} /></Page>;
  }
  if (!info.data) {
    return <Loading />;
  }
  let max = info.data.max || 3;
  let models = info.data.models;
  let label = (id: string) => {
    let m = models.find(x => x.id === id);
    return m ? `${m.label}${m.model ? ` (${m.model})` : ''}` : id;
  };

  let ask = async () => {
    let text = prompt.trim();
    if (!text || picked.length === 0) {
      return;
    }
    setPrompt('');
    setBusy(picked);
    setChats(c => {
      let next = {...c};
      for (let id of picked) {
        next[id] = [...(next[id] || []), {role: 'user', content: text}];
      }
      return next;
    });
    await Promise.all(picked.map(async id => {
      let history = (chats[id] || []).filter(t => !t.error).map(t => ({role: t.role, content: t.content}));
      let turn: Turn;
      try {
        let r = await post<Reply>('/api/playground/ask', {model: id, prompt: text, system, history, temperature, max_tokens: maxTokens});
        turn = {role: 'assistant', content: r.text, ms: r.ms, tokens: r.tokens};
      } catch (e: any) {
        turn = {role: 'assistant', content: '', error: e.message};
      }
      setChats(c => ({...c, [id]: [...(c[id] || []), turn]}));
      setBusy(b => b.filter(x => x !== id));
    }));
  };

  let choose = (ids: string[]) => {
    if (ids.length > max) {
      ToastQueue.info(`Compare at most ${max} models at once.`);
      return;
    }
    setPicked(ids);
  };

  return (
    <Page width="full">
      <PageHeader title="Playground"
        description="Ask up to three models the same thing side by side. Add models in Settings › Models, and more in Settings › Search and chats." />
      <Section label="Models" attn="medium">
        <CheckboxGroup label="Models to compare" orientation="horizontal" value={picked} onChange={choose}>
          {models.map(m => (
            <Checkbox key={m.id} value={m.id} isDisabled={!!m.problem && !picked.includes(m.id)}>
              {label(m.id)}{m.local ? '' : ' · remote'}{m.problem ? ` · ${m.problem}` : ''}
            </Checkbox>
          ))}
        </CheckboxGroup>
        <div style={{display: 'flex', gap: 16, flexWrap: 'wrap', marginBlockStart: 12}}>
          <NumberField label="Temperature" value={temperature} onChange={setTemperature} minValue={0} maxValue={2} step={0.1} />
          <NumberField label="Longest reply (tokens)" value={maxTokens} onChange={setMaxTokens} minValue={1} maxValue={200000} />
        </div>
        <TextArea label="System prompt (optional)" value={system} onChange={setSystem} styles={style({width: '100%'})} />
      </Section>
      <div style={{display: 'grid', gridTemplateColumns: `repeat(${Math.max(1, picked.length)}, minmax(0, 1fr))`, gap: 16}}>
        {picked.map(id => (
          <Section key={id} title={label(id)} label={label(id)} attn="low">
            {(chats[id] || []).length === 0 && <p className="fu-muted">No messages yet.</p>}
            {(chats[id] || []).map((t, i) => (
              <div key={i} style={{marginBlockEnd: 12}}>
                <div className="fu-muted" style={{fontSize: 12}}>
                  {t.role === 'user' ? 'You' : 'Model'}
                  {t.ms != null && ` · ${(t.ms / 1000).toFixed(1)} s`}
                  {t.tokens && ` · ${t.tokens.in} in, ${t.tokens.out} out`}
                </div>
                {t.error ? <p style={{color: 'var(--fu-negative, #c00)'}}>{t.error}</p>
                  : <div style={{whiteSpace: 'pre-wrap', overflowWrap: 'anywhere'}}>{t.content}</div>}
              </div>
            ))}
            {busy.includes(id) && <p className="fu-muted">Writing…</p>}
          </Section>
        ))}
      </div>
      <Section label="Ask" attn="high">
        <form onSubmit={e => { e.preventDefault(); void ask(); }}>
          <TextArea label="Ask all of them" value={prompt} onChange={setPrompt} autoFocus styles={style({width: '100%'})}
            onKeyDown={e => { if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) { e.preventDefault(); void ask(); } }} />
          <div style={{display: 'flex', gap: 8, marginBlockStart: 8}}>
            <Button type="submit" variant="accent" isDisabled={!prompt.trim() || picked.length === 0 || busy.length > 0}>Ask</Button>
            <Button variant="secondary" onPress={() => setChats({})} isDisabled={Object.keys(chats).length === 0}>Start over</Button>
          </div>
        </form>
      </Section>
    </Page>
  );
}
