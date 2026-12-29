// A conversation with the AI, built from the Spectrum AI components: the thread, what the model did (tools,
// steps), the answer as it streams, its sources, and the prompt. Every conversation is saved; the history
// (a column beside the thread, or behind the History button when the panel is narrow) reopens earlier ones
// with the steps they took.
import {RefObject, useEffect, useLayoutEffect, useMemo, useRef, useState} from 'react';
import {
  Chat, Thread, ThreadItem, UserMessage, ResponseStatus, ResponseStatusTitle, ResponseStatusPanel, ExecutionTrace,
  ExecutionTraceItem, MessageSource, SourceList, SourceListItem, MessageSuggestion, MessageSuggestionList, Alert,
  PromptField, PromptFieldSubmitButton, PromptFieldToolbar, PromptFieldValue, PromptTokenField
} from '@react-spectrum/ai';
import {comment, mag} from '@react-spectrum/ai/loader';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import ChevronLeft from '@react-spectrum/s2/icons/ChevronLeft';
import History from '@react-spectrum/s2/icons/History';
import {Asked, AT, completions, question} from '../mention/ask';
import {get, useApi, ChatSummary, ChatMessage} from '../api';
import {ago, plural} from '../format';
import {describe, JobEvent, useJob, toolLabel} from '../jobs';
import {Markdown} from './Markdown';
import {download} from '../download';

interface Message {
  id: string;
  role: 'user' | 'assistant' | 'status' | 'alert';
  text: string;
  meta?: any;
  steps?: JobEvent[];
  status?: 'pending' | 'success' | 'failed';
  streaming?: boolean;
}

export interface SendOptions {
  deep: boolean;
  report: boolean;
}

interface Props {
  listUrl: string;
  send: (question: string, chatId: number | null, opts: SendOptions) => Promise<{job: string}>;
  suggestions?: string[];
  /** A question to start from (written in the box, not sent). */
  initial?: string;
  placeholder?: string;
  canGoDeep?: boolean;
  /** A CSS height, or 'fit': down to the bottom of the window from wherever the panel starts (so the prompt is
   *  always on screen, even before a sticky side panel has scrolled up). */
  height?: number | string;
  disabled?: string;   // why it can't be used (AI not set up)
  onAnswered?: (result: any) => void;
}

function toMessages(messages: ChatMessage[]): Message[] {
  let out: Message[] = [];
  messages.forEach((m, i) => {
    if (m.role === 'user') {
      out.push({id: `u${i}`, role: 'user', text: m.content});
    } else {
      let steps = (m.meta?.steps || []) as JobEvent[];
      if (steps.length) {
        out.push({id: `s${i}`, role: 'status', text: `${plural(m.meta?.tool_calls ?? steps.filter(s => s.type === 'tool').length, 'step')}`, steps, status: 'success'});
      }
      out.push({id: `a${i}`, role: 'assistant', text: m.content, meta: m.meta});
    }
  });
  return out;
}

function stepLabel(e: JobEvent) {
  if (e.type === 'tool') {
    return describe(e) || toolLabel(e.name);
  }
  if (e.type === 'result') {
    return `${toolLabel(e.name)}: got ${String(e.text || '').split('\n').length} lines`;
  }
  if (e.type === 'thinking') {
    return 'Thinking';
  }
  return describe(e) || e.type;
}

function stepDetail(e: JobEvent) {
  let text = e.type === 'result' || e.type === 'thinking' || e.type === 'note' ? String(e.text || '') : e.args ? (typeof e.args === 'string' ? e.args : JSON.stringify(e.args, null, 1)) : '';
  if (!text) {
    return undefined;
  }
  return <pre className={style({font: 'code-xs', whiteSpace: 'pre-wrap', margin: 0})}>{text.slice(0, 1500)}</pre>;
}

// Below this width the history column would squeeze the conversation (the recording page's side panel is
// 380-480px), so it moves behind the History button instead.
const NARROW = 620;

// The element's width, kept current as it resizes. Measured in a frame callback so a layout change it causes
// never re-triggers the observer in the same frame (the "ResizeObserver loop" warning).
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

// The height that takes an element from where it starts down to the bottom of the window (never less than
// `min`), followed as the page scrolls or the window resizes.
export function useFit(ref: RefObject<HTMLElement | null>, enabled: boolean, min = 360, gap = 24) {
  let [height, setHeight] = useState<number | null>(null);
  useLayoutEffect(() => {
    let el = ref.current;
    if (!enabled || !el) {
      return;
    }
    // the window less the header and a margin: the page scrolls, so it's sized to the window, not to where it is
    // on the page now (measured on scroll, its height changed under the scroll and the page jumped)
    let measure = () => setHeight(Math.max(min, Math.round(window.innerHeight - 64 - 2 * gap)));
    let frame = 0;
    let later = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(measure);
    };
    measure();
    window.addEventListener('resize', later);
    return () => {
      window.removeEventListener('resize', later);
      cancelAnimationFrame(frame);
    };
  }, [ref, enabled, min, gap]);
  return height;
}

export function ChatPanel({listUrl, send, suggestions = [], placeholder = 'Ask a question', canGoDeep, height = 640, disabled, onAnswered, initial}: Props) {
  let chats = useApi<ChatSummary[]>(listUrl);
  let [chatId, setChatId] = useState<number | null>(null);
  let [messages, setMessages] = useState<Message[]>([]);
  let [value, setValue] = useState<PromptFieldValue>(() => new PromptFieldValue(initial ? [{type: 'text', text: initial}] : []));
  let [deep, setDeep] = useState(false);
  let [report, setReport] = useState(false);
  let [showList, setShowList] = useState(true);
  let [listOpen, setListOpen] = useState(false);
  let root = useRef<HTMLDivElement>(null);
  let narrow = useWidth(root) < NARROW;
  let fitted = useFit(root, height === 'fit');
  let pending = useRef<string>('');
  let job = useJob(j => {
    let result = j.result || {};
    setMessages(ms => {
      let rest = ms.filter(m => m.id !== 'live' && m.id !== 'live-status');
      let live = ms.find(m => m.id === 'live-status');
      if (j.status !== 'done') {
        return [...rest, ...(live ? [{...live, status: 'failed' as const}] : []), {id: `x${Date.now()}`, role: 'alert', text: j.error || 'That didn’t work'}];
      }
      return [
        ...rest,
        ...(live && live.steps?.length ? [{...live, id: `s${Date.now()}`, status: 'success' as const, text: plural(result.tool_calls ?? live.steps.filter(s => s.type === 'tool').length, 'step')}] : []),
        {id: `a${Date.now()}`, role: 'assistant', text: result.answer || '', meta: {sources: result.sources, report_id: result.report_id}}
      ];
    });
    if (result.chat_id) {
      setChatId(result.chat_id);
    }
    chats.reload();
    onAnswered?.(result);
  });

  // keep the live answer and steps in the thread while the job runs
  useEffect(() => {
    if (!job.running) {
      return;
    }
    setMessages(ms => {
      let rest = ms.filter(m => m.id !== 'live' && m.id !== 'live-status');
      let steps = job.events.filter(e => ['tool', 'result', 'thinking', 'note', 'call', 'step'].includes(e.type));
      let status: Message = {id: 'live-status', role: 'status', text: job.label || 'Working', steps, status: 'pending'};
      let live: Message[] = job.text ? [{id: 'live', role: 'assistant', text: job.text, streaming: true}] : [];
      return [...rest, status, ...live];
    });
  }, [job.events.length, job.text, job.label, job.running]);

  let open = async (id: number) => {
    job.reset();
    setChatId(id);
    let c = await get<{messages: ChatMessage[]}>(`/api/chats/${id}`);
    setMessages(toMessages(c.messages));
  };

  let ask = (question: string) => {
    if (!question.trim() || job.running) {
      return;
    }
    pending.current = question;
    setMessages(ms => [...ms, {id: `u${Date.now()}`, role: 'user', text: question}]);
    job.start(() => send(question, chatId, {deep, report}));
  };

  let list = chats.data || [];
  let empty = messages.length === 0;
  let items = useMemo(() => messages, [messages]);

  let startNew = () => {
    job.reset();
    setChatId(null);
    setMessages([]);
    setListOpen(false);
  };

  let pick = (id: number) => {
    setListOpen(false);
    open(id);
  };

  let historyList = (
    <>
      {!list.length && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>Conversations are kept here.</span>}
      {list.map(c => (
        <button key={c.id} type="button" onClick={() => pick(c.id)} aria-current={c.id === chatId ? 'true' : undefined}
          className={historyItem({isCurrent: c.id === chatId})}>
          <span className={style({font: 'ui-sm', display: 'block', truncate: true})}>{c.title}</span>
          <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{ago(c.updated)}{c.questions ? ` · ${plural(c.questions, 'question')}` : ''}</span>
        </button>
      ))}
    </>
  );

  // Wide: the history is a column beside the conversation. Narrow (a side panel, a phone): it takes the
  // conversation's place while it's open, so the thread and the prompt always get the full width.
  let side = !narrow && showList;
  let listing = narrow && listOpen;

  return (
    <div ref={root} className={style({display: 'flex', gap: 16, minHeight: 0, minWidth: 0, width: 'full'})} style={{height: height === 'fit' ? (fitted ?? 480) : height}}>
      {side && (
        <nav aria-label="Earlier conversations" className={style({width: 240, flexShrink: 0, display: 'flex', flexDirection: 'column', gap: 8, overflowY: 'auto', borderWidth: 0, borderEndWidth: 1, borderStyle: 'solid', borderColor: 'gray-200', paddingEnd: 12})}>
          <ActionButton onPress={startNew}><Add /><Text>New conversation</Text></ActionButton>
          <span className={style({font: 'detail-sm', color: 'neutral-subdued', marginTop: 8})}>History</span>
          {historyList}
        </nav>
      )}
      <div className={style({flexGrow: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: 8})}>
        <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
          {narrow ? (
            <ActionButton isQuiet onPress={() => setListOpen(!listOpen)}>
              {listing ? <ChevronLeft /> : <History />}
              <Text>{listing ? 'Back to the conversation' : `History${list.length ? ` (${list.length})` : ''}`}</Text>
            </ActionButton>
          ) : (
            <ActionButton isQuiet onPress={() => setShowList(!showList)} aria-label={showList ? 'Hide the history' : 'Show the history'}><History /></ActionButton>
          )}
          {!side && !listing && (messages.length > 0 || chatId != null) && <ActionButton isQuiet onPress={startNew}><Add /><Text>New conversation</Text></ActionButton>}
          {canGoDeep && !listing && (
            <>
              <Switch isSelected={deep} onChange={setDeep} size="S">Deep search (more steps, slower)</Switch>
              <Switch isSelected={report} onChange={setReport} size="S">Also write a report</Switch>
            </>
          )}
        </div>
        {listing ? (
          <nav aria-label="Earlier conversations" className={style({flexGrow: 1, minHeight: 0, overflowY: 'auto', display: 'flex', flexDirection: 'column', gap: 4})}>
            <ActionButton onPress={startNew} styles={style({alignSelf: 'start', marginBottom: 8})}><Add /><Text>New conversation</Text></ActionButton>
            {historyList}
          </nav>
        ) : (
          <div className={style({flexGrow: 1, minHeight: 0})}>
            <Chat>
              <Thread items={items} aria-label="Conversation" styles={style({height: 'full'})}>
                {m => {
                  switch (m.role) {
                    case 'user':
                      return (
                        <ThreadItem id={m.id} textValue={m.text} styles={style({display: 'flex', justifyContent: 'end'})}>
                          <UserMessage><Asked text={m.text} /></UserMessage>
                        </ThreadItem>
                      );
                    case 'status':
                      return (
                        <ThreadItem id={m.id} textValue={m.text}>
                          <ResponseStatus status={m.status} defaultExpanded={m.status === 'pending'}>
                            <ResponseStatusTitle pixelLoader={canGoDeep ? mag : comment}>{m.status === 'pending' ? m.text : `Done in ${m.text}`}</ResponseStatusTitle>
                            {!!m.steps?.length && (
                              <ResponseStatusPanel>
                                <ExecutionTrace>
                                  {m.steps.slice(-40).map((s, i, arr) => (
                                    <ExecutionTraceItem key={i} status={m.status === 'pending' && i === arr.length - 1 ? 'pending' : 'success'} detail={stepDetail(s)}>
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
                          <Alert variant="negative">{m.text}</Alert>
                        </ThreadItem>
                      );
                    default:
                      return (
                        <ThreadItem id={m.id} textValue={m.text} isStreaming={m.streaming}>
                          <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
                            <Markdown text={m.text} />
                            {!!m.meta?.sources?.length && (
                              <MessageSource label={`${plural(m.meta.sources.length, 'source')}`}>
                                <SourceList>
                                  {m.meta.sources.map((s: {id: number; name: string}) => (
                                    <SourceListItem key={s.id} href={`/file/${s.id}`}>{`#${s.id} ${s.name}`}</SourceListItem>
                                  ))}
                                </SourceList>
                              </MessageSource>
                            )}
                            {m.meta?.report_id && (
                              <span className={style({font: 'body-sm'})}>The report is saved with the AI notes (<a href={`/api/docs/${m.meta.report_id}/download`} onClick={e => {
                                e.preventDefault();
                                download(`/api/docs/${m.meta.report_id}/download`);
                              }}>download it</a>).</span>
                            )}
                          </div>
                        </ThreadItem>
                      );
                  }
                }}
              </Thread>
              {disabled && <Alert variant="notice">{disabled}</Alert>}
              {empty && !disabled && suggestions.length > 0 && (
                <MessageSuggestionList title="Try asking">
                  {suggestions.map(s => <MessageSuggestion key={s} onPress={() => setValue(new PromptFieldValue([{type: 'text', text: s}]))}>{s}</MessageSuggestion>)}
                </MessageSuggestionList>
              )}
              <PromptField
                value={value}
                onChange={setValue}
                isGenerating={job.running}
                onStop={job.cancel}
                aiDisclaimer="Answers come from your AI provider, which is sent the parts of the transcripts it needs. Check what matters against the recording."
                onSubmit={v => {
                  if (disabled) {
                    return;
                  }
                  let q = question(v);
                  setValue(new PromptFieldValue([]));
                  ask(q);
                }}>
                <PromptTokenField completionTrigger={AT} renderCompletions={completions} menuWidth={320} placeholder={disabled || placeholder} pixelLoader={canGoDeep ? mag : comment} />
                <PromptFieldToolbar>
                  <div style={{marginInlineStart: 'auto'}}>
                    <PromptFieldSubmitButton />
                  </div>
                </PromptFieldToolbar>
              </PromptField>
            </Chat>
          </div>
        )}
      </div>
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
