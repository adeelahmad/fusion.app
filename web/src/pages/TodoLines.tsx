// The lines of everything there is to do: ticked off here, or opened where they're from. Home shows the first few,
// and the first suggestions; the To-dos page shows them all.
import {PlayFrom} from '../components/bits';
import {date, stem} from '../format';
import {when} from '../noticed/model';
import {useApi} from '../api';
import {Said} from '../mention/Said';
import type {SpaceList} from '../components/NamespaceSwitcher';
import {Line as Icon} from '../shell/icons';
import {go} from '../shell/Shell';
import {type Line, say, useEverything} from './todos';
import '../people/catchup.css';
import './homes.css';

/** Where a line is from: "Notes on Kitchen", "Said on 3 Dec", "Email from Maya". */
function whence(l: Line): string {
  let s = l.source;
  if (!s) {
    return '';
  }
  let title = stem(s.title || '');
  switch (l.from) {
    case 'notes': return title && title !== 'Notes' ? `Notes on ${title}` : 'Notes';
    case 'email': return l.quote && l.person ? `Email with ${l.person}` : 'Email';
    default: return s.recording ? `You said this on ${date(s.at)}` : `Catch up with ${l.person}`;
  }
}

export function TodoLine({l, today, reload, suggested}: {l: Line; today: string; reload: () => void; suggested?: boolean}) {
  let s = l.source;
  let from = whence(l);
  return (
    <li className="fu-found" data-done={l.done != null || undefined}>
      {suggested
        ? <span className="fu-foundicon" aria-hidden><Icon name={l.from === 'email' ? 'mail' : 'mic'} size={20} /></span>
        : <button type="button" className="fu-cutick" data-done={l.done != null || undefined} aria-label={l.done != null ? `Put back: ${l.text}` : `Done: ${l.text}`}
            onClick={() => say(l, 'done', reload, l.done == null)}><span><Icon name="check" size={16} /></span></button>}
      <div>
        <p className="fu-foundtext"><Said text={l.written || l.text} /></p>
        {suggested && l.quote && <p className="fu-foundquote">{`“${l.quote}”`}</p>}
        <div className="fu-todosrc">
          {l.due && <b data-late={l.done == null && l.due < today || undefined}>{when(l.due, today).replace(/^./, c => c.toUpperCase())}</b>}
          {l.home && <span>{l.home}</span>}
          {s?.recording != null && s.t != null && <PlayFrom track={{id: s.recording, name: s.title || 'Recording', duration: s.duration ?? null}} at={s.t} label={`where it was said, in ${stem(s.title || 'the recording')}`} />}
          {s && <a href={s.href} onClick={e => go(e, s!.href)}>{from}</a>}
        </div>
        {suggested && <div className="fu-foundacts">
          <button type="button" className="fu-btn fu-sm" aria-label={`Add to your to-dos: ${l.text}`} onClick={() => say(l, 'keep', reload)}>Add</button>
          <button type="button" className="fu-btn fu-sm" aria-label={`Not a to-do: ${l.text}`} onClick={() => say(l, 'no', reload)}>Not a to-do</button>
        </div>}
      </div>
    </li>
  );
}

const ON_HOME = 5;
const FOUND_ON_HOME = 2;

/** On Home: what's next to do in the open namespace, what Fusion found, and the way to the rest. Nothing when
 * there's nothing. */
export function TodosOnHome() {
  let res = useEverything();
  let spaces = useApi<SpaceList>('/api/namespaces');
  let d = res.data;
  if (!d || !(d.todos.length || d.suggested.length)) {
    return null;
  }
  let all = spaces.data?.spaces || [];
  let here = all.length > 1 ? all.find(s => s.id === spaces.data!.open)?.name : '';
  let line = {today: d.today, reload: res.reload};
  let more = d.open + d.suggested.length;
  return (
    <section className="fu-hometodos" aria-label="To do">
      <h2>{here ? `To do in ${here}` : 'To do'}</h2>
      {d.todos.length > 0 && <ul>{d.todos.slice(0, ON_HOME).map(l => <TodoLine key={l.ref} l={l} {...line} />)}</ul>}
      {d.suggested.length > 0 && <>
        <h3>Should these be on your list?</h3>
        <ul>{d.suggested.slice(0, FOUND_ON_HOME).map(l => <TodoLine key={l.ref} l={l} {...line} suggested />)}</ul>
      </>}
      <a className="fu-homemore" href="/todos" onClick={e => go(e, '/todos')}>{d.todos.length > ON_HOME || d.suggested.length > FOUND_ON_HOME ? `See all ${more}` : 'Open To-dos'}</a>
    </section>
  );
}
