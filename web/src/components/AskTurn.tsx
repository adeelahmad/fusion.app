// Under a question and its answer (ADR-210): change the question or ask it again, go between the versions there are of
// it, and mark the answer good or not. Nothing asked or answered is lost: what gives way is kept as a version.
import {createContext, useContext, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post} from '../api';

export interface Mark {good: boolean; note: string}
export interface Versions {
  /** For a question that has others: which it is (`n`, 0 the first), each version's id in order, null the one shown. */
  versions: {n: number; shown: number; of: (number | null)[]}[];
  ratings: Record<string, Mark>;
}

/** What the tools need to know of the conversation. A context, because the thread keeps each message as it was first
 *  drawn: only what a message itself reads from here follows the versions, the marks and whether a question runs. */
export interface Turns {
  data?: Versions;
  busy: boolean;
  /** Which question of the conversation a message is, 0 the first (undefined: none). */
  numberOf: (id: string) => number | undefined;
  /** The question a message answers. */
  asked: (id: string) => {id: string; text: string} | undefined;
  ask: (question: string, instead?: number) => void;
  show: (version: number) => void;
  marked: () => void;
}
export const TurnsContext = createContext<Turns | null>(null);

const row = style({display: 'flex', gap: 4, alignItems: 'center', flexWrap: 'wrap'});
const small = style({font: 'ui-xs', color: 'neutral-subdued'});

export function QuestionTools({id, text}: {id: string; text: string}) {
  let turns = useContext(TurnsContext);
  let [draft, setDraft] = useState<string | null>(null);
  let n = turns?.numberOf(id);
  if (!turns || n === undefined) {
    return null;
  }
  let {busy, ask, show} = turns;
  let version = turns.data?.versions.find(v => v.n === n);
  if (draft !== null) {
    let send = () => {
      if (draft!.trim() && !busy) {
        ask(draft!.trim(), n);
        setDraft(null);
      }
    };
    return (
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8, width: 'full'})}>
        <TextArea aria-label="Your question" value={draft} onChange={setDraft} autoFocus styles={style({width: 'full'})} onKeyDown={e => {
          if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            send();
          } else if (e.key === 'Escape') {
            setDraft(null);
          } else {
            e.continuePropagation();
          }
        }} />
        <div className={row}>
          <Button size="S" variant="accent" onPress={send} isDisabled={busy || !draft.trim()}>Ask</Button>
          <Button size="S" variant="secondary" onPress={() => setDraft(null)}>Cancel</Button>
          <span className={small}>What’s here from this question on is kept as another version.</span>
        </div>
      </div>
    );
  }
  let to = (by: number) => version && version.of[version.shown + by];
  return (
    <div className={row}>
      {version && (
        <>
          <ActionButton size="XS" isQuiet aria-label="The version before" isDisabled={busy || to(-1) == null} onPress={() => show(to(-1)!)}><Text>‹</Text></ActionButton>
          <span className={small}>{`${version.shown + 1} of ${version.of.length}`}</span>
          <ActionButton size="XS" isQuiet aria-label="The version after" isDisabled={busy || to(1) == null} onPress={() => show(to(1)!)}><Text>›</Text></ActionButton>
        </>
      )}
      <ActionButton size="XS" isQuiet isDisabled={busy} onPress={() => setDraft(text)}><Text>Edit</Text></ActionButton>
    </div>
  );
}

export function AnswerTools({id, run}: {id: string; run?: string}) {
  let turns = useContext(TurnsContext);
  if (!turns) {
    return null;
  }
  let mark = run ? turns.data?.ratings[run] : undefined;
  let q = turns.asked(id);
  let set = async (good: boolean) => {
    try {
      await post(`/api/ask/runs/${encodeURIComponent(run!)}/rating`, {good: mark?.good === good ? null : good});
      turns.marked();
    } catch (e: any) {
      ToastQueue.negative(e.message || String(e));
    }
  };
  let press = (good: boolean, label: string) => (
    <ActionButton size="XS" isQuiet aria-pressed={mark?.good === good} onPress={() => void set(good)}><Text>{mark?.good === good ? `${label} ✓` : label}</Text></ActionButton>
  );
  return (
    <div className={row}>
      <ActionButton size="XS" isQuiet isDisabled={turns.busy || !q} onPress={() => q && turns.ask(q.text, turns.numberOf(q.id))}><Text>Ask again</Text></ActionButton>
      {run && press(true, 'Good answer')}
      {run && press(false, 'Not good')}
    </div>
  );
}
