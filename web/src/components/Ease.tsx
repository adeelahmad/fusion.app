// When this computer is busy with something else, Fusion's background work slows down, then waits, and goes on by
// itself (ADR-185). Here: why, on every page while it waits; a way to go on anyway; and the switch in Settings.
import {useEffect, useReducer} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Switch} from '@react-spectrum/s2/Switch';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Clock from '@react-spectrum/s2/icons/Clock';
import {get, post, put} from '../api';
import {useEvents} from '../events';
import {usePause} from './Pause';

export interface EaseStatus {
  on: boolean;
  /** How far it gives way: half as much at once, one thing at a time, still or stop (it waits). */
  level: 'full' | 'half' | 'one' | 'still' | 'stop';
  held: boolean;
  why: string | null;
  /** The reason, and what Fusion does about it, a sentence each. */
  text: string;
  does: string;
  since: number | null;
  /** Minutes left of going on anyway. */
  going_on: number | null;
}

// one copy for every place that shows it, kept fresh by the event stream
let now: EaseStatus | null = null;
let asked = false;
const listeners = new Set<() => void>();
function set(s: EaseStatus) {
  now = s;
  listeners.forEach(f => f());
}

export function useEase(): EaseStatus | null {
  let [, again] = useReducer((x: number) => x + 1, 0);
  useEffect(() => {
    listeners.add(again);
    if (!asked) {
      asked = true;
      get<EaseStatus>('/api/ease').then(set, () => {
        asked = false;
      });
    }
    return () => {
      listeners.delete(again);
    };
  }, []);
  useEvents(ev => {
    if (ev?.type === 'ease' && ev.ease) {
      set(ev.ease);
    }
  });
  return now;
}

async function tell(call: Promise<EaseStatus>, said: string) {
  try {
    set(await call);
    ToastQueue.positive(said, {timeout: 5000});
  } catch (e: any) {
    ToastQueue.negative(e?.message || String(e));
  }
}

const goOn = (minutes: number) => tell(post<EaseStatus>('/api/ease/go-on', {minutes}),
  minutes ? 'Working at full speed for an hour.' : 'Fusion slows down again when this computer is busy.');

/** Too hot, or the battery or memory nearly gone: going on anyway isn't offered. */
const canGoOn = (s: EaseStatus) => s.level !== 'full' && s.level !== 'stop' && s.why !== 'recording' && s.why !== 'answering';

/** Across the top of every page while background work waits for the computer (not while it's paused by hand). */
export function EaseBanner() {
  let s = useEase();
  let {data} = usePause();
  if (!s?.held || data?.here.paused.paused) {
    return null;
  }
  return (
    <div role="status" className={style({display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap', paddingX: 24, paddingY: 8,
      backgroundColor: 'informative-subtle', font: 'body-sm'})}>
      <Clock />
      <span className={style({flexGrow: 1, flexShrink: 1, flexBasis: 240, minWidth: 0})}><strong>Waiting for this computer: </strong>{s.text} {s.does}</span>
      {canGoOn(s) && <Button variant="secondary" size="S" onPress={() => goOn(60)}>Go on anyway</Button>}
    </div>
  );
}

export const EASE_ID = 'busy';

/** Settings › Speed and memory: the switch, and what it's doing now. */
export function EaseCard() {
  let s = useEase();
  if (!s) {
    return null;
  }
  let state = !s.on ? 'Off: Fusion works at full speed however busy this computer is.'
    : s.level !== 'full' ? `${s.text} ${s.does}`
      : s.going_on ? `Working at full speed for ${s.going_on} more ${s.going_on === 1 ? 'minute' : 'minutes'}, as you asked.`
        : 'Working at full speed.';
  return (
    <section id={EASE_ID} className="fu-section" data-attn="medium" aria-label="When this computer is busy" style={{gap: 12, scrollMarginTop: 80}}>
      <h2 className={style({font: 'heading', margin: 0})}>When this computer is busy</h2>
      <Switch isSelected={s.on} onChange={on => tell(put<EaseStatus>('/api/ease', {on}),
        on ? 'Fusion slows down when this computer is busy.' : 'Fusion no longer slows down by itself.')}>
        Slow down and wait by itself
      </Switch>
      <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
        When other programs need the processor, the graphics or the memory, or this computer is hot or on battery, Fusion does less at once in
        the background, then waits, and goes on once things are calm. What you start yourself goes on, and so do recordings. Backups go on
        slowly. On a computer that’s busy all day, the work gets 15 minutes every 2 hours.
      </span>
      <div className={style({display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap', font: 'body-sm'})}>
        <span role="status"><strong>Now: </strong>{state}</span>
        {s.on && canGoOn(s) && <Button variant="secondary" size="S" onPress={() => goOn(60)}>Go on anyway for an hour</Button>}
        {s.on && s.going_on ? <Button variant="secondary" size="S" onPress={() => goOn(0)}>Slow down again</Button> : null}
      </div>
    </section>
  );
}
