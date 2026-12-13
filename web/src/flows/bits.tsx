// Small pieces the flow pages share: a run's state as a pill, its progress as a bar, how long it took, and the note
// shown when the engine isn't running.
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {duration} from '../format';
import {Counts, itemState, itemTone, runState, runTone, tally} from './model';

export function RunPill({state}: {state: string}) {
  return <span className="fu-status" data-tone={runTone(state) || undefined}>{runState(state)}</span>;
}

/** An item's state; `waitingFor`: a blocked item whose server isn't answering, shown as waiting (not a problem). */
export function ItemPill({state, waitingFor}: {state: string; waitingFor?: boolean}) {
  if (waitingFor) {
    return <span className="fu-status" data-tone="info">Waiting for its server</span>;
  }
  return <span className="fu-status" data-tone={itemTone(state) || undefined}>{itemState(state)}</span>;
}

const ORDER: [string, string][] = [
  ['done', 'var(--fu-good)'], ['cached', 'color-mix(in srgb, var(--fu-good) 55%, var(--fu-surface))'], ['skipped', 'var(--fu-ink-3)'],
  ['running', 'var(--fu-accent)'], ['sharded', 'var(--fu-accent)'], ['waiting', 'var(--fu-warn)'], ['retry', 'var(--fu-warn)'],
  ['blocked', 'var(--fu-warn)'], ['failed', 'var(--fu-negative)'], ['cancelled', 'var(--fu-ink-3)']
];

/** A run's items as one bar (finished first), with the words for it. */
export function RunMeter({counts, compact}: {counts: Counts | null | undefined; compact?: boolean}) {
  let t = tally(counts);
  if (!t.total) {
    return <span className="fu-muted">No items yet</span>;
  }
  let said = `${t.finished.toLocaleString()} of ${t.total.toLocaleString()} done`
    + ((t.states.failed || 0) ? ` · ${t.states.failed.toLocaleString()} failed` : '')
    + ((t.states.waiting || 0) ? ` · ${t.states.waiting.toLocaleString()} waiting for you` : '');
  return (
    <div style={{display: 'flex', flexDirection: 'column', gap: compact ? 4 : 8, minWidth: 0}}>
      <div className="fu-runbar" role="img" aria-label={said} style={compact ? {height: 8} : undefined}>
        {ORDER.filter(([k]) => (t.states[k] || 0) > 0).map(([k, c]) => <span key={k} style={{flex: t.states[k], background: c}} title={`${itemState(k)}: ${t.states[k]}`} />)}
        {t.total > t.finished && <span style={{flex: Math.max(0, t.total - ORDER.reduce((s, [k]) => s + (t.states[k] || 0), 0)), background: 'transparent'}} />}
      </div>
      <span className="fu-muted" style={{fontSize: compact ? '.875rem' : '.9375rem'}}>{said}</span>
    </div>
  );
}

export function took(started: number | null | undefined, finished: number | null | undefined): string {
  if (!started) {
    return '';
  }
  let s = (finished || Date.now() / 1000) - started;
  return s < 1 ? 'under a second' : duration(s);
}

export function EngineOff({detail}: {detail?: string}) {
  return (
    <InlineAlert variant="notice">
      <Heading>The flow engine isn’t running here</Heading>
      <Content>
        {detail || 'flows.json turns it off, or another Fusion uses this home’s flows.db. Turn it on in Engine settings, then restart Fusion.'}
      </Content>
    </InlineAlert>
  );
}
