// Put files of any kind in a collection, one you have or a new one.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Form} from '@react-spectrum/s2/Form';
import {Heading} from '@react-spectrum/s2/Heading';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {collectionsChanged} from '../App';
import {Collection, post, useApi} from '../api';
import {ErrorNote} from '../components/Page';
import {plural} from '../format';
import {navigate} from '../router';

export function AddTo({refs, title, not, onDone}: {refs: () => Promise<string[]>; title: string; /** The collection they're in already. */ not?: number; onDone?: () => void}) {
  let cols = useApi<Collection[]>('/api/collections');
  let rows = (cols.data || []).filter(c => c.id !== not);
  let [mode, setMode] = useState<'old' | 'new'>('old');
  let [cid, setCid] = useState<number | null>(null);
  let [name, setName] = useState('');
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  let how = rows.length ? mode : 'new';
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Add to a collection</Heading>
          <Content>
            <p style={{marginTop: 0}}>{title}</p>
            <Form onSubmit={e => e.preventDefault()}>
              {rows.length > 0 && (
                <SegmentedControl aria-label="Which collection" selectedKey={mode} onSelectionChange={k => setMode(k as 'old' | 'new')}>
                  <SegmentedControlItem id="old">A collection you have</SegmentedControlItem>
                  <SegmentedControlItem id="new">A new collection</SegmentedControlItem>
                </SegmentedControl>
              )}
              {how === 'old' ? (
                <Picker label="Collection" items={rows} value={cid} onChange={k => setCid(k as number)} placeholder="Choose one">
                  {c => <PickerItem id={c.id} textValue={c.name}>{c.name}</PickerItem>}
                </Picker>
              ) : <TextField label="Name" value={name} onChange={setName} isRequired autoFocus />}
            </Form>
            <ErrorNote error={error} />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={how === 'old' ? cid == null : !name.trim()} onPress={async () => {
              setBusy(true);
              setError('');
              try {
                let list = await refs();
                let id = how === 'old' ? cid! : (await post('/api/collections', {name: name.trim()})).id;
                await post(`/api/collections/${id}/things`, {action: 'add', refs: list});
                ToastQueue.positive(`Added ${plural(list.length, 'thing')} to ${how === 'old' ? rows.find(c => c.id === cid)?.name : name.trim()}`, {
                  timeout: 6000, actionLabel: 'Open', onAction: () => navigate(`/collections/${id}`), shouldCloseOnAction: true
                });
                collectionsChanged();
                onDone?.();
                close();
              } catch (e: any) {
                setError(e.message);
              } finally {
                setBusy(false);
              }
            }}>Add</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
