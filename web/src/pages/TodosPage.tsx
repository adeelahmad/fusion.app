// To-dos (ADR-163): what there is to do, a line each, in a project or an area or in none. Added here, on a home's page,
// from a phone, a Watch, Siri or the assistant; one table behind them all. Under them, what there is to do elsewhere
// (ADR-180): checkboxes in notes, promises in calls, asks in email.
import {type ReactNode, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import {del, patch, post, useApi} from '../api';
import {useEvents} from '../events';
import {navigate} from '../router';
import {Empty, ErrorNote, Page, PageHeader} from '../components/Page';
import {HomePicker, type Home} from './HomesPage';
import {Linked} from '../mention/Linked';
import {MentionArea} from '../mention/MentionArea';
import {MENTION} from '../mention/refs';
import {MentionLink, Said} from '../mention/Said';
import {TodoLine} from './TodoLines';
import {type Line, useEverything} from './todos';
import {go} from '../shell/Shell';
import './homes.css';

export interface Todo {
  id: number;
  uid: string;
  text: string;
  /** The same with its links, when it has some. */
  written?: string;
  home_id: number | null;
  home: string | null;
  home_kind: string | null;
  due: string | null;
  by: string;
  done: number | null;
  deleted: number | null;
  created: number;
  updated: number;
}

interface Todos {todos: Todo[]; open: number}

const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});
const muted = style({font: 'body-sm', color: 'neutral-subdued'});

function oops(e: unknown) {
  ToastQueue.negative(e instanceof Error ? e.message : String(e));
}

/** Today where the person is, as YYYY-MM-DD. */
function today() {
  let d = new Date();
  return [d.getFullYear(), String(d.getMonth() + 1).padStart(2, '0'), String(d.getDate()).padStart(2, '0')].join('-');
}

function Words({todo, onSave}: {todo: Todo; onSave: (text: string) => void}) {
  let was = todo.written || todo.text;
  let [text, setText] = useState(was);
  let save = () => {
    if (text.trim() && text.trim() !== was) {
      onSave(text.trim());
    }
  };
  return (
    <form className={style({flexGrow: 1, minWidth: 200})} onSubmit={e => { e.preventDefault(); save(); }}>
      <MentionArea line makes={false} aria-label="To-do" value={text} onChange={setText} onBlur={save} />
      <Mentions text={text} />
    </form>
  );
}

/** What a to-do mentions, to open from under its box. */
function Mentions({text}: {text: string}) {
  let all = [...text.matchAll(MENTION)];
  return all.length ? <div className="fu-todolinks">{all.map((m, i) => <MentionLink key={i} href={m[2]} className="fu-mention">{m[1]}</MentionLink>)}</div> : null;
}

function Row({todo, homes, inHome, onChanged}: {todo: Todo; homes: Home[]; inHome: boolean; onChanged: () => void}) {
  let change = (body: Record<string, unknown>) => patch(`/api/todos/${todo.id}`, body).then(onChanged, oops);
  let remove = async () => {
    try {
      await del(`/api/todos/${todo.id}`);
      onChanged();
      ToastQueue.neutral('To-do deleted', {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => { change({deleted: false}); }
      });
    } catch (e) {
      oops(e);
    }
  };
  let late = !todo.done && !!todo.due && todo.due < today();
  return (
    <li className="fu-todo">
      <Checkbox isSelected={!!todo.done} onChange={on => change({done: on})} aria-label={`Done: ${todo.text}`} />
      {todo.done ? <s className={style({flexGrow: 1})}><Said text={todo.written || todo.text} /></s> : <Words key={todo.written || todo.text} todo={todo} onSave={text => change({text})} />}
      {late && <span className="fu-status" data-tone="warn">Late</span>}
      {!todo.done && <input type="date" aria-label={`Due day of ${todo.text}`} defaultValue={todo.due || ''} key={todo.due || ''}
        onBlur={e => (e.target.value || null) !== todo.due && change({due: e.target.value})} />}
      {!inHome && !todo.done && <HomePicker homes={homes} label={`Where ${todo.text} belongs`} value={todo.home_id} onChange={id => change({home_id: id})} />}
      {!inHome && todo.done && todo.home && <span className={muted}>{todo.home}</span>}
      <ActionButton size="S" aria-label={`Delete ${todo.text}`} onPress={remove}>Delete</ActionButton>
    </li>
  );
}

/** The to-dos of one home, or all of them, with a line to add one. `more`: what else there is to do, given whether the
 * ones that are done show too; null when there's nothing. */
export function TodoList({home, homes, more, done, onDone}: {home?: number; homes: Home[]; more?: ReactNode; done: boolean; onDone: (on: boolean) => void}) {
  let [text, setText] = useState('');
  let [into, setInto] = useState<number | null>(null);
  let [busy, setBusy] = useState(false);
  let res = useApi<Todos>(`/api/todos?home=${home ?? 0}&done=${done ? 1 : 0}`);
  useEvents(ev => {
    if (ev?.type === 'todos' || ev?.type === 'homes') {
      res.reload();
    }
  });
  let add = async () => {
    if (!text.trim()) {
      return;
    }
    setBusy(true);
    try {
      await post('/api/todos', {text: text.trim(), home_id: home ?? into});
      setText('');
      res.reload();
    } catch (e) {
      oops(e);
    } finally {
      setBusy(false);
    }
  };
  let todos = res.data?.todos || [];
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <form className={row} onSubmit={e => { e.preventDefault(); add(); }}>
        <div className={style({flexGrow: 1, minWidth: 200})}><MentionArea line makes={false} aria-label="New to-do" placeholder="What is there to do? Type @ to link a person, a file or a day" value={text} onChange={setText} /></div>
        {home == null && homes.length > 0 && <HomePicker homes={homes} label="Project or area" value={into} onChange={setInto} />}
        <Button variant="accent" type="submit" isPending={busy} isDisabled={!text.trim()}><Add /><Text>Add</Text></Button>
      </form>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {res.data && todos.length === 0 && !more && (home == null
        ? <Empty title="Nothing to do">Add one above, tell Siri “Add a to-do to Fusion”, or add it on your phone or Apple Watch.</Empty>
        : <p className={muted}>Nothing to do here.</p>)}
      {todos.length > 0 && (
        <ul className={style({listStyleType: 'none', padding: 0, margin: 0})}>
          {todos.map(t => <Row key={t.id} todo={t} homes={homes} inHome={home != null} onChanged={res.reload} />)}
        </ul>
      )}
      {more}
      <Switch isSelected={done} onChange={onDone}>Show the ones that are done</Switch>
    </div>
  );
}

/** One to-do on a page of its own: where a link to it goes, and what it's linked with. */
export function TodoPage({id}: {id: number}) {
  let homes = useApi<{homes: Home[]}>('/api/homes');
  let res = useApi<Todo>(`/api/todos/${id}`);
  useEvents(ev => {
    if (ev?.type === 'todos') {
      res.reload();
    }
  });
  let t = res.data;
  return (
    <Page>
      <PageHeader title={t?.text || 'To-do'} actions={<ActionButton onPress={() => navigate('/todos')}>All to-dos</ActionButton>} />
      {res.error
        ? <Empty title="This to-do isn’t here any more">It was deleted. What linked to it is still where it was written.</Empty>
        : t && <ul className={style({listStyleType: 'none', padding: 0, margin: 0})}><Row todo={t} homes={homes.data?.homes || []} inHome={false} onChanged={res.reload} /></ul>}
      {t && !res.error && <Linked of={`todo:${id}`} />}
    </Page>
  );
}

const PLACES: [Line['from'], string][] = [['notes', 'In your notes'], ['talk', 'You said you would'], ['email', 'From your email']];

export default function TodosPage() {
  let homes = useApi<{homes: Home[]}>('/api/homes');
  let [done, setDone] = useState(false);
  let res = useEverything(done);
  let d = res.data;
  let line = {today: d?.today || today(), reload: res.reload};
  let parts = PLACES.map(([from, title]) => ({title, lines: (d?.todos || []).filter(l => l.from === from)})).filter(p => p.lines.length);
  let found = d?.suggested || [];
  return (
    <Page>
      <PageHeader title="To-dos" description="What there is to do: your list, the checkboxes in your notes, and what calls and email leave you to do."
        actions={<ActionButton onPress={() => navigate('/homes')}>Homes</ActionButton>} />
      <TodoList homes={homes.data?.homes || []} done={done} onDone={setDone} more={parts.length || found.length ? <>
        {found.length > 0 && <section className="fu-cupart"><h3>Should these be on your list?</h3>
          <ul>{found.map(l => <TodoLine key={l.ref} l={l} {...line} suggested />)}</ul></section>}
        {parts.map(p => <section key={p.title} className="fu-cupart"><h3>{p.title}</h3><ul>{p.lines.map(l => <TodoLine key={l.ref} l={l} {...line} />)}</ul></section>)}
      </> : null} />
      <ErrorNote error={res.error} onRetry={res.reload} />
      {d && !d.me_known && <p className={muted}>Fusion can also find what you said you’d do in calls, and what email asks of you, once it knows which voice is yours. <a className="fu-culink" href="/catch-up" onClick={e => go(e, '/catch-up')}>Say which one is you</a></p>}
    </Page>
  );
}
