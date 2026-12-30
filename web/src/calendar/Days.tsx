// The days a file says, each put on the calendar with one press: beside what was found in a file, and under an
// email. /api/calendar/found/….
import {useState} from 'react';
import {useApi} from '../api';
import {useEvents} from '../events';
import {navigate} from '../router';
import {Btn} from '../ui/fusion';
import {Line} from '../shell/icons';
import {oops} from '../people/paperwork';
import {create, whenOf} from './model';
import './days.css';

/** A day to come that a file says. `find` puts it on the calendar; `event`: it's there. */
export interface Day {find: number; group: number; day: string; title: string; start: string; event: {id: string; title: string} | null}

/** The days to come in a file (`m2`, `x3`); none while they load, or when they can't be read. */
export function useDays(target: string | null) {
  let doc = useApi<{days: Day[]}>(target ? `/api/calendar/found/${target}` : null);
  useEvents(ev => {
    if (ev?.type === 'questions' || ev?.type === 'flows') {
      doc.reload();
    }
  });
  return {days: doc.data?.days || [], reload: doc.reload};
}

export function AddDay({d, onDone}: {d: Day; onDone: () => void}) {
  let [busy, setBusy] = useState(false);
  let to = `/calendar?day=${d.day}${d.event ? `&event=${d.event.id}` : ''}`;
  if (d.event) {
    return <a className="fu-link" href={to} onClick={e => { e.preventDefault(); navigate(to); }}>On your calendar</a>;
  }
  let add = async () => {
    setBusy(true);
    await create({found: d.find}, onDone).catch(oops);
    setBusy(false);
  };
  return <Btn small disabled={busy} label={`Add to calendar: ${d.title}, ${whenOf({start: d.start, end: d.start})}`} onPress={add}>Add to calendar</Btn>;
}

/** Under an email, or beside a document (`card`): its days to come, a few at first. */
export function Days({target, label, card}: {target: string | null; label: string; card?: boolean}) {
  let {days, reload} = useDays(target);
  let [all, setAll] = useState(false);
  if (!days.length) {
    return null;
  }
  return (
    <section className={card ? 'fu-section fu-caldays' : 'fu-caldays'} aria-label={label}>
      <ul>
        {(all ? days : days.slice(0, 3)).map(d => (
          <li key={d.find}><Line name="calendar" size={18} /><span><b>{d.title}</b> {whenOf({start: d.start, end: d.start})}</span><AddDay d={d} onDone={reload} /></li>
        ))}
      </ul>
      {days.length > 3 && !all && <button type="button" className="fu-link" onClick={() => setAll(true)}>{`Show ${days.length - 3} more`}</button>}
    </section>
  );
}
