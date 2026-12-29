// Your dictionary (ADR-138): the words and snippets Fusion's keyboards and Quick Search type for you, on this
// computer and on your phone. Ideas come from the archive: names in your recordings, words you corrected, lines you
// use again and again.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Form} from '@react-spectrum/s2/Form';
import {Heading} from '@react-spectrum/s2/Heading';
import {Radio, RadioGroup} from '@react-spectrum/s2/RadioGroup';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import {del, patch, post, qs, useApi} from '../api';
import {plural} from '../format';
import {navigate} from '../router';
import {Empty, ErrorNote, Loading, Page, PageHeader} from '../components/Page';
import {NewTemplate, WritingView} from './WritingView';

type Kind = 'word' | 'snippet';

interface Entry {
  id: string;
  kind: Kind;
  text: string;
  shortcut?: string;
  note?: string;
  uses?: number;
  from?: {title?: string; url?: string} | null;
}

interface Idea {kind: Kind; text: string; why: string}

const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});
const muted = style({font: 'body-sm', color: 'neutral-subdued'});
const plain = style({listStyleType: 'none', padding: 0, margin: 0});
const item = style({
  display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between', paddingY: 8,
  borderWidth: 0, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'
});
const what = style({display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0});
const words = style({font: 'body', whiteSpace: 'pre-wrap', overflowWrap: 'anywhere', lineClamp: 3});

function oops(e: unknown) {
  ToastQueue.negative(e instanceof Error ? e.message : String(e), {timeout: 6000});
}

/** The form for an entry: a new one, or one to change. */
function EntryDialog({entry, start, onSaved}: {entry?: Entry; start?: Partial<Entry>; onSaved: () => void}) {
  let from = entry || start || {};
  let [kind, setKind] = useState<Kind>(from.kind || 'word');
  let [text, setText] = useState(from.text || '');
  let [shortcut, setShortcut] = useState(from.shortcut || '');
  let [note, setNote] = useState(from.note || '');
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  let save = async (close: () => void) => {
    setBusy(true);
    setError('');
    try {
      let body = {kind, text, shortcut, note};
      if (entry) {
        await patch(`/api/dictionary/${encodeURIComponent(entry.id)}`, body);
      } else {
        let out = await post<{new: boolean}>('/api/dictionary', body);
        if (!out.new) {
          ToastQueue.neutral('That was in your dictionary already.', {timeout: 5000});
        }
      }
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
          <Heading slot="title">{entry ? 'Edit entry' : 'New entry'}</Heading>
          <Content>
            <Form onSubmit={e => { e.preventDefault(); save(close); }}>
              <RadioGroup label="What it is" value={kind} onChange={k => setKind(k as Kind)} orientation="horizontal">
                <Radio value="word">A word or a name</Radio>
                <Radio value="snippet">A snippet of text</Radio>
              </RadioGroup>
              {kind === 'word'
                ? <TextField label="Word" value={text} onChange={setText} autoFocus isRequired />
                : <TextArea label="Text" value={text} onChange={setText} autoFocus isRequired />}
              <TextField label="Shortcut" value={shortcut} onChange={setShortcut}
                description="Type this and a space to get the whole text, such as ;addr. Leave it empty to find the entry by its words." />
              <TextField label="Note" value={note} onChange={setNote} description="Only for you. Searched too, never typed." />
              {error && <span role="alert" className={style({font: 'body-sm', color: 'negative'})}>{error}</span>}
              <button type="submit" hidden aria-hidden="true" tabIndex={-1} />
            </Form>
          </Content>
          <ButtonGroup>
            <Button slot="close" variant="secondary">Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={!text.trim()} onPress={() => save(close)}>{entry ? 'Save' : 'Create'}</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function Entries({onAdd}: {onAdd: number}) {
  let [q, setQ] = useState('');
  let [kind, setKind] = useState('');
  let [most, setMost] = useState(200);
  let res = useApi<{items: Entry[]; total: number}>(`/api/dictionary${qs({q, kind, limit: most, n: onAdd || null})}`);
  let remove = async (e: Entry) => {
    try {
      await del(`/api/dictionary/${encodeURIComponent(e.id)}`);
      res.reload();
      ToastQueue.neutral('Entry deleted.', {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => post('/api/dictionary', {kind: e.kind, text: e.text, shortcut: e.shortcut || '', note: e.note || ''}).then(res.reload, oops)
      });
    } catch (x) {
      oops(x);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <div className={row}>
        <SearchField aria-label="Search your dictionary" placeholder="Search" value={q} onChange={setQ} styles={style({width: 280})} />
        <SegmentedControl aria-label="Kind" selectedKey={kind || 'all'} onSelectionChange={k => setKind(k === 'all' ? '' : String(k))}>
          <SegmentedControlItem id="all">All</SegmentedControlItem>
          <SegmentedControlItem id="word">Words</SegmentedControlItem>
          <SegmentedControlItem id="snippet">Snippets</SegmentedControlItem>
        </SegmentedControl>
        {res.data && <span className={muted} role="status">{plural(res.data.total, 'entry', 'entries')}</span>}
      </div>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!res.data && !res.error && <Loading />}
      {res.data?.items.length === 0 && (q || kind
        ? <Empty title="Nothing found">Try fewer letters, or another kind.</Empty>
        : <Empty title="Your dictionary is empty">Add a word or a snippet, or look through the ideas from your archive.</Empty>)}
      <ul className={plain} aria-label="Entries">
        {res.data?.items.map(e => (
          <li key={e.id} className={item}>
            <div className={what}>
              <span className={words} dir="auto">{e.text}</span>
              <span className={muted}>{[e.shortcut && `Shortcut ${e.shortcut}`, e.note, e.uses ? `Used ${plural(e.uses, 'time')}` : ''].filter(Boolean).join(' · ') || (e.kind === 'word' ? 'Word' : 'Snippet')}</span>
            </div>
            <div className={style({display: 'flex', gap: 4, flexShrink: 0})}>
              <DialogTrigger>
                <ActionButton size="S" aria-label={`Edit ${e.text.slice(0, 40)}`}>Edit</ActionButton>
                <EntryDialog entry={e} onSaved={res.reload} />
              </DialogTrigger>
              <ActionButton size="S" aria-label={`Delete ${e.text.slice(0, 40)}`} onPress={() => remove(e)}>Delete</ActionButton>
            </div>
          </li>
        ))}
      </ul>
      {res.data && res.data.total > res.data.items.length && <div><Button variant="secondary" onPress={() => setMost(m => m + 500)}>Show more</Button></div>}
    </div>
  );
}

function Ideas() {
  let res = useApi<{items: Idea[]}>('/api/dictionary/ideas?limit=200');
  let [gone, setGone] = useState<Set<string>>(new Set());
  let act = async (i: Idea, add: boolean) => {
    setGone(g => new Set(g).add(i.text));
    try {
      await post(add ? '/api/dictionary' : '/api/dictionary/ideas/skip', {kind: i.kind, text: i.text});
    } catch (e) {
      setGone(g => { let n = new Set(g); n.delete(i.text); return n; });
      oops(e);
    }
  };
  let items = (res.data?.items || []).filter(i => !gone.has(i.text));
  let addAll = async () => {
    for (let i of items.filter(i => i.kind === 'word')) {
      await act(i, true);
    }
    ToastQueue.positive('The words are in your dictionary.', {timeout: 5000});
  };
  let count = items.filter(i => i.kind === 'word').length;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <p className={muted}>Names from your recordings, words you corrected in transcripts, and lines you use again and again in documents and email.</p>
      {count > 1 && <div><Button variant="secondary" onPress={addAll}>{`Add all ${count} words`}</Button></div>}
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!res.data && !res.error && <Loading label="Reading your archive" />}
      {res.data && items.length === 0 && <Empty title="No ideas right now">More come as Fusion takes in recordings, documents and email, and as you correct transcripts.</Empty>}
      <ul className={plain} aria-label="Ideas">
        {items.map(i => (
          <li key={i.text} className={item}>
            <div className={what}>
              <span className={words} dir="auto">{i.text}</span>
              <span className={muted}>{i.why}</span>
            </div>
            <div className={style({display: 'flex', gap: 4, flexShrink: 0})}>
              <ActionButton size="S" aria-label={`Add ${i.text.slice(0, 40)}`} onPress={() => act(i, true)}>Add</ActionButton>
              <ActionButton size="S" isQuiet aria-label={`Skip ${i.text.slice(0, 40)}`} onPress={() => act(i, false)}>Skip</ActionButton>
            </div>
          </li>
        ))}
      </ul>
    </div>
  );
}

export default function DictionaryPage({view}: {view?: 'ideas' | 'writing'}) {
  let [added, setAdded] = useState(0);
  return (
    <Page>
      <PageHeader title="Dictionary" description={view === 'writing'
        ? 'What the pencil on Fusion’s iPhone and iPad keyboard does with your text.'
        : 'Your own words and snippets. Fusion’s keyboards and Quick Search type them for you in any app.'}
        actions={
          <>
            <SegmentedControl aria-label="Show" selectedKey={view || 'entries'} onSelectionChange={k => navigate(k === 'entries' ? '/dictionary' : `/dictionary/${k}`)}>
              <SegmentedControlItem id="entries">Entries</SegmentedControlItem>
              <SegmentedControlItem id="ideas">Ideas</SegmentedControlItem>
              <SegmentedControlItem id="writing">AI writing</SegmentedControlItem>
            </SegmentedControl>
            {view === 'writing'
              ? <NewTemplate onSaved={() => setAdded(n => n + 1)} />
              : (
                <DialogTrigger>
                  <Button variant="accent"><Add /><Text>New entry</Text></Button>
                  <EntryDialog onSaved={() => { setAdded(n => n + 1); navigate('/dictionary'); }} />
                </DialogTrigger>
              )}
          </>
        } />
      {view === 'writing' ? <WritingView added={added} /> : view === 'ideas' ? <Ideas /> : <Entries onAdd={added} />}
    </Page>
  );
}
