// An event's whole form, and the question a change of one that repeats asks: this one, or the others too.
// (Each form's state is outside its Dialog: a Dialog draws its children once for each of its parts.)
import {useState} from 'react';
import {patch} from '../api';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {Addresses} from '../mail/Addresses';
import {addressIn, looksRight, nameIn, people} from '../mail/model';
import {MentionArea} from '../mention/MentionArea';
import {oops} from '../people/paperwork';
import {Line} from '../shell/icons';
import {CalEvent, Calendar, change, create, DAY_REMINDS, DAYS, Every, every, Form, minutes, moment, between, plus, REMINDS, remindOf, REPEATS, ruleOf, Scope, seen, several, UNITS, weekday} from './model';

/** Asks which of an event's times something is for. */
export function Which({what, title, rule, onPick, onClose}: {what: 'Change' | 'Delete' | 'Answer'; title: string; /** How it repeats changes: not for one alone. */ rule?: boolean; onPick: (s: Scope) => void; onClose: () => void}) {
  let choices: [Scope, string][] = [...(rule ? [] : [['one', 'This one'] as [Scope, string]]), ...(what === 'Answer' ? [] : [['following', 'This one and all after it'] as [Scope, string]]), ['all', 'All of them']];
  return (
    <DialogContainer onDismiss={onClose}>
      <Dialog size="S">{() => <>
        <Heading slot="title">{`${what} which?`}</Heading>
        <Content>
          <p style={{margin: '0 0 12px'}}>{`${title} repeats.`}</p>
          <div className="fu-calwhich">{choices.map(([s, l]) => <button key={s} type="button" className="fu-btn" onClick={() => onPick(s)}>{l}</button>)}</div>
        </Content>
        <ButtonGroup><Button variant="secondary" onPress={onClose}>Cancel</Button></ButtonGroup>
      </>}</Dialog>
    </DialogContainer>
  );
}

export interface Telling {title: string; text: string; yes: string; run: () => void}
/** Asks before guests get an email. */
export function Tell({telling, onClose}: {telling: Telling; onClose: () => void}) {
  return (
    <DialogContainer onDismiss={onClose}>
      <Dialog size="S">{() => <>
        <Heading slot="title">{telling.title}</Heading>
        <Content><p style={{margin: 0}}>{telling.text}</p></Content>
        <ButtonGroup>
          <Button variant="secondary" onPress={onClose}>Back</Button>
          <Button variant="accent" autoFocus onPress={() => {
            onClose();
            telling.run();
          }}>{telling.yes}</Button>
        </ButtonGroup>
      </>}</Dialog>
    </DialogContainer>
  );
}
/** What's asked before a change that an event's guests see: null when it has none. */
export function telling(e: CalEvent, what: 'change' | 'delete', run: () => void): Telling | null {
  let names = e.people.filter(p => p.name !== e.organizer).map(p => p.name || p.email);
  if (!e.people.length) {
    return null;
  }
  if (e.organizer && !e.mine) {
    return {title: what === 'delete' ? 'Delete it?' : 'Change it?', text: `${e.organizer} asks people to ${e.title}. ${e.calendar_name} may tell them what you did.`, yes: what === 'delete' ? 'Delete' : 'Change', run};
  }
  return {title: 'Tell the guests?', text: `${several(names)} ${names.length > 1 ? 'get' : 'gets'} an email that ${e.title} ${what === 'delete' ? 'is off' : 'has changed'}.`, yes: what === 'delete' ? 'Delete and send' : 'Send', run};
}

/** Writes a new event, or changes one (`was`, as it's kept, and `of`, the time of it that was opened). */
export function EventForm({was, of, calendars, first, day, close, onDone}: {
  was: Partial<Form>; of?: CalEvent; calendars: Calendar[]; first: string; day: string; close: () => void; onDone: (start: string) => void;
}) {
  let start = was.start || `${day}T09:00`;
  let end = was.end || (start.length === 10 ? start : moment(start.slice(0, 10), minutes(start) + 60));
  let [title, setTitle] = useState(was.title || '');
  let [allDay, setAllDay] = useState(start.length === 10);
  let [d1, setD1] = useState(start.slice(0, 10));
  let [t1, setT1] = useState(start.slice(11) || '09:00');
  let [d2, setD2] = useState(end.slice(0, 10));
  let [t2, setT2] = useState(end.slice(11) || '10:00');
  let [place, setPlace] = useState(was.place || '');
  let [link, setLink] = useState(was.link || '');
  let [repeats, setRepeats] = useState(was.repeats || '');
  let [own, setOwn] = useState<Every | null>(was.repeats === 'custom' ? every(was.rule || '') : {n: 1, unit: 'WEEKLY', on: [weekday(start)]});
  let [ends, setEnds] = useState<'never' | 'on' | 'after'>(was.count ? 'after' : was.until ? 'on' : 'never');
  let [until, setUntil] = useState(was.until || plus(start, 90));
  let [count, setCount] = useState(was.count || 10);
  let [too, setToo] = useState(false);
  let [remind, setRemind] = useState<number[]>(was.remind || (start.length === 10 ? [] : [10]));
  let [calendar, setCalendar] = useState(was.calendar || first);
  let [free, setFree] = useState(!!was.free);
  let [notes, setNotes] = useState(was.notes || '');
  let [guests, setGuests] = useState((was.guests || []).join(', '));
  let [tell, setTell] = useState<Telling | null>(null);
  let [busy, setBusy] = useState(false);
  let [asks, setAsks] = useState<'any' | 'rule' | null>(null);
  let list = people(guests);
  let theirs = !!of?.organizer && !of.mine;
  let ready = list.every(looksRight) && !!title.trim() && !!d1 && (allDay || (!!t1 && !!t2));

  /** Moved: it ends as long after as it did. */
  let begins = (d: string, t: string) => {
    if (d && t && d1 && t1) {
      let to = moment(d, minutes(`${d}T${t}`) + Math.max(0, between(`${d1}T${t1}`, `${d2}T${t2}`)));
      setD2(allDay ? plus(d, between(`${d1}T00:00`, `${d2}T00:00`) / 1440) : to.slice(0, 10));
      setT2(to.slice(11));
    }
    setD1(d);
    setT1(t);
  };
  let days = (on: boolean) => {
    setAllDay(on);
    // (what "before" means isn't the same)
    setRemind(on ? [] : [10]);
    if (!on && d2 !== d1) {
      setD2(d1);
    }
  };
  let body = (): Record<string, unknown> => ({
    title: title.trim(), start: allDay ? d1 : `${d1}T${t1}`, end: allDay ? d2 || d1 : `${d2 || d1}T${t2}`, place, link: link.trim(), notes, remind, free, calendar, guests: list,
    repeats: repeats || 'never', ...(repeats === 'custom' ? {rule: own ? ruleOf(own) : was.rule} : {}), until: repeats && ends === 'on' ? until : '', count: repeats && ends === 'after' ? count : 0
  });
  /** What's different from how it was. */
  let changes = () => {
    let b = body();
    let before: Record<string, unknown> = {...was, repeats: was.repeats || 'never', until: was.until || '', count: was.count || 0, calendar: was.calendar || of?.calendar, guests: was.guests || []};
    return Object.fromEntries(Object.entries(b).filter(([k, v]) => JSON.stringify(v) !== JSON.stringify(before[k] ?? '')));
  };

  let loud = async () => {
    if (too && quiet) {
      await patch(`/api/calendar/calendars/${quiet.id}`, {remind: true});
    }
  };
  let save = async (scope?: Scope, told = false) => {
    if (!ready || busy) {
      return;
    }
    let b = of ? changes() : body();
    if (of && !Object.keys(b).length) {
      loud().catch(oops);
      close();
      return;
    }
    if (of?.repeats && !scope) {
      // (how it repeats is asked of all of them, or from this one on)
      if ('calendar' in b) {
        scope = 'all';
      } else {
        setAsks(['repeats', 'rule', 'until', 'count'].some(k => k in b) ? 'rule' : 'any');
        return;
      }
    }
    let had = was.guests || [];
    let all = [...had, ...list.filter(g => !had.some(h => addressIn(h) === addressIn(g)))];
    if (!told && all.length && seen(b)) {
      let fresh = all.filter(g => !had.includes(g)).map(nameIn);
      let only = !had.length || ('guests' in b && Object.keys(b).filter(k => k !== 'guests').every(k => !seen({[k]: 1})) && had.every(h => list.includes(h)));
      let send = () => void save(scope, true);
      setTell(theirs ? telling(of!, 'change', send) : only
        ? {title: `Invite ${several(fresh)}?`, text: `${fresh.length > 1 ? 'They get' : `${fresh[0]} gets`} an email with the event, and can answer it.`, yes: 'Send', run: send}
        : {title: 'Tell the guests?', text: `${several(all.map(nameIn))} ${all.length > 1 ? 'get' : 'gets'} an email about the change.`, yes: 'Send', run: send});
      return;
    }
    if (told) {
      b.tell = true;
    }
    setBusy(true);
    try {
      await loud();
      let at = String(body().start);
      await (of ? change(of, 'until' in b || 'count' in b ? {...b, until: body().until, count: body().count} : b, scope, () => onDone(at)) : create(b, () => onDone(at)));
      close();
    } catch (e) {
      oops(e);
      setBusy(false);
    }
  };
  // (a calendar the phone has as well: Fusion says nothing of it until it's asked to)
  let quiet = calendars.find(c => c.id === calendar && !c.remind);
  let choices = (allDay ? DAY_REMINDS : REMINDS);
  return (
    <>
      <Dialog size="M">{() => <>
        <Heading slot="title">{of ? 'Change the event' : 'New event'}</Heading>
        <Content>
          <form className="fu-paperform fu-calform" onSubmit={e => {
            e.preventDefault();
            void save();
          }}>
            <label>What it is<input value={title} autoFocus maxLength={300} autoComplete="off" onChange={e => setTitle(e.target.value)} /></label>
            <label className="fu-calcheck"><input type="checkbox" checked={allDay} onChange={e => days(e.target.checked)} />All day</label>
            <div className="fu-paperpair">
              <label>{allDay ? 'First day' : 'Starts on'}<input type="date" value={d1} onChange={e => begins(e.target.value, t1)} /></label>
              {allDay ? <label>Last day<input type="date" value={d2} min={d1} onChange={e => setD2(e.target.value)} /></label>
                : <label>At<input type="time" value={t1} onChange={e => begins(d1, e.target.value)} /></label>}
            </div>
            {!allDay && <div className="fu-paperpair">
              <label>Ends on<input type="date" value={d2} min={d1} onChange={e => setD2(e.target.value)} /></label>
              <label>At<input type="time" value={t2} onChange={e => setT2(e.target.value)} /></label>
            </div>}
            <div className="fu-paperpair">
              <label>Repeats<select value={repeats} onChange={e => {
                setRepeats(e.target.value);
                if (e.target.value === 'custom' && !own) {
                  setOwn({n: 1, unit: 'WEEKLY', on: [weekday(d1)]});
                }
              }}>{REPEATS.map(([v, l]) => <option key={v} value={v}>{l}</option>)}<option value="custom">{was.repeats === 'custom' && !own ? 'In its own way' : 'Another way'}</option></select></label>
              {repeats && <label>Ends<select value={ends} onChange={e => setEnds(e.target.value as typeof ends)}><option value="never">Never</option><option value="on">On a day</option><option value="after">After some times</option></select></label>}
            </div>
            {repeats === 'custom' && own && (
              <fieldset className="fu-calevery">
                <legend>How often</legend>
                <label>Every<input type="number" min={1} max={99} value={own.n} onChange={e => setOwn({...own!, n: Math.max(1, Math.min(99, Number(e.target.value) || 1))})} /></label>
                <label><span className="fu-sr-only">Unit</span><select value={own.unit} onChange={e => setOwn({...own!, unit: e.target.value as Every['unit']})}>{Object.entries(UNITS).map(([v, l]) => <option key={v} value={v}>{own!.n > 1 ? `${l}s` : l}</option>)}</select></label>
                {own.unit === 'WEEKLY' && <div role="group" aria-label="On these days">{DAYS.map((d, i) => <button key={d} type="button" aria-label={d} aria-pressed={own!.on.includes(i)} onClick={() => setOwn({...own!, on: own!.on.includes(i) ? own!.on.filter(x => x !== i) : [...own!.on, i]})}>{d.slice(0, 2)}</button>)}</div>}
              </fieldset>
            )}
            {repeats && ends === 'on' && <label>Its last day<input type="date" value={until} min={d1} onChange={e => setUntil(e.target.value)} /></label>}
            {repeats && ends === 'after' && <label>How many times<input type="number" min={1} max={999} value={count} onChange={e => setCount(Math.max(1, Math.min(999, Number(e.target.value) || 1)))} /></label>}
            <label>Where, if it’s somewhere<input value={place} autoComplete="off" maxLength={1000} onChange={e => setPlace(e.target.value)} /></label>
            {!theirs && <Addresses label="Guests" value={guests} onChange={setGuests} />}
            <label>Link, such as a video call<input value={link} inputMode="url" autoComplete="off" placeholder="https://" onChange={e => setLink(e.target.value)} /></label>
            <fieldset className="fu-calreminds">
              <legend>Remind me</legend>
              {remind.map(m => <span key={m}>{remindOf(m, allDay)}<button type="button" className="fu-iconbtn" aria-label={`Remove the reminder ${remindOf(m, allDay)}`} onClick={() => setRemind(remind.filter(x => x !== m))}><Line name="close" size={16} /></button></span>)}
              {remind.length < 5 && <select aria-label="Add a reminder" value="" onChange={e => e.target.value && setRemind([...new Set([...remind, Number(e.target.value)])].sort((a, b) => a - b))}>
                <option value="">{remind.length ? 'Add another' : 'No reminder'}</option>
                {choices.filter(m => !remind.includes(m)).map(m => <option key={m} value={m}>{remindOf(m, allDay)}</option>)}
              </select>}
            </fieldset>
            {remind.length > 0 && quiet && <label className="fu-calcheck"><input type="checkbox" checked={too} onChange={e => setToo(e.target.checked)} />{`Fusion reminds me of what’s in ${quiet.name} too, not only my phone`}</label>}
            <div className="fu-paperpair">
              <label>Calendar<select value={calendar} onChange={e => setCalendar(e.target.value)}>{calendars.filter(c => c.writes).map(c => <option key={c.id} value={c.id}>{c.name}</option>)}</select></label>
              <label>Meanwhile you’re<select value={free ? 'free' : 'busy'} onChange={e => setFree(e.target.value === 'free')}><option value="busy">Busy</option><option value="free">Free</option></select></label>
            </div>
            <MentionArea label="Notes" value={notes} onChange={setNotes} description="Type @ to link a person, a file or anything else." />
            <button type="submit" hidden />
          </form>
        </Content>
        <ButtonGroup>
          <Button variant="secondary" onPress={close}>Cancel</Button>
          <Button variant="accent" isPending={busy} isDisabled={!ready} onPress={() => void save()}>{of ? 'Save' : 'Create'}</Button>
        </ButtonGroup>
      </>}</Dialog>
      {asks && of && <Which what="Change" title={of.title} rule={asks === 'rule'} onClose={() => setAsks(null)} onPick={s => {
        setAsks(null);
        void save(s);
      }} />}
      {tell && <Tell telling={tell} onClose={() => setTell(null)} />}
    </>
  );
}
