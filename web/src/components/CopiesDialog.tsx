// Copies in a collection: recordings that are the same file (its bytes) or the same sound once decoded (another
// container, other tags). One stays in each group - the one transcribed, edited by hand, then the oldest, or the
// one you pick - and the others are taken out of the collection (left out when its rules bring them in). The
// recordings themselves stay in the catalogue.
import {useEffect, useState} from 'react';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Button} from '@react-spectrum/s2/Button';
import {RadioGroup, Radio} from '@react-spectrum/s2/RadioGroup';
import {ProgressCircle} from '@react-spectrum/s2/ProgressCircle';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get, post} from '../api';
import {date, duration, plural, size} from '../format';

interface Copy {
  id: number;
  name: string;
  dir: string | null;
  dated: number | null;
  duration: number | null;
  size: number | null;
  kind: string | null;
  reused_from: number | null;
  edited: number | null;
}
interface Group {
  why: 'same file' | 'same sound';
  keep: number;
  copies: number[];
  items: Copy[];
}
export interface Copies {
  groups: Group[];
  copies: number;
  recordings: number;
}

function about(c: Copy): string {
  let bits = [date(c.dated), duration(c.duration)];
  if (c.size) {
    bits.push(size(c.size));
  }
  if (c.kind !== 'ok') {
    bits.push(c.kind ? `not transcribed (${c.kind})` : 'not transcribed');
  } else if (c.reused_from) {
    bits.push('transcript taken from a copy');
  }
  if (c.edited) {
    bits.push('edited by hand');
  }
  return bits.filter(Boolean).join(', ');
}

export function CopiesDialog({collection, rules, onDone}: {collection: number; rules: boolean; onDone: () => void}) {
  let [data, setData] = useState<Copies | null>(null);
  let [error, setError] = useState('');
  let [keep, setKeep] = useState<Record<number, number>>({});
  let [busy, setBusy] = useState(false);
  useEffect(() => {
    let ctl = new AbortController();
    get<Copies>(`/api/collections/${collection}/duplicates`, ctl.signal)
      .then(d => {
        setData(d);
        setKeep(Object.fromEntries(d.groups.map((g, i) => [i, g.keep])));
      })
      .catch(e => e?.name !== 'AbortError' && setError(e.message || String(e)));
    return () => ctl.abort();
  }, [collection]);
  let out = data ? data.groups.flatMap((g, i) => g.items.map(x => x.id).filter(x => x !== (keep[i] ?? g.keep))) : [];
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">Copies in this collection</Heading>
          <Content>
            {!data && !error && <ProgressCircle aria-label="Looking for copies" isIndeterminate />}
            {error && <p className={style({font: 'body', color: 'negative'})}>{error}</p>}
            {data && !data.groups.length && (
              <p className={style({font: 'body'})}>No copies among its {plural(data.recordings, 'recording')}: none is the same file or the same sound as another.</p>
            )}
            {data && !!data.groups.length && (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
                <p className={style({font: 'body', margin: 0})}>
                  {plural(data.groups.length, 'recording')} {data.groups.length === 1 ? 'is' : 'are'} here more than once ({plural(data.copies, 'copy', 'copies')}). Pick the one to keep in each; the others {rules ? 'are left out of' : 'are taken out of'} the collection. They stay in the catalogue.
                </p>
                {data.groups.map((g, i) => (
                  <RadioGroup key={i} label={`${g.why === 'same file' ? 'The same file' : 'The same sound'}: ${plural(g.items.length, 'recording')}`}
                    value={String(keep[i] ?? g.keep)} onChange={v => setKeep(k => ({...k, [i]: Number(v)}))} isDisabled={busy}>
                    {g.items.map(x => (
                      <Radio key={x.id} value={String(x.id)}>
                        <span className={style({display: 'flex', flexDirection: 'column'})}>
                          <span className={style({font: 'ui', fontWeight: 'bold', overflowWrap: 'anywhere'})}>{x.name}{x.id === g.keep ? ' (suggested)' : ''}</span>
                          <span className={style({font: 'body-xs', color: 'neutral-subdued', overflowWrap: 'anywhere'})}>{[x.dir, about(x)].filter(Boolean).join('; ')}</span>
                        </span>
                      </Radio>
                    ))}
                  </RadioGroup>
                ))}
              </div>
            )}
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>{data && !data.groups.length ? 'Close' : 'Cancel'}</Button>
            {!!out.length && (
              <Button variant="accent" isPending={busy} onPress={async () => {
                setBusy(true);
                try {
                  await post(`/api/collections/${collection}/items`, {ids: out, action: 'remove'});
                  ToastQueue.positive(`${plural(out.length, 'copy', 'copies')} ${rules ? 'left out' : 'taken out'}`, {timeout: 4000});
                  onDone();
                  close();
                } catch (e: any) {
                  ToastQueue.negative(e.message);
                } finally {
                  setBusy(false);
                }
              }}>{`${rules ? 'Leave out' : 'Take out'} ${plural(out.length, 'copy', 'copies')}`}</Button>
            )}
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
