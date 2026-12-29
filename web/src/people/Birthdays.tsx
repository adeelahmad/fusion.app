// /birthdays - Birthdays, and other days of people worth remembering: whose is next, how old they'll be, a note, and a
// reminder in time (ADR-193). What a document says of one is asked, never assumed. A line of it is on Home, and a part of
// it on each person's page.
import {useEffect, useId, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {del, post, put, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {MentionArea} from '../mention/MentionArea';
import {Linked} from '../mention/Linked';
import {Said, unlinked} from '../mention/Said';
import {Act, CardHead, Facts, List, PlacePage, Row, State, usePicked} from '../place/parts';
import {setParams, useLocation} from '../router';
import {go} from '../shell/Shell';
import {Btn} from '../ui/fusion';
import {away, called, dayIn, MaybeDate, MONTHS, PersonDate, readDay, turns, useDates, whoseIs} from './dates';
import {Disc} from './Disc';
import {oops, told} from './paperwork';
import '../review/review.css';
import './catchup.css';
import './papers.css';

const BEFORE: [number, string][] = [[0, 'On the day'], [1, 'The day before, and on the day'], [3, '3 days before, and on the day'], [7, 'A week before, and on the day'], [14, '2 weeks before, and on the day'], [30, 'A month before, and on the day'], [-1, 'Don’t remind me']];
const personHref = (name: string) => `/people/${encodeURIComponent(name)}`;

// (what's typed is kept here, above the Dialog: S2 draws a dialog's children once for each of its parts, so a component
// with state inside it would have one for the fields and another for the buttons)
/** Writes one down, or changes one. A year can be left out; a new name makes a new person. */
export function DateForm({date: was, person, onDone}: {date?: PersonDate; person?: string; onDone?: (d: PersonDate) => void}) {
  let voices = useApi<{voices: {name: string; auto: number}[]}>('/api/voices');
  let id = useId();
  let [who, setWho] = useState(was?.person || person || '');
  let [kind, setKind] = useState<PersonDate['kind']>(was?.kind || 'birthday');
  let [name, setName] = useState(was?.name || '');
  let [day, setDay] = useState(was ? String(was.day) : '');
  let [month, setMonth] = useState(was ? String(was.month) : '');
  let [year, setYear] = useState(was?.year ? String(was.year) : '');
  let [remind, setRemind] = useState(was?.remind ?? 7);
  let [note, setNote] = useState(was?.note || '');
  let [busy, setBusy] = useState(false);
  let ready = !!who.trim() && !!day && !!month && (!year || /^\d{4}$/.test(year)) && (kind !== 'other' || !!name.trim());
  let save = async (close: () => void) => {
    if (!ready || busy) {
      return;
    }
    setBusy(true);
    let two = (n: string) => n.padStart(2, '0');
    try {
      let b = {person: who.trim(), kind, name: kind === 'other' ? name.trim() : '', date: `${year || '-'}-${two(month)}-${two(day)}`, note, remind};
      let d = was ? await put<PersonDate>(`/api/dates/${was.id}`, b) : await post<PersonDate>('/api/dates', b);
      told(was ? 'Saved.' : `${called(d)} is written down.`, was ? undefined : () => del(`/api/dates/${d.id}`));
      onDone?.(d);
      close();
    } catch (e) {
      oops(e);
      setBusy(false);
    }
  };
  let before = BEFORE.some(([n]) => n === remind) ? BEFORE : [...BEFORE, [remind, `${remind} days before, and on the day`] as [number, string]];
  return (
    <Dialog size="M">{({close}) => (
      <>
        <Heading slot="title">{was ? `Change ${called(was)}` : 'Add a birthday'}</Heading>
        <Content>
          <form className="fu-paperform" onSubmit={e => {
            e.preventDefault();
            void save(close);
          }}>
            <label>Who<input value={who} autoFocus={!who} list={`${id}p`} autoComplete="off" placeholder="Someone you know, or a new name" onChange={e => setWho(e.target.value)} /></label>
            <datalist id={`${id}p`}>{(voices.data?.voices || []).filter(v => !v.auto).map(v => <option key={v.name} value={v.name} />)}</datalist>
            <div className="fu-paperday">
              <label>Day<select value={day} autoFocus={!!who && !was} onChange={e => setDay(e.target.value)}><option value="" />{Array.from({length: 31}, (_, i) => <option key={i}>{i + 1}</option>)}</select></label>
              <label>Month<select value={month} onChange={e => setMonth(e.target.value)}><option value="" />{MONTHS.map((m, i) => <option key={m} value={i + 1}>{m}</option>)}</select></label>
              <label>Year, if you know it<input value={year} inputMode="numeric" maxLength={4} autoComplete="off" onChange={e => setYear(e.target.value.trim())} /></label>
            </div>
            <div className="fu-paperpair">
              <label>What it is<select value={kind} onChange={e => setKind(e.target.value as PersonDate['kind'])}><option value="birthday">Birthday</option><option value="anniversary">Anniversary</option><option value="other">Something else</option></select></label>
              <label>Remind me<select value={remind} onChange={e => setRemind(Number(e.target.value))}>{before.map(([n, l]) => <option key={n} value={n}>{l}</option>)}</select></label>
            </div>
            {kind === 'other' && <label>What it’s called<input value={name} maxLength={80} placeholder="First day at school" onChange={e => setName(e.target.value)} /></label>}
            <MentionArea label="Note" value={note} onChange={setNote} description="What they’d like, what you gave. Type @ to link a person, a file or anything else." />
            <button type="submit" hidden />
          </form>
        </Content>
        <ButtonGroup>
          <Button variant="secondary" onPress={close}>Cancel</Button>
          <Button variant="accent" isPending={busy} isDisabled={!ready} onPress={() => save(close)}>{was ? 'Save' : 'Add'}</Button>
        </ButtonGroup>
      </>
    )}</Dialog>
  );
}

async function remove(d: PersonDate) {
  await del(`/api/dates/${d.id}`);
  told(`${called(d)} is removed.`, () => post('/api/dates', {person: d.person, kind: d.kind, name: d.name, date: d.date, note: d.note || '', remind: d.remind}));
}

/** Birthdays that documents say: yes or no, once each. */
function Maybes({all}: {all: MaybeDate[]}) {
  if (!all.length) {
    return null;
  }
  return (
    <section className="fu-waitcard fu-asks" aria-label="Is this right?">
      <div className="fu-placelisthead"><h2>Is this right?</h2></div>
      <ul>{all.slice(0, 4).map(m => {
        let day = dayIn(readDay(m.date));
        return (
          <li className="fu-ask fu-askplain" key={`${m.person}-${m.date}`}>
            <div className="fu-askbody"><h3>{`Is ${whoseIs(m.person)} birthday ${day}?`}</h3><p>Their <a href={`/resource/${m.from.ref}`} onClick={e => go(e, `/resource/${m.from.ref}`)}>{m.from.title}</a> says so.</p></div>
            <div className="fu-askacts">
              <Btn primary label={`Yes: ${whoseIs(m.person)} birthday is ${day}`} onPress={() => void post<PersonDate>('/api/dates', {person: m.person, date: m.date, read: true}).then(d => told(`${called(d)} is written down.`, () => del(`/api/dates/${d.id}`)), oops)}>Yes</Btn>
              <Btn label={`No: ${whoseIs(m.person)} birthday isn’t ${day}`} onPress={() => void post('/api/dates/no', {person: m.person, date: m.date}).then(() => told('You won’t be asked that again.'), oops)}>No</Btn>
            </div>
          </li>
        );
      })}</ul>
    </section>
  );
}

function DateCard({d, onGone}: {d: PersonDate; onGone: () => void}) {
  let [editing, setEditing] = useState(false);
  let href = personHref(d.person);
  return (
    <div className="fu-papercard">
      <CardHead type={d.title} title={called(d)} meta={[away(d.in_days), turns(d)].filter(Boolean).join(', ')}>
        <Act main icon="tune" onPress={() => setEditing(true)}>Change</Act>
        <Act icon="people" href={href}>{`Open ${d.person}`}</Act>
        <Act icon="close" onPress={() => void remove(d).then(onGone, oops)}>Remove</Act>
      </CardHead>
      <Facts rows={[['Day', dayIn(d)], ['Reminder', BEFORE.find(([n]) => n === d.remind)?.[1] || `${d.remind} days before, and on the day`]]} />
      {d.note && <p className="fu-papernote"><Said text={d.note} /></p>}
      <Linked of={d.ref} />
      <DialogContainer onDismiss={() => setEditing(false)}>{editing && <DateForm date={d} />}</DialogContainer>
    </div>
  );
}

function Rows({title, rows, picked}: {title: string; rows: PersonDate[]; picked: ReturnType<typeof usePicked<PersonDate>>}) {
  return rows.length ? (
    <List title={title} note={rows.length}>{rows.map(d => (
      <Row key={d.id} lead={<Disc name={d.person} />} title={d.person} meta={[d.kind === 'birthday' ? '' : d.title, dayIn(d), turns(d), d.note ? unlinked(d.note).split('\n')[0] : ''].filter(Boolean).join(' · ')}
        end={<State tone={(d.in_days ?? 99) <= 7 ? 'wait' : 'off'}>{away(d.in_days)}</State>} current={picked.is(d)} onPick={() => picked.pick(d)} />
    ))}</List>
  ) : null;
}

/** `open`: the one an @ link or a reminder points to. */
export default function Birthdays({open}: {open?: string}) {
  let {params} = useLocation();
  let res = useDates({});
  let [q, setQ] = useState('');
  let [adding, setAdding] = useState(params.get('add') != null);
  let all = res.data?.items || [];
  let has = q.trim().toLowerCase();
  let items = all.filter(d => !has || `${d.person} ${d.title} ${d.note || ''}`.toLowerCase().includes(has));
  let picked = usePicked(items, d => String(d.id));
  let there = !!res.data;
  useEffect(() => {
    let d = open && all.find(x => String(x.id) === open);
    if (d) {
      picked.pick(d);
    }
  }, [open, there]);
  let p = picked.current;
  let soon = (d: PersonDate) => (d.in_days ?? 999) <= 31;
  return (
    <PlacePage title="Birthdays" lead="Whose is next, and a reminder in time. Anniversaries and other days too." about={p ? called(p) : undefined} onClose={picked.clear}
      actions={<Act main icon="add" onPress={() => setAdding(true)}>Add a birthday</Act>} details={p ? <DateCard key={p.id} d={p} onGone={picked.clear} /> : null}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      <Maybes all={res.data?.suggested || []} />
      {all.length > 5 && <SearchField aria-label="Find a birthday" placeholder="Find a birthday" value={q} onChange={setQ} styles={style({width: 'full'})} />}
      {!res.data && !res.error && <Loading label="Reading the birthdays" />}
      {there && open && !all.some(d => String(d.id) === open) && <p className="fu-muted" role="status">That one was removed.</p>}
      {there && !items.length && <List empty={<p>{has ? `Nothing matches “${q.trim()}”.` : 'No birthdays yet. Add the first: Fusion reminds you a week before, and on the day.'}</p>} />}
      <Rows title="Coming up" rows={items.filter(soon)} picked={picked} />
      <Rows title="Later" rows={items.filter(d => !soon(d))} picked={picked} />
      <DialogContainer onDismiss={() => {
        setAdding(false);
        if (params.get('add') != null) {
          setParams({add: null}, {replace: true});
        }
      }}>{adding && <DateForm person={params.get('add') || undefined} />}</DialogContainer>
    </PlacePage>
  );
}

/** On a person's page and card: their birthday and other days, or the way to write one down. */
export function DatesPart({name}: {name: string}) {
  let {data} = useDates({person: name});
  let [form, setForm] = useState<{date?: PersonDate} | null>(null);
  if (!data) {
    return null;
  }
  return (
    <section className="fu-cusmall" aria-label={`${whoseIs(name)} birthday and other days`}>
      <h3>Birthday</h3>
      {data.items.length > 0 && <ul className="fu-ties">{data.items.map(d => (
        <li key={d.id}><span>{d.kind === 'birthday' ? away(d.in_days) : d.title}</span><a href={`/birthdays/${d.id}`} onClick={e => go(e, `/birthdays/${d.id}`)}>{[dayIn(d), turns(d)].filter(Boolean).join(', ')}</a>
          <button type="button" className="fu-link" aria-label={`Change ${called(d)}`} onClick={() => setForm({date: d})}>Change</button></li>
      ))}</ul>}
      {data.suggested.length > 0 && <Maybes all={data.suggested} />}
      <button type="button" className="fu-culink" onClick={() => setForm({})}>{data.items.some(d => d.kind === 'birthday') ? 'Add another day' : 'Add their birthday'}</button>
      <DialogContainer onDismiss={() => setForm(null)}>{form && <DateForm date={form.date} person={name} />}</DialogContainer>
    </section>
  );
}
