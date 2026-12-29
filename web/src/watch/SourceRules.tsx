// A source's own rules (ADR-060): which kinds of file it takes, and which flows run on them. Nothing set: what it
// took and ran before (recordings, every flow on). The same options `fusion sources` and PATCH /api/watch/{id} set.
import {Checkbox, CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {Switch} from '@react-spectrum/s2/Switch';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useApi} from '../api';
import {flowName, FlowSummary} from '../flows/model';
import {Pills} from '../ui/fusion';

export const KINDS: [string, string][] = [
  ['audio', 'Audio'], ['video', 'Video'], ['image', 'Pictures'], ['document', 'Documents'], ['email', 'Email files'],
  ['webpage', 'Web pages'], ['archive', 'Archives'], ['other', 'Anything else']
];

export interface SourceRulesValue {
  /** empty: recordings, as before */
  kinds: string[];
  /** flow id: false keeps it off this source's files */
  flows: Record<string, boolean>;
}

/** Flows that start by themselves (as files come in): the ones a source can keep off. */
export function automatic(f: FlowSummary): boolean {
  return f.enabled !== false && (f.triggers || []).some(t => t !== 'manual' && !t.startsWith('schedule'));
}

export function SourceRules({value, onChange}: {value: SourceRulesValue; onChange: (v: SourceRulesValue) => void}) {
  let list = useApi<{flows: FlowSummary[]}>('/api/flows');
  let flows = (list.data?.flows || []).filter(f => automatic(f) && f.id !== 'transcription');
  let some = value.kinds.length > 0;
  let on = (id: string) => value.flows[id] !== false;
  let setFlow = (id: string, yes: boolean) => {
    let next = {...value.flows};
    if (yes) {
      delete next[id];
    } else {
      next[id] = false;
    }
    onChange({...value, flows: next});
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <Pills label="Files it takes" value={some ? 'some' : 'recordings'}
        onChange={v => onChange({...value, kinds: v === 'some' ? ['audio', 'video'] : []})}
        options={[['recordings', 'Recordings (audio and video)'], ['some', 'Only these kinds']]} />
      {some && (
        <CheckboxGroup label="Kinds" orientation="horizontal" value={value.kinds} onChange={k => onChange({...value, kinds: k})}>
          {KINDS.map(([id, label]) => <Checkbox key={id} value={id}>{label}</Checkbox>)}
        </CheckboxGroup>
      )}
      <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
        <Switch isSelected={on('transcription')} onChange={yes => setFlow('transcription', yes)}>Transcribe its recordings</Switch>
        {!on('transcription') && (
          <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
            They're catalogued without a transcript, so the flows below still see them.
          </span>
        )}
        {flows.map(f => (
          <Switch key={f.id} isSelected={on(f.id)} onChange={yes => setFlow(f.id, yes)}>{`Run "${flowName(f)}"`}</Switch>
        ))}
      </div>
      <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
        Other kinds than recordings are taken in as they come. From a storage remote such as Google Drive, documents, web pages and email files are copied here first (a Google Doc as a Word file); pictures and archives aren’t taken from there yet.
        Flows you run by hand still run on everything.
      </span>
    </div>
  );
}

/** The value as folder options (unset ones left out, so a folder without rules stays as it was). */
export function rulesOptions(v: SourceRulesValue): {kinds?: string[]; flows?: Record<string, boolean>} {
  return {
    kinds: v.kinds.length ? v.kinds : undefined,
    flows: Object.keys(v.flows).length ? v.flows : undefined
  };
}
