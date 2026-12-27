// Flow control on the canvas's side panel (ADR-079): how many steps run at once per key, how fast files start the
// workflow (throttle), how many may at all (rate limit), waiting for a quiet moment (debounce), tries again, events
// that start it and events that stop a file's run. Each setting is the flow's own top-level field, in the shape a
// workflow engine's users know; priority rules and anything fancier stay in the JSON.

import {Disclosure, DisclosurePanel, DisclosureTitle} from '@react-spectrum/s2/Disclosure';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextField} from '@react-spectrum/s2/TextField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import type {FlowDef} from './model';

/** What a key groups files by, as the engine reads it. */
export const KEYS: [string, string][] = [
  ['', 'The whole workflow'],
  ['resource', 'Each file'],
  ['folder', 'Folder'],
  ['collection', 'Collection'],
  ['kind', 'Kind of file'],
  ['parent', 'The file it came from'],
  ['origin', 'Where it came from'],
];

type Any = Record<string, any>;

function KeyPicker({value, onChange, readOnly, label = 'Per'}: {value?: string; onChange: (k: string | undefined) => void; readOnly: boolean; label?: string}) {
  let known = KEYS.some(([k]) => k === (value || ''));
  return known ? (
    <Picker label={label} value={value || ''} isDisabled={readOnly} onChange={k => onChange(k ? String(k) : undefined)} styles={style({width: 170})}>
      {KEYS.map(([k, l]) => <PickerItem key={k || 'all'} id={k}>{l}</PickerItem>)}
    </Picker>
  ) : <TextField label={label} value={value || ''} isReadOnly={readOnly} onChange={v => onChange(v || undefined)} styles={style({width: 170})} />;
}

const row = style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'});

/** One flow-control setting with a limit, a period and a key (throttle, rate limit). */
function Windowed({title, doc, value, onChange, readOnly, burst}: {
  title: string; doc: string; value: Any | undefined; onChange: (v: Any | undefined) => void; readOnly: boolean; burst?: boolean;
}) {
  let v = value || {};
  let set = (k: string, x: unknown) => {
    let next: Any = {...v, [k]: x};
    if (x === undefined || (typeof x === 'number' && Number.isNaN(x))) delete next[k];
    onChange(next.limit ? {period: '1m', ...next} : undefined);
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <b>{title}</b>
      <span className="fu-sidedoc">{doc}</span>
      <div className={row}>
        <NumberField label="Files" value={v.limit ?? NaN} minValue={1} maxValue={100000} isReadOnly={readOnly} onChange={x => set('limit', x)} styles={style({width: 100})} />
        <TextField label="Per" value={String(v.period ?? '')} isReadOnly={readOnly || !v.limit} onChange={x => set('period', x || '1m')} description="30s, 5m, 1h, 1d" styles={style({width: 100})} />
        {burst && <NumberField label="Burst" value={v.burst ?? NaN} minValue={0} maxValue={10000} isReadOnly={readOnly || !v.limit} onChange={x => set('burst', x)} styles={style({width: 90})} />}
        <KeyPicker value={v.key} readOnly={readOnly || !v.limit} onChange={k => set('key', k)} label="Counted per" />
      </div>
    </div>
  );
}

/** Words for a flow's flow control, for its card: "2 at once per folder · 10 a minute". */
export function controlWords(f: Any): string[] {
  let out: string[] = [];
  let per = (k?: string) => k ? ` per ${(KEYS.find(([x]) => x === k)?.[1] || k).toLowerCase()}` : '';
  for (let c of f.concurrency || []) out.push(`${c.limit} at once${per(c.key)}`);
  if (f.throttle) out.push(`${f.throttle.limit} start per ${f.throttle.period}${per(f.throttle.key)}`);
  if (f.rate_limit) out.push(`at most ${f.rate_limit.limit} per ${f.rate_limit.period}${per(f.rate_limit.key)}`);
  if (f.debounce) out.push(`waits for ${f.debounce.period} of quiet${per(f.debounce.key)}`);
  if (f.priority?.run?.length) out.push(`${f.priority.run.length} priority rule${f.priority.run.length > 1 ? 's' : ''}`);
  for (let c of f.cancel_on || []) out.push(`stops on ${c.event}`);
  if (f.retries != null) out.push(`${f.retries} tries again`);
  if (f.shadow_of) out.push(`shadow of ${f.shadow_of}`);
  if (f.variant) out.push(`variant of ${f.variant.group} (weight ${f.variant.weight ?? 1})`);
  return out;
}

export function FlowControlPanel({meta, onMeta, readOnly}: {meta: FlowDef; onMeta: (m: FlowDef) => void; readOnly: boolean}) {
  let m = meta as Any;
  let set = (k: string, v: unknown) => {
    let next: Any = {...m, [k]: v};
    if (v === undefined || (Array.isArray(v) && !v.length)) delete next[k];
    onMeta(next as FlowDef);
  };
  let conc: Any = (m.concurrency || [])[0] || {};
  let deb: Any = m.debounce || {};
  let events = (meta.triggers || []).filter(t => t.startsWith('event:')).map(t => t.slice(6));
  let cancel: Any = (m.cancel_on || [])[0] || {};
  let summary = controlWords(m);
  return (
    <Disclosure isQuiet>
      <DisclosureTitle>{`Flow control${summary.length ? `: ${summary.join(' · ')}` : ''}`}</DisclosureTitle>
      <DisclosurePanel>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
            <b>At once</b>
            <span className="fu-sidedoc">Steps running at the same time, across all its runs. Per folder (or collection), each gets its own places, so one busy folder can’t hold up the rest.</span>
            <div className={row}>
              <NumberField label="Steps" value={conc.limit ?? NaN} minValue={1} maxValue={100000} isReadOnly={readOnly} styles={style({width: 100})}
                onChange={x => set('concurrency', Number.isNaN(x) ? [] : [{...conc, limit: x}, ...(m.concurrency || []).slice(1)])} />
              <KeyPicker value={conc.key} readOnly={readOnly || !conc.limit}
                onChange={k => set('concurrency', [{...conc, key: k}, ...(m.concurrency || []).slice(1)].map((c: Any) => { let d: Any = {...c}; if (!d.key) delete d.key; return d; }))} />
            </div>
          </div>
          <Windowed title="Throttle" doc="How many files start it in a while; the rest wait their turn (none is dropped)." burst
            value={m.throttle} readOnly={readOnly} onChange={v => set('throttle', v)} />
          <Windowed title="Rate limit" doc="How many files start it in a while; the rest are skipped."
            value={m.rate_limit} readOnly={readOnly} onChange={v => set('rate_limit', v)} />
          <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
            <b>Debounce</b>
            <span className="fu-sidedoc">Waits until nothing new has come for a while, then runs only the last file (say, once a folder stops changing).</span>
            <div className={row}>
              <TextField label="Quiet for" value={String(deb.period ?? '')} isReadOnly={readOnly} description="30s, 5m"
                onChange={x => set('debounce', x ? {...deb, period: x} : undefined)} styles={style({width: 100})} />
              <TextField label="At most" value={String(deb.timeout ?? '')} isReadOnly={readOnly || !deb.period} description="then runs anyway"
                onChange={x => { let d: Any = {...deb, timeout: x}; if (!x) delete d.timeout; set('debounce', d); }} styles={style({width: 100})} />
              <KeyPicker value={deb.key} readOnly={readOnly || !deb.period}
                onChange={k => { let d: Any = {...deb, key: k}; if (!k) delete d.key; set('debounce', d); }} />
            </div>
          </div>
          <NumberField label="Tries again after a failure" value={m.retries ?? NaN} minValue={0} maxValue={100} isReadOnly={readOnly}
            description="For every step that sets none of its own. Empty: each step’s own (3)."
            onChange={x => set('retries', Number.isNaN(x) ? undefined : x)} styles={style({width: 220})} />
          <TextField label="Starts on events" value={events.join(', ')} isReadOnly={readOnly}
            description="Event names (invoice.paid): the files an event names run through it. Send one with POST /api/events or a webhook."
            onChange={x => {
              let names = x.split(',').map(s => s.trim()).filter(Boolean);
              onMeta({...meta, triggers: [...meta.triggers.filter(t => !t.startsWith('event:')), ...names.map(n => `event:${n}`)]});
            }} />
          <div className={row}>
            <TextField label="Stops a file’s run on the event" value={cancel.event || ''} isReadOnly={readOnly} description="tag.added, review.rejected"
              onChange={x => set('cancel_on', x ? [{...cancel, event: x}, ...(m.cancel_on || []).slice(1)] : (m.cancel_on || []).slice(1))} />
            <TextField label="When its tag is" value={cancel.if?.path === '/tag' ? String(cancel.if.value ?? '') : ''} isReadOnly={readOnly || !cancel.event}
              description="for tag.added (empty: any)"
              onChange={x => {
                let c: Any = {...cancel};
                if (x) c.if = {path: '/tag', cmp: 'eq', value: x}; else delete c.if;
                set('cancel_on', [c, ...(m.cancel_on || []).slice(1)]);
              }} />
          </div>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
            <b>Experiments</b>
            <span className="fu-sidedoc">A shadow runs on the same files as the workflow it names, at the same time, but changes nothing and sends nothing; compare the two under Automate › Compare workflows. Variants in the same group share the files that come in: each file goes to one of them, by weight.</span>
            <div className={row}>
              <TextField label="Shadow of" value={String(m.shadow_of ?? '')} isReadOnly={readOnly || !!m.variant} description="a workflow's id"
                onChange={x => set('shadow_of', x.trim() || undefined)} styles={style({width: 170})} />
              <TextField label="Variant group" value={String(m.variant?.group ?? '')} isReadOnly={readOnly || !!m.shadow_of} description="the same in each variant"
                onChange={x => set('variant', x.trim() ? {weight: 1, ...(m.variant || {}), group: x.trim()} : undefined)} styles={style({width: 170})} />
              <NumberField label="Weight" value={m.variant?.weight ?? NaN} minValue={1} maxValue={1000} isReadOnly={readOnly || !m.variant}
                onChange={x => set('variant', {...m.variant, weight: Number.isNaN(x) ? 1 : x})} styles={style({width: 90})} />
            </div>
            <span className="fu-sidedoc">Scores: give a node one in the JSON ({'"score": {"name": "wer", "from": "wer"}'}), as you give it a retry.</span>
          </div>
          {m.priority?.run?.length ? <span className="fu-sidedoc">{`${m.priority.run.length} priority rule(s), in the JSON.`}</span>
            : <span className="fu-sidedoc">Priority rules (some files first) are written in the JSON: {'"priority": {"run": [{"when": {...}, "add": 300}]}'}.</span>}
        </div>
      </DisclosurePanel>
    </Disclosure>
  );
}
