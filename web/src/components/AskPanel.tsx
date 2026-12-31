// Ask (ADR-016): a conversation with the AI over the recordings, the web, folders on this computer and
// earlier conversations, with the model, the sources (and how the recordings may be searched: their words,
// their meaning, the knowledge graph), quick or deep research and the budgets. Each conversation keeps its
// own choices, starting from the defaults (Ask settings); changing them changes only that conversation. What
// the AI does shows as it goes; a question can be stopped, and one that stopped or failed goes on from its
// last step (Continue), with another model if one is picked. Conversations are kept in the same history.
import {RefObject, useEffect, useLayoutEffect, useMemo, useRef, useState} from 'react';
import {
  Chat, Thread, ThreadItem, UserMessage, ResponseStatus, ResponseStatusTitle, ResponseStatusPanel, ExecutionTrace,
  ExecutionTraceItem, MessageSource, SourceList, SourceListItem, MessageSuggestion, MessageSuggestionList, Alert,
  PromptField, PromptFieldSubmitButton, PromptFieldToolbar, PromptFieldValue, PromptTokenField
} from '@react-spectrum/ai';
import {comment, mag} from '@react-spectrum/ai/loader';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {ToggleButton} from '@react-spectrum/s2/ToggleButton';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {DialogContainer, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Header, Heading, Picker, PickerItem, PickerSection} from '@react-spectrum/s2/Picker';
import {Popover} from '@react-spectrum/s2/Popover';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import ChevronLeft from '@react-spectrum/s2/icons/ChevronLeft';
import History from '@react-spectrum/s2/icons/History';
import {Asked, AT, completions, plainly, question, tagged} from '../mention/ask';
import {get, post, useApi, ChatSummary, ChatMessage} from '../api';
import {ago, plural} from '../format';
import {describe, JobEvent, toolLabel} from '../jobs';
import {
  AskAttachment, AskChoice, AskDepth, AskOptions, AskResult, AskRun, AskScope, AskSearch, AskSource, askModels, budgetFor, chatSettings,
  choiceOf, conversationHref, defaultChoice, followAsk, linkSources, readAttachment, retryAsk, saveChatSettings, startAsk, stopAsk
} from '../ask';
import {collectionsChanged} from '../App';
import {Markdown} from './Markdown';
import {useFit} from './ChatPanel';
import {download} from '../download';
import {RunOnPicker} from './RunOn';
import {ChatPick, CollectFromChatsDialog, ExportChatsDialog} from './AskExport';
import {AnswerTools, QuestionTools, TurnsContext, type Turns, type Versions} from './AskTurn';
import {ChatChange, ChatChangesDialog} from './AskChanges';
import {appName, ChatAct, ChatActDialog, ChatFiles, ChatHead, ChatMenu, HistoryFilter, useHistory} from '../chats/history';
import {Question, answerQuestion, overview, undoStep, waiting} from '../assistant/assistant';
import {ModePicker, ModeWarning, useMode} from '../assistant/ModePicker';
import '../assistant/assistant.css';
import {navigate} from '../router';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {VoiceControls} from '../voice/VoiceControls';
import {VoiceLive} from '../voice/VoiceLive';
import {speakReply, yesOrNo} from '../voice/voice';

interface Message {
  id: string;
  role: 'user' | 'assistant' | 'status' | 'alert';
  text: string;
  meta?: any;
  steps?: JobEvent[];
  status?: 'pending' | 'success' | 'failed';
  streaming?: boolean;
  run?: string;
  resumable?: boolean;
}

const STEP_TYPES = ['tool', 'result', 'thinking', 'note', 'fix', 'plan', 'phase', 'collection', 'ai.retry', 'ai.waiting', 'call', 'permission', 'permission.done', 'step', 'open', 'choose'];

const TOOL_LABELS: Record<string, string> = {
  search_recordings: 'Searching the recordings',
  search_words: 'Searching the words',
  search_meaning: 'Searching by meaning',
  search_everything: 'Searching everything',
  what_it_learned_from: 'Looking at what it learned from',
  graph_find: 'Looking in the graph',
  graph_walk: 'Walking the graph',
  search_conversations: 'Looking through earlier chats',
  read_conversation: 'Reading an earlier chat',
  read_recording: 'Reading a transcript',
  recording_info: 'Looking at a recording',
  list_recordings: 'Listing recordings',
  list_speakers: 'Listing people',
  list_things: 'Looking at what’s in here',
  read_document: 'Reading a file',
  web_search: 'Searching the web',
  read_web_page: 'Reading a page',
  search_files: 'Searching your files',
  read_file: 'Reading a file',
  list_folder: 'Looking in a folder',
  add_to_collection: 'Adding to the collection',
  remove_from_collection: 'Taking out of the collection',
  collection_so_far: 'Looking at the collection so far',
  name_collection: 'Naming the collection',
  bash: 'Running a command',
  fix_line: 'Fixing a line',
  fix_words: 'Fixing a word',
  graph_fix: 'Fixing the graph',
  graph_merge: 'Merging in the graph',
  graph_link: 'Linking in the graph',
  graph_forget: 'Removing from the graph',
  undo_fix: 'Undoing a change'
};

/** A model you taught goes by the name you gave it. */
const nameOf = (e: {id: string; label: string}, model: string) => (e.id.startsWith('mine-') ? e.label : model);

function stepLabel(e: JobEvent) {
  switch (e.type) {
    case 'tool': {
      if (e.name === 'do_action') {
        return toolLabel(String(e.args?.action || 'do_action'));
      }
      let what = TOOL_LABELS[e.name] || toolLabel(e.name);
      let ids = Array.isArray(e.args?.file_ids) ? e.args.file_ids.map((i: number) => `#${i}`).join(', ') : '';
      let walk = e.args?.from ? `${e.args.from}${e.args?.to ? ` to ${e.args.to}` : ''}` : '';
      let arg = e.args?.command || e.args?.find || e.args?.query || e.args?.pattern || e.args?.url || e.args?.path || e.args?.name || e.args?.type || walk || e.args?.conversation || ids
        || (e.args?.file_id != null ? `#${e.args.file_id}` : '');
      return arg ? `${what}: ${String(arg).slice(0, 90)}` : what;
    }
    case 'result':
      return `${TOOL_LABELS[e.name] || toolLabel(e.name)}: ${String(e.text || '').split('\n')[0].slice(0, 110)}`;
    case 'thinking':
      return 'Thinking';
    case 'permission':
      return `Asked you: ${e.label}`;
    case 'permission.done':
      return e.allowed ? 'You allowed it' : 'You didn’t allow it';
    case 'step':
      return `Done: ${e.label}`;
    case 'choose':
      return 'Asked which one you mean';
    case 'open':
      return `A button to ${e.label}`;
    case 'fix':
      return `Changed: ${String(e.text || '').split('\n')[0].slice(0, 110)}`;
    case 'plan':
      return `Plan: ${(e.items || []).length} parts`;
    case 'collection':
      return `${plural(e.count || 0, 'recording')} in the collection`;
    case 'phase':
      return e.text || e.phase;
    case 'call':
      return e.label === 'research' ? `Asking ${e.model}` : `Asking ${e.model}: ${e.label}`;
    default:
      return describe(e) || e.type;
  }
}

// Undo on a step the assistant took that has an undo (ADR-129)
function UndoStep({id}: {id: string}) {
  let [state, setState] = useState<'ready' | 'busy' | 'done'>('ready');
  if (state === 'done') {
    return <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>Undone</span>;
  }
  return (
    <Button size="S" variant="secondary" isPending={state === 'busy'} onPress={async () => {
      setState('busy');
      try {
        await undoStep(id);
        setState('done');
      } catch (err: any) {
        setState('ready');
        ToastQueue.negative(`Not undone: ${err.message}`, {timeout: 8000});
      }
    }}>Undo</Button>
  );
}

function stepDetail(e: JobEvent) {
  if (e.type === 'step') {
    return e.undo ? <UndoStep id={e.id} /> : undefined;
  }
  if (e.type === 'permission') {
    return <pre className={style({font: 'code-xs', whiteSpace: 'pre-wrap', margin: 0})}>{`${e.says}\n${JSON.stringify(e.args, null, 1).slice(0, 1200)}`}</pre>;
  }
  let text = e.type === 'plan' ? (e.items || []).map((p: string, i: number) => `${i + 1}. ${p}`).join('\n')
    : ['result', 'thinking', 'note', 'fix'].includes(e.type) ? String(e.text || '')
      : e.args ? JSON.stringify(e.args, null, 1) : '';
  if (!text) {
    return undefined;
  }
  return <pre className={style({font: 'code-xs', whiteSpace: 'pre-wrap', margin: 0})}>{text.slice(0, 1500)}</pre>;
}

// A page the AI gave a button to (its answer says so): only ever a page of this app.
function OpenPages({steps}: {steps: JobEvent[]}) {
  let pages = steps.filter((s, i) => s.type === 'open' && /^\/(?!\/)/.test(s.href || '') && steps.findIndex(x => x.type === 'open' && x.href === s.href) === i);
  if (!pages.length) {
    return null;
  }
  return (
    <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
      {pages.map(p => <Button key={p.href} size="S" variant="secondary" onPress={() => navigate(p.href)}>{`Open ${p.label}`}</Button>)}
    </div>
  );
}

function toMessages(messages: ChatMessage[]): Message[] {
  let out: Message[] = [];
  messages.forEach((m, i) => {
    if (m.role === 'user') {
      out.push({id: `u${i}`, role: 'user', text: m.content, meta: m.meta});
      return;
    }
    let steps = (m.meta?.steps || []) as JobEvent[];
    if (steps.length) {
      out.push({id: `s${i}`, role: 'status', text: plural(m.meta?.tool_calls ?? steps.filter(s => s.type === 'tool').length, 'step'), steps, status: m.meta?.status === 'failed' ? 'failed' : 'success', run: m.meta?.run_id});
    }
    let partial = m.meta?.status === 'failed' || m.meta?.status === 'stopped';
    out.push({id: `a${i}`, role: partial && !m.meta?.answer && m.content.startsWith('(') ? 'alert' : 'assistant', text: m.content, meta: m.meta, steps,
      run: m.meta?.run_id, resumable: partial});
  });
  return out;
}

// the element's width, kept current as it resizes
function useWidth(ref: RefObject<HTMLElement | null>) {
  let [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    let el = ref.current;
    if (!el) {
      return;
    }
    setWidth(el.getBoundingClientRect().width);
    let frame = 0;
    let observer = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => setWidth(el.getBoundingClientRect().width));
    });
    observer.observe(el);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
    };
  }, [ref]);
  return width;
}

const NARROW = 720;

function Sources({sources}: {sources: AskSource[]}) {
  let recs = sources.filter(s => s.kind === 'recording');
  let docs = sources.filter(s => s.kind === 'document');
  let web = sources.filter(s => s.kind === 'web');
  let files = sources.filter(s => s.kind === 'file');
  let talks = sources.filter(s => s.kind === 'conversation');
  return (
    <MessageSource label={plural(sources.length, 'source')}>
      <SourceList>
        {[
          ...recs.map(s => <SourceListItem key={`r${s.id}`} href={`/file/${s.id}`}>{`#${s.id} ${s.name}`}</SourceListItem>),
          ...docs.map(s => <SourceListItem key={`x${s.id}`} href={`/resource/x${s.id}`}>{`x${s.id} ${s.name}`}</SourceListItem>),
          ...web.map(s => <SourceListItem key={`w${s.n}`} href={s.url} target="_blank" rel="noreferrer">{`W${s.n} ${s.title || s.url}`}</SourceListItem>),
          ...files.map(s => <SourceListItem key={`f${s.n}`}>{`F${s.n} ${s.path}${s.lines?.length ? ` (line ${s.lines.slice(0, 5).join(', ')})` : ''}`}</SourceListItem>),
          ...talks.map(s => <SourceListItem key={`c${s.n}`} href={conversationHref(s)}>{`C${s.n} ${s.title || 'An earlier chat'}${s.about && s.about !== 'Ask' && s.about !== 'Chats' ? ` (${s.about})` : ''}`}</SourceListItem>)
        ]}
      </SourceList>
    </MessageSource>
  );
}

function modelKey(endpoint: string, model: string) {
  return `${endpoint}::${model}`;
}

const SEARCH_KINDS: {key: keyof AskSearch; label: string}[] = [
  {key: 'words', label: 'By their words'},
  {key: 'meaning', label: 'By meaning'},
  {key: 'graph', label: 'Through the knowledge graph'}
];

// A question from the assistant, waiting for the person's answer (ADR-129)
function QuestionCard({q}: {q: Question}) {
  let [busy, setBusy] = useState(false);
  let [gone, setGone] = useState(false);
  if (gone) {
    return null;
  }
  let reply = async (a: 'once' | 'chat' | 'no') => {
    setBusy(true);
    try {
      await answerQuestion(q.id, a);
      setGone(true);
    } catch (err: any) {
      ToastQueue.negative(err.message, {timeout: 8000});
      setGone(true);
    } finally {
      setBusy(false);
    }
  };
  let tone: 'notice' | 'informative' = q.risk === 'destructive' || q.risk === 'paid' ? 'notice' : 'informative';
  if (q.kind === 'plan') {
    return (
      <div role="group" aria-label="The assistant's plan" className={style({display: 'flex', flexDirection: 'column', gap: 8, padding: 12, borderRadius: 'lg', borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-300', backgroundColor: 'layer-2'})}>
        <Alert variant={tone}>{`The assistant's plan: ${q.goal}`}</Alert>
        <ol className={style({font: 'ui-sm', margin: 0, paddingStart: 20})}>
          {(q.steps ?? []).map((st, i) => (
            <li key={i}>{st.does}{st.risk === 'destructive' ? ' (deletes)' : st.risk === 'paid' ? ' (costs money: asks again)' : st.risk === 'local' ? ' (on this computer)' : ''}</li>
          ))}
        </ol>
        <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
          <Button size="S" variant="accent" isDisabled={busy} onPress={() => reply('chat')}>Run it all</Button>
          <Button size="S" variant="secondary" isDisabled={busy} onPress={() => reply('once')}>Step by step</Button>
          <Button size="S" variant="secondary" fillStyle="outline" isDisabled={busy} onPress={() => reply('no')}>Don’t do it</Button>
        </div>
      </div>
    );
  }
  return (
    <div role="group" aria-label="The assistant asks" className={style({display: 'flex', flexDirection: 'column', gap: 8, padding: 12, borderRadius: 'lg', borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-300', backgroundColor: 'layer-2'})}>
      <Alert variant={tone}>{`May the AI ${q.label.charAt(0).toLowerCase()}${q.label.slice(1)}? ${q.says}.`}</Alert>
      {q.args && Object.keys(q.args).length > 0 && (
        <details>
          <summary className={style({font: 'ui-sm', cursor: 'pointer'})}>What it would send</summary>
          <pre className={style({font: 'code-xs', whiteSpace: 'pre-wrap', margin: 0})}>{JSON.stringify(q.args, null, 1).slice(0, 2000)}</pre>
        </details>
      )}
      <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
        <Button size="S" variant="accent" isDisabled={busy} onPress={() => reply('once')}>Allow once</Button>
        {q.for_chat && <Button size="S" variant="secondary" isDisabled={busy} onPress={() => reply('chat')}>{q.local ? 'Allow in this chat' : 'Allow this in this chat'}</Button>}
        <Button size="S" variant="secondary" fillStyle="outline" isDisabled={busy} onPress={() => reply('no')}>Don’t allow</Button>
      </div>
    </div>
  );
}

/** The questions asked elsewhere that were taken up (a panel opened again doesn't ask them twice). */
const asked = new Set<string>();

/** A question that only a press answers yes to: anything but reading, or changing what can be changed back. */
function needsPress(q: Question): boolean {
  return (q.kind === 'plan' ? (q.steps ?? []).map(st => st.risk) : [q.risk]).some(r => r !== 'read' && r !== 'change');
}

function spokenQuestion(q: Question): string {
  let what = q.kind === 'plan' ? `This is the plan: ${(q.steps ?? []).map(st => st.does).join('. ')}.`
    : `May I ${q.label.charAt(0).toLowerCase()}${q.label.slice(1)}?`;
  return `${what} ${needsPress(q) ? 'Choose on the screen.' : 'Yes, or no?'}`;
}

export function AskPanel({suggestions = [], initial, chat, height = 640, onAnswered, scope, placeholder, assistant, onChat, with: with_, now, talk, page, find}: {
  suggestions?: string[]; initial?: string; onAnswered?: (r: AskResult | null) => void;
  /** A CSS height, or 'fit': the window's height less the header (as the chat panel's). */
  height?: number | string;
  /** A conversation to open (from a link to it). */
  chat?: number;
  /** A collection's or a recording's conversations: its own list, and every question asked within it. */
  scope?: AskScope;
  /** The prompt's hint (scoped: "Ask about <it>"). */
  placeholder?: string;
  /** The assistant's conversations (the dock, ADR-129): every app action is a tool, under the permission mode. */
  assistant?: boolean;
  /** Told when the conversation shown changes (the dock keeps it). */
  onChat?: (id: number | null) => void;
  /** The endpoint a new conversation starts with (from a link: one of your own models). */
  with?: string;
  /** A question asked elsewhere in the app, to ask as soon as it can be (each `n` once). */
  now?: {text: string; n: number};
  /** A conversation by voice to begin (each `n` once): hands-free, about these things if there are any. */
  talk?: {n: number; about: {ref: string; name: string}[]};
  /** The Chats page: every chat can be searched, narrowed, named, starred and deleted, and the address follows. */
  page?: boolean;
  /** The words the page's list opens with. */
  find?: string;
}) {
  let opts = useApi<AskOptions>('/api/ask/options');
  let hist = useHistory(!!page, find);
  let chats = useApi<ChatSummary[]>(page ? null : scope?.collection_id != null ? `/api/chats?collection=${scope.collection_id}`
    : scope?.file_id != null ? `/api/chats?file=${scope.file_id}` : '/api/chats');
  let o = opts.data;
  let [choice, setChoice] = useState<AskChoice | null>(null);
  let [models, setModels] = useState<Record<string, string[]>>({});
  let [chatId, setChatId] = useState<number | null>(null);
  let [messages, setMessages] = useState<Message[]>([]);
  let [value, setValue] = useState<PromptFieldValue>(() => new PromptFieldValue(initial ? [{type: 'text', text: initial}] : []));
  let [showList, setShowList] = useState(true);
  let [listOpen, setListOpen] = useState(false);
  // picking conversations to export or to make a collection from
  let [selecting, setSelecting] = useState(false);
  let [picked, setPicked] = useState<Set<number>>(new Set());
  let [dialog, setDialog] = useState<{kind: 'export' | 'collect'; chats: ChatPick} | {kind: 'changes'} | {kind: 'act'; act: ChatAct} | null>(null);
  // the chat that's open, as the list has it (it may be further down the list than what's shown)
  let [head, setHead] = useState<ChatHead | null>(null);
  let [run, setRun] = useState<{id: string; events: JobEvent[]; text: string; label: string} | null>(null);
  let [files, setFiles] = useState<AskAttachment[]>([]);
  // what a conversation by voice is about: its first question says so
  let [about, setAbout] = useState<{ref: string; name: string}[]>([]);
  useEffect(() => {
    if (talk) {
      startNew();
      setAbout(talk.about);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [talk?.n]);
  let [newDir, setNewDir] = useState('');
  let [dirProblem, setDirProblem] = useState('');
  let picker = useRef<HTMLInputElement>(null);
  let ctl = useRef<AbortController | null>(null);
  let root = useRef<HTMLDivElement>(null);
  let saving = useRef<number | undefined>(undefined);
  let narrow = useWidth(root) < NARROW;
  let fitted = useFit(root, height === 'fit');

  // a new conversation starts from the defaults (Ask settings); an earlier one comes back with its own
  useEffect(() => {
    if (o && !choice) {
      let own = with_ ? o.endpoints.find(e => e.id === with_) : undefined;  // (one of your models, from its page)
      setChoice(own ? {...defaultChoice(o), endpoint: own.id, model: own.model} : defaultChoice(o));
    }
  }, [o, choice]);

  // each endpoint's models, for the picker
  useEffect(() => {
    if (!o) {
      return;
    }
    for (let e of o.endpoints) {
      if (e.problem) {
        continue;
      }
      askModels(e.id).then(r => setModels(m => ({...m, [e.id]: r.models || []}))).catch(() => {});
    }
  }, [o]);

  // a change is this conversation's alone (kept with it once it has begun); the defaults stay as they are
  let change = (patch: Partial<AskChoice>) => {
    if (!choice) {
      return;
    }
    let next = {...choice, ...patch};
    if (patch.depth && patch.depth !== choice.depth && o) {
      ({steps: next.steps, minutes: next.minutes} = budgetFor(o.defaults, patch.depth));
      if (patch.depth === 'collect') {
        next.recordings = o.sources.recordings.available;  // a collection is made of recordings
      }
    }
    setChoice(next);
    if (chatId != null) {
      let id = chatId;
      window.clearTimeout(saving.current);
      saving.current = window.setTimeout(() => {
        saveChatSettings(id, next).catch(() => {});
      }, 400);
    }
  };

  useEffect(() => () => {
    ctl.current?.abort();
    window.clearTimeout(saving.current);
  }, []);

  let running = !!run;
  // the conversation shown, for whoever keeps it (the dock)
  useEffect(() => {
    onChat?.(chatId);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [chatId]);
  // what this conversation changed so far (read again when a step changes something, and when the answer is in)
  let changedSoFar = run ? run.events.filter(e => e.type === 'step' || e.type === 'fix').length : -1;
  let changes = useApi<{changes: ChatChange[]}>(chatId != null ? `/api/ask/chats/${chatId}/changes` : null);
  let reloadChanges = changes.reload;
  useEffect(() => {
    reloadChanges();
  }, [changedSoFar, reloadChanges]);
  let changed = changes.data?.changes || [];
  // the versions there are of its questions, and how its answers are marked (read again when an answer is in)
  let turns = useApi<Versions>(chatId != null && !run ? `/api/ask/chats/${chatId}/versions` : null);
  let numberOf = useMemo(() => new Map(messages.filter(m => m.role === 'user').map((m, i) => [m.id, i])), [messages]);
  let showVersion = async (version: number) => {
    try {
      await post(`/api/ask/chats/${chatId}/versions/${version}/show`);
      await open(chatId!);
      turns.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message || String(e));
    }
  };
  let questions = useMemo(() => (run ? waiting(run.events as any) : []), [run]);

  let asking = questions.at(-1) ?? null;
  // (asked by voice, answered by voice: what deletes, sends, costs or reaches files outside Fusion waits for a press)
  let answerAloud = async (q: Question, said: string) => {
    let a = yesOrNo(said);
    if (a === null) {
      speakReply('Say yes to allow it, or no.');
    } else if (a && needsPress(q)) {
      speakReply('This one needs a press. Choose on the screen.');
    } else {
      await answerQuestion(q.id, a ? 'once' : 'no').catch((e: any) => ToastQueue.negative(e.message, {timeout: 8000}));
    }
  };

  let follow = (id: string, base: Message[]) => {
    ctl.current?.abort();
    let c = new AbortController();
    ctl.current = c;
    setRun({id, events: [], text: '', label: 'Starting'});
    followAsk(id, ev => {
      setRun(r => {
        if (!r) {
          return r;
        }
        let next = {...r, events: r.events.length > 400 ? [...r.events.slice(-300), ev] : [...r.events, ev]};
        if (ev.type === 'text') {
          next.text = r.text + (ev.text || '');
        } else if (ev.type === 'restart') {
          next.text = '';
        }
        let d = ev.type === 'text' ? '' : stepLabel(ev);
        if (d && STEP_TYPES.includes(ev.type)) {
          next.label = d;
        }
        return next;
      });
    }, c.signal).then(view => {
      if (c.signal.aborted) {
        return;
      }
      finished(view, base);
    }, e => {
      if (!c.signal.aborted) {
        setRun(null);
        setMessages(ms => [...ms.filter(m => !m.id.startsWith('live')), {id: `x${Date.now()}`, role: 'alert', text: String(e?.message || e), run: id, resumable: true}]);
      }
    });
  };

  let finished = (view: AskRun, base: Message[]) => {
    setRun(r => {
      let res = view.result;
      let steps = (r?.events || []).filter(e => STEP_TYPES.includes(e.type) && e.type !== 'call' && e.type !== 'ai.waiting');
      let out: Message[] = [...base];
      if (steps.length) {
        out.push({id: `s${Date.now()}`, role: 'status', text: plural(res?.tool_calls ?? steps.filter(s => s.type === 'tool').length, 'step'), steps, status: view.status === 'done' ? 'success' : 'failed', run: view.id});
      }
      if (res?.answer) {
        out.push({id: `a${Date.now()}`, role: 'assistant', text: res.answer, meta: res, steps, run: view.id});
      }
      if (view.status !== 'done') {
        let why = view.status === 'cancelled' ? `Stopped after ${plural(res?.tool_calls ?? 0, 'step')}.` : `This question couldn't be finished: ${view.error || 'the AI didn’t answer'}.`;
        out.push({id: `x${Date.now()}`, role: 'alert', text: `${why} ${res?.found ? `What was found (${plural(res.found, 'result')}) is kept. ` : ''}Continue goes on from the last step.`, run: view.id, resumable: view.resumable});
      }
      setMessages(out);
      return null;
    });
    if (view.chat_id) {
      setChatId(view.chat_id);
    }
    chats.reload();
    hist.reload();
    if (view.result?.collection) {
      collectionsChanged();
    }
    onAnswered?.(view.result);
  };

  // the live answer and steps while a question runs
  let live: Message[] = useMemo(() => {
    if (!run) {
      return [];
    }
    let steps = run.events.filter(e => STEP_TYPES.includes(e.type));
    return [
      {id: 'live-status', role: 'status', text: run.label || 'Working', steps, status: 'pending'},
      ...(run.text ? [{id: 'live', role: 'assistant' as const, text: run.text, streaming: true}] : [])
    ];
  }, [run]);

  let items = useMemo(() => [...messages, ...live], [messages, live]);
  let lastAnswer = useMemo(() => messages.filter(m => m.role === 'assistant').at(-1), [messages]);

  // A chat opens at its end. The list can lose the end while its rows and pictures are still being measured (a slow
  // computer), so it's held there for a moment, until the person scrolls.
  let thread = useRef<HTMLDivElement>(null);
  let [opened, setOpened] = useState(0);
  let [options, setOptions] = useState(false);
  useEffect(() => {
    let box = thread.current;
    if (!opened || !box) {
      return;
    }
    let times = 0;
    let hold = window.setInterval(() => {
      let list = box.querySelector('[role="grid"]');
      if (list && list.scrollHeight - list.clientHeight - list.scrollTop > 1) {
        list.scrollTop = list.scrollHeight;
      }
      if (++times >= 30) {
        stop();
      }
    }, 100);
    let does = ['wheel', 'touchstart', 'pointerdown', 'keydown'] as const;
    let stop = () => {
      window.clearInterval(hold);
      does.forEach(d => box.removeEventListener(d, stop));
    };
    does.forEach(d => box.addEventListener(d, stop, {passive: true}));
    return stop;
  }, [opened]);

  let open = async (id: number) => {
    ctl.current?.abort();
    window.clearTimeout(saving.current);
    setRun(null);
    setChatId(id);
    let [c, own] = await Promise.all([
      get<{messages: ChatMessage[]}>(`/api/chats/${id}`).catch((e: any) => {
        setMessages([{id: 'x', role: 'alert', text: e.message}]);
        throw e;
      }),
      chatSettings(id).catch(() => null)
    ]);
    setMessages(toMessages(c.messages));
    setOpened(n => n + 1);
    if (own) {
      setChoice(choiceOf(own.settings, o ? defaultChoice(o) : own.defaults));
    }
  };

  // a conversation linked to (?chat=12): opened once
  useEffect(() => {
    if (chat && chat !== chatId) {
      open(chat).catch(() => {});
    } else if (page && !chat && chatId != null) {
      startNew();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [chat]);

  // Ask can do anything the app does, under the permission mode picked beside its question (ADR-154)
  let acts = !assistant && choice?.depth !== 'collect';
  let [mode, setModeState] = useMode();
  useEffect(() => {
    if (!assistant) {
      overview().then(v => setModeState(v.mode)).catch(() => {});
    }
  }, [assistant, setModeState]);
  // what was asked elsewhere: once, when the models are known and nothing else is being answered
  useEffect(() => {
    if (now && choice && !running && !asked.has(`${!!assistant}${now.n}`)) {
      asked.add(`${!!assistant}${now.n}`);
      setValue(new PromptFieldValue([]));
      if (problem) {
        setValue(new PromptFieldValue([{type: 'text', text: now.text}]));
      } else {
        void ask(now.text);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [now, choice, running]);

  // `instead`: another go at the conversation's question of that number; what was there is kept as a version
  let ask = async (question: string, instead?: number) => {
    if (!question.trim() || running || !choice) {
      return;
    }
    if (about.length && instead == null) {
      question = `About ${about.map(tagged).join(' and ')}: ${question}`;
      setAbout([]);
    }
    let attached = instead == null ? files : [];
    let before = messages;
    let from = instead == null ? -1 : messages.findIndex(m => numberOf.get(m.id) === instead);
    let base: Message[] = [...(from < 0 ? messages : messages.slice(0, from)), {id: `u${Date.now()}`, role: 'user', text: question,
      meta: attached.length ? {attachments: attached.map(f => ({name: f.name, size: f.size}))} : from < 0 ? undefined : messages[from].meta}];
    setMessages(base);
    if (instead == null) {
      setFiles([]);
    }
    try {
      // doing things in the app (ADR-154) goes step by step: room for more steps than a quick question
      let own = assistant ? {assistant: true, steps: Math.max(choice.steps || 0, 40), minutes: Math.max(choice.minutes || 0, 30)}
        : acts ? {act: true, steps: Math.max(choice.steps || 0, 24), minutes: Math.max(choice.minutes || 0, 15)} : {};
      let r = await startAsk({...choice, ...own, ...(scope || {}), question, chat_id: chatId, ...(instead == null ? {} : {instead_of: instead}),
        ...(attached.length ? {attachments: attached.map(f => ({name: f.name, data: f.data}))} : {})});
      if (r.chat_id) {
        setChatId(r.chat_id);
      }
      if (r.attempt) {
        // "continue" took up a question that stopped or failed: its earlier attempt gives way
        base = base.filter(m => m.run !== r.run || m.role === 'user');
        setMessages(base);
      }
      follow(r.run, base);
    } catch (e: any) {
      if (instead == null) {
        setFiles(attached);
      }
      setMessages([...(instead == null ? base : before), {id: `x${Date.now()}`, role: 'alert', text: e.message}]);
    }
  };

  let attach = async (list: FileList | null) => {
    if (!list?.length) {
      return;
    }
    try {
      let read = await Promise.all(Array.from(list).map(readAttachment));
      setFiles(f => [...f, ...read].slice(0, 20));
    } catch (e: any) {
      setMessages(ms => [...ms, {id: `x${Date.now()}`, role: 'alert', text: e.message}]);
    }
  };

  // a folder for this conversation alone: checked (and kept) by the server once the conversation has begun
  let addDir = async () => {
    let path = newDir.trim();
    if (!path || !choice) {
      return;
    }
    let dirs = Array.from(new Set([...(choice.dirs || []), path]));
    setDirProblem('');
    if (chatId != null) {
      try {
        let kept = await saveChatSettings(chatId, {dirs});
        setChoice({...choice, dirs: kept.settings.dirs || dirs});
      } catch (e: any) {
        setDirProblem(e.message);
        return;
      }
    } else {
      setChoice({...choice, dirs});
    }
    setNewDir('');
  };

  let removeDir = (d: string) => change({dirs: (choice?.dirs || []).filter(x => x !== d)});

  let resume = async (id: string, withModel: boolean) => {
    if (running || !choice) {
      return;
    }
    // the run's earlier attempt gives way: its steps come back with the rest of the run's events
    let base = messages.filter(m => m.run !== id || m.role === 'user');
    setMessages(base);
    try {
      await retryAsk(id, withModel ? {endpoint: choice.endpoint, model: choice.model} : {});
      follow(id, base);
    } catch (e: any) {
      setMessages([...base, {id: `x${Date.now()}`, role: 'alert', text: e.message, run: id, resumable: false}]);
    }
  };

  let startNew = () => {
    ctl.current?.abort();
    window.clearTimeout(saving.current);
    setRun(null);
    setChatId(null);
    setMessages([]);
    setFiles([]);
    setDirProblem('');
    setListOpen(false);
    setChoice(o ? defaultChoice(o) : null);
  };

  let list: ChatSummary[] = page ? hist.chats : chats.data || [];
  let mine = page ? (hist.chats.find(c => c.id === chatId) || (head?.id === chatId ? head : null)) : null;
  useEffect(() => {
    if (mine) {
      setHead(mine);
    }
  }, [mine]);
  // one opened from a link, a search or the last visit may be further down than the list goes
  let far = page && chatId != null && !mine && !hist.loading;
  useEffect(() => {
    if (far) {
      get<{chats: ChatHead[]}>(`/api/ask/history?id=${chatId}&own=1`).then(r => r.chats[0] && setHead(r.chats[0]), () => {});
    }
  }, [far, chatId]);
  let gone = (ids: number[]) => {
    if (chatId != null && ids.includes(chatId)) {
      startNew();
    }
    setSelecting(false);
    setPicked(new Set());
  };
  let empty = messages.length === 0 && !run;
  let problem = o && !o.ai.ready && choice?.endpoint === 'main' ? `Set up an AI provider in Settings first (${o.ai.problem}).` : undefined;
  // the model's own search goes with the model: OpenAI's, Anthropic's and Gemini's have one
  let chosen = o?.endpoints.find(e => e.id === choice?.endpoint);
  let ownSearch = !!chosen && (['openai', 'anthropic'].includes(chosen.provider) || chosen.base_url.includes('generativelanguage.googleapis.com'));
  let usableWeb = (o?.sources.web.backends || []).filter(b => b.usable && (b.name !== 'model' || ownSearch));
  let sourcesLabel = choice ? [
    choice.recordings && 'Recordings',
    choice.conversations && 'Chats',
    choice.web && 'Web',
    (choice.folders.length + (choice.dirs?.length || 0)) && plural(choice.folders.length + (choice.dirs?.length || 0), 'folder')
  ].filter(Boolean).join(', ') || 'No sources' : 'Sources';
  let meaning = o?.sources.meaning;
  let graph = o?.sources.graph;
  let kindNote = (key: keyof AskSearch) => {
    if (key === 'meaning') {
      if (!meaning || meaning.problem) {
        return meaning?.problem ? ` (${meaning.problem})` : '';
      }
      return meaning.indexed ? ` (${meaning.indexed} of ${plural(meaning.recordings, 'recording')} indexed)` : ' (not built yet: Settings › Search and chats)';
    }
    if (key === 'graph') {
      return graph?.available ? ` (${plural(graph.entities, 'name')})` : ' (nothing in it yet)';
    }
    return '';
  };

  let togglePick = (id: number, on: boolean) => setPicked(p => {
    let next = new Set(p);
    if (on) {
      next.add(id);
    } else {
      next.delete(id);
    }
    return next;
  });
  let pickedList = list.filter(c => picked.has(c.id)).map(c => c.id);

  let selectBar = list.length > 0 && (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <div className={style({display: 'flex', gap: 4, alignItems: 'center', flexWrap: 'wrap'})}>
        <ActionButton size="S" isQuiet onPress={() => {
          setSelecting(!selecting);
          setPicked(new Set());
        }}>{selecting ? 'Done' : 'Select'}</ActionButton>
        {!selecting && <ActionButton size="S" isQuiet onPress={() => setDialog({kind: 'export', chats: page ? hist.all : scope ? list.map(c => c.id) : 'all'})}>{page && (hist.asked || hist.show !== 'all') ? 'Export these' : 'Export all'}</ActionButton>}
        {selecting && (
          <ActionButton size="S" isQuiet onPress={() => setPicked(pickedList.length === list.length ? new Set() : new Set(list.map(c => c.id)))}>
            {pickedList.length === list.length ? 'Clear' : 'Select all'}
          </ActionButton>
        )}
      </div>
      {selecting && (
        <div className={style({display: 'flex', gap: 4, alignItems: 'center', flexWrap: 'wrap'})}>
          <span aria-live="polite" className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{`${pickedList.length} selected`}</span>
          <ActionButton size="S" isDisabled={!pickedList.length} onPress={() => setDialog({kind: 'export', chats: pickedList})}>Export</ActionButton>
          <ActionButton size="S" isDisabled={!pickedList.length} onPress={() => setDialog({kind: 'collect', chats: pickedList})}>Make a collection</ActionButton>
          {page && <ActionButton size="S" isDisabled={!pickedList.length} onPress={() => setDialog({kind: 'act', act: {kind: 'delete', chats: list.filter(c => picked.has(c.id))}})}>Delete</ActionButton>}
        </div>
      )}
    </div>
  );

  let historyList = (
    <>
      {page && <HistoryFilter h={hist} />}
      {selectBar}
      {!list.length && !(page && (hist.loading || hist.asked || hist.show !== 'all')) && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{page ? 'Your chats are kept here. Import brings in the ones you had in other apps.' : 'Chats are kept here.'}</span>}
      {list.map(c => {
        let item = (
          <button key={c.id} type="button" onClick={() => {
            setListOpen(false);
            open(c.id);
          }} aria-current={c.id === chatId ? 'true' : undefined} className={historyItem({isCurrent: c.id === chatId})}>
            <span className={style({font: 'ui-sm', display: 'block', truncate: true})}>{plainly(c.title || '')}</span>
            <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{[(c as ChatHead).starred && '★', (c as ChatHead).source && (c as ChatHead).source !== 'fusion' && appName((c as ChatHead).source), ago(c.updated), c.questions && plural(c.questions, 'question')].filter(Boolean).join(' · ')}</span>
            {(c as ChatHead).snippet && <small>{plainly((c as ChatHead).snippet!)}</small>}
          </button>
        );
        if (page && !selecting) {
          item = (
            <div key={c.id} className="fu-chatrow">
              {item}
              <ChatMenu quiet c={c as ChatHead} onAct={act => setDialog({kind: 'act', act})} onExport={() => setDialog({kind: 'export', chats: [c.id]})} />
            </div>
          );
        }
        return selecting ? (
          <div key={c.id} className={style({display: 'flex', alignItems: 'center', gap: 4, minWidth: 0})}>
            <Checkbox aria-label={`Select ${c.title || `chat ${c.id}`}`} isSelected={picked.has(c.id)} onChange={on => togglePick(c.id, on)} />
            <div className={style({flexGrow: 1, minWidth: 0})}>{item}</div>
          </div>
        ) : item;
      })}
      {page && hist.canMore && <ActionButton isQuiet onPress={hist.more}>Show more</ActionButton>}
    </>
  );

  let side = !narrow && showList;
  let listing = narrow && listOpen;

  let controls = choice && o && (
    <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
      <Picker aria-label="Model" size="S" value={modelKey(choice.endpoint, choice.model)} styles={style({width: {default: 220, isPage: 144}})({isPage: !!page})}
        onChange={k => {
          let [endpoint, ...rest] = String(k).split('::');
          change({endpoint, model: rest.join('::')});
        }}>
        {o.endpoints.map(e => {
          let names = Array.from(new Set([...(models[e.id] || []), e.model, e.id === choice.endpoint ? choice.model : ''].filter(Boolean)));
          return (
            <PickerSection key={e.id} id={e.id}>
              <Header><Heading>{e.problem ? `${e.label} (${e.problem})` : e.label}</Heading></Header>
              {names.map(m => <PickerItem key={modelKey(e.id, m)} id={modelKey(e.id, m)} textValue={nameOf(e, m)}>{nameOf(e, m)}</PickerItem>)}
            </PickerSection>
          );
        })}
      </Picker>
      <div className="fu-segwrap">
      <SegmentedControl aria-label="How deep" selectedKey={choice.depth} onSelectionChange={k => change({depth: k as AskDepth})}>
        <SegmentedControlItem id="quick">Quick</SegmentedControlItem>
        <SegmentedControlItem id="deep">Deep research</SegmentedControlItem>
        <SegmentedControlItem id="collect" isDisabled={!o.sources.recordings.available}>Build a collection</SegmentedControlItem>
      </SegmentedControl>
      </div>
      <DialogTrigger>
        <ActionButton size="S">{sourcesLabel}</ActionButton>
        <Popover>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 8, padding: 4, maxWidth: 360})}>
            <span className={style({font: 'title-sm'})}>What the AI may use</span>
            <Checkbox isSelected={choice.recordings} isDisabled={!o.sources.recordings.available || choice.depth === 'collect'} onChange={v => change({recordings: v})}>
              {`Your recordings${o.sources.recordings.count != null ? ` (${o.sources.recordings.count})` : ''}`}
            </Checkbox>
            {choice.recordings && (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 4, paddingStart: 24})} role="group" aria-label="How the recordings may be searched">
                <span className={style({font: 'detail-sm', color: 'neutral-subdued'})}>Searched (the AI picks the way)</span>
                {SEARCH_KINDS.map(k => (
                  <Checkbox key={k.key} size="S" isSelected={choice.search[k.key]}
                    isDisabled={(k.key === 'meaning' && !meaning?.available) || (k.key === 'graph' && !graph?.available)}
                    onChange={v => change({search: {...choice.search, [k.key]: v}})}>
                    {`${k.label}${kindNote(k.key)}`}
                  </Checkbox>
                ))}
                <Checkbox size="S" isSelected={!!choice.fixes} onChange={v => change({fixes: v})}>
                  Fix transcripts and the graph
                </Checkbox>
                {choice.fixes && (
                  <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                    The AI may correct misheard words, speakers, names and duplicates. Each one is listed under Changes above the chat, with Undo.
                  </span>
                )}
              </div>
            )}
            <Checkbox isSelected={choice.conversations} onChange={v => change({conversations: v})}>
              {`Earlier chats${o.sources.conversations ? ` (${o.sources.conversations.count})` : ''}`}
            </Checkbox>
            <Checkbox isSelected={choice.web} isDisabled={!usableWeb.length} onChange={v => change({web: v})}>
              {usableWeb.length ? `The web (${usableWeb.map(b => b.label).join(', then ')})` : 'The web (set up a search in Settings › Search and chats)'}
            </Checkbox>
            {o.sources.folders.length ? (
              <>
                <span className={style({font: 'detail-sm', color: 'neutral-subdued', marginTop: 4})}>Folders on this computer (read only)</span>
                {o.sources.folders.map(f => (
                  <Checkbox key={f.id} isSelected={choice.folders.includes(f.id)} isDisabled={!f.ok}
                    onChange={v => change({folders: v ? [...choice.folders, f.id] : choice.folders.filter(x => x !== f.id)})}>
                    {`${f.label}${f.ok ? '' : ' (not found)'}`}
                  </Checkbox>
                ))}
              </>
            ) : (
              <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>No folders in Settings › Search and chats yet.</span>
            )}
            <span className={style({font: 'detail-sm', color: 'neutral-subdued', marginTop: 4})}>This chat’s own folders (read only; nothing outside them)</span>
            {(choice.dirs || []).map(d => (
              <div key={d} className={style({display: 'flex', gap: 4, alignItems: 'center'})}>
                <span className={style({font: 'body-xs', flexGrow: 1, truncate: true})} title={d}>{d}</span>
                <ActionButton size="XS" isQuiet onPress={() => removeDir(d)} aria-label={`Remove ${d}`}><Text>Remove</Text></ActionButton>
              </div>
            ))}
            <form onSubmit={e => {
              e.preventDefault();
              addDir();
            }} className={style({display: 'flex', gap: 4, alignItems: 'end'})}>
              <TextField aria-label="Add a folder" size="S" value={newDir} onChange={v => {
                setNewDir(v);
                setDirProblem('');
              }} placeholder="/Users/me/Documents/project" styles={style({flexGrow: 1})}
                errorMessage={dirProblem} isInvalid={!!dirProblem} />
              <ActionButton size="S" type="submit" isDisabled={!newDir.trim()}><Add /><Text>Add</Text></ActionButton>
            </form>
            {o.sandbox && (o.machines?.length ?? 0) > 1 && (
              <RunOnPicker label="Run the shell on" value={choice.sandbox_on} onChange={v => change({sandbox_on: v})} />
            )}
            {o.sandbox && (
              <Checkbox size="S" isSelected={!!choice.sandbox_write} onChange={v => change({sandbox_write: v})}>
                Let the shell change these folders
              </Checkbox>
            )}
            {o.sandbox && (
              <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                The AI has a shell in a sandbox with no network: it sees only these folders and the attachments, read only unless you tick the box.
              </span>
            )}
            <span className={style({font: 'body-xs', color: 'neutral-subdued', marginTop: 4})}>
              {chatId != null ? 'These are this chat’s own: changing them doesn’t change the defaults (Sources and models).' : 'A new chat starts from the defaults (Sources and models); what you change here is kept with it.'}
            </span>
          </div>
        </Popover>
      </DialogTrigger>
      <DialogTrigger>
        <ActionButton size="S">{`${plural(choice.steps, 'step')} · ${choice.minutes} min${choice.report ? ' · report' : ''}`}</ActionButton>
        <Popover>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12, padding: 4, width: 280})}>
            <span className={style({font: 'title-sm'})}>Budget for this question</span>
            <NumberField label="Steps (searches and reads)" value={choice.steps} minValue={o.limits.steps[0]} maxValue={o.limits.steps[1]} onChange={v => change({steps: v || 1})} />
            <NumberField label="Time limit (minutes)" value={choice.minutes} minValue={o.limits.minutes[0]} maxValue={o.limits.minutes[1]} onChange={v => change({minutes: v || 1})} />
            {choice.web && <NumberField label="Web pages to read" value={choice.pages} minValue={o.limits.pages[0]} maxValue={o.limits.pages[1]} onChange={v => change({pages: v ?? 0})} />}
            <Switch isSelected={choice.report} onChange={v => change({report: v})}>Also write a report</Switch>
            <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{choice.depth === 'collect'
              ? 'When a budget runs out, the collection is made from what was found so far.'
              : 'When a budget runs out, the AI answers from what it found.'}</span>
          </div>
        </Popover>
      </DialogTrigger>
    </div>
  );

  // on the Chats page, an open chat has its name, the way to the list and what's done with it in one row
  let named = !!page && !!mine && !listing;
  // on a phone the chat itself gets the room: the model, sources and limits are behind Options
  let compact = narrow && named;
  let lists = narrow ? (
      <ActionButton isQuiet onPress={() => setListOpen(!listOpen)}>
        {listing ? <ChevronLeft /> : <History />}
        <Text>{listing ? 'Back to the chat' : `${page ? 'Your chats' : 'History'}${(page ? hist.total : list.length) ? ` (${(page ? hist.total : list.length).toLocaleString()})` : ''}`}</Text>
      </ActionButton>
    ) : (
      <ActionButton isQuiet onPress={() => setShowList(!showList)} aria-label={showList ? 'Hide your chats' : 'Show your chats'}><History /></ActionButton>
    );
  let more = chatId != null && (
    <>
      {!named && <ActionButton isQuiet onPress={() => setDialog({kind: 'export', chats: [chatId!]})}><Text>Export</Text></ActionButton>}
      <ActionButton isQuiet onPress={() => setDialog({kind: 'collect', chats: [chatId!]})}><Text>Make a collection</Text></ActionButton>
      {changed.length > 0 && <ActionButton isQuiet onPress={() => setDialog({kind: 'changes'})}><Text>{`Changes (${changed.length})`}</Text></ActionButton>}
    </>
  );

  let tools: Turns | null = chatId == null ? null : {
    data: turns.data,
    busy: running,
    numberOf: id => numberOf.get(id),
    asked: id => messages.slice(0, messages.findIndex(m => m.id === id)).filter(m => m.role === 'user').at(-1),
    ask: (q, instead) => void ask(q, instead),
    show: v => void showVersion(v),
    marked: turns.reload
  };
  return (
    <div ref={root} className={style({display: 'flex', gap: 16, minHeight: 0, minWidth: 0, width: 'full'})} style={{height: compact ? `max(${options ? 760 : 560}px, calc(100dvh - 120px))` : height === 'fit' ? (fitted ?? 480) : height}}>
      {side && (
        <nav aria-label="Your chats" className={style({width: {default: 240, isPage: 300}, flexShrink: 0, display: 'flex', flexDirection: 'column', gap: 8, overflowY: 'auto', borderWidth: 0, borderEndWidth: 1, borderStyle: 'solid', borderColor: 'gray-200', paddingEnd: 12})({isPage: !!page})}>
          <ActionButton onPress={startNew} styles={style({flexShrink: 0})}><Add /><Text>New chat</Text></ActionButton>
          {!page && <span className={style({font: 'detail-sm', color: 'neutral-subdued', marginTop: 8})}>History</span>}
          {historyList}
        </nav>
      )}
      <div className={style({flexGrow: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: 8})}>
        {named && mine && (
          <div className="fu-chatname">
            {!compact && lists}
            <h2>{plainly(mine.title || '')}</h2>
            {mine.source !== 'fusion' && (/^https:\/\//.test(mine.url || '')
              ? <a href={mine.url} target="_blank" rel="noreferrer">{`From ${appName(mine.source)}`}</a> : <span>{`From ${mine.source === 'other' ? 'another app' : appName(mine.source)}`}</span>)}
            <ChatMenu c={mine} onAct={act => setDialog({kind: 'act', act})} onExport={() => setDialog({kind: 'export', chats: [mine.id]})} />
            {!compact && <span className="fu-chatdo">{more}</span>}
          </div>
        )}
        <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
          {(!named || compact) && lists}
          {!side && !listing && (messages.length > 0 || chatId != null) && <ActionButton isQuiet onPress={startNew}><Add /><Text>New chat</Text></ActionButton>}
          {compact && <ToggleButton isQuiet isSelected={options} onChange={setOptions}>Options</ToggleButton>}
          {!listing && (!compact || options) && controls}
          {!listing && (!named || (compact && options)) && more}
        </div>
        {listing ? (
          <nav aria-label="Your chats" className={style({flexGrow: 1, minHeight: 0, overflowY: 'auto', display: 'flex', flexDirection: 'column', gap: 4})}>
            <ActionButton onPress={startNew} styles={style({alignSelf: 'start', marginBottom: 8})}><Add /><Text>New chat</Text></ActionButton>
            {historyList}
          </nav>
        ) : (
          <div ref={thread} className={style({flexGrow: 1, minHeight: 0})}>
            <TurnsContext.Provider value={tools}>
            <Chat>
              <Thread items={items} aria-label="Conversation" styles={style({height: 'full'})}>
                {m => {
                  switch (m.role) {
                    case 'user':
                      return (
                        <ThreadItem id={m.id} textValue={m.text} styles={style({display: 'flex', flexDirection: 'column', alignItems: 'end', gap: 4})}>
                          <UserMessage><Asked text={m.text} /></UserMessage>
                          <ChatFiles chat={m.id.startsWith('u') && m.id.length < 12 ? chatId : null} files={m.meta?.attachments} />
                          <QuestionTools id={m.id} text={m.text} />
                        </ThreadItem>
                      );
                    case 'status':
                      return (
                        <ThreadItem id={m.id} textValue={m.text}>
                          <ResponseStatus status={m.status} defaultExpanded={m.status === 'pending'}>
                            <ResponseStatusTitle pixelLoader={choice?.depth === 'quick' ? comment : mag}>{m.status === 'pending' ? m.text : `${m.status === 'failed' ? 'Stopped' : 'Done'} in ${m.text}`}</ResponseStatusTitle>
                            {!!m.steps?.length && (
                              <ResponseStatusPanel>
                                <ExecutionTrace>
                                  {m.steps.slice(-60).map((s, i, arr) => (
                                    <ExecutionTraceItem key={i} status={m.status === 'pending' && i === arr.length - 1 ? 'pending' : s.type === 'ai.retry' ? 'failed' : 'success'} detail={stepDetail(s)}>
                                      {stepLabel(s)}
                                    </ExecutionTraceItem>
                                  ))}
                                </ExecutionTrace>
                              </ResponseStatusPanel>
                            )}
                          </ResponseStatus>
                        </ThreadItem>
                      );
                    case 'alert':
                      return (
                        <ThreadItem id={m.id} textValue={m.text}>
                          <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
                            <Alert variant="negative">{m.text}</Alert>
                            {m.run && m.resumable && (
                              <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
                                <Button size="S" variant="accent" onPress={() => resume(m.run!, false)} isDisabled={running}>Continue</Button>
                                <Button size="S" variant="secondary" onPress={() => resume(m.run!, true)} isDisabled={running}>{`Continue with ${choice?.model || 'the model picked'}`}</Button>
                              </div>
                            )}
                          </div>
                        </ThreadItem>
                      );
                    default: {
                      let res = m.meta as AskResult | undefined;
                      return (
                        <ThreadItem id={m.id} textValue={m.text} isStreaming={m.streaming}>
                          <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
                            <Markdown text={linkSources(m.text, res?.sources)} />
                            <ChatFiles chat={chatId} files={m.meta?.attachments} />
                            {/* a few things it could do: press one, or say it (ADR-154) */}
                            {m.id === lastAnswer?.id && !running && (m.steps || []).filter(s => s.type === 'choose').map((s, i) => (
                              <div key={i} role="group" aria-label="Which do you mean?" className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
                                {(s.of as string[]).map(w => <Button key={w} size="S" variant="secondary" onPress={() => ask(w)}>{w}</Button>)}
                              </div>
                            ))}
                            {!!m.steps?.length && <OpenPages steps={m.steps} />}
                            {!!res?.sources?.length && <Sources sources={res.sources} />}
                            {res && (res.status === 'budget' || res.fell_back || res.model) && (
                              <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                                {[res.model && `${nameOf(o?.endpoints.find(e => e.id === res.endpoint || e.model === res.model) || {id: '', label: ''}, res.model)}${res.fell_back ? ' (the fallback model)' : ''}`,
                                  !!res.tool_calls && plural(res.tool_calls, 'step'),
                                  res.pages ? plural(res.pages, 'page') : '',
                                  res.status === 'budget' && `answered when it ran out of ${res.cut}`].filter(Boolean).join(' · ')}
                              </span>
                            )}
                            {res?.report_id && (
                              <span className={style({font: 'body-sm'})}>The report is saved with the AI notes (<a href={`/api/docs/${res.report_id}/download`} onClick={e => {
                                e.preventDefault();
                                download(`/api/docs/${res.report_id}/download`);
                              }}>download it</a>).</span>
                            )}
                            {!m.streaming && <AnswerTools id={m.id} run={m.run} />}
                          </div>
                        </ThreadItem>
                      );
                    }
                  }
                }}
              </Thread>
              {problem && <Alert variant="notice">{problem}</Alert>}
              {opts.error && <Alert variant="negative">{`Chats can’t answer now: ${opts.error.message}`}</Alert>}
              {empty && !problem && suggestions.length > 0 && (
                <MessageSuggestionList title="Try asking">
                  {suggestions.map(s => <MessageSuggestion key={s} onPress={() => setValue(new PromptFieldValue([{type: 'text', text: s}]))}>{s}</MessageSuggestion>)}
                </MessageSuggestionList>
              )}
              {acts && <ModeWarning mode={mode} />}
              {questions.map(q => <QuestionCard key={q.id} q={q} />)}
              {about.length > 0 && (
                <div className="fu-about">
                  <div className="fu-mic-text"><span>{`Your next question is about ${about.map(a => a.name).join(', ')}.`}</span></div>
                  <ActionButton size="S" isQuiet onPress={() => setAbout([])}><Text>About anything</Text></ActionButton>
                </div>
              )}
              <VoiceLive />
              <PromptField
                value={value}
                onChange={setValue}
                isGenerating={running}
                onStop={() => run && stopAsk(run.id).catch(() => {})}
                aiDisclaimer={named && messages.length > 0
                  ? 'The AI you picked is sent this chat and what it reads for you. Check what matters against the source.'
                  : assistant
                  ? 'The assistant acts in Fusion with the AI you picked. It asks before what your permission mode says it should; each step it took shows here, with Undo where it can be undone.'
                  : acts ? 'Answers come from the AI you picked, which is sent the parts of your recordings, pages and files it reads. Check what matters against the source. It can also do things in Fusion, and asks first as your permission mode says.'
                    : 'Answers come from the AI you picked, which is sent the parts of your recordings, pages and files it reads. Check what matters against the source.'}
                onSubmit={v => {
                  if (problem) {
                    return;
                  }
                  let q = question(v);
                  setValue(new PromptFieldValue([]));
                  ask(q);
                }}>
                <PromptTokenField completionTrigger={AT} renderCompletions={completions} menuWidth={320} placeholder={problem || (choice?.depth === 'collect' ? 'Describe the recordings to collect, such as every talk about the product launch in London' : placeholder || (assistant ? 'Ask Fusion to find, organise, clean, train or set up something' : 'Ask a question, or say what to do in Fusion'))} pixelLoader={choice?.depth === 'quick' ? comment : mag} />
                <PromptFieldToolbar>
                  <input ref={picker} type="file" multiple hidden onChange={e => {
                    attach(e.currentTarget.files);
                    e.currentTarget.value = '';
                  }} />
                  <ActionButton size="S" isQuiet onPress={() => picker.current?.click()} isDisabled={running} aria-label="Attach files"><Add /><Text>Attach</Text></ActionButton>
                  {acts && mode && <ModePicker mode={mode} />}
                  {files.map((f, i) => (
                    <ActionButton key={`${f.name}${i}`} size="XS" isQuiet onPress={() => setFiles(fs => fs.filter((_, j) => j !== i))} aria-label={`Remove ${f.name}`}>
                      <Text>{`${f.name} ✕`}</Text>
                    </ActionButton>
                  ))}
                  {/* voice: talk to ask, the answer spoken back (ADR-131) */}
                  <VoiceControls busy={running} disabled={!!problem || !choice} start={talk?.n}
                    reply={lastAnswer ? {id: lastAnswer.id, text: lastAnswer.text} : null}
                    writing={run?.text}
                    question={asking && {id: asking.id, text: spokenQuestion(asking)}}
                    onInterrupt={() => run && stopAsk(run.id).catch(() => {})}
                    onTranscript={said => (asking ? answerAloud(asking, said) : ask(said))} />
                  <div style={{marginInlineStart: 'auto'}}>
                    <PromptFieldSubmitButton />
                  </div>
                </PromptFieldToolbar>
              </PromptField>
            </Chat>
            </TurnsContext.Provider>
          </div>
        )}
      </div>
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog?.kind === 'export' && <ExportChatsDialog chats={dialog.chats} />}
        {dialog?.kind === 'changes' && chatId != null && <ChatChangesDialog chat={chatId} changes={changed} onChanged={reloadChanges} />}
        {dialog?.kind === 'act' && <ChatActDialog act={dialog.act} onGone={gone} />}
        {dialog?.kind === 'collect' && <CollectFromChatsDialog chats={dialog.chats} />}
      </DialogContainer>
    </div>
  );
}

const historyItem = style({
  display: 'block',
  textAlign: 'start',
  width: 'full',
  paddingX: 8,
  paddingY: 8,
  borderRadius: 'default',
  borderWidth: 0,
  cursor: 'pointer',
  color: 'neutral',
  backgroundColor: {default: 'transparent', isCurrent: 'gray-100'}
});
