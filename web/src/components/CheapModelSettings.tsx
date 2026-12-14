// Settings › AI › Cheap model (ADR-123): a second, cheap model for bulk work beside the main one: cleaning up names
// in the graph, guessing labels, kinds and homes, making questions and answers, and ranking at scale. Hosted
// (DeepSeek or any OpenAI-compatible server) or local through Ollama: the same requests, only the address changes.
// Every call is counted in Costs and AI spend; a local model has a price too (per 100,000 tokens, editable), so its
// use is metered as well. Saved apart from the settings above (cheap-model.json; the key in the secret store).
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, put, useApi} from '../api';

type Task = 'names' | 'labels' | 'qa' | 'rank';

interface CheapView {
  on: boolean;
  provider: 'deepseek' | 'ollama' | 'fusion' | 'custom';
  base_url: string;
  model: string;
  use_for: Task[];
  base: string;
  model_used: string;
  has_key: boolean;
  local: boolean;
  price_per_100k: {input: number; output: number} | null;
  price_from: 'yours' | 'table' | 'local default' | 'none';
  problem: string;
  ready: boolean;
  providers: {id: string; base_url: string; model: string}[];
}

const PROVIDER_NAMES: Record<string, string> = {
  deepseek: 'DeepSeek (hosted)',
  ollama: 'Ollama (on this computer)',
  fusion: 'Fusion’s own model (on this computer)',
  custom: 'Another OpenAI-compatible server'
};

const TASK_NAMES: Record<Task, string> = {
  names: 'Cleaning up names in the graph',
  labels: 'Labels, kinds and homes',
  qa: 'Questions and answers for datasets',
  rank: 'Ranking and judging at scale'
};

const FROM: Record<string, string> = {
  yours: 'your price',
  table: 'the provider’s list price (an estimate)',
  'local default': 'the default for a local model',
  none: 'no price yet: calls are counted at the fallback price'
};

export function CheapModelSettings() {
  let res = useApi<CheapView>('/api/ai/cheap');
  let c = res.data;
  let [model, setModel] = useState('');
  let [base, setBase] = useState('');
  let [key, setKey] = useState('');
  let [priceIn, setPriceIn] = useState(NaN);
  let [priceOut, setPriceOut] = useState(NaN);
  let [busy, setBusy] = useState<string | null>(null);
  let [test, setTest] = useState<{ok: boolean; text: string} | null>(null);
  useEffect(() => {
    if (c) {
      setModel(c.model);
      setBase(c.base_url);
      setPriceIn(c.price_per_100k?.input ?? NaN);
      setPriceOut(c.price_per_100k?.output ?? NaN);
    }
  }, [c?.model, c?.base_url, c?.price_per_100k?.input, c?.price_per_100k?.output]);
  if (res.error) {
    return <InlineAlert variant="negative"><Heading>Cheap model</Heading><Content>{res.error.message}</Content></InlineAlert>;
  }
  if (!c) {
    return null;
  }
  let save = async (patch: Record<string, unknown>, said = 'Saved') => {
    setBusy('save');
    try {
      await put('/api/ai/cheap', patch);
      ToastQueue.positive(said, {timeout: 2000});
      setTest(null);
      res.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(null);
    }
  };
  let runTest = async () => {
    setBusy('test');
    try {
      let r = await post<{reply: string; model: string; seconds: number}>('/api/ai/cheap/test');
      setTest({ok: true, text: `${r.model || c!.model_used} answered “${r.reply}” in ${r.seconds} s.`});
    } catch (e: any) {
      setTest({ok: false, text: e.message});
    } finally {
      setBusy(null);
    }
  };
  let defaults = c.providers.find(p => p.id === c!.provider);
  let changed = model !== c.model || base !== c.base_url || key !== '';
  let priceChanged = Number.isFinite(priceIn) && Number.isFinite(priceOut)
    && (priceIn !== c.price_per_100k?.input || priceOut !== c.price_per_100k?.output);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12, paddingTop: 16, maxWidth: 640})}>
      <div className={style({display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12, flexWrap: 'wrap'})}>
        <h3 className={style({font: 'title', margin: 0})}>Cheap model</h3>
        {c.on && <Button variant="secondary" size="S" isPending={busy === 'test'} onPress={runTest}>Test it</Button>}
      </div>
      <span className="fu-muted">
        A small, cheap model for bulk work, so the main model above is kept for answers that need it. Hosted (DeepSeek) or on this computer through Ollama: the same requests either way. Every call is counted in Costs and AI spend.
      </span>
      <Switch isSelected={c.on} onChange={v => save({on: v}, v ? 'Cheap model on' : 'Cheap model off')}>Use a cheap model for bulk work</Switch>
      {c.on && (
        <>
          <StatusLight variant={c.ready ? 'positive' : 'notice'}>
            {c.ready ? `${c.model_used} at ${c.base}` : c.problem}
          </StatusLight>
          {test && (
            <InlineAlert variant={test.ok ? 'positive' : 'negative'}>
              <Heading>{test.ok ? 'It works' : 'It doesn’t work yet'}</Heading>
              <Content>{test.text}</Content>
            </InlineAlert>
          )}
          <Picker label="Provider" selectedKey={c.provider} onSelectionChange={k => k !== c!.provider && save({provider: k, model: '', base_url: ''})}>
            {c.providers.map(p => <PickerItem key={p.id} id={p.id}>{PROVIDER_NAMES[p.id] ?? p.id}</PickerItem>)}
          </Picker>
          <form onSubmit={e => { e.preventDefault(); save(key ? {model, base_url: base, api_key: key} : {model, base_url: base}); setKey(''); }}
            className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
            <TextField label="Model" value={model} onChange={setModel} placeholder={defaults?.model || 'the model’s name'}
              description={c.provider === 'ollama' ? 'Any model you pulled with Ollama, such as deepseek-r1:8b or gemma3:4b.' : undefined} />
            {c.provider !== 'fusion' && (
              <TextField label="Server" value={base} onChange={setBase} placeholder={defaults?.base_url || 'https://…/v1'} />
            )}
            {(c.provider === 'deepseek' || c.provider === 'custom') && (
              <TextField label="API key" type="password" value={key} onChange={setKey}
                placeholder={c.has_key ? 'Saved (type to replace it)' : c.provider === 'deepseek' ? 'Or set DEEPSEEK_API_KEY' : 'If the server needs one'} />
            )}
            {changed && <div><Button type="submit" variant="accent" isPending={busy === 'save'}>Save</Button></div>}
          </form>
          <CheckboxGroup label="Use it for" value={c.use_for} onChange={v => save({use_for: v})}>
            {(Object.keys(TASK_NAMES) as Task[]).map(t => <Checkbox key={t} value={t}>{TASK_NAMES[t]}</Checkbox>)}
          </CheckboxGroup>
          <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
            <NumberField label="Price per 100,000 tokens in (USD)" value={priceIn} minValue={0} step={0.001}
              formatOptions={{maximumFractionDigits: 4}} onChange={setPriceIn} />
            <NumberField label="Price per 100,000 tokens out (USD)" value={priceOut} minValue={0} step={0.001}
              formatOptions={{maximumFractionDigits: 4}} onChange={setPriceOut} />
            {priceChanged && <Button variant="secondary" isPending={busy === 'save'} onPress={() => save({price_per_100k: {input: priceIn, output: priceOut}})}>Save price</Button>}
            {c.price_from === 'yours' && !c.local && <Button variant="secondary" onPress={() => save({price_per_100k: null}, 'Using the list price')}>Use the list price</Button>}
          </div>
          <span className="fu-muted">
            {`Counted at ${FROM[c.price_from] ?? c.price_from}.`}
            {c.local ? ' A model on this computer costs power and wear, so it has a small price too; change it to what it costs you.' : ''}
          </span>
        </>
      )}
    </div>
  );
}
