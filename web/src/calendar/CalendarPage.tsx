// /calendar - every calendar in one place (ADR-201, ADR-202): the ones kept in step with iCloud, Google or another
// server, the ones only read, events kept in Fusion, invitations found in email, and birthdays and to-dos beside them.
// Day, week, month, year and schedule; `?day=`, `?view=`, `?event=` (one event, open), `?new`, `?add`.
import {useEffect, useRef, useState} from 'react';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {get, patch, post} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {useEvents} from '../events';
import {Menu} from '../mail/bits';
import {oops, told} from '../people/paperwork';
import {setParams, useLocation} from '../router';
import {Line} from '../shell/icons';
import {PHONE, useMedia} from '../shell/Shell';
import {Btn} from '../ui/fusion';
import {EventCard, Quick} from './Card';
import {EventForm, Tell, Telling, telling, Which} from './EventForm';
import {Grid, Pick, Slot} from './Grid';
import {answer, CalendarView, CalEvent, change, daysOf, Form, FoundEvent, hours, longDay, monthName, remove, Scope, step, titleOf, today as here, useCalendar, View, VIEWS} from './model';
import {Month, Schedule, Year} from './Month';
import {AddCalendar, Side} from './Side';
import '../review/review.css';
import '../people/papers.css';
import '../mail/mail.css';
import './calendar.css';

const isDay = (s: string | null) => (s && /^\d{4}-\d\d-\d\d$/.test(s) ? s : null);
const isView = (s: string | null) => VIEWS.find(v => v[0] === s)?.[0] || null;
const VIEW = 'calendar.view';

/** Invitations from people Fusion doesn't know: on the calendar, or not. Nobody is answered. */
function Invitations({view, reload}: {view: CalendarView; reload: () => void}) {
  if (!view.invitations.length) {
    return null;
  }
  let say = (id: string, keep: boolean) => void post(`/api/calendar/invitations/${id}`, {keep}).then(() => {
    told(keep ? 'It’s on your calendar.' : 'You won’t be asked that again.', () => post(`/api/calendar/invitations/${id}`, {keep: !keep}).then(reload));
    reload();
  }, oops);
  let v = view.invitations[0];
  let more = view.invitations.length - 1;
  return (
    <section className="fu-calinvite" aria-label="Invitations in email">
      <Line name="mail" size={20} />
      <p><b>{v.event.title}</b>{` ${longDay(v.event.day)}, ${hours(v.event).toLowerCase()}. From ${v.from || 'someone'}, whom Fusion doesn’t know. They won’t be answered.${more ? ` ${more} more after this one.` : ''}`}</p>
      <Btn small primary label={`Yes: ${v.event.title}`} onPress={() => say(v.id, true)}>Put it on</Btn>
      <Btn small label={`No: ${v.event.title}`} onPress={() => say(v.id, false)}>Leave it out</Btn>
    </section>
  );
}

function Results({q, onOpen}: {q: string; onOpen: (e: FoundEvent) => void}) {
  let [found, setFound] = useState<{q: string; events: FoundEvent[]} | null>(null);
  useEffect(() => {
    let stop = new AbortController();
    let soon = setTimeout(() => get<{events: FoundEvent[]}>(`/api/calendar/search?q=${encodeURIComponent(q)}`, stop.signal).then(r => setFound({q, events: r.events}), () => {}), 150);
    return () => {
      stop.abort();
      clearTimeout(soon);
    };
  }, [q]);
  return (
    <div className="fu-calschedule fu-calfound" tabIndex={0} role="region" aria-label="Events found">
      <p className="fu-sr-only" role="status">{found ? `${found.events.length} found` : ''}</p>
      <ul>{found?.events.map(e => (
        <li key={e.id} data-colour={e.colour}><i aria-hidden />
          <button type="button" onClick={() => onOpen(e)}><span>{`${longDay(e.day)} ${e.day.slice(0, 4)}${e.clock ? `, ${e.clock}` : ''}`}</span><b>{e.title}</b><span>{[e.place, e.calendar_name].filter(Boolean).join(' · ')}</span></button>
        </li>
      ))}</ul>
      {found && !found.events.length && <p className="fu-calempty">{`No event says “${found.q}”.`}</p>}
    </div>
  );
}

const KEYS: [string, string][] = [
  ['c  n', 'New event'], ['t', 'Today'], ['j  k', 'Next, before'], ['d', 'Day'], ['w', 'Week'], ['m', 'Month'], ['y', 'Year'], ['a', 'Schedule'], ['/', 'Search your events'], ['Esc', 'Close what’s open'], ['?', 'These keys']
];

export default function CalendarPage() {
  let {params} = useLocation();
  let phone = useMedia(PHONE);
  let roomy = useMedia('(min-width: 1000px)');
  let today = here();
  let day = isDay(params.get('day')) || today;
  let view: View = isView(params.get('view')) || isView(localStorage.getItem(VIEW)) || (phone ? 'schedule' : 'week');
  let [more, setMore] = useState(0);
  let days = daysOf(view, day, phone, more);
  let res = useCalendar(days[0], days[days.length - 1]);
  // (the next days' events come in under the ones that were there)
  let [d, setD] = useState<CalendarView | undefined>(undefined);
  // what was just dragged stays where it was put until it's read again (after the change, not on its way there)
  let going = useRef(0);
  let [put, setPut] = useState<Record<string, {start: string; end: string}>>({});
  useEffect(() => {
    if (res.data) {
      setD(res.data);
      if (!going.current) {
        setPut({});
      }
    }
  }, [res.data]);
  let reload = res.reload;

  let [q, setQ] = useState<string | null>(null);
  let [side, setSide] = useState(false);
  let [open, setOpen] = useState<Pick | {e: CalEvent; at: null} | null>(null);
  let [slot, setSlot] = useState<Slot | null>(null);
  let [quick, setQuick] = useState(false);
  let [form, setForm] = useState<{was: Partial<Form>; of?: CalEvent} | null>(null);
  let [adding, setAdding] = useState(false);
  let [asks, setAsks] = useState<{what: 'Change' | 'Delete' | 'Answer'; e: CalEvent; run: (s?: Scope) => void} | null>(null);
  let [tell, setTell] = useState<Telling | null>(null);
  let [keys, setKeys] = useState(false);
  // (a dialog that closes stays until it has faded: each opening is a new form, never the last one's)
  let [opened, setOpened] = useState(0);

  let events = (d?.events || []).map(e => (put[e.id] ? {...e, ...put[e.id], day: put[e.id].start.slice(0, 10), last: put[e.id].end.slice(0, 10)} : e));
  // (what's open follows what's read)
  let shown = open && (events.find(e => e.id === open!.e.id) || open.e);

  let shut = () => {
    setOpen(null);
    setSlot(null);
    setQuick(false);
    if (params.get('event') || params.get('new') != null) {
      setParams({event: null, time: null, new: null});
    }
  };
  let show = (v: View, to = day) => {
    shut();
    setMore(0);
    localStorage.setItem(VIEW, v);
    setParams({view: v, day: to === today ? null : to, event: null, time: null, new: null}, {replace: v === view});
  };
  let pick = (p: Pick) => {
    setSlot(null);
    setQuick(false);
    setOpen(p);
    setParams({event: p.e.event, time: p.e.repeats && p.e.event ? String(p.e.time) : null, new: null});
  };
  let make = (s: Slot | null) => {
    if (open || quick) {
      shut();
      if (s) {
        return;  // (the press that shuts a card makes nothing)
      }
    }
    setSlot(s);
    setQuick(true);
  };
  let whole = (was: Partial<Form>, of?: CalEvent) => {
    shut();
    setOpened(n => n + 1);
    setForm({was, of});
  };

  // an event's own address: its day, and the event open on it
  let wanted = params.get('event');
  let at = params.get('time');
  useEffect(() => {
    if (!wanted || open?.e.event === wanted) {
      return;
    }
    let stop = new AbortController();
    get<{event: CalEvent}>(`/api/calendar/events/${encodeURIComponent(wanted)}${at ? `?time=${at}` : ''}`, stop.signal).then(({event}) => {
      setParams({day: event.day === today ? null : event.day});
      setQ(null);
      setOpen({e: event, at: null});
    }, e => {
      if (e?.name !== 'AbortError') {
        oops(e);
        setParams({event: null, time: null});
      }
    });
    return () => stop.abort();
  }, [wanted, at]);
  // one opened by its address: brought into sight once its days are drawn, with its card beside it
  let find = open && !open.at ? shown?.id : null;
  useEffect(() => {
    let el = find && d ? document.querySelector<HTMLElement>(`.fu-calmain [data-event="${CSS.escape(find)}"]`) : null;
    if (el && open) {
      el.scrollIntoView({block: 'center'});
      setOpen({e: open.e, at: el.getBoundingClientRect()});
    }
  }, [find, d]);
  useEffect(() => {
    if (params.get('new') != null) {
      setQuick(true);
    }
    if (params.get('add') != null) {
      setAdding(true);
      setParams({add: null});
    }
  }, [params.get('new'), params.get('add')]);

  // in step: while an account is being looked at or something waits to go, soon; else now and then, and on coming back
  let waits = !!d && (d.busy || d.events.some(e => e.waits && !e.error));
  let tries = useRef(0);
  useEffect(() => {
    tries.current = waits ? tries.current + 1 : 0;
    let t = setTimeout(reload, waits ? Math.min(30_000, 1200 * 1.4 ** tries.current) : 180_000);
    return () => clearTimeout(t);
  }, [d]);
  useEffect(() => {
    let back = () => document.visibilityState === 'visible' && reload();
    document.addEventListener('visibilitychange', back);
    return () => document.removeEventListener('visibilitychange', back);
  }, []);
  useEvents(ev => {
    if (['todos', 'papers'].includes(ev?.type)) {
      reload();
    }
  });

  /** Which of its times, when it repeats; then whether its guests may get an email. */
  let guarded = (e: CalEvent, what: 'Change' | 'Delete', run: (s?: Scope) => void) => {
    let go = (s?: Scope) => {
      let t = telling(e, what === 'Delete' ? 'delete' : 'change', () => run(s));
      t ? setTell(t) : run(s);
    };
    e.repeats ? setAsks({what, e, run: go}) : go();
  };
  let move = (e: CalEvent, to: {start: string; end: string}) => {
    let run = (scope?: Scope) => {
      setPut(p => ({...p, [e.id]: to}));
      going.current++;
      let sent = () => {
        going.current--;
        sent = () => {};  // (Undo reads again too)
      };
      change(e, e.people.length ? {...to, tell: true} : to, scope, () => {
        sent();
        reload();
      }).catch(x => {
        sent();
        oops(x);
        setPut({});
      });
    };
    shut();
    guarded(e, 'Change', run);
  };
  let drop = (e: CalEvent) => {
    shut();
    let run = (scope?: Scope) => void remove(e, scope, reload);
    guarded(e, 'Delete', run);
  };
  let reply = (e: CalEvent, said: string) => {
    let run = (scope?: Scope) => void answer(e, said, scope, reload);
    e.repeats ? setAsks({what: 'Answer', e, run}) : run();
  };
  let edit = (e: CalEvent) => {
    get<{form: Form | null}>(`/api/calendar/events/${e.event}?calendar=${encodeURIComponent(e.calendar)}${e.time == null ? '' : `&time=${e.time}`}`).then(r => r.form && whole(r.form, e), oops);
  };
  let tick = (e: CalEvent) => {
    let say = (done: boolean) => patch(`/api/todos/found/${encodeURIComponent(e.ref!)}`, {done}).then(reload);
    shut();
    say(true).then(() => told('Done.', () => say(false)), oops);
  };

  let press = useRef<(e: KeyboardEvent) => void>(() => {});
  press.current = ev => {
    let el = ev.target as HTMLElement;
    if (ev.metaKey || ev.ctrlKey || ev.altKey || ev.isComposing || (['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName) && (el as HTMLInputElement).type !== 'checkbox') || el.isContentEditable || el.closest('[role=menu]') || document.querySelector('dialog[open], [role=dialog]:not(.fu-calcard)')) {
      return;
    }
    let to = VIEWS.find(v => v[2] === ev.key);
    if (ev.key === 'c' || ev.key === 'n') {
      make(null);
    } else if (ev.key === 't') {
      show(view, today);
    } else if (ev.key === 'j' || ev.key === 'k') {
      show(view, step(view, day, ev.key === 'j' ? 1 : -1, phone));
    } else if (ev.key === '/') {
      setQ('');
    } else if (ev.key === '?') {
      setKeys(true);
    } else if (to) {
      show(to[0]);
    } else {
      return;
    }
    ev.preventDefault();
    ev.stopImmediatePropagation();
  };
  useEffect(() => {
    let f = (e: KeyboardEvent) => press.current(e);
    window.addEventListener('keydown', f, true);
    return () => window.removeEventListener('keydown', f, true);
  }, []);

  let name = titleOf(view, days, day);
  let grid = {events, days, today: d?.today || today, picked: shown?.id || null, slot: quick ? slot : null, onPick: pick, onSlot: make, onMove: move, onTick: tick, onDay: (x: string) => show('day', x)};
  let writes = d?.calendars.filter(c => c.writes) || [];
  let beside = roomy || side;
  let alone = d && !d.accounts.length && !d.calendars.some(c => c.kind === 'address' || c.kind === 'file');
  let label = (v: View) => (v === 'week' && phone ? '3 days' : VIEWS.find(x => x[0] === v)![1]);
  return (
    <div className="fu-cal" data-side={beside || undefined} data-phone={phone || undefined}>
      <h1 className="fu-sr-only">Calendar</h1>
      {beside && (
        <nav className="fu-calsidebox" aria-label="Calendars" data-over={!roomy || undefined} onKeyDown={e => e.key === 'Escape' && !roomy && setSide(false)}>
          {!roomy && <button type="button" className="fu-iconbtn fu-calsideshut" aria-label="Close" autoFocus onClick={() => setSide(false)}><Line name="close" size={20} /></button>}
          {!phone && <button type="button" className="fu-mailnew" onClick={() => make(null)}><Line name="add" size={22} />New event</button>}
          {d && <Side view={d} day={day} reload={reload} onAdd={() => {
            setOpened(n => n + 1);
            setSide(false);
            setAdding(true);
          }} onDay={x => {
            setSide(false);
            show(view === 'year' ? 'month' : view, x);
          }} />}
        </nav>
      )}
      <div className="fu-calmain">
        <div className="fu-calbar">
          {!roomy && <button type="button" className="fu-iconbtn" aria-label="Your calendars" title="Your calendars" onClick={() => setSide(true)}><Line name="list" size={22} /></button>}
          {q == null ? <>
            <button type="button" className="fu-btn" onClick={() => show(view, today)} title="Today (t)">Today</button>
            <button type="button" className="fu-iconbtn" aria-label="Before" title="Before (k)" onClick={() => show(view, step(view, day, -1, phone))}><Line name="prev" size={24} /></button>
            <button type="button" className="fu-iconbtn" aria-label="Next" title="Next (j)" onClick={() => show(view, step(view, day, 1, phone))}><Line name="next" size={24} /></button>
            <h2 aria-live="polite">{phone ? <><span className="fu-sr-only">{view === 'day' ? longDay(day) : name}</span><span aria-hidden>{view === 'year' ? name : monthName(day).slice(0, 3)}{view !== 'year' && day.slice(0, 4) !== today.slice(0, 4) ? ` ${day.slice(0, 4)}` : ''}</span></> : name}</h2>
            <button type="button" className="fu-iconbtn" aria-label="Search your events" title="Search (/)" onClick={() => setQ('')}><Line name="search" size={22} /></button>
            {phone ? <Menu icon="calendar" label={`View: ${label(view)}`} choices={VIEWS.map(([v]) => ({id: v, label: label(v), icon: v === view ? 'check' : undefined, onPick: () => show(v)}))} />
              : <div className="fu-calviews" role="group" aria-label="View">{VIEWS.map(([v, l, k]) => <button key={v} type="button" aria-pressed={v === view} title={`${l} (${k})`} onClick={() => show(v)}>{l}</button>)}</div>}
          </> : (
            <div className="fu-calsearch"><Line name="search" size={20} />
              <input type="search" aria-label="Search your events" placeholder="What, who or where" autoFocus value={q} onChange={e => setQ(e.target.value)} onKeyDown={e => e.key === 'Escape' && setQ(null)} />
              <button type="button" className="fu-iconbtn" aria-label="Close the search" onClick={() => setQ(null)}><Line name="close" size={20} /></button>
            </div>
          )}
        </div>
        <ErrorNote error={res.error} onRetry={reload} />
        {d && <Invitations view={d} reload={reload} />}
        {d?.accounts.filter(a => a.error).map(a => <p key={a.id} className="fu-calbad fu-calwide" role="status"><Line name="info" size={18} />{`${a.name}, ${a.user}: ${a.error}`}</p>)}
        {alone && q == null && <p className="fu-calhint"><Line name="calendar" size={20} /><span>Sign in to iCloud, Google or another calendar once, and your phone’s events are here and yours are there.</span><button type="button" className="fu-btn fu-sm" onClick={() => {
          setOpened(n => n + 1);
          setAdding(true);
        }}>Add your calendar</button></p>}
        {!d && !res.error && <Loading label="Reading your calendars" />}
        {d && (q?.trim() ? <Results q={q.trim()} onOpen={e => {
          setQ(null);
          setOpen(null);
          setParams({event: e.id, time: null});
        }} />
          : view === 'month' ? <Month {...grid} day={day} phone={phone} />
            : view === 'year' ? <Year year={day.slice(0, 4)} day={day} today={d.today} events={events.filter(e => !e.kind)} onDay={x => show('day', x)} />
              : view === 'schedule' ? <Schedule {...grid} onMore={() => setMore(n => Math.min(5, n + 1))} />
                : <Grid {...grid} zone={d.zone} key={`${view}-${phone}`} />)}
      </div>
      {phone && !open && !quick && <button type="button" className="fu-calfab" aria-label="New event" onClick={() => make(null)}><Line name="add" size={28} /></button>}
      {shown && <EventCard key={shown.id} e={shown} at={open!.at} onClose={shut} onChange={() => edit(shown!)} onRemove={() => drop(shown!)} onAnswer={s => reply(shown!, s)} onTick={() => tick(shown!)} />}
      {quick && d && <Quick key={slot?.start || 'new'} slot={slot} day={day} calendars={d.calendars} first={d.first} onClose={shut} onMore={f => whole(f)} onDone={start => {
        reload();
        if (!slot && !days.includes(start.slice(0, 10)) && view !== 'year') {
          show(view, start.slice(0, 10));
        }
      }} />}
      <DialogContainer onDismiss={() => setForm(null)}>
        {form && d && <EventForm key={opened} was={form.was} of={form.of} calendars={writes} first={d.first} day={day} close={() => setForm(null)} onDone={() => reload()} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setAdding(false)}>
        {adding && d && <AddCalendar key={opened} calendars={d.calendars} first={d.first} close={() => setAdding(false)} onDone={reload} />}
      </DialogContainer>
      {tell && <Tell telling={tell} onClose={() => setTell(null)} />}
      {asks && <Which what={asks.what} title={asks.e.title} onClose={() => setAsks(null)} onPick={s => {
        setAsks(null);
        asks!.run(s);
      }} />}
      <DialogContainer onDismiss={() => setKeys(false)}>
        {keys && <Dialog size="S">{({close}) => <>
          <Heading slot="title">Keys for the calendar</Heading>
          <Content><dl className="fu-mailkeys">{KEYS.map(([k, what]) => <div key={k}><dt>{k.split('  ').map(x => <kbd key={x}>{x}</kbd>)}</dt><dd>{what}</dd></div>)}</dl></Content>
          <ButtonGroup><Button variant="secondary" onPress={close}>Close</Button></ButtonGroup>
        </>}</Dialog>}
      </DialogContainer>
    </div>
  );
}
