// What opens beside a day or an event on the calendar: the event with what can be done with it, or a quick form for a new
// one. A phone shows it over the page, from below.
import {ReactNode, useEffect, useLayoutEffect, useRef, useState} from 'react';
import {get, post} from '../api';
import {useMedia, PHONE} from '../shell/Shell';
import {Line} from '../shell/icons';
import {Linked} from '../mention/Linked';
import {Said} from '../mention/Said';
import {Act, Facts} from '../place/parts';
import {oops} from '../people/paperwork';
import {CalEvent, Calendar, create, Form, looksLikeWeb, remindOf, repeatsOf, whenOf} from './model';
import type {Slot} from './Grid';

/** A card beside `at`, where there's room. Esc or a press outside shuts it. */
export function Beside({at, label, onClose, children, wide}: {at: DOMRect | null; label: string; onClose: () => void; children: ReactNode; wide?: boolean}) {
  let phone = useMedia(PHONE);
  let box = useRef<HTMLDivElement>(null);
  let shut = useRef(onClose);
  shut.current = onClose;
  let [place, setPlace] = useState<{left: number; top: number} | null>(null);
  useLayoutEffect(() => {
    let el = box.current;
    if (!el || phone) {
      return;
    }
    let put = () => {
      let [w, h] = [el!.offsetWidth, el!.offsetHeight];
      let [W, H] = [window.innerWidth, window.innerHeight];
      let a = at || new DOMRect(W / 2 - w / 2, 120, w, 0);
      // (over something as wide as the page: on its right half, never over the side)
      let left = !at ? a.left : a.width > w * 1.5 ? Math.min(W - w - 8, a.right - w - 16) : a.right + 10 + w < W - 8 ? a.right + 10 : a.left - 10 - w > 8 ? a.left - 10 - w : Math.max(8, Math.min(W - w - 8, a.left));
      // (over a wide bar: under it, or above)
      let beside = !at || left >= a.right || left + w <= a.left;
      let top = beside ? a.top - 12 : a.bottom + 8 + h < H - 8 ? a.bottom + 8 : a.top - h - 8;
      setPlace({left, top: Math.max(8, Math.min(H - h - 8, top))});
    };
    put();
    let watch = new ResizeObserver(put);
    watch.observe(el);
    window.addEventListener('resize', put);
    return () => {
      watch.disconnect();
      window.removeEventListener('resize', put);
    };
  }, [at, phone]);
  useEffect(() => {
    let back = document.activeElement as HTMLElement | null;
    let id = back?.dataset?.event;
    (box.current?.querySelector<HTMLElement>('[data-first]') || box.current)?.focus({preventScroll: true});
    let away = (e: MouseEvent) => {
      let t = e.target as HTMLElement;
      if (!box.current?.contains(t) && !t.closest('[role=dialog], [role=listbox], [data-rac], .fu-mention-list')) {
        shut.current();
      }
    };
    window.addEventListener('mousedown', away);
    return () => {
      window.removeEventListener('mousedown', away);
      // (the page was drawn again meanwhile: the same event's button)
      let to = back?.isConnected ? back : id ? document.querySelector<HTMLElement>(`[data-event="${CSS.escape(id)}"]`) : null;
      if (!document.activeElement || document.activeElement === document.body) {
        to?.focus({preventScroll: true});
      }
    };
  }, []);
  return (
    <div ref={box} className="fu-calcard" role="dialog" aria-label={label} tabIndex={-1} data-phone={phone || undefined} data-wide={wide || undefined} style={phone ? undefined : place ? {...place} : {opacity: 0, left: 0, top: 0}}
      onKeyDown={e => {
        if (e.key === 'Escape' && !e.defaultPrevented) {
          e.stopPropagation();
          onClose();
        }
      }}>{children}</div>
  );
}

const ANSWERS: [string, string][] = [['accepted', 'Yes'], ['tentative', 'Maybe'], ['declined', 'No']];
const SAYS: Record<string, string> = {accepted: 'coming', declined: 'not coming', tentative: 'maybe'};

export function EventCard({e, at, onClose, onChange, onRemove, onAnswer, onTick}: {
  e: CalEvent; at: DOMRect | null; onClose: () => void; onChange: () => void; onRemove: () => void; onAnswer: (said: string) => void; onTick: () => void;
}) {
  let [form, setForm] = useState<Form | null>(null);
  useEffect(() => {
    let stop = new AbortController();
    setForm(null);
    if (e.event && e.writes) {
      get<{form: Form | null}>(`/api/calendar/events/${e.event}?calendar=${encodeURIComponent(e.calendar)}${e.time == null ? '' : `&time=${e.time}`}`, stop.signal).then(r => setForm(r.form), () => {});
    }
    return () => stop.abort();
  }, [e.id, e.start, e.repeats]);
  let [all, setAll] = useState(false);
  let people = all ? e.people : e.people.slice(0, 6);
  let come = (s: string) => e.people.filter(p => p.said === s).length;
  let counts = [come('accepted') && `${come('accepted')} coming`, come('declined') && `${come('declined')} not coming`, come('tentative') && `${come('tentative')} maybe`].filter(Boolean).join(', ');
  let web = e.link && looksLikeWeb(e.link) ? e.link : null;
  return (
    <Beside at={at} label={e.title} onClose={onClose}>
      <div className="fu-calcardtop">
        {e.kind === 'todo' ? <Act icon="check" main onPress={onTick}>Mark as done</Act> : e.kind && e.href ? <Act main href={e.href}>Open the day</Act> : web ? <a className="fu-btn fu-sm fu-on" href={web} target="_blank" rel="noreferrer"><Line name="video" size={18} />Join</a> : null}
        {e.kind === 'todo' && e.href && <Act href={e.href}>Open the to-do</Act>}
        <span />
        {e.writes && <button type="button" className="fu-iconbtn" data-first={!web || undefined} aria-label="Change" title="Change" onClick={onChange}><Line name="pen" size={20} /></button>}
        {e.writes && <button type="button" className="fu-iconbtn" aria-label="Delete" title="Delete" onClick={onRemove}><Line name="bin" size={20} /></button>}
        <button type="button" className="fu-iconbtn" data-first={!e.writes || undefined} aria-label="Close" title="Close" onClick={onClose}><Line name="close" size={20} /></button>
      </div>
      <div className="fu-calcardbody">
        <h2><i data-colour={e.colour} aria-hidden />{e.title}</h2>
        <p className="fu-calwhen">{whenOf(e)}{e.turns ? `. Turns ${e.turns}` : ''}</p>
        {e.error && <p className="fu-calbad" role="status"><Line name="info" size={18} />{`${e.calendar_name} didn’t take this change: ${e.error}`}</p>}
        {!e.error && e.waits && <p className="fu-muted">Saved here. It goes to {e.calendar_name} when Fusion can reach it.</p>}
        {e.late && <p className="fu-calbad"><Line name="clock" size={18} />Late</p>}
        <Facts rows={[
          ['Repeats', form ? repeatsOf(form) : e.repeats && !e.kind && 'Yes'], ['Where', e.place], ['Asked by', e.mine ? 'You' : e.organizer],
          ['Reminders', e.remind.map(m => remindOf(m, e.all_day)).join(', ')], ['Calendar', e.calendar_name]
        ]} />
        {e.said != null && !e.mine && (e.writes || e.calendar === 'email') && (
          <div className="fu-calanswer" role="group" aria-label="Are you going?"><span>Going?</span>
            {ANSWERS.map(([v, l]) => <button key={v} type="button" className={`fu-btn fu-sm${e.said === v ? ' fu-on' : ''}`} aria-pressed={e.said === v} onClick={() => e.said !== v && onAnswer(v)}>{l}</button>)}
          </div>
        )}
        {e.people.length > 0 && (
          <div className="fu-calpeople">
            <h3>{`${e.people.length === 1 ? '1 guest' : `${e.people.length} guests`}${counts ? `: ${counts}` : ''}`}</h3>
            <ul>{people.map(p => <li key={p.email || p.name}>{p.name || p.email}{SAYS[p.said] && <small>{SAYS[p.said]}</small>}</li>)}</ul>
            {people.length < e.people.length && <button type="button" className="fu-calplain" onClick={() => setAll(true)}>Show all of them</button>}
          </div>
        )}
        {e.notes && <p className="fu-calnotes"><Said text={e.notes} /></p>}
        {e.event && <Linked of={`event:${e.event}`} />}
        {e.event && !e.writes && <p className="fu-muted">{e.calendar === 'email' ? 'From an invitation in your email.' : `Fusion only reads ${e.calendar_name}. Change it where it’s from, or sign in to its account here.`}</p>}
      </div>
    </Beside>
  );
}

/** A new event in one line: what it is, with a day, a time and a place if they're typed too. */
export function Quick({slot, day, calendars, first, onClose, onMore, onDone}: {
  slot: Slot | null; day: string; calendars: Calendar[]; first: string; onClose: () => void; onMore: (f: Partial<Form>) => void; onDone: (start: string) => void;
}) {
  let [words, setWords] = useState('');
  let [calendar, setCalendar] = useState(first);
  let [read, setRead] = useState<{of: string; form: Partial<Form>} | null>(null);
  let [busy, setBusy] = useState(false);
  let timed = slot && slot.start.length > 10;
  // (on a time that was pressed, the words are its name; else they say when it is)
  let body = timed ? {title: words.trim(), start: slot!.start, end: slot!.end} : {words: words.trim(), on: slot ? slot.start : undefined};
  useEffect(() => {
    if (timed || !words.trim()) {
      setRead(null);
      return;
    }
    let late = false;
    let soon = setTimeout(() => post<{form: Partial<Form>}>('/api/calendar/events', {words: words.trim(), on: slot?.start, look: true}).then(r => !late && setRead({of: words, form: r.form}), () => {}), 120);
    return () => {
      late = true;
      clearTimeout(soon);
    };
  }, [words, slot?.start]);
  let form: Partial<Form> = timed ? {title: words.trim(), start: slot!.start, end: slot!.end} : read?.form || {title: words.trim(), start: slot?.start || day, end: slot?.end || day};
  let when = form.start ? whenOf({start: form.start, end: form.end || form.start}) : '';
  let save = async () => {
    if (!words.trim() || busy) {
      return;
    }
    setBusy(true);
    try {
      await create({...body, calendar}, () => onDone(form.start || day));
      onClose();
    } catch (e) {
      oops(e);
      setBusy(false);
    }
  };
  // (pressed before the last words were read: they're read first, so that the form has their time and place)
  let more = async () => {
    let f = form;
    if (!timed && words.trim() && read?.of !== words) {
      setBusy(true);
      f = await post<{form: Partial<Form>}>('/api/calendar/events', {words: words.trim(), on: slot?.start, look: true}).then(r => r.form, () => form);
    }
    onMore({...f, title: f.title || words.trim(), calendar});
  };
  return (
    <Beside at={slot?.at || null} label="New event" onClose={onClose}>
      <form className="fu-calquick" onSubmit={e => {
        e.preventDefault();
        void save();
      }}>
        <label className="fu-calname"><span className="fu-sr-only">What it is</span><input data-first value={words} maxLength={300} autoComplete="off" placeholder={timed ? 'What is it?' : slot ? 'Dentist 9:30 at Hill Street' : 'Lunch with Grace Friday 1pm'} onChange={e => setWords(e.target.value)} /></label>
        <p aria-live="polite">{words.trim() || slot ? <><Line name="clock" size={18} /><span>{[when, form.repeats && repeatsOf({repeats: form.repeats, rule: form.rule || '', until: form.until || '', count: form.count || 0}).toLowerCase(), form.place].filter(Boolean).join(', ')}</span></> : <span className="fu-muted">Type what it is and when, in one line.</span>}</p>
        <label className="fu-calin">Calendar<select value={calendar} onChange={e => setCalendar(e.target.value)}>{calendars.filter(c => c.writes).map(c => <option key={c.id} value={c.id}>{c.name}</option>)}</select></label>
        <div className="fu-calacts">
          <button type="button" className="fu-btn" disabled={busy} onClick={more}>More choices</button>
          <button type="submit" className="fu-btn fu-primary" disabled={!words.trim() || busy}>Save</button>
        </div>
      </form>
    </Beside>
  );
}

