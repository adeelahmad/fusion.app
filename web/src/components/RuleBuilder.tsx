// Collection rules: written as text (transcript has budget and voice = John) or built condition by condition
// over any field - what was said, the recording, your fields - with AND / OR, regex and words; previewed live.
import {useEffect, useMemo, useRef, useState} from 'react';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {TextField} from '@react-spectrum/s2/TextField';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Text} from '@react-spectrum/s2/Text';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {Link} from '@react-spectrum/s2/Link';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import Delete from '@react-spectrum/s2/icons/Delete';
import {post, useApi} from '../api';
import {clock, date, hours, plural, stem} from '../format';

interface FieldInfo {
  name: string;
  label: string;
  type: string;
  group: string;
  help: string;
  line: boolean;
  unit: string;
  ops: {op: string; label: string; value: string | null}[];
  values: string[];
}

interface Cond {
  field: string;
  op: string;
  value?: any;
}

interface Preview {
  rules?: any;
  text?: string;
  count?: number;
  seconds?: number;
  results?: {id: number; name: string; dated: number; duration: number; lines?: {idx: number; t0: number; speaker: string; text: string}[]}[];
  error?: string;
  where?: string;
  at?: number;
}

function flat(rules: any): {mode: 'all' | 'any'; conds: Cond[]} | null {
  if (!rules) {
    return {mode: 'all', conds: []};
  }
  if (rules.field) {
    return {mode: 'all', conds: [rules]};
  }
  let key: 'all' | 'any' | null = rules.all ? 'all' : rules.any ? 'any' : null;
  if (!key) {
    return null;
  }
  let items = rules[key] as any[];
  if (items.every(x => x && x.field)) {
    return {mode: key, conds: items};
  }
  return null;
}

export function RuleBuilder({text, onChange}: {text: string; onChange: (text: string, rules: any) => void}) {
  let fields = useApi<{fields: FieldInfo[]}>('/api/rules/fields');
  let [mode, setMode] = useState<'text' | 'build'>('build');
  let [value, setValue] = useState(text);
  let [preview, setPreview] = useState<Preview | null>(null);
  let timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  let byName = useMemo(() => new Map((fields.data?.fields || []).map(f => [f.name, f])), [fields.data]);
  // The conditions as you're building them: kept here, so one that isn't finished yet (a value still to type)
  // or a preview that fails doesn't make the others disappear.
  let [draft, setDraft] = useState<{mode: 'all' | 'any'; conds: Cond[]} | null>(null);
  let [lastGood, setLastGood] = useState<any>(undefined);
  let built = draft ?? flat(preview?.rules !== undefined ? preview.rules : lastGood);
  useEffect(() => setValue(text), [text]);
  let needsValue = (c: Cond) => !!byName.get(c.field)?.ops.find(o => o.op === c.op)?.value;
  let unfinished = (c: Cond) => needsValue(c) && (c.value == null || c.value === '' || (Array.isArray(c.value) && !c.value.length));

  let check = (next: {text?: string; rules?: any}) => {
    if (timer.current) {
      clearTimeout(timer.current);
    }
    timer.current = setTimeout(async () => {
      try {
        let p = await post<Preview>('/api/rules/preview', {...next, limit: 6});
        setPreview(p);
        if (!p.error) {
          setLastGood(p.rules ?? null);
          if (next.rules !== undefined) {
            setValue(p.text || '');
          } else {
            setDraft(null);  // written as text: the builder shows what it reads as
          }
          onChange(p.text || '', p.rules);
        }
      } catch (e: any) {
        setPreview({error: e.message});
      }
    }, 350);
  };
  useEffect(() => {
    check({text: value});
  }, []);

  let setConds = (m: 'all' | 'any', conds: Cond[]) => {
    setDraft({mode: m, conds});
    let ready = conds.filter(c => !unfinished(c));  // one still missing its value isn't used until it has one
    let rules = ready.length === 0 ? null : ready.length === 1 ? ready[0] : {[m]: ready};
    if (rules) {
      check({rules});
    } else {
      setValue('');
      setPreview(null);
      setLastGood(null);
      onChange('', null);
    }
  };

  let groups = useMemo(() => {
    let g = new Map<string, FieldInfo[]>();
    for (let f of fields.data?.fields || []) {
      g.set(f.group, [...(g.get(f.group) || []), f]);
    }
    return g;
  }, [fields.data]);

  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <SegmentedControl aria-label="How to write the rules" selectedKey={mode} onSelectionChange={k => setMode(k as any)}>
        <SegmentedControlItem id="build">Build</SegmentedControlItem>
        <SegmentedControlItem id="text">Write</SegmentedControlItem>
      </SegmentedControl>
      {mode === 'text' || !built ? (
        <>
          {!built && mode === 'build' && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>These rules have groups inside groups: edit them as text.</span>}
          <TextArea
            label="Rules"
            value={value}
            onChange={v => {
              setValue(v);
              check({text: v});
            }}
            styles={style({width: 'full'})}
            description="transcript has budget or invoice · transcript ~ /deposit|invoice/ · voice = John and duration > 10m · field.venue contains London · date within 90d · not folder contains Archive · line(speaker = John and transcript has payment)" />
        </>
      ) : (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
          {built.conds.length > 1 && (
            <SegmentedControl aria-label="Match" selectedKey={built.mode} onSelectionChange={k => setConds(k as any, built!.conds)}>
              <SegmentedControlItem id="all">All of these (AND)</SegmentedControlItem>
              <SegmentedControlItem id="any">Any of these (OR)</SegmentedControlItem>
            </SegmentedControl>
          )}
          {built.conds.map((c, i) => {
            let f = byName.get(c.field);
            let op = f?.ops.find(o => o.op === c.op);
            let update = (patch: Partial<Cond>) => {
              let next = [...built!.conds];
              next[i] = {...c, ...patch};
              setConds(built!.mode, next);
            };
            return (
              <div key={i} className={style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'})}>
                <Picker label={i === 0 ? 'Field' : undefined} aria-label="Field" value={c.field} styles={style({width: 220})}
                  onChange={k => {
                    let nf = byName.get(String(k));
                    update({field: String(k), op: nf?.ops[0]?.op || 'contains', value: ''});
                  }}>
                  {[...groups.entries()].map(([g, fs]) => fs.map(x => <PickerItem key={x.name} id={x.name} textValue={x.label}>{`${x.label}${g === 'What was said' ? '' : ''}`}</PickerItem>)).flat()}
                </Picker>
                <Picker label={i === 0 ? 'Test' : undefined} aria-label="Test" value={c.op} styles={style({width: 190})} onChange={k => update({op: String(k)})}>
                  {(f?.ops || []).map(o => <PickerItem key={o.op} id={o.op}>{o.label}</PickerItem>)}
                </Picker>
                {op?.value && (
                  f?.values?.length && ['text', 'list'].includes(op.value) ? (
                    <ComboBox label={i === 0 ? 'Value' : undefined} aria-label="Value" allowsCustomValue inputValue={String(c.value ?? '')}
                      onInputChange={v => update({value: v})} styles={style({width: 240})}>
                      {f.values.map(v => <ComboBoxItem key={v} id={v}>{v}</ComboBoxItem>)}
                    </ComboBox>
                  ) : (
                    <TextField label={i === 0 ? 'Value' : undefined} aria-label="Value" value={Array.isArray(c.value) ? c.value.join(', ') : String(c.value ?? '')}
                      onChange={v => update({value: v})} styles={style({width: 240})}
                      description={op.value === 'pattern' ? 'a regular expression' : op.value === 'age' ? 'such as 30d or 6mo' : f?.unit ? `in ${f.unit} (or 10m, 1h)` : undefined} />
                  )
                )}
                <ActionButton isQuiet aria-label="Remove this condition" onPress={() => setConds(built!.mode, built!.conds.filter((_, j) => j !== i))}><Delete /></ActionButton>
              </div>
            );
          })}
          <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
            <ActionButton onPress={() => setConds(built!.mode, [...built!.conds, {field: 'transcript', op: 'has', value: ''}])}>
              <Add /><Text>Add a condition</Text>
            </ActionButton>
            {built.conds.some(unfinished) && (
              <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>A condition without its value isn't used until you give it one.</span>
            )}
          </div>
        </div>
      )}
      {preview?.error ? (
        <InlineAlert variant="negative">
          <Heading>The rules don't read right</Heading>
          <Content>{preview.error}{preview.where ? ` (at “${preview.where}”)` : ''}</Content>
        </InlineAlert>
      ) : preview && preview.count != null && (value.trim() || built?.conds.length) ? (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8, backgroundColor: 'gray-50', borderRadius: 'lg', padding: 12})}>
          <span className={style({font: 'heading-sm'})}>{plural(preview.count, 'recording')} match, {hours(preview.seconds)}</span>
          {(preview.results || []).map(r => (
            <div key={r.id} className={style({display: 'flex', flexDirection: 'column', gap: 2, font: 'body-sm'})}>
              <Link href={`/file/${r.id}`} isQuiet>{stem(r.name)}</Link>
              <span className={style({color: 'neutral-subdued'})}>{date(r.dated)}</span>
              {(r.lines || []).slice(0, 2).map(l => (
                <span key={l.idx} className={style({color: 'neutral-subdued'})}>[{clock(l.t0)}] {l.speaker ? l.speaker + ': ' : ''}{l.text}</span>
              ))}
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}
