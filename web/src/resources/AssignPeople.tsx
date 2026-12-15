// Who a document or an email is about (ADR-122): one or more people, picked from those Fusion knows or typed as a
// new name. Each person's page then lists it under Resources. `onAssign` lets the Inbox take a held-back email in
// first; by default the people are saved on the resource itself.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {Tag, TagGroup} from '@react-spectrum/s2/TagGroup';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {put, useApi} from '../api';
import {navigate} from '../router';

interface Person {voice_id: number; name: string; relation: string; by: string}

export function AssignPeople({target, onAssign, hint}: {
  target: string | null;
  onAssign?: (people: string[]) => Promise<void>;
  hint?: string;
}) {
  let res = useApi<{people: Person[]}>(target ? `/api/resources/${target}/people` : null);
  let voices = useApi<{voices: {name: string; auto: number}[]}>('/api/voices');
  let [typed, setTyped] = useState('');
  let [busy, setBusy] = useState(false);
  let names = (res.data?.people || []).map(p => p.name);
  let known = (voices.data?.voices || []).filter(v => !v.auto).map(v => v.name)
    .filter(n => !names.includes(n));
  let save = async (next: string[], said: string) => {
    setBusy(true);
    try {
      if (onAssign) {
        await onAssign(next);
      } else if (target) {
        await put(`/api/resources/${target}/people`, {people: next});
      }
      ToastQueue.positive(said, {timeout: 4000});
      res.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let add = (name: string) => {
    let n = name.trim();
    if (!n || names.includes(n)) {
      return;
    }
    setTyped('');
    save([...names, n], `Assigned to ${n}: it’s under Resources on their page`);
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      {names.length > 0 ? (
        <TagGroup label="About these people" onRemove={keys => save(names.filter(n => !keys.has(n)), 'Taken off')}
          onAction={k => navigate(`/people/${encodeURIComponent(String(k))}`)}>
          {names.map(n => <Tag key={n} id={n}>{n}</Tag>)}
        </TagGroup>
      ) : (
        <Text>{hint || 'Not assigned to anyone yet.'}</Text>
      )}
      <form className={style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'})}
        onSubmit={e => { e.preventDefault(); add(typed); }}>
        <ComboBox label="Assign to a person" allowsCustomValue inputValue={typed} onInputChange={setTyped}
          onSelectionChange={k => k != null && add(String(k))} styles={style({width: 260})}
          description="Pick someone, or type a new name and press Assign.">
          {known.map(n => <ComboBoxItem key={n} id={n}>{n}</ComboBoxItem>)}
        </ComboBox>
        <Button type="submit" variant="secondary" isDisabled={!typed.trim() || busy} isPending={busy}>Assign</Button>
      </form>
    </div>
  );
}
