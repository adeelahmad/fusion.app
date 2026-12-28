// To-dos (ADR-163): what there is to do, a line each, in a project or an area or in none. Added here, on a home's page,
// from a phone, a Watch, Siri or the assistant; one table behind them all.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import {del, patch, post, useApi} from '../api';
import {useEvents} from '../events';
import {navigate} from '../router';
import {Empty, ErrorNote, Page, PageHeader} from '../components/Page';
import {HomePicker, type Home} from './HomesPage';
import './homes.css';

export interface Todo {
  id: number;
  uid: string;
  text: string;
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
  let [text, setText] = useState(todo.text);
  let save = () => {
    if (text.trim() && text.trim() !== todo.text) {
      onSave(text.trim());
    }
  };
  return (
    <form className={style({flexGrow: 1, minWidth: 200})} onSubmit={e => { e.preventDefault(); save(); }}>
      <TextField aria-label="To-do" value={text} onChange={setText} onBlur={save} styles={style({width: 'full'})} />
    </form>
  );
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
      {todo.done ? <s className={style({flexGrow: 1})}>{todo.text}</s> : <Words key={todo.text} todo={todo} onSave={text => change({text})} />}
      {late && <span className="fu-status" data-tone="warn">Late</span>}
      {!todo.done && <input type="date" aria-label={`Due day of ${todo.text}`} defaultValue={todo.due || ''} key={todo.due || ''}
        onBlur={e => (e.target.value || null) !== todo.due && change({due: e.target.value})} />}
      {!inHome && !todo.done && <HomePicker homes={homes} label={`Where ${todo.text} belongs`} value={todo.home_id} onChange={id => change({home_id: id})} />}
      {!inHome && todo.done && todo.home && <span className={muted}>{todo.home}</span>}
      <ActionButton size="S" aria-label={`Delete ${todo.text}`} onPress={remove}>Delete</ActionButton>
    </li>
  );
}

/** The to-dos of one home, or all of them, with a line to add one. */
export function TodoList({home, homes}: {home?: number; homes: Home[]}) {
  let [done, setDone] = useState(false);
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
        <TextField aria-label="New to-do" placeholder="What is there to do?" value={text} onChange={setText} styles={style({flexGrow: 1, minWidth: 200})} />
        {home == null && homes.length > 0 && <HomePicker homes={homes} label="Project or area" value={into} onChange={setInto} />}
        <Button variant="accent" type="submit" isPending={busy} isDisabled={!text.trim()}><Add /><Text>Add</Text></Button>
      </form>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {res.data && todos.length === 0 && (home == null
        ? <Empty title="Nothing to do">Add one above, tell Siri “Add a to-do to Fusion”, or add it on your phone or Apple Watch.</Empty>
        : <p className={muted}>Nothing to do here.</p>)}
      {todos.length > 0 && (
        <ul className={style({listStyleType: 'none', padding: 0, margin: 0})}>
          {todos.map(t => <Row key={t.id} todo={t} homes={homes} inHome={home != null} onChanged={res.reload} />)}
        </ul>
      )}
      <Switch isSelected={done} onChange={setDone}>Show the ones that are done</Switch>
    </div>
  );
}

export default function TodosPage() {
  let homes = useApi<{homes: Home[]}>('/api/homes');
  return (
    <Page>
      <PageHeader title="To-dos" description="What there is to do, in your projects and areas or on its own."
        actions={<ActionButton onPress={() => navigate('/homes')}>Homes</ActionButton>} />
      <TodoList homes={homes.data?.homes || []} />
    </Page>
  );
}
