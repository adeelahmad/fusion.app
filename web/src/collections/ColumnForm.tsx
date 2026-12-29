// A column of a collection: its name, what goes in it, and its choices.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Form} from '@react-spectrum/s2/Form';
import {Heading} from '@react-spectrum/s2/Heading';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {patch, post} from '../api';
import {ErrorNote} from '../components/Page';
import type {Column} from './model';

const TYPES: [string, string][] = [['text', 'Text'], ['choice', 'One of a list'], ['multichoice', 'Several of a list'], ['number', 'Number'], ['date', 'Date'], ['boolean', 'Yes or no'],
  ['tags', 'Tags'], ['url', 'Web link'], ['ref', 'Links to things in Fusion'], ['person', 'Person’s name'], ['longtext', 'Long text']];

export function ColumnForm({id, column, onDone}: {id: number; column: Column | null; onDone: () => void}) {
  let [label, setLabel] = useState(column?.label || '');
  let [type, setType] = useState(column?.type || 'text');
  let [choices, setChoices] = useState((column?.options.choices || []).join('\n'));
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  let listed = type === 'choice' || type === 'multichoice';
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">{column ? `Change ${column.label}` : 'New column'}</Heading>
          <Content>
            <Form onSubmit={e => e.preventDefault()}>
              <TextField label="Name" value={label} onChange={setLabel} isRequired autoFocus />
              <Picker label="What goes in it" items={TYPES.map(([k, l]) => ({id: k, label: l}))} value={type} onChange={k => setType(String(k))}>
                {t => <PickerItem id={t.id} textValue={t.label}>{t.label}</PickerItem>}
              </Picker>
              {listed && <TextArea label="The list, one on each line" value={choices} onChange={setChoices} description="They sort and show on a board in this order." />}
            </Form>
            <ErrorNote error={error} />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={!label.trim() || (listed && !choices.trim())} onPress={async () => {
              setBusy(true);
              setError('');
              let {choices: _, ...rest} = column?.options || {};
              let body = {label: label.trim(), type, options: listed ? {...rest, choices: [...new Set(choices.split('\n').map(c => c.trim()).filter(Boolean))]} : rest};
              try {
                await (column ? patch(`/api/collections/${id}/columns/${encodeURIComponent(column.name)}`, body) : post(`/api/collections/${id}/columns`, body));
                onDone();
                close();
              } catch (e: any) {
                setError(e.message);
              } finally {
                setBusy(false);
              }
            }}>{column ? 'Save' : 'Add column'}</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
