// Details: the title, date, language, description and notes you give a recording; your own fields (any type);
// notes on moments; and the facts Fusion knows about the file.
import {useEffect, useState} from 'react';
import {Form} from '@react-spectrum/s2/Form';
import {TextField} from '@react-spectrum/s2/TextField';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {DatePicker} from '@react-spectrum/s2/DatePicker';
import {Switch} from '@react-spectrum/s2/Switch';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TagGroup, Tag} from '@react-spectrum/s2/TagGroup';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Text} from '@react-spectrum/s2/Text';
import {Dialog, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {parseDate} from '@internationalized/date';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import Delete from '@react-spectrum/s2/icons/Delete';
import {MentionArea} from '../../mention/MentionArea';
import {Said} from '../../mention/Said';
import {del, get, patch, post, useApi, FileDoc} from '../../api';
import {clock, date as fmtDate, duration, language, size} from '../../format';
import {Facts, Section} from '../../components/Page';
import {EnterForm} from '../../ui/EnterForm';

export interface FieldValue {
  id: number;
  name: string;
  label: string;
  type: string;
  options: {choices?: string[]};
  help?: string;
  value: any;
}

export interface Note {
  id: number;
  media_id: number;
  idx: number | null;
  t: number | null;
  text: string;
  line?: string | null;
  created: number;
}

const LANGS = [['roman-urdu', 'Roman Urdu'], ['english', 'English'], ['urdu', 'Urdu'], ['mixed', 'Mixed'],
  ...['Arabic', 'Bengali', 'Chinese', 'Dutch', 'French', 'German', 'Gujarati', 'Hindi', 'Indonesian', 'Italian', 'Japanese', 'Korean', 'Persian', 'Polish',
    'Portuguese', 'Punjabi', 'Russian', 'Spanish', 'Swahili', 'Tamil', 'Telugu', 'Turkish', 'Ukrainian', 'Vietnamese'].map(l => [l.toLowerCase(), l])];

function isoDay(epoch: number | null | undefined) {
  if (!epoch) {
    return null;
  }
  let d = new Date(epoch * 1000);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

/** An editor for one value of a field, by its type. */
export function FieldInput({f, value, onChange, label}: {f: {type: string; label: string; options?: {choices?: string[]}; help?: string}; value: any; onChange: (v: any) => void; label?: string}) {
  let l = label ?? f.label;
  switch (f.type) {
    case 'number':
      return <NumberField label={l} value={typeof value === 'number' ? value : NaN} onChange={v => onChange(isNaN(v) ? null : v)} description={f.help} />;
    case 'date':
      return <DatePicker label={l} value={value ? parseDate(String(value).slice(0, 10)) : null} onChange={v => onChange(v ? v.toString() : null)} description={f.help} />;
    case 'boolean':
      return <Switch isSelected={!!value} onChange={onChange}>{l}</Switch>;
    case 'choice':
      return (
        <Picker label={l} value={value ?? null} onChange={k => onChange(k)} description={f.help}>
          {(f.options?.choices || []).map(c => <PickerItem key={c} id={c}>{c}</PickerItem>)}
        </Picker>
      );
    case 'tags':
      return <TagsInput label={l} value={Array.isArray(value) ? value : []} onChange={onChange} />;
    case 'longtext':
    case 'json':
      return <TextArea label={l} value={f.type === 'json' && value != null && typeof value !== 'string' ? JSON.stringify(value) : value ?? ''} onChange={onChange} description={f.help || (f.type === 'json' ? 'JSON' : undefined)} />;
    default:
      return <TextField label={l} value={value ?? ''} onChange={onChange} description={f.help} type={f.type === 'url' ? 'url' : 'text'} />;
  }
}

function TagsInput({label, value, onChange}: {label: string; value: string[]; onChange: (v: string[]) => void}) {
  let [text, setText] = useState('');
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <TextField label={label} value={text} onChange={setText} description="Type a tag and press Enter"
        onKeyDown={e => {
          if (e.key === 'Enter' && text.trim()) {
            e.preventDefault();
            onChange([...new Set([...value, ...text.split(',').map(t => t.trim()).filter(Boolean)])]);
            setText('');
          }
        }} />
      {value.length > 0 && (
        <TagGroup aria-label={label} items={value.map(v => ({id: v}))} onRemove={keys => onChange(value.filter(v => !keys.has(v)))}>
          {t => <Tag id={t.id}>{t.id}</Tag>}
        </TagGroup>
      )}
    </div>
  );
}

export function Details({doc, onChanged, onSeek}: {doc: FileDoc & {fields?: FieldValue[]; notes?: Note[]}; onChanged: () => void; onSeek: (t: number) => void}) {
  let m = doc.media;
  let [form, setForm] = useState<Record<string, any>>({});
  let [values, setValues] = useState<Record<string, any>>({});
  let [busy, setBusy] = useState(false);
  useEffect(() => {
    setForm({title: m.title || '', description: m.description || '', notes: m.notes || '', date: isoDay(m.dated), language: m.language || ''});
    setValues(Object.fromEntries((doc.fields || []).map(f => [f.name, f.value])));
  }, [doc]);
  let fields = doc.fields || [];
  let dirty = JSON.stringify(form) !== JSON.stringify({title: m.title || '', description: m.description || '', notes: m.notes || '', date: isoDay(m.dated), language: m.language || ''}) ||
    fields.some(f => JSON.stringify(values[f.name] ?? null) !== JSON.stringify(f.value ?? null));

  let save = async () => {
    setBusy(true);
    try {
      let changedFields = Object.fromEntries(fields.filter(f => JSON.stringify(values[f.name] ?? null) !== JSON.stringify(f.value ?? null)).map(f => [f.name, values[f.name] ?? null]));
      await patch(`/api/files/${m.id}/meta`, {...form, fields: Object.keys(changedFields).length ? changedFields : undefined});
      ToastQueue.positive('Details saved', {timeout: 3000});
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={style({display: 'grid', gridTemplateColumns: {default: ['1fr'], lg: ['minmax(0, 2fr)', 'minmax(0, 1fr)']}, gap: 32})}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 24})}>
        <Section title="About this recording">
          <Form onSubmit={e => {
            e.preventDefault();
            save();
          }}>
            <TextField label="Title" value={form.title || ''} onChange={v => setForm({...form, title: v})} description={`Shown instead of the file name (${m.name})`} />
            <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap'})}>
              <DatePicker label="Recorded on" value={form.date ? parseDate(form.date) : null} onChange={v => setForm({...form, date: v ? v.toString() : ''})}
                description={m.date_set ? 'You set this date' : "The file's own date"} />
              <Picker label="Language" value={form.language || null} onChange={k => setForm({...form, language: String(k)})}>
                {(!form.language || LANGS.some(([id]) => id === form.language) ? LANGS : [...LANGS, [form.language, language(form.language)]]).map(([id, label]) => <PickerItem key={id} id={id}>{label}</PickerItem>)}
              </Picker>
            </div>
            <TextArea label="Description" value={form.description || ''} onChange={v => setForm({...form, description: v})} />
            <MentionArea label="Notes" value={form.notes || ''} onChange={v => setForm({...form, notes: v})} description="Your notes about the whole recording. They're searchable. Type @ to tag anything in Fusion." />
          </Form>
        </Section>
        <Section title="Your fields" description="Fields you add exist on every recording; set them here or for many at once from a list."
          actions={<AddField onAdded={onChanged} />}>
          {!fields.length && <p className={style({font: 'body-sm', color: 'neutral-subdued', margin: 0})}>No fields yet. Add one for anything you want to record: a place, an occasion, a rating, people present.</p>}
          <div className={style({display: 'grid', gridTemplateColumns: {default: ['1fr'], md: ['1fr', '1fr']}, gap: 16})}>
            {fields.map(f => (
              <FieldInput key={f.name} f={f} value={values[f.name]} onChange={v => setValues({...values, [f.name]: v})} />
            ))}
          </div>
        </Section>
        <div className={style({display: 'flex', gap: 12})}>
          <Button variant="accent" onPress={save} isPending={busy} isDisabled={!dirty}>Save details</Button>
          {dirty && <Button variant="secondary" onPress={() => onChanged()}>Discard changes</Button>}
        </div>
        <NotesList fileId={m.id} notes={doc.notes || []} onChanged={onChanged} onSeek={onSeek} />
      </div>
      <aside className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
        <Section title="The file">
          <Facts items={[
            ['File', m.name],
            ['Folder', m.dir],
            ['Length', duration(m.duration)],
            ['Size', size(m.size)],
            ['Format', [m.format_name, m.codec, m.sample_rate ? `${m.sample_rate} Hz` : '', m.channels ? `${m.channels} ch` : ''].filter(Boolean).join(', ')],
            ['Status', m.status],
            ['Model', m.model],
            ['Recorded', fmtDate(m.dated)],
            ['Found', fmtDate(m.first_seen)],
            ['Last edited', m.edited ? fmtDate(m.edited) : '']
          ]} />
        </Section>
      </aside>
    </div>
  );
}

const TYPES: [string, string][] = [['text', 'Text'], ['longtext', 'Long text'], ['number', 'Number'], ['date', 'Date'], ['boolean', 'Yes / no'],
  ['choice', 'One of a list'], ['tags', 'Tags'], ['url', 'Link'], ['person', 'Person'], ['json', 'JSON']];

export function AddField({onAdded}: {onAdded: () => void}) {
  let [label, setLabel] = useState('');
  let [type, setType] = useState('text');
  let [choices, setChoices] = useState('');
  let [help, setHelp] = useState('');
  return (
    <DialogTrigger>
      <ActionButton><Add /><Text>Add a field</Text></ActionButton>
      <Dialog size="M">
        {({close}) => (
          <>
            <Heading slot="title">Add a field</Heading>
            <Content>
              <EnterForm>
                <TextField label="Name" value={label} onChange={setLabel} isRequired autoFocus description="Such as Venue, Occasion, People present or Rating" />
                <Picker label="Type" value={type} onChange={k => setType(String(k))}>
                  {TYPES.map(([id, l]) => <PickerItem key={id} id={id}>{l}</PickerItem>)}
                </Picker>
                {type === 'choice' && <TextField label="Choices" value={choices} onChange={setChoices} description="Separated by commas" isRequired />}
                <TextField label="Help (optional)" value={help} onChange={setHelp} />
              </EnterForm>
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isDisabled={!label.trim() || (type === 'choice' && !choices.trim())} onPress={async () => {
                try {
                  await post('/api/fields', {label: label.trim(), type, help, options: type === 'choice' ? {choices: choices.split(',').map(c => c.trim()).filter(Boolean)} : {}});
                  ToastQueue.positive(`Added the field ${label.trim()}`, {timeout: 3000});
                  setLabel('');
                  onAdded();
                  close();
                } catch (e: any) {
                  ToastQueue.negative(e.message);
                }
              }}>Add</Button>
            </ButtonGroup>
          </>
        )}
      </Dialog>
    </DialogTrigger>
  );
}

function NotesList({fileId, notes, onChanged, onSeek}: {fileId: number; notes: Note[]; onChanged: () => void; onSeek: (t: number) => void}) {
  let [text, setText] = useState('');
  return (
    <Section title="Notes on moments" description="Notes you add to lines (from the transcript) or to the whole recording.">
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        {notes.map(n => (
          <div key={n.id} className={style({display: 'flex', gap: 12, alignItems: 'start', backgroundColor: 'notice-subtle', borderRadius: 'lg', padding: 12})}>
            {n.t != null && <ActionButton size="S" isQuiet onPress={() => onSeek(n.t!)}><Text>{clock(n.t)}</Text></ActionButton>}
            <div className={style({flexGrow: 1, display: 'flex', flexDirection: 'column', gap: 4})}>
              <span className={style({font: 'body'})}><Said text={n.text} /></span>
              {n.line && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>On: “{n.line}”</span>}
            </div>
            <ActionButton size="S" isQuiet aria-label="Delete the note" onPress={async () => {
              await del(`/api/notes/${n.id}`);
              onChanged();
            }}><Delete /></ActionButton>
          </div>
        ))}
        <div className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
          <MentionArea label="A note on the whole recording" value={text} onChange={setText} />
          <Button variant="secondary" isDisabled={!text.trim()} onPress={async () => {
            await post(`/api/files/${fileId}/notes`, {text});
            setText('');
            onChanged();
          }}>Add note</Button>
        </div>
      </div>
    </Section>
  );
}

/** Add a note to one line (from the transcript). */
export function NoteDialog({fileId, idx, line, onDone}: {fileId: number; idx: number; line: string; onDone: () => void}) {
  let [text, setText] = useState('');
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">Note on this line</Heading>
          <Content>
            <p className={style({font: 'body-sm', color: 'neutral-subdued', marginTop: 0})}>“{line}”</p>
            <MentionArea label="Note" value={text} onChange={setText} autoFocus />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!text.trim()} onPress={async () => {
              try {
                await post(`/api/files/${fileId}/notes`, {text, idx});
                onDone();
                close();
              } catch (e: any) {
                ToastQueue.negative(e.message);
              }
            }}>Add note</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

export function useFields() {
  return useApi<{fields: FieldValue[]; types: {type: string; label: string}[]}>('/api/fields');
}

export async function fieldsNow() {
  return get<{fields: FieldValue[]}>('/api/fields');
}
