// Days side by side with their hours (Day and Week): what's on all day in a row above, the rest where its time is. An
// event is dragged to another time or day, its lower edge to another end; dragging over an empty part makes a new one.
// Everything a drag does can be done in the event's form too.
import {PointerEvent as Pressed, useEffect, useLayoutEffect, useRef, useState} from 'react';
import {across, Bar, bars, blocks, CalEvent, clock, DAYS, hours, longDay, minutes, moment, monthName, between, said, weekday} from './model';

export interface Pick {e: CalEvent; at: DOMRect}
/** What a new event is made on: a time of a day, or a day. */
export interface Slot {start: string; end: string; at: DOMRect}
export interface GridProps {
  events: CalEvent[]; days: string[]; today: string; zone: string; picked: string | null; slot: Slot | null;
  onPick: (p: Pick) => void; onSlot: (s: Slot) => void; onMove: (e: CalEvent, to: {start: string; end: string}) => void; onDay: (d: string) => void;
  onTick: (e: CalEvent) => void;
}

/** What an event looks like: its colour, and whether it's asked, refused, sent or over. */
export const looks = (e: CalEvent) => ({
  'data-colour': e.colour, 'data-asked': e.said === '' || e.said === 'tentative' || undefined, 'data-no': e.said === 'declined' || undefined,
  'data-free': e.free && !e.kind ? true : undefined, 'data-bad': !!e.error || undefined, 'data-kind': e.kind
});

/** Now, in minutes of the day where the calendar is. */
function useNow(zone: string) {
  let read = () => {
    let t = new Intl.DateTimeFormat('en-GB', {hour: '2-digit', minute: '2-digit', hourCycle: 'h23', timeZone: zone}).format(new Date());
    return Number(t.slice(0, 2)) * 60 + Number(t.slice(3, 5));
  };
  let [now, setNow] = useState(read);
  useEffect(() => {
    let every = setInterval(() => setNow(read()), 30_000);
    return () => clearInterval(every);
  }, [zone]);
  return now;
}

/** An event as a line: in the row above the hours, and in a month. A to-do has its box. */
export function Chip({b, day, picked, onPick, onTick, onPointerDown}: {
  b: Bar; day: string; picked: boolean; onPick: (p: Pick) => void; onTick: (e: CalEvent) => void; onPointerDown?: (ev: Pressed<HTMLElement>) => void;
}) {
  let {e} = b;
  let timed = !across(e);
  return (
    <span className="fu-calchip" {...looks(e)} data-timed={timed || undefined} data-from={b.begins ? undefined : true} data-to={b.ends ? undefined : true} data-picked={picked || undefined} onPointerDown={onPointerDown}>
      {e.kind === 'todo' && <input type="checkbox" aria-label={`Done: ${e.title}`} checked={false} onChange={() => onTick(e)} />}
      <button type="button" data-event={e.id} aria-label={said(e, day)} aria-haspopup="dialog" onClick={ev => onPick({e, at: ev.currentTarget.parentElement!.getBoundingClientRect()})}>
        {timed && <b>{e.day === day ? e.start.slice(11) : '…'}</b>}<span>{e.title}</span>
      </button>
    </span>
  );
}

const SNAP = 15;
const MOST_LINES = 3;
interface Drag {kind: 'move' | 'end' | 'new'; e?: CalEvent; x: number; y: number; from: string; to: string; moved: boolean; grab: number}

export function Grid({events, days, today, zone, picked, slot, onPick, onSlot, onMove, onDay, onTick}: GridProps) {
  let now = useNow(zone);
  let scroll = useRef<HTMLDivElement>(null);
  let cols = useRef<HTMLDivElement>(null);
  let [drag, setDrag] = useState<Drag | null>(null);
  let live = useRef<Drag | null>(null);
  let [all, setAll] = useState(false);
  let hour = () => (cols.current?.offsetHeight || 1152) / 24;

  // (it opens a little before now, or at the start of a day's work)
  let shown = days.includes(today);
  useLayoutEffect(() => {
    if (scroll.current) {
      scroll.current.scrollTop = hour() * (shown ? Math.max(0, Math.min(now / 60 - 1.5, 16)) : 7.5);
    }
  }, [shown]);

  /** The day and the minute under the pointer. */
  let under = (x: number, y: number) => {
    let box = cols.current!.getBoundingClientRect();
    let n = Math.max(0, Math.min(days.length - 1, Math.floor((x - box.left) / (box.width / days.length))));
    return {day: days[n], at: Math.max(0, Math.min(1440, (y - box.top) / box.height * 1440))};
  };
  let set = (d: Drag | null) => {
    live.current = d;
    setDrag(d);
  };
  let begin = (ev: Pressed<HTMLElement>, kind: Drag['kind'], e?: CalEvent) => {
    // (a finger scrolls; it taps to open or make one)
    if (ev.button !== 0 || ev.pointerType === 'touch' || (e && !e.writes)) {
      return;
    }
    let u = under(ev.clientX, ev.clientY);
    let here = moment(u.day, Math.floor(u.at / 30) * 30);
    ev.stopPropagation();
    set({kind, e, x: ev.clientX, y: ev.clientY, from: e?.start || here, to: e?.end || here, moved: false, grab: e ? between(e.start, `${u.day}T00:00`) + u.at : 0});
    let move = (m: PointerEvent) => {
      let d = live.current;
      if (!d || (!d.moved && Math.hypot(m.clientX - d.x, m.clientY - d.y) < 5)) {
        return;
      }
      let {day, at} = under(m.clientX, m.clientY);
      let snapped = Math.round(at / SNAP) * SNAP;
      if (d.kind === 'move' && d.e) {
        let start = Math.round((at - d.grab) / SNAP) * SNAP;
        set({...d, moved: true, from: moment(day, start), to: moment(day, start + between(d.e.start, d.e.end))});
      } else if (d.kind === 'end' && d.e) {
        let long = Math.max(SNAP, between(d.e.start, `${day}T00:00`) + snapped);
        set({...d, moved: true, to: moment(d.e.start.slice(0, 10), minutes(d.e.start) + long)});
      } else if (d.kind === 'new') {
        // (one day's column, up or down from where it was pressed)
        let first = Math.floor(minutes(here) / 30) * 30;
        let to = snapped < first ? first + 30 : Math.max(first + SNAP, snapped);
        set({...d, moved: true, from: moment(u.day, Math.min(first, snapped)), to: moment(u.day, to)});
      }
    };
    let over = (keep: boolean) => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      window.removeEventListener('pointercancel', stop);
      window.removeEventListener('keydown', esc, true);
      let d = live.current;
      set(null);
      if (!keep || !d?.moved) {
        return;
      }
      if (d.kind === 'new') {
        slotAt(d.from, d.to);
      } else if (d.e && (d.from !== d.e.start || d.to !== d.e.end)) {
        onMove(d.e, {start: d.from, end: d.to});
      }
      // (the click that ends a drag opens nothing)
      window.addEventListener('click', c => c.stopPropagation(), {capture: true, once: true});
      setTimeout(() => window.dispatchEvent(new MouseEvent('click')), 0);
    };
    let up = () => over(true);
    let stop = () => over(false);
    let esc = (k: KeyboardEvent) => {
      if (k.key === 'Escape') {
        k.preventDefault();
        k.stopPropagation();
        over(false);
      }
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', stop);
    window.addEventListener('keydown', esc, true);
  };
  /** A new event there: its box is where the form points. */
  let slotAt = (start: string, end: string) => {
    let box = cols.current!.getBoundingClientRect();
    let w = box.width / days.length;
    let top = box.top + minutes(start) / 1440 * box.height;
    onSlot({start, end, at: new DOMRect(box.left + days.indexOf(start.slice(0, 10)) * w, top, w, Math.max(20, between(start, end) / 1440 * box.height))});
  };

  let long = bars(events, days, across);
  let lines = Math.max(0, ...long.map(b => b.line + 1));
  let most = all || lines <= MOST_LINES + 1 ? lines : MOST_LINES;
  let hidden = days.map((_, i) => long.filter(b => b.line >= most && b.from <= i && i < b.from + b.days).length);
  let ghost = drag?.moved ? {start: drag.from, end: drag.to, title: drag.e?.title || 'New event', colour: drag.e?.colour} : slot && slot.start.length > 10 ? {start: slot.start, end: slot.end, title: 'New event', colour: undefined} : null;
  let wide = {gridTemplateColumns: `repeat(${days.length}, minmax(0, 1fr))`};

  return (
    <div className="fu-calgrid" data-dragging={drag?.moved || undefined} data-one={days.length === 1 || undefined}>
      <div className="fu-calscroll" ref={scroll} tabIndex={0} role="region" aria-label="Hours of the day">
        <div className="fu-caltop">
          <div className="fu-calcorner" />
          <div className="fu-calheads" style={wide}>
            {days.map(d => (
              <button key={d} type="button" className="fu-calhead" data-today={d === today || undefined} onClick={() => onDay(d)} title={days.length > 1 ? 'Show this day' : undefined}>
                <span>{DAYS[weekday(d)].slice(0, 3)}</span>{' '}<b>{Number(d.slice(8))}</b><span className="fu-sr-only">{` ${monthName(d).split(' ')[0]}${d === today ? ', today' : ''}`}</span>
              </button>
            ))}
          </div>
          <div className="fu-callabel">{lines > 0 && 'All day'}</div>
          <div className="fu-calalldays" style={{...wide, gridTemplateRows: `repeat(${Math.max(1, most + (hidden.some(Boolean) ? 1 : 0))}, 24px)`}}>
            {days.map((d, i) => <div key={d} className="fu-calallday" style={{gridColumn: i + 1}} data-slot={slot?.start === d || undefined} onClick={ev => onSlot({start: d, end: d, at: ev.currentTarget.getBoundingClientRect()})} />)}
            {long.filter(b => b.line < most).map(b => (
              <div key={b.e.id} style={{gridColumn: `${b.from + 1} / span ${b.days}`, gridRow: b.line + 1}}><Chip b={b} day={days[b.from]} picked={picked === b.e.id} onPick={onPick} onTick={onTick} /></div>
            ))}
            {hidden.map((n, i) => n > 0 && <button key={days[i]} type="button" className="fu-calmore" style={{gridColumn: i + 1, gridRow: most + 1}} onClick={() => setAll(true)} aria-label={`${n} more on ${longDay(days[i])}`}>{`${n} more`}</button>)}
          </div>
        </div>
        <div className="fu-calbody">
          <div className="fu-calhours" aria-hidden>{Array.from({length: 23}, (_, h) => <span key={h} style={{top: `${(h + 1) / 24 * 100}%`}}>{clock((h + 1) * 60)}</span>)}</div>
          <div className="fu-calcols" ref={cols} style={wide}>
            {days.map(d => (
              <div key={d} className="fu-calcol" role="group" aria-label={longDay(d)} data-today={d === today || undefined} onPointerDown={ev => ev.target === ev.currentTarget && begin(ev, 'new')} onClick={ev => {
                if (ev.target === ev.currentTarget) {
                  let at = Math.min(1410, Math.floor(under(ev.clientX, ev.clientY).at / 30) * 30);
                  slotAt(moment(d, at), moment(d, at + 60));
                }
              }}>
                {blocks(events, d).map(b => {
                  let {e} = b;
                  let tall = b.to - b.from;
                  return (
                    <div key={e.id} className="fu-calblock" {...looks(e)} data-picked={picked === e.id || undefined} data-short={tall < 50 || undefined} data-moving={(drag?.moved && drag.e?.id === e.id) || undefined} data-can={e.writes || undefined}
                      style={{top: `${b.from / 14.4}%`, height: `${tall / 14.4}%`, left: `${b.col / b.cols * 100}%`, width: `${100 / b.cols}%`}} onPointerDown={ev => begin(ev, 'move', e)}>
                      <button type="button" data-event={e.id} aria-label={said(e, d)} aria-haspopup="dialog" onClick={ev => onPick({e, at: ev.currentTarget.getBoundingClientRect()})}>
                        <b>{e.title}</b><span>{hours(e, d)}{e.place && tall < 75 ? `, ${e.place}` : ''}</span>{e.place && tall >= 75 && <span>{e.place}</span>}
                      </button>
                      {e.writes && e.last === d && <i aria-hidden onPointerDown={ev => begin(ev, 'end', e)} />}
                    </div>
                  );
                })}
                {ghost && ghost.start.slice(0, 10) <= d && ghost.end.slice(0, 10) >= d && !(ghost.end === `${d}T00:00` && ghost.start.slice(0, 10) < d) && (() => {
                  let from = ghost!.start.slice(0, 10) === d ? minutes(ghost!.start) : 0;
                  let to = ghost!.end.slice(0, 10) === d ? minutes(ghost!.end) : 1440;
                  return <div className="fu-calblock fu-calghost" data-colour={ghost!.colour} aria-hidden style={{top: `${from / 14.4}%`, height: `${(to - from) / 14.4}%`, left: 0, width: '100%'}}><b>{ghost!.title}</b><span>{`${ghost!.start.slice(11)} – ${ghost!.end.slice(11)}`}</span></div>;
                })()}
                {d === today && <div className="fu-calnow" aria-hidden style={{top: `${now / 14.4}%`}} />}
              </div>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}
