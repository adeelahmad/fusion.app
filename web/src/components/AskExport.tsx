// Chats exported, and collections made of what the AI read in them (ADR-116). One, several or all
// of them: JSON in the OpenAI chat messages shape (a dataset row as it is), JSON Lines, Markdown, HTML or
// PDF, each in its own file (a zip) or all in one. "Make a collection" puts the files the AI opened through its
// tools in a new collection.
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {Link} from '@react-spectrum/s2/Link';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {useEffect, useState} from 'react';
import {get, post, qs} from '../api';
import {download} from '../download';
import {plural} from '../format';
import {collectionsChanged} from '../App';
import {navigate} from '../router';
import {appName} from '../chats/history';

/** Which chats: their numbers, every one ('all'), the starred ones ('starred') or an app's ('from:chatgpt'). */
export type ChatPick = number[] | string;

const FORMATS = [
  {id: 'md', name: 'Markdown', says: 'Each question, its steps, the answer, its sources and any report.'},
  {id: 'json', name: 'JSON (OpenAI messages)', says: 'System, user, assistant with tool_calls, and tool messages, with Fusion’s facts under metadata.'},
  {id: 'jsonl', name: 'JSON Lines (dataset rows)', says: 'One {"messages": [...]} row per chat, ready to train on.'},
  {id: 'chatgpt', name: 'ChatGPT’s own format', says: 'The conversations.json that ChatGPT gives you, which Open WebUI, LibreChat and many other tools bring in.'},
  {id: 'sharegpt', name: 'ShareGPT', says: 'Turns as "human" and "gpt", which most training tools read.'},
  {id: 'html', name: 'HTML', says: 'A page to open in any browser; the steps fold away.'},
  {id: 'pdf', name: 'PDF', says: 'To print or send.'}
] as const;

function count(chats: ChatPick) {
  return chats === 'all' ? 'all chats' : chats === 'starred' ? 'your starred chats' : typeof chats === 'string' ? `your chats from ${appName(chats.slice(5))}` : plural(chats.length, 'chat');
}

function chatsParam(chats: ChatPick) {
  return typeof chats === 'string' ? chats : chats.join(',');
}

/** The Export dialog (render inside a DialogTrigger or DialogContainer). */
export function ExportChatsDialog({chats}: {chats: ChatPick}) {
  let [format, setFormat] = useState<string>('md');
  let [combine, setCombine] = useState(true);
  let [steps, setSteps] = useState(true);
  let [system, setSystem] = useState(false);
  let several = typeof chats === 'string' || chats.length > 1;
  let isJson = format === 'json' || format === 'jsonl';
  let one = ['jsonl', 'chatgpt', 'sharegpt'].includes(format);
  let words = one && format !== 'jsonl';  // (only what was said: these shapes have no place for steps)
  let f = FORMATS.find(x => x.id === format);
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">{`Export ${count(chats)}`}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              <Picker label="Format" value={format} onChange={k => setFormat(String(k))} description={f?.says} styles={style({width: 'full'})}>
                {FORMATS.map(x => <PickerItem key={x.id} id={x.id}>{x.name}</PickerItem>)}
              </Picker>
              {several && (
                <Switch isSelected={combine || one} isDisabled={one} onChange={setCombine}>
                  Put them all in one file (off: one file each, in a zip)
                </Switch>
              )}
              {!isJson && !words && <Switch isSelected={steps} onChange={setSteps}>Include the steps (what the AI searched and read)</Switch>}
              <Switch isSelected={system} onChange={setSystem}>Include the instructions the AI was given</Switch>
              {isJson && (
                <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                  JSON always has the steps: each tool call with its arguments, and its result.
                </span>
              )}
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" onPress={() => {
              download(`/api/ask/export${qs({
                chats: chatsParam(chats), format, combine: several && (combine || one) ? 1 : 0,
                steps: steps ? 1 : 0, system: system ? 1 : 0
              })}`);
              close();
            }}>Export</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

type Read = {conversations: {id: number; title: string}[]; files: {id: number; name: string}[]};

/** The Make a collection dialog: what the AI read in these conversations, put in a new collection. */
export function CollectFromChatsDialog({chats}: {chats: ChatPick}) {
  let [cited, setCited] = useState(false);
  let [read, setRead] = useState<Read | null>(null);
  let [problem, setProblem] = useState('');
  let [name, setName] = useState('');
  let [busy, setBusy] = useState(false);
  useEffect(() => {
    let live = true;
    setRead(null);
    setProblem('');
    get<Read>(`/api/ask/read${qs({chats: chatsParam(chats), cited: cited ? 1 : 0})}`)
      .then(r => live && setRead(r))
      .catch(e => live && setProblem(e.message));
    return () => {
      live = false;
    };
  }, [chatsParam(chats), cited]);
  let suggested = read ? (read.conversations.length === 1 && read.conversations[0].title ? `Read in: ${read.conversations[0].title}` : `Read in ${plural(read.conversations.length, 'chat')}`) : '';
  let n = read?.files.length ?? 0;
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Make a collection</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              <span className={style({font: 'body-sm'})}>
                {`A new collection of the files the AI opened in ${count(chats)}: the recordings, documents and pictures it read through its tools. Its members stay as they are now.`}
              </span>
              <Checkbox isSelected={cited} onChange={setCited}>Also add the recordings the answers cite</Checkbox>
              {problem && <span role="alert" className={style({font: 'body-sm', color: 'negative'})}>{problem}</span>}
              {!problem && !read && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Looking at what the AI read…</span>}
              {read && (n === 0
                ? <span className={style({font: 'body-sm'})}>The AI didn’t open any file here, so there’s nothing to put in a collection.</span>
                : (
                  <>
                    <span className={style({font: 'body-sm', fontWeight: 'bold'})}>{plural(n, 'file')}</span>
                    <ul aria-label="Files the AI read" className={style({margin: 0, paddingStart: 20, maxHeight: 180, overflowY: 'auto', font: 'body-sm'})}>
                      {read.files.slice(0, 200).map(f => <li key={f.id}><Link href={`/file/${f.id}`}>{`#${f.id} ${f.name}`}</Link></li>)}
                    </ul>
                    {n > 200 && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{`and ${n - 200} more`}</span>}
                  </>
                ))}
              <TextField label="Name" value={name} onChange={setName} placeholder={suggested}
                description={suggested ? `Left empty: ${suggested}` : undefined} styles={style({width: 'full'})} />
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!n} isPending={busy} onPress={async () => {
              setBusy(true);
              try {
                let made = await post<{id: number; name: string; count: number}>('/api/ask/collection', {chats, cited, name: name.trim() || undefined});
                collectionsChanged();
                ToastQueue.positive(`Created the collection ${made.name} with ${plural(made.count, 'file')}`, {
                  timeout: 8000, actionLabel: 'Open it', shouldCloseOnAction: true, onAction: () => navigate(`/collections/${made.id}`)
                });
                close();
              } catch (e: any) {
                ToastQueue.negative(`The collection wasn’t created: ${e?.message || e}`, {timeout: 8000});
              } finally {
                setBusy(false);
              }
            }}>Create</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
