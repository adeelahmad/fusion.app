// AI writing (ADR-174): what the pencil on the iPhone and iPad keyboard does with your text. One template is used by a
// tap; the menu, on touch and hold, lists the ones you keep in it. You can add your own, and try each one here.
import {useEffect, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Badge} from '@react-spectrum/s2/Badge';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Form} from '@react-spectrum/s2/Form';
import {Heading} from '@react-spectrum/s2/Heading';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import {api, del, patch, post, qs, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';

interface Template {id: string; name: string; ask: string; group: 'yours' | 'change' | 'tone' | 'template'; hidden: boolean}
interface Shown {tap: string; items: Template[]}
interface Told {text?: string; run?: string; by?: {name: string; local: boolean} | null}

const GROUPS: [Template['group'], string][] = [['yours', 'Yours'], ['change', 'Improve'], ['tone', 'Tone'], ['template', 'Templates']];
const muted = style({font: 'body-sm', color: 'neutral-subdued'});
const item = style({
  display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap', paddingY: 8,
  borderWidth: 0, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'
});
const column = style({display: 'flex', flexDirection: 'column', gap: 16});

function oops(e: unknown) {
  ToastQueue.negative(e instanceof Error ? e.message : String(e), {timeout: 6000});
}

export function TemplateDialog({template, onSaved}: {template?: Template; onSaved: () => void}) {
  let [name, setName] = useState(template?.name || '');
  let [ask, setAsk] = useState(template?.ask || '');
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  let save = async (close: () => void) => {
    setBusy(true);
    setError('');
    try {
      await post('/api/writing', {id: template?.id, name, ask});
      onSaved();
      close();
    } catch (e: any) {
      setError(e?.message || 'It wasn’t saved.');
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog>
      {({close}) => (
        <>
          <Heading slot="title">{template ? 'Edit template' : 'New template'}</Heading>
          <Content>
            <Form onSubmit={e => { e.preventDefault(); save(close); }}>
              <TextField label="Name" value={name} onChange={setName} autoFocus description="What the keyboard’s menu shows. Leave it empty to use the first words." />
              <TextArea label="What to do with the text" value={ask} onChange={setAsk} isRequired
                description="For example: Turn it into a polite reminder to a customer, in two sentences." />
              {error && <span role="alert" className={style({font: 'body-sm', color: 'negative'})}>{error}</span>}
              <button type="submit" hidden aria-hidden="true" tabIndex={-1} />
            </Form>
          </Content>
          <ButtonGroup>
            <Button slot="close" variant="secondary">Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={!ask.trim()} onPress={() => save(close)}>{template ? 'Save' : 'Create'}</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** One template on a text of yours, as the pencil does it. */
function Try({all}: {all: Shown}) {
  let [text, setText] = useState('');
  let [picked, setPicked] = useState(all.tap);
  let [told, setTold] = useState<Told | null>(null);
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  let open = useRef(true);
  useEffect(() => { open.current = true; return () => { open.current = false; }; }, []);
  let id = all.items.some(t => t.id === picked) ? picked : all.tap;
  let run = async () => {
    setBusy(true);
    setTold(null);
    setError('');
    try {
      let out = await post<Told>('/api/writing/run', {text, id});
      while (out.run && open.current) {
        out = await api<Told>(`/api/writing/run/${encodeURIComponent(out.run)}`);
      }
      setTold(out);
    } catch (e: any) {
      setError(e?.message || 'Nothing was written. Try again.');
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className={style({display: 'flex', flexDirection: 'column', gap: 8, maxWidth: 640})} aria-label="Try a template">
      <Heading level={2} styles={style({font: 'title', margin: 0})}>Try it here</Heading>
      <TextArea label="Your text" value={text} onChange={setText} styles={style({width: 'full'})} />
      <div className={style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'})}>
        <Picker label="Template" selectedKey={id} onSelectionChange={k => setPicked(String(k))}>
          {all.items.map(t => <PickerItem key={t.id} id={t.id}>{t.name}</PickerItem>)}
        </Picker>
        <Button variant="secondary" isPending={busy} isDisabled={!text.trim()} onPress={run}>Rewrite</Button>
      </div>
      {error && <span role="alert" className={style({font: 'body-sm', color: 'negative'})}>{error}</span>}
      <div role="status">
        {told?.text && (
          <>
            <p dir="auto" className={style({font: 'body', whiteSpace: 'pre-wrap', overflowWrap: 'anywhere', margin: 0})}>{told.text}</p>
            {told.by && <span className={muted}>{`Written by ${told.by.name}${told.by.local ? ', on your own computer' : ''}`}</span>}
          </>
        )}
      </div>
    </section>
  );
}

export function WritingView({added}: {added: number}) {
  let res = useApi<Shown>(`/api/writing${qs({n: added || null})}`);
  let change = async (t: Template, body: object) => {
    try {
      await patch(`/api/writing/${encodeURIComponent(t.id)}`, body);
    } catch (e) {
      oops(e);
    }
    res.reload();
  };
  let remove = async (t: Template) => {
    try {
      await del(`/api/writing/${encodeURIComponent(t.id)}`);
      ToastQueue.neutral('Template deleted.', {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => post('/api/writing', {id: t.id, name: t.name, ask: t.ask}).then(res.reload, oops)
      });
    } catch (e) {
      oops(e);
    }
    res.reload();
  };
  let all = res.data;
  return (
    <div className={column}>
      <p className={muted}>Tap the pencil to rewrite what you typed with one template. Touch and hold it to choose another. The model that answers in Chats writes it: on your own computer, unless you chose a provider in Settings › AI.</p>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!all && !res.error && <Loading />}
      {all && GROUPS.map(([group, title]) => {
        let items = all!.items.filter(t => t.group === group);
        return items.length === 0 ? null : (
          <section key={group} aria-label={title}>
            <Heading level={2} styles={style({font: 'title', margin: 0})}>{title}</Heading>
            <ul className={style({listStyleType: 'none', padding: 0, margin: 0})}>
              {items.map(t => (
                <li key={t.id} className={item}>
                  <div className={style({display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0, flexGrow: 1, flexBasis: 240})}>
                    <span className={style({font: 'body', display: 'flex', gap: 8, alignItems: 'center'})}><span dir="auto">{t.name}</span>{t.id === all!.tap && <Badge variant="accent" size="S">Used by a tap</Badge>}</span>
                    <span className={muted} dir="auto">{t.ask}</span>
                  </div>
                  <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
                    <Switch size="S" isSelected={!t.hidden} onChange={on => change(t, {hidden: !on})} aria-label={`${t.name} in the menu`}>In the menu</Switch>
                    {t.id !== all!.tap && <ActionButton size="S" aria-label={`Use for a tap: ${t.name}`} onPress={() => change(t, {tap: true})}>Use for a tap</ActionButton>}
                    {t.group === 'yours' && (
                      <>
                        <DialogTrigger>
                          <ActionButton size="S" aria-label={`Edit ${t.name}`}>Edit</ActionButton>
                          <TemplateDialog template={t} onSaved={res.reload} />
                        </DialogTrigger>
                        <ActionButton size="S" aria-label={`Delete ${t.name}`} onPress={() => remove(t)}>Delete</ActionButton>
                      </>
                    )}
                  </div>
                </li>
              ))}
            </ul>
          </section>
        );
      })}
      {all && <Try all={all} />}
    </div>
  );
}

export function NewTemplate({onSaved}: {onSaved: () => void}) {
  return (
    <DialogTrigger>
      <Button variant="accent"><Add /><Text>New template</Text></Button>
      <TemplateDialog onSaved={onSaved} />
    </DialogTrigger>
  );
}
