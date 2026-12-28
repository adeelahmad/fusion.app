// What a conversation changed, with Undo on each and one Undo for all: the corrections its AI made in transcripts
// and the graph, and what the assistant did with Fusion's actions.
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {useState} from 'react';
import {post} from '../api';
import {ago, plural} from '../format';

export interface ChatChange {
  id: string;
  at: number;
  tool: string;
  label: string;
  detail: string;
  can_undo: boolean;
  undone: boolean;
}

interface Undone {
  undone: number;
  failed: {id: string; label: string; why: string}[];
  changes: ChatChange[];
}

export const undoChange = (chat: number, id: string) =>
  post<Undone>(`/api/ask/chats/${chat}/changes/${encodeURIComponent(id)}/undo`, {});

/** The Changes dialog (render inside a DialogContainer). */
export function ChatChangesDialog({chat, changes, onChanged}: {chat: number; changes: ChatChange[]; onChanged: () => void}) {
  let [list, setList] = useState(changes);
  let [busy, setBusy] = useState('');
  let open = list.filter(c => c.can_undo);
  let undo = async (id: string) => {
    setBusy(id);
    try {
      let r = await undoChange(chat, id);
      setList(r.changes);
      if (r.failed.length) {
        ToastQueue.negative(`${plural(r.failed.length, 'change')} couldn’t be undone. ${r.failed[0].label}: ${r.failed[0].why}`, {timeout: 10000});
      } else {
        ToastQueue.positive(id === 'all' ? `${plural(r.undone, 'change')} undone.` : 'Undone.', {timeout: 4000});
      }
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(`Not undone: ${e.message}`, {timeout: 8000});
    }
    setBusy('');
  };
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">Changes in this conversation</Heading>
          <Content>
            <ul className={style({margin: 0, padding: 0, display: 'flex', flexDirection: 'column'})} style={{listStyle: 'none'}} aria-label="Changes, newest first">
              {[...list].reverse().map(c => (
                <li key={c.id} className={style({display: 'flex', gap: 12, alignItems: 'start', paddingY: 12, borderWidth: 0, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'})}>
                  <div className={style({flexGrow: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: 4})}>
                    <span className={style({font: 'ui'})}>{c.label}</span>
                    {c.detail && <span className={style({font: 'body-sm', color: 'neutral-subdued'})} style={{whiteSpace: 'pre-wrap', overflowWrap: 'anywhere'}}>{c.detail}</span>}
                    <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{ago(c.at)}</span>
                  </div>
                  {c.can_undo
                    ? <Button size="S" variant="secondary" isPending={busy === c.id} isDisabled={!!busy && busy !== c.id} aria-label={`Undo: ${c.label}`} onPress={() => undo(c.id)}>Undo</Button>
                    : <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>{c.undone ? 'Undone' : 'Can’t be undone here'}</span>}
                </li>
              ))}
            </ul>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Close</Button>
            <Button variant="accent" isPending={busy === 'all'} isDisabled={!open.length || (!!busy && busy !== 'all')} onPress={() => undo('all')}>
              {open.length > 1 ? `Undo all ${open.length}` : 'Undo all'}
            </Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
