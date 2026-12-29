// The day page (ADR-099): one day of everything, put together by date. The recordings made that day and the files
// from it (each with its home), the people heard, what was filed in a home and the notes written. It's a view over
// what's already there: it stores nothing. Back and Next jump to the nearest day with something in it.

import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {MentionedIn} from '../mention/Said';
import {qs, useApi} from '../api';
import {duration, plural} from '../format';
import {navigate} from '../router';
import {useEvents} from '../events';
import {Empty, ErrorNote, Page, PageHeader} from '../components/Page';
import './homes.css';

interface Item {
  target: string;
  name: string | null;
  detail: string | null;
  href: string;
  t: number | null;
  home?: {id: number; name: string; kind?: string} | null;
  duration?: number | null;
  mentions?: number;
  recordings?: number;
  by?: string;
  text?: string;
  at?: number | null;
}

interface Day {
  from: number;
  to: number;
  counts: Record<string, number>;
  recordings: Item[];
  files: Item[];
  people: Item[];
  filed: Item[];
  notes: Item[];
  prev: number | null;
  next: number | null;
}

const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});
const muted = style({font: 'body-sm', color: 'neutral-subdued'});
const plain = style({listStyleType: 'none', padding: 0, margin: 0});
const section = style({display: 'flex', flexDirection: 'column', gap: 8});
const line = style({display: 'flex', gap: 8, alignItems: 'baseline', flexWrap: 'wrap', paddingY: 4});

/** A day as YYYY-MM-DD in this browser's time zone. */
function ymd(d: Date) {
  let p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

/** The day's start and end in this browser's time zone (a day can be 23 or 25 hours long). */
function span(day: string): [number, number] {
  let [y, m, d] = day.split('-').map(Number);
  let a = new Date(y, m - 1, d);
  let b = new Date(y, m - 1, d + 1);
  return [a.getTime() / 1000, b.getTime() / 1000];
}

const hm = new Intl.DateTimeFormat(undefined, {hour: 'numeric', minute: '2-digit'});
const long = new Intl.DateTimeFormat(undefined, {weekday: 'long', day: 'numeric', month: 'long', year: 'numeric'});

function Link({href, children}: {href: string; children: React.ReactNode}) {
  return (
    <a href={href} onClick={e => {
      if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
        e.preventDefault();
        navigate(href);
      }
    }}>{children}</a>
  );
}

function When({t}: {t: number | null}) {
  return <span className={muted} style={{minWidth: 64, display: 'inline-block'}}>{t ? hm.format(new Date(t * 1000)) : ''}</span>;
}

function HomeChip({home}: {home?: Item['home']}) {
  return home ? <a className="fu-chip" href={`/homes/${home.id}`} onClick={e => { e.preventDefault(); navigate(`/homes/${home.id}`); }}>{home.name}</a> : null;
}

function Section({title, items, render}: {title: string; items: Item[]; render: (x: Item, n: number) => React.ReactNode}) {
  if (!items.length) {
    return null;
  }
  return (
    <section className={section}>
      <h2 className={style({font: 'title', margin: 0})}>{`${title} (${items.length})`}</h2>
      <ul className={plain}>{items.map(render)}</ul>
    </section>
  );
}

export default function DayPage({date}: {date?: string}) {
  let today = ymd(new Date());
  let day = date && /^\d{4}-\d{2}-\d{2}$/.test(date) ? date : today;
  let [from, to] = span(day);
  let res = useApi<Day>(`/api/day${qs({from, to})}`);
  useEvents(ev => {
    if (ev?.type === 'homes') {
      res.reload();
    }
  });
  let [picked, setPicked] = useState(day);
  useEffect(() => setPicked(day), [day]);
  let open = (d: string) => navigate(d === today ? '/day' : `/day/${d}`);
  let d = res.data;
  let nothing = d && Object.values(d.counts).every(n => !n);
  let [y, m, dd] = day.split('-').map(Number);
  return (
    <Page width="reading">
      <PageHeader
        title={long.format(new Date(y, m - 1, dd))}
        description="Everything from this day: what was recorded, the files from it, who was heard and what was filed."
        actions={
          <div className={row}>
            <Button variant="secondary" isDisabled={!d?.prev} onPress={() => d?.prev && open(ymd(new Date(d.prev * 1000)))}>Back</Button>
            <input type="date" aria-label="Day" value={picked} max={today}
              onChange={e => setPicked(e.target.value)}
              onKeyDown={e => { if (e.key === 'Enter' && picked) open(picked); }}
              onBlur={() => picked && picked !== day && open(picked)}
              style={{font: 'inherit', padding: '4px 8px', borderRadius: 8, border: '1px solid var(--fu-line, #8884)', background: 'transparent', color: 'inherit'}} />
            <Button variant="secondary" isDisabled={!d?.next} onPress={() => d?.next && open(ymd(new Date(d.next * 1000)))}>Next</Button>
            {day !== today && <ActionButton onPress={() => open(today)}>Today</ActionButton>}
          </div>
        } />
      <ErrorNote error={res.error} onRetry={res.reload} />
      <MentionedIn of={`day:${day}`} />
      {nothing && (
        <Empty title="Nothing from this day">
          {d?.prev || d?.next ? 'Back and Next go to the nearest day with recordings or files.' : 'Recordings and files show up here on the day they were made.'}
        </Empty>
      )}
      {d && !nothing && (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 24})}>
          <p className={muted}>{[
            d.counts.recordings && plural(d.counts.recordings, 'recording'),
            d.counts.files && plural(d.counts.files, 'file'),
            d.counts.people && plural(d.counts.people, 'person', 'people') + ' heard',
            d.counts.filed && plural(d.counts.filed, 'thing') + ' filed',
            d.counts.notes && plural(d.counts.notes, 'note')
          ].filter(Boolean).join(' · ')}</p>
          <Section title="Recordings" items={d.recordings} render={x => (
            <li key={x.target} className={line}>
              <When t={x.t} />
              <Link href={x.href}>{x.name || x.target}</Link>
              <span className={muted}>{[x.detail, x.duration ? duration(x.duration) : ''].filter(Boolean).join(' · ')}</span>
              <HomeChip home={x.home} />
            </li>
          )} />
          <Section title="Files" items={d.files} render={x => (
            <li key={x.target} className={line}>
              <When t={x.t} />
              <Link href={x.href}>{x.name || x.target}</Link>
              <span className={muted}>{x.detail}</span>
              <HomeChip home={x.home} />
            </li>
          )} />
          <Section title="People heard" items={d.people} render={x => (
            <li key={x.target} className={line}>
              <Link href={x.href}>{x.name || x.target}</Link>
              <span className={muted}>{`${plural(x.mentions || 0, 'mention')} in ${plural(x.recordings || 0, 'recording')}`}</span>
              <HomeChip home={x.home} />
            </li>
          )} />
          <Section title="Filed in a home" items={d.filed} render={x => (
            <li key={x.target} className={line}>
              <When t={x.t} />
              <span className="fu-chip">{x.detail}</span>
              <Link href={x.href}>{x.name || x.target}</Link>
              <span className={muted}>into</span>
              <HomeChip home={x.home} />
            </li>
          )} />
          <Section title="Notes" items={d.notes} render={(x, n) => (
            <li key={`${x.target}-${n}`} className={line}>
              <When t={x.t} />
              <span>{x.text}</span>
              <span className={muted}>on <Link href={x.href}>{x.name || x.target}</Link></span>
            </li>
          )} />
        </div>
      )}
    </Page>
  );
}
