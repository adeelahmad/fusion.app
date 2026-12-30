// Over a daily note: the days around it, which of them have a note, and what's in the calendar that day. A day without
// one gets its note when it's pressed. An event can be written about: its name and time go in the note as a heading.
import {type CalEvent, DAYS, hours, longDay, on, plus, today, useCalendar, weekday} from '../calendar/model';
import {MONTHS} from '../people/dates';
import {navigate} from '../router';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';
import {type Note, openDay} from './model';
import {useNotes} from './Tree';

export function Days({day, onWrite}: {day: string; onWrite: (markdown: string) => Promise<void>}) {
  let from = plus(day, -weekday(day));
  let week = Array.from({length: 7}, (_, i) => plus(from, i));
  let has = useNotes<{notes: Note[]}>(`/api/my-notes/days?from=${week[0]}&to=${week[6]}`);
  let cal = useCalendar(day, day);
  let events = on(cal.data?.events || [], day);
  let now = today();
  let go_ = (d: string) => {
    let n = has.data?.notes.find(x => x.day === d);
    n ? navigate(n.href) : void openDay(d);
  };
  let write = (e: CalEvent) => {
    let clean = (s: string) => s.replace(/\s+/g, ' ').trim();
    let who = e.people.map(p => clean(p.name || p.email)).filter(Boolean).slice(0, 12).join(', ');
    return onWrite([`## ${clean(e.title) || 'Event'}`, [e.all_day ? '' : hours(e, day), clean(e.place), who].filter(Boolean).join(' · ')].filter(Boolean).join('\n\n') + '\n');
  };
  return (
    <section className="fu-days" aria-label="Days">
      <div className="fu-dayrow">
        <button type="button" className="fu-iconbtn" aria-label="The week before" title="The week before" onClick={() => go_(plus(day, -7))}><Line name="left" size={18} /></button>
        <ul>{week.map(d => {
          let n = has.data?.notes.find(x => x.day === d);
          return (
            <li key={d}><button type="button" aria-current={d === day ? 'date' : undefined} data-today={d === now || undefined} data-has={!!n || undefined}
              aria-label={`${longDay(d)}${d === now ? ', today' : ''}${n ? '' : ', no note yet'}`} onClick={() => d !== day && go_(d)}>
              <span>{DAYS[weekday(d)].slice(0, 3)}</span><b>{Number(d.slice(8))}</b><i aria-hidden /></button></li>
          );
        })}</ul>
        <button type="button" className="fu-iconbtn" aria-label="The week after" title="The week after" onClick={() => go_(plus(day, 7))}><Line name="right" size={18} /></button>
        <label className="fu-daypick"><span>{`${MONTHS[Number(day.slice(5, 7)) - 1]} ${day.slice(0, 4)}`}</span><Line name="calendar" size={18} />
          <input type="date" aria-label="Go to a day" value={day} onChange={e => /^[12]\d{3}-\d\d-\d\d$/.test(e.target.value) && e.target.value !== day && go_(e.target.value)} onClick={e => e.currentTarget.showPicker?.()} /></label>
        {day !== now && <button type="button" className="fu-btn fu-sm" onClick={() => go_(now)}>Today</button>}
        <a className="fu-link" href={`/day/${day}`} onClick={e => go(e, `/day/${day}`)}>Everything from this day</a>
      </div>
      {!!events.length && (
        <ul className="fu-dayevents" aria-label="In your calendar">{events.map(e => (
          <li key={e.id + e.start} data-colour={e.colour}><span>{hours(e, day)}</span><b>{e.title || 'Event'}</b>{e.place && <span>{e.place}</span>}
            <button type="button" className="fu-btn fu-sm" aria-label={`Write about ${e.title || 'this event'}`} onClick={() => void write(e)}>Write about it</button></li>
        ))}</ul>
      )}
    </section>
  );
}
