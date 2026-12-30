// A month of days, a year of months, and the days ahead as a list.
import {PointerEvent as Pressed, useLayoutEffect, useRef, useState} from 'react';
import {Line} from '../shell/icons';
import {plural} from '../format';
import {MONTHS} from '../people/dates';
import {Chip, GridProps, looks, Pick} from './Grid';
import {bars, between, CalEvent, daysFrom, DAYS, hours, longDay, moment, minutes, monthDays, monthName, on, plus, said} from './model';

type MonthProps = Omit<GridProps, 'zone'> & {day: string; phone: boolean};

export function Month({day, events, days, today, picked, slot, phone, onPick, onSlot, onMove, onDay, onTick}: MonthProps) {
  let weeks = Array.from({length: days.length / 7}, (_, i) => days.slice(i * 7, i * 7 + 7));
  let box = useRef<HTMLDivElement>(null);
  let [room, setRoom] = useState(3);
  let [over, setOver] = useState<string | null>(null);
  // (as many lines as there's room for in a week)
  useLayoutEffect(() => {
    let el = box.current;
    if (!el) {
      return;
    }
    let fit = () => setRoom(Math.max(1, Math.floor(((el!.clientHeight / weeks.length) - 34) / 26)));
    fit();
    let watch = new ResizeObserver(fit);
    watch.observe(el);
    return () => watch.disconnect();
  }, [weeks.length]);

  let dayAt = (x: number, y: number) => document.elementsFromPoint(x, y).map(el => (el as HTMLElement).dataset?.day).find(Boolean) || null;
  let begin = (ev: Pressed<HTMLElement>, e: CalEvent) => {
    if (ev.button !== 0 || ev.pointerType === 'touch' || !e.writes) {
      return;
    }
    let [x, y, from] = [ev.clientX, ev.clientY, dayAt(ev.clientX, ev.clientY)];
    let to: string | null = null;
    let move = (m: PointerEvent) => {
      if (to || Math.hypot(m.clientX - x, m.clientY - y) > 5) {
        to = dayAt(m.clientX, m.clientY) || to;
        setOver(to);
      }
    };
    let end = (keep: boolean) => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      window.removeEventListener('keydown', esc, true);
      setOver(null);
      if (!to) {
        return;
      }
      if (keep && from && to !== from) {
        let by = between(`${from}T00:00`, `${to}T00:00`) / 1440;
        onMove(e, e.all_day ? {start: plus(e.start, by), end: plus(e.end, by)}
          : {start: moment(plus(e.start, by), minutes(e.start)), end: moment(plus(e.end, by), minutes(e.end))});
      }
      window.addEventListener('click', c => c.stopPropagation(), {capture: true, once: true});
      setTimeout(() => window.dispatchEvent(new MouseEvent('click')), 0);
    };
    let up = () => end(true);
    let esc = (k: KeyboardEvent) => {
      if (k.key === 'Escape') {
        k.stopPropagation();
        end(false);
      }
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    window.addEventListener('keydown', esc, true);
  };

  return (
    <div className="fu-calmonth">
      <div className="fu-calweekdays" aria-hidden>{DAYS.map(d => <span key={d}>{phone ? d[0] : d.slice(0, 3)}</span>)}</div>
      <div className="fu-calweeks" ref={box}>
        {weeks.map(w => {
          let all = bars(events, w);
          let lines = Math.max(0, ...all.map(b => b.line + 1));
          let most = lines > room ? Math.max(0, room - 1) : lines;
          return (
            <div key={w[0]} className="fu-calweek" role="group" aria-label={`Week of ${longDay(w[0])}`}>
              {w.map(d => {
                let n = on(events, d).length;
                return (
                  <div key={d} className="fu-calday" data-day={d} data-other={d.slice(0, 7) !== day.slice(0, 7) || undefined} data-today={d === today || undefined} data-over={over === d || slot?.start.slice(0, 10) === d || undefined} onClick={ev => {
                    if (phone) {
                      onDay(d);
                    } else if (ev.target === ev.currentTarget) {
                      onSlot({start: d, end: d, at: ev.currentTarget.getBoundingClientRect()});
                    }
                  }}>
                    <button type="button" aria-label={`${Number(d.slice(8))} ${monthName(d).slice(0, 3)}, ${longDay(d).split(',')[0]}${d === today ? ', today' : ''}: ${n ? plural(n, 'event') : 'nothing on'}`} onClick={ev => {
                      ev.stopPropagation();
                      onDay(d);
                    }}>{Number(d.slice(8)) === 1 && !phone ? `1 ${MONTHS[Number(d.slice(5, 7)) - 1].slice(0, 3)}` : Number(d.slice(8))}</button>
                  </div>
                );
              })}
              <div className="fu-calbars" style={{gridTemplateRows: `repeat(${Math.max(1, most + 1)}, 26px)`}}>
                {all.filter(b => b.line < most).map(b => (
                  <div key={b.e.id} style={{gridColumn: `${b.from + 1} / span ${b.days}`, gridRow: b.line + 1}}>
                    <Chip b={b} day={w[b.from]} picked={picked === b.e.id} onPick={onPick} onTick={onTick} onPointerDown={ev => begin(ev, b.e)} />
                  </div>
                ))}
                {w.map((d, i) => {
                  let more = all.filter(b => b.line >= most && b.from <= i && i < b.from + b.days).length;
                  return more > 0 && <button key={d} type="button" className="fu-calmore" style={{gridColumn: i + 1, gridRow: most + 1}} aria-label={`${more} more on ${longDay(d)}`} onClick={() => onDay(d)}>{phone ? `+${more}` : `${more} more`}</button>;
                })}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** A small month to go to a day with; a dot under the days with something on, when they're known. */
export function Mini({month, day, today, busy, onDay, name}: {month: string; day: string; today: string; busy?: Set<string>; onDay: (d: string) => void; name?: boolean}) {
  return (
    <div className="fu-calmini" role="group" aria-label={`${MONTHS[Number(month.slice(5, 7)) - 1]} ${month.slice(0, 4)}`}>
      {name && <h3>{MONTHS[Number(month.slice(5, 7)) - 1]}</h3>}
      <div aria-hidden>{DAYS.map(d => <span key={d}>{d[0]}</span>)}</div>
      <div>{monthDays(month).map(d => d.slice(0, 7) === month.slice(0, 7) || !name
        ? <button key={d} type="button" data-other={d.slice(0, 7) !== month.slice(0, 7) || undefined} data-today={d === today || undefined} aria-current={d === day ? 'date' : undefined} data-busy={busy?.has(d) || undefined}
          aria-label={`${longDay(d)}${d === today ? ', today' : ''}${busy?.has(d) ? ', something on' : ''}`} onClick={() => onDay(d)}>{Number(d.slice(8))}</button> : <span key={d} />)}</div>
    </div>
  );
}

export function Year({year, day, today, events, onDay}: {year: string; day: string; today: string; events: CalEvent[]; onDay: (d: string) => void}) {
  let busy = new Set(events.flatMap(e => daysFrom(e.day, Math.min(366, between(`${e.day}T00:00`, `${e.last}T00:00`) / 1440 + 1))));
  return (
    <div className="fu-calyear" tabIndex={0} role="region" aria-label={`The months of ${year}`}>
      {MONTHS.map((m, i) => <Mini key={m} name month={`${year}-${String(i + 1).padStart(2, '0')}-01`} day={day} today={today} busy={busy} onDay={onDay} />)}
    </div>
  );
}

export function Schedule({days, today, events, picked, onPick, onDay, onTick, onMore}: {
  days: string[]; today: string; events: CalEvent[]; picked: string | null; onPick: (p: Pick) => void; onDay: (d: string) => void; onTick: (e: CalEvent) => void; onMore: () => void;
}) {
  let full = days.map((d, i) => ({d, list: on(events, d).filter(e => e.day === d || i === 0 || e.last === d)})).filter(x => x.list.length || x.d === today);
  return (
    <div className="fu-calschedule" tabIndex={0} role="region" aria-label="Schedule">
      {full.map(({d, list}) => (
        <section key={d} aria-label={longDay(d)} data-today={d === today || undefined}>
          <button type="button" className="fu-calschedday" onClick={() => onDay(d)}><b>{Number(d.slice(8))}</b>{' '}<span>{`${MONTHS[Number(d.slice(5, 7)) - 1].slice(0, 3)}, ${longDay(d).slice(0, 3)}`}</span>{d === today && <span className="fu-sr-only">, today</span>}</button>
          <ul>
            {list.map(e => (
              <li key={e.id} {...looks(e)} data-picked={picked === e.id || undefined}>
                {e.kind === 'todo' ? <input type="checkbox" aria-label={`Done: ${e.title}`} checked={false} onChange={() => onTick(e)} /> : <i aria-hidden />}
                <button type="button" data-event={e.id} aria-label={said(e, d)} aria-haspopup="dialog" onClick={ev => onPick({e, at: ev.currentTarget.getBoundingClientRect()})}>
                  <span>{hours(e, d)}</span><b>{e.title}</b><span>{[e.place, e.calendar_name].filter(Boolean).join(' · ')}</span>
                </button>
              </li>
            ))}
            {!list.length && <li className="fu-calnone">Nothing on today.</li>}
          </ul>
        </section>
      ))}
      {!full.some(x => x.d !== today) && <p className="fu-calempty">{`Nothing until ${longDay(days[days.length - 1])}.`}</p>}
      <p><button type="button" className="fu-btn" onClick={onMore}><Line name="down" size={18} />Show later days</button></p>
    </div>
  );
}
