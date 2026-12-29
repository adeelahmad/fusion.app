// /calendar - every calendar on one page (ADR-201): the ones read from their address or a file, the person's own
// events, and invitations found in email. Fusion reads other calendars and never writes to them.
import {ReactNode, useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {Switch} from '@react-spectrum/s2/Switch';
import {del, patch, post, put} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {ago, plural} from '../format';
import {MentionArea} from '../mention/MentionArea';
import {Said} from '../mention/Said';
import {oops, told} from '../people/paperwork';
import {Act, CardHead, Facts, List, PlacePage, Row, State} from '../place/parts';
import {setParams, useLocation} from '../router';
import {Line} from '../shell/icons';
import {go} from '../shell/Shell';
import {Btn} from '../ui/fusion';
import {Calendar, CalendarView, CalEvent, COLOURS, Colour, DAYS, hours, longDay, monthDays, monthName, on, Own, REPEATS, today, useCalendar} from './model';
import '../review/review.css';
import '../people/papers.css';
import './calendar.css';

const isDay = (s: string | null) => (s && /^\d{4}-\d\d-\d\d$/.test(s) ? s : null);

// (each form's state is outside its Dialog: a Dialog draws its children once for each of its parts)
/** Writes an event of the person's own, or changes one. */
function EventForm({was, day, close, onDone}: {was?: Own; day: string; close: () => void; onDone: () => void}) {
  let [title, setTitle] = useState(was?.title || '');
  let [allDay, setAllDay] = useState(!!was && was.start.length === 10);
  let [first, setFirst] = useState(was?.start.slice(0, 10) || day);
  let [from, setFrom] = useState(was?.start.slice(11) || '09:00');
  let [last, setLast] = useState(was?.end.slice(0, 10) || day);
  let [to, setTo] = useState(was?.end.slice(11) || '10:00');
  let [place, setPlace] = useState(was?.place || '');
  let [link, setLink] = useState(was?.link || '');
  let [repeats, setRepeats] = useState(was?.repeats || '');
  let [until, setUntil] = useState(was?.until || '');
  let [notes, setNotes] = useState(was?.notes || '');
  let [busy, setBusy] = useState(false);
  let ready = !!title.trim() && !!first && (allDay || (!!from && !!to));
  // (moved to a later day: it doesn't end before it starts)
  let begins = (d: string) => {
    setFirst(d);
    if (last < d || last === first) {
      setLast(d);
    }
  };
  let save = async () => {
    if (!ready || busy) {
      return;
    }
    setBusy(true);
    try {
      let b = {title, start: allDay ? first : `${first}T${from}`, end: allDay ? last || first : `${last || first}T${to}`, place, link, repeats, until: repeats ? until : '', notes};
      let r = was ? await put<{event: Own}>(`/api/calendar/events/${was.id}`, b) : await post<{event: Own}>('/api/calendar/events', b);
      told(was ? 'Saved.' : 'It’s on your calendar.', was ? undefined : () => del(`/api/calendar/events/${r.event.id}`).then(onDone));
      onDone();
      close();
    } catch (e) {
      oops(e);
      setBusy(false);
    }
  };
  return (
    <Dialog size="M">{() => <>
      <Heading slot="title">{was ? 'Change the event' : 'New event'}</Heading>
      <Content>
        <form className="fu-paperform fu-calform" onSubmit={e => {
          e.preventDefault();
          void save();
        }}>
          <label>What it is<input value={title} autoFocus maxLength={300} autoComplete="off" onChange={e => setTitle(e.target.value)} /></label>
          <label className="fu-calcheck"><input type="checkbox" checked={allDay} onChange={e => setAllDay(e.target.checked)} />All day</label>
          <div className="fu-paperpair">
            <label>{allDay ? 'First day' : 'Starts on'}<input type="date" value={first} onChange={e => begins(e.target.value)} /></label>
            {allDay ? <label>Last day<input type="date" value={last} min={first} onChange={e => setLast(e.target.value)} /></label>
              : <label>At<input type="time" value={from} onChange={e => {
                setFrom(e.target.value);
                if (last === first && to <= e.target.value) {
                  setTo(`${String(Math.min(23, Number(e.target.value.slice(0, 2)) + 1)).padStart(2, '0')}${e.target.value.slice(2)}`);
                }
              }} /></label>}
          </div>
          {!allDay && <div className="fu-paperpair">
            <label>Ends on<input type="date" value={last} min={first} onChange={e => setLast(e.target.value)} /></label>
            <label>At<input type="time" value={to} onChange={e => setTo(e.target.value)} /></label>
          </div>}
          <label>Where, if it’s somewhere<input value={place} autoComplete="off" onChange={e => setPlace(e.target.value)} /></label>
          <div className="fu-paperpair">
            <label>Repeats<select value={repeats} onChange={e => setRepeats(e.target.value)}>{REPEATS.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select></label>
            {repeats && <label>Until, if it ends<input type="date" value={until} min={first} onChange={e => setUntil(e.target.value)} /></label>}
          </div>
          <label>Link, such as a video call<input value={link} inputMode="url" autoComplete="off" placeholder="https://" onChange={e => setLink(e.target.value)} /></label>
          <MentionArea label="Notes" value={notes} onChange={setNotes} description="Type @ to link a person, a file or anything else." />
          <button type="submit" hidden />
        </form>
      </Content>
      <ButtonGroup>
        <Button variant="secondary" onPress={close}>Cancel</Button>
        <Button variant="accent" isPending={busy} isDisabled={!ready} onPress={save}>{was ? 'Save' : 'Create'}</Button>
      </ButtonGroup>
    </>}</Dialog>
  );
}

const HOW: [string, string[]][] = [
  ['Google Calendar', ['On a computer, open calendar.google.com, then Settings.', 'Under “Settings for my calendars”, choose your calendar.', 'Under “Integrate calendar”, copy “Secret address in iCal format”.']],
  ['Apple (iCloud)', ['In the Calendar app, press the sharing or info button beside the calendar.', 'Turn on Public Calendar, then share its link and copy it. Whoever has that link can read the calendar.', 'To keep it private instead: on a Mac, choose File, Export, and add the .ics file here.']],
  ['Outlook.com and Microsoft 365', ['On the web, open Settings, Calendar, Shared calendars.', 'Under “Publish a calendar”, choose the calendar, let it show all details, and press Publish.', 'Copy the ICS link.']],
  ['Any other', ['Look for “iCal”, “ICS” or “Subscribe” in its settings and copy that address, or export an .ics file.']]
];

/** Another calendar, by its address or a file. */
function AddCalendar({close, onDone}: {close: () => void; onDone: () => void}) {
  let [url, setUrl] = useState('');
  let [file, setFile] = useState<File | null>(null);
  let [name, setName] = useState('');
  let [busy, setBusy] = useState(false);
  let ready = !!url.trim() || !!file;
  let save = async () => {
    if (!ready || busy) {
      return;
    }
    setBusy(true);
    try {
      let r = await post<{calendar: Calendar; events: number}>('/api/calendar/calendars', file ? {ics: await file.text(), name: name || file.name.replace(/\.ics$/i, '')} : {url, name});
      told(`${r.calendar.name} is in Fusion.`);
      onDone();
      close();
    } catch (e) {
      oops(e);
      setBusy(false);
    }
  };
  return (
    <Dialog size="M">{() => <>
      <Heading slot="title">Add a calendar</Heading>
      <Content>
        <form className="fu-paperform fu-calform" onSubmit={e => {
          e.preventDefault();
          void save();
        }}>
          <label>The calendar’s address<input value={url} autoFocus inputMode="url" autoComplete="off" spellCheck={false} placeholder="https://…/basic.ics or webcal://…" disabled={!!file} onChange={e => setUrl(e.target.value)} /></label>
          <div>
            <p>Where to find it:</p>
            {HOW.map(([app, steps]) => <details key={app}><summary>{app}</summary><ol className="fu-calsteps">{steps.map(s => <li key={s}>{s}</li>)}</ol></details>)}
          </div>
          <label>Or a file<input type="file" accept=".ics,text/calendar" onChange={e => setFile(e.target.files?.[0] || null)} /></label>
          <label>Its name here, if you want another<input value={name} maxLength={80} autoComplete="off" onChange={e => setName(e.target.value)} /></label>
          <p className="fu-muted">Fusion looks at an address every hour and never changes that calendar. The address stays on this computer. A file is read once.</p>
          <button type="submit" hidden />
        </form>
      </Content>
      <ButtonGroup>
        <Button variant="secondary" onPress={close}>Cancel</Button>
        <Button variant="accent" isPending={busy} isDisabled={!ready} onPress={save}>Add</Button>
      </ButtonGroup>
    </>}</Dialog>
  );
}

function ChangeCalendar({c, close, onDone}: {c: Calendar; close: () => void; onDone: () => void}) {
  let [name, setName] = useState(c.name);
  let [colour, setColour] = useState<Colour>(c.colour);
  let [every, setEvery] = useState(c.every);
  let save = () => patch(`/api/calendar/calendars/${c.id}`, {name, colour, every: every || 1}).then(() => {
    onDone();
    close();
  }, oops);
  let lengths = [1, 3, 6, 12, 24];
  return (
    <Dialog size="S">{() => <>
      <Heading slot="title">{`Change ${c.name}`}</Heading>
      <Content>
        <form className="fu-paperform" onSubmit={e => {
          e.preventDefault();
          void save();
        }}>
          <label>Name<input value={name} autoFocus maxLength={80} onChange={e => setName(e.target.value)} /></label>
          <label>Colour<select value={colour} onChange={e => setColour(e.target.value as Colour)}>{COLOURS.map(k => <option key={k} value={k}>{k.replace(/^./, x => x.toUpperCase())}</option>)}</select></label>
          {c.kind === 'address' && <label>Look for changes<select value={every} onChange={e => setEvery(Number(e.target.value))}>{[...new Set([...lengths, every])].sort((a, b) => a - b).map(n => <option key={n} value={n}>{n === 1 ? 'Every hour' : `Every ${n} hours`}</option>)}</select></label>}
          <button type="submit" hidden />
        </form>
      </Content>
      <ButtonGroup>
        <Button variant="secondary" onPress={close}>Cancel</Button>
        <Button variant="accent" isDisabled={!name.trim()} onPress={save}>Save</Button>
      </ButtonGroup>
    </>}</Dialog>
  );
}

/** Invitations from people Fusion doesn't know: on the calendar, or not. Nobody is answered. */
function Invitations({view, reload}: {view: CalendarView; reload: () => void}) {
  if (!view.invitations.length) {
    return null;
  }
  let say = (id: string, keep: boolean) => void post(`/api/calendar/invitations/${id}`, {keep}).then(() => {
    told(keep ? 'It’s on your calendar.' : 'You won’t be asked that again.', () => post(`/api/calendar/invitations/${id}`, {keep: !keep}).then(reload));
    reload();
  }, oops);
  return (
    <section className="fu-waitcard fu-asks" aria-label="Invitations in email">
      <div className="fu-placelisthead"><h2>Put these on your calendar?</h2></div>
      <ul>{view.invitations.slice(0, 4).map(v => (
        <li className="fu-ask fu-askplain" key={v.id}>
          <div className="fu-askbody"><h3>{v.event.title}</h3><p>{`${longDay(v.event.day)}, ${hours(v.event).toLowerCase()}. From ${v.from || 'someone'}, whom Fusion doesn’t know. They won’t be answered.`}</p></div>
          <div className="fu-askacts">
            <Btn primary label={`Yes: ${v.event.title}`} onPress={() => say(v.id, true)}>Yes</Btn>
            <Btn label={`No: ${v.event.title}`} onPress={() => say(v.id, false)}>No</Btn>
          </div>
        </li>
      ))}</ul>
    </section>
  );
}

function Month({day, view, events, pick}: {day: string; view: string[]; events: CalEvent[]; pick: (d: string) => void}) {
  let now = today();
  let weeks = view.reduce<string[][]>((w, d, i) => (i % 7 ? w[w.length - 1].push(d) : w.push([d]), w), []);
  return (
    <table className="fu-month" aria-label={monthName(day)}>
      <thead><tr>{DAYS.map(d => <th key={d} scope="col" abbr={d}>{d.slice(0, 3)}</th>)}</tr></thead>
      <tbody>{weeks.map(w => (
        <tr key={w[0]}>{w.map(d => {
          let these = on(events, d);
          let more = these.length > 3 ? these.length - 2 : 0;
          return (
            <td key={d} data-other={d.slice(0, 7) !== day.slice(0, 7) || undefined} data-today={d === now || undefined}>
              <button type="button" aria-pressed={d === day} aria-label={`${longDay(d)}${d === now ? ', today' : ''}: ${these.length ? plural(these.length, 'event') : 'nothing on'}`} onClick={() => pick(d)}>
                <b>{Number(d.slice(8))}</b>
                {these.slice(0, more ? 2 : 3).map(e => <span key={e.id} data-colour={e.colour}>{e.all_day || e.day !== d ? '' : `${e.start.slice(11)} `}{e.title}</span>)}
                {more > 0 && <i>{`${more} more`}</i>}
              </button>
            </td>
          );
        })}</tr>
      ))}</tbody>
    </table>
  );
}

function EventCard({e, own, onChange, reload, close}: {e: CalEvent; own?: Own; onChange: () => void; reload: () => void; close: () => void}) {
  let [asking, setAsking] = useState(false);
  let remove = (day?: string) => del<{was: Own}>(`/api/calendar/events/${e.own}${day ? `?day=${day}` : ''}`).then(r => {
    // (one time of it can't be put back by itself, so the way back is only for the whole event)
    told('It’s deleted.', day ? undefined : () => post('/api/calendar/events', r.was).then(reload));
    setAsking(false);
    close();
    reload();
  }, oops);
  let people = e.people.map(p => `${p.name || p.email}${p.said === 'accepted' ? ' (coming)' : p.said === 'declined' ? ' (not coming)' : p.said === 'tentative' ? ' (maybe)' : ''}`);
  return (
    <div className="fu-papercard">
      <CardHead type={e.calendar_name} title={e.title} meta={`${longDay(e.day)}, ${hours(e).replace(/^[A-Z]/, c => c.toLowerCase())}`}>
        {e.link && /^https?:/.test(e.link) && <a className="fu-btn fu-sm fu-on" href={e.link} target="_blank" rel="noreferrer"><Line name="video" size={18} />Join</a>}
        {own && <Act icon="tune" main={!e.link} onPress={onChange}>Change</Act>}
        {own && <Act icon="close" onPress={() => (own!.repeats ? setAsking(true) : void remove())}>Delete</Act>}
      </CardHead>
      <Facts rows={[['Where', e.place], ['Who', people.length > 8 ? `${people.slice(0, 8).join(', ')} and ${people.length - 8} more` : people.join(', ')], ['Asked by', e.organizer], ['Repeats', own ? REPEATS.find(([v]) => v === own!.repeats && v)?.[1] : e.repeats && 'Yes']]} />
      {e.notes && <p className="fu-papernote fu-calnotes"><Said text={e.notes} /></p>}
      {!own && <p className="fu-muted">{e.calendar === 'email' ? 'From an invitation in your email.' : `Change it in ${e.calendar_name}; Fusion only reads that calendar.`}</p>}
      <DialogContainer onDismiss={() => setAsking(false)}>{asking && (
        <Dialog size="S">{({close: shut}) => <>
          <Heading slot="title">Delete one, or all of them?</Heading>
          <Content>{`${e.title} repeats.`}</Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={shut}>Cancel</Button>
            <Button variant="secondary" onPress={() => void remove(e.day)}>{`Only on ${longDay(e.day)}`}</Button>
            <Button variant="negative" onPress={() => void remove()}>All of them</Button>
          </ButtonGroup>
        </>}</Dialog>
      )}</DialogContainer>
    </div>
  );
}

const FROM: Record<Calendar['kind'], (c: Calendar) => string> = {
  own: () => 'Events you add here',
  email: () => 'From people you know, and ones you say yes to',
  file: () => 'From a file',
  address: c => `${c.host}${c.checked ? `, read ${ago(c.checked)}` : ''}`
};

function Calendars({view, reload, add}: {view: CalendarView; reload: () => void; add: ReactNode}) {
  let [changing, setChanging] = useState<Calendar | null>(null);
  let [busy, setBusy] = useState(false);
  let set = (c: Calendar, v: object) => void patch(`/api/calendar/calendars/${c.id}`, v).then(reload, oops);
  let read = () => {
    setBusy(true);
    post('/api/calendar/calendars/check').then(reload, oops).finally(() => setBusy(false));
  };
  let others = view.calendars.some(c => c.kind === 'address');
  return (
    <>
      <List title="Your calendars" actions={<>{others && <Act disabled={busy} onPress={read}>{busy ? 'Looking' : 'Look for changes now'}</Act>}{add}</>}>
        {view.calendars.map(c => (
          <Row key={c.id} lead={<span className="fu-caldot" data-colour={c.colour} aria-hidden style={{display: 'block'}} />} title={c.name} meta={c.error ? <State tone="bad">{c.error}</State> : FROM[c.kind](c)}
            end={<>
              <Act onPress={() => setChanging(c)}>Change</Act>
              {(c.kind === 'address' || c.kind === 'file') && <Act onPress={() => void del(`/api/calendar/calendars/${c.id}`).then(() => {
                told(`${c.name} is removed from Fusion. The calendar itself is as it was.`);
                reload();
              }, oops)}>Remove</Act>}
              <Switch aria-label={`Show ${c.name}`} isSelected={c.on} onChange={v => set(c, {on: v})} />
            </>} />
        ))}
      </List>
      {view.calendars.some(c => c.kind === 'own') && <p className="fu-muted"><a href="/api/calendar/events.ics" download>Save your own events as a file</a> any calendar app can open.</p>}
      <DialogContainer onDismiss={() => setChanging(null)}>{changing && <ChangeCalendar key={`${changing.id}-${changing.name}-${changing.colour}-${changing.every}`} c={changing} close={() => setChanging(null)} onDone={reload} />}</DialogContainer>
    </>
  );
}

export default function CalendarPage() {
  let {params} = useLocation();
  let day = isDay(params.get('day')) || today();
  let view = monthDays(day);
  let res = useCalendar(view[0], view[view.length - 1]);
  let [form, setForm] = useState<{own?: Own} | null>(params.get('new') != null ? {} : null);
  // (a dialog that closes stays until it has faded: each opening is a new form, never the last one's)
  let [opened, setOpened] = useState(0);
  let open = (own?: Own) => {
    setOpened(n => n + 1);
    setForm({own});
  };
  let add = () => {
    setOpened(n => n + 1);
    setAdding(true);
  };
  let [adding, setAdding] = useState(params.get('add') != null);
  let [picked, setPicked] = useState<string | null>(null);
  // (the next month's events come in under the one that was there)
  let [d, setD] = useState<CalendarView | undefined>(undefined);
  useEffect(() => {
    if (res.data) {
      setD(res.data);
    }
  }, [res.data]);
  let pick = (to: string) => {
    setPicked(null);
    setParams({day: to === today() ? null : to}, {replace: true});
  };
  let month = (n: number) => {
    let to = new Date(Number(day.slice(0, 4)), Number(day.slice(5, 7)) - 1 + n, 1);
    let first = `${to.getFullYear()}-${String(to.getMonth() + 1).padStart(2, '0')}-01`;
    pick(first.slice(0, 7) === today().slice(0, 7) ? today() : first);
  };
  let events = d?.events || [];
  let these = on(events, day);
  let e = events.find(x => x.id === picked);
  let alone = d && !d.calendars.some(c => c.kind === 'address' || c.kind === 'file');
  let done = () => {
    setForm(null);
    setAdding(false);
    if (params.get('add') != null || params.get('new') != null) {
      setParams({add: null, new: null}, {replace: true});
    }
  };
  return (
    <div className="fu-cal">
      <PlacePage title="Calendar" lead="Your calendars together, your own events, and invitations from your email." about={e?.title} onClose={() => setPicked(null)}
        actions={<><Act main icon="add" onPress={() => open()}>New event</Act><Act icon="calendar" onPress={add}>Add a calendar</Act></>}
        details={e ? <EventCard key={e.id} e={e} own={e.own ? d?.mine[e.own] : undefined} onChange={() => open(d?.mine[e!.own!])} reload={res.reload} close={() => setPicked(null)} /> : null}>
        <ErrorNote error={res.error} onRetry={res.reload} />
        {d && <Invitations view={d} reload={res.reload} />}
        {alone && <p className="fu-muted">Fusion doesn’t read any other calendar yet. Add yours once, from Google, Apple, Outlook or anywhere else, and what’s on is here and in your <a href="/briefing" onClick={x => go(x, '/briefing')}>briefings</a>.</p>}
        <div className="fu-calhead">
          <h2 aria-live="polite">{monthName(day)}</h2>
          <Act onPress={() => pick(today())}>Today</Act>
          <Btn small label="The month before" onPress={() => month(-1)}><span className="fu-calback"><Line name="go" size={18} /></span></Btn>
          <Btn small label="The month after" onPress={() => month(1)}><Line name="go" size={18} /></Btn>
        </div>
        <Month day={day} view={view} events={events} pick={pick} />
        {!d && !res.error && <Loading label="Reading your calendars" />}
        {d && <List title={day === today() ? `Today, ${longDay(day)}` : longDay(day)} empty={these.length ? undefined : <p>Nothing on.</p>}
          actions={day === today() ? undefined : <Act href={`/day/${day}`}>What happened that day</Act>}>
          {these.map(x => <Row key={x.id} lead={<span className="fu-caldot" data-colour={x.colour} aria-hidden style={{display: 'block'}} />} title={x.title}
            meta={[hours(x, day), x.place, x.calendar_name].filter(Boolean).join(' · ')} current={x.id === picked} onPick={() => setPicked(x.id)} />)}
        </List>}
        {d && <Calendars view={d} reload={res.reload} add={<Act icon="add" onPress={add}>Add a calendar</Act>} />}
        <DialogContainer onDismiss={done}>
          {form ? <EventForm key={opened} was={form.own} day={day} close={done} onDone={res.reload} />
            : adding ? <AddCalendar key={opened} close={done} onDone={res.reload} /> : null}
        </DialogContainer>
      </PlacePage>
    </div>
  );
}

