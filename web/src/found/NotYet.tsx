// "Not confirmed yet" beside a name Fusion picked out by itself (ADR-222), answered where it stands: the same question
// Review asks, about everything that says the name.
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post} from '../api';
import {Btn} from '../ui/fusion';
import {Settled, undo} from './model';
import './found.css';

/** Whether a name in the graph still waits for the person: not theirs, nor somebody whose voice they named. */
export function waits(e: Record<string, any> | null | undefined) {
  return !!e && e.kept === 0 && !e.voice_id && !e.hidden && e.type !== 'Date' && e.origin !== 'yours' && e.origin !== 'metadata';
}

export function NotYet({entity, onDone}: {entity: Record<string, any> | null | undefined; onDone: () => void}) {
  if (!entity || !waits(entity)) {
    return null;
  }
  let oops = (e: unknown) => {
    ToastQueue.negative(e instanceof Error ? e.message : String(e));
  };
  let yes = async () => {
    try {
      let s = await post<Settled>(`/api/questions/name-${entity.id}/answer`, {answer: 'yes', via: 'page'});
      ToastQueue.positive(`Confirmed: ${entity.name}`, {timeout: 6000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => {
        undo(s).then(onDone, oops);
      }});
      onDone();
    } catch (e) {
      oops(e);
    }
  };
  return (
    <span className="fu-notyet">
      Not confirmed yet
      <Btn label={`It's right: ${entity.name}`} onPress={yes}>It’s right</Btn>
    </span>
  );
}
