// Picking your own requests to teach Ask's model with (ADR-183): the things you asked Fusion to do and what it did,
// newest first. What you pick goes in the dataset "Requests to Ask", where each can be put right or dropped.
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {useState} from 'react';
import {post, useApi} from '../api';
import {dateTime, plural} from '../format';

type Request = {run: string; asked: string; at: number; picked: boolean; calls: {name: string; about: string | null; args: Record<string, unknown>}[]};
type Teachable = {requests: Request[]; others: number; picked: number; dataset: string};

const said = (v: unknown) => (Array.isArray(v) ? v.join(', ') : typeof v === 'object' && v ? JSON.stringify(v) : String(v));

function does(c: Request['calls'][number]) {
  let parts = Object.entries(c.args).map(([k, v]) => `${k}: ${said(v)}`);
  let about = (c.about ?? c.name).replace(/\.$/, '');
  return parts.length ? `${about} (${parts.join('; ')})` : about;
}

/** The dialog (render inside a DialogTrigger). */
export function TeachAskDialog({onDone}: {onDone: () => void}) {
  let all = useApi<Teachable>('/api/ask/teach');
  let [picked, setPicked] = useState<string[]>([]);
  let [busy, setBusy] = useState(false);
  let left = all.data?.requests.filter(r => !r.picked) ?? [];
  let there = all.data?.picked ?? 0;
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">Teach the model with your requests</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              <span className={style({font: 'body-sm'})}>
                Tick the requests the AI got right in Chats. Its model learns to do the same with others like them. The teaching happens on this computer. Other ways to ask the same thing may be written by the AI in Settings › Models.
              </span>
              {all.loading && !all.data && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Looking through your conversations…</span>}
              {all.error && <span role="alert" className={style({font: 'body-sm', color: 'negative'})}>{all.error.message}</span>}
              {all.data && left.length === 0 && (
                <span className={style({font: 'body-sm'})}>
                  {there ? 'Every request that can teach it is picked already.' : 'Nothing to pick yet. Ask Fusion to do something, such as “tag recording 4 with work”, and it shows here.'}
                </span>
              )}
              {left.length > 0 && (
                <div role="group" aria-label="Your requests" className={style({display: 'flex', flexDirection: 'column', gap: 12, maxHeight: 400, overflowY: 'auto', padding: 4})}>
                  {left.map(r => (
                    <div key={r.run} className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
                      <Checkbox isSelected={picked.includes(r.run)}
                        onChange={on => setPicked(on ? [...picked, r.run] : picked.filter(x => x !== r.run))}>
                        {r.asked}
                      </Checkbox>
                      <span className={style({font: 'body-xs', color: 'neutral-subdued', paddingStart: 24})}>
                        {`${r.calls.map(does).join(', then ')} · ${dateTime(r.at)}`}
                      </span>
                    </div>
                  ))}
                </div>
              )}
              {!!all.data?.others && (
                <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                  {`${plural(all.data.others, 'request')} answered by an online AI ${all.data.others === 1 ? 'isn’t' : 'aren’t'} listed, because its terms may not allow teaching another model with ${all.data.others === 1 ? 'it' : 'them'}.`}
                </span>
              )}
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={picked.length === 0} isPending={busy} onPress={async () => {
              setBusy(true);
              try {
                let r = await post<{added: number}>('/api/ask/teach', {runs: picked});
                ToastQueue.positive(`${plural(r.added, 'request')} added`, {timeout: 8000});
                onDone();
                close();
              } catch (e: any) {
                ToastQueue.negative(e.message, {timeout: 10000});
              } finally {
                setBusy(false);
              }
            }}>{picked.length ? `Teach with ${plural(picked.length, 'request')}` : 'Teach with these'}</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
