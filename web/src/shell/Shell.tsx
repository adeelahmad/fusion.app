// The frame around every page: on a computer the rail down the left (the places, then the assistant, alerts, the space
// and Settings), a slim row on top (search, and what Fusion is doing) and the place's sections beside the page; on a
// phone the places as tabs at the bottom and the sections as a row of chips.
import {useEffect, useRef, useState} from 'react';
import {ActionMenu} from '@react-spectrum/s2/ActionMenu';
import {MenuItem} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import Contrast from '@react-spectrum/s2/icons/Contrast';
import LockIcon from '@react-spectrum/s2/icons/Lock';
import {post} from '../api';
import {ASSISTANT_KEY, toggleAssistant, useDock} from '../assistant/dock';
import {CollectionsButton, CollectionsSidebar} from '../components/CollectionsSidebar';
import {CostsButton} from '../components/CostsSettings';
import {JobsButton} from '../components/BackgroundJobs';
import {MonitorMeter} from '../components/MonitorMeter';
import {NamespaceSwitcher} from '../components/NamespaceSwitcher';
import {PauseControl} from '../components/Pause';
import {NotificationBell} from '../notify/NotificationBell';
import {NoteTree} from '../notes/Tree';
import {navigate} from '../router';
import {SearchBox} from '../search/SearchBox';
import {openSpotlight} from '../spotlight/Spotlight';
import {FusionMark} from '../ui/FusionMark';
import {Line, LineIcon} from './icons';
import {useCounts} from './counts';
import {RailButton} from './RailButton';
import {PLACES, Place, PlaceSection} from './places';
import './shell.css';

/** Whether a media query matches now (and follows it). */
export function useMedia(query: string) {
  let [on, setOn] = useState(() => window.matchMedia?.(query).matches ?? false);
  useEffect(() => {
    let mq = window.matchMedia?.(query);
    if (!mq) {
      return;
    }
    let change = () => setOn(mq.matches);
    change();
    mq.addEventListener('change', change);
    return () => mq.removeEventListener('change', change);
  }, [query]);
  return on;
}

export const PHONE = '(max-width: 760px)';
export const ROOMY = '(min-width: 1081px)';

/** A link the app follows itself (a click with a key held still opens a new tab). */
export function go(e: React.MouseEvent, href: string) {
  if (e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) {
    e.preventDefault();
    navigate(href);
  }
}

function RailLink({place, current}: {place: Place; current: boolean}) {
  return (
    <a href={place.href} className="fu-railitem" aria-current={current ? 'page' : undefined} onClick={e => go(e, place.href)}>
      <Line name={place.icon} /><span>{place.label}</span>
    </a>
  );
}

const assistantLabel = (pending: number) => `Assistant${pending ? `: ${pending} question${pending === 1 ? '' : 's'} waiting` : ''} (${ASSISTANT_KEY})`;

/** A computer's rail. */
export function Rail({place, all}: {place: Place | null; all?: boolean}) {
  let {pending} = useDock();
  let settings = PLACES[PLACES.length - 1];
  return (
    <div className="fu-rail">
      <nav aria-label="Main" className="fu-railgroup">
        {PLACES.slice(0, -1).map(p => <RailLink key={p.id} place={p} current={place?.id === p.id} />)}
        <a href="/more" className="fu-railitem" aria-label="All features" aria-current={all ? 'page' : undefined} onClick={e => go(e, '/more')}>
          <Line name="more" /><span>All</span>
        </a>
      </nav>
      <div className="fu-railgroup">
        <RailButton icon={<Line name="assistant" />} label={assistantLabel(pending)} count={pending} onPress={toggleAssistant}>Assistant</RailButton>
        <CollectionsButton />
        <NotificationBell rail />
        <NamespaceSwitcher rail />
        <RailLink place={settings} current={place?.id === 'settings'} />
      </div>
    </div>
  );
}

/** What a phone's tabs show; the other places are under More. */
const TABS = ['home', 'library', 'capture', 'people'];

export function Tabs({place, pathname}: {place: Place | null; pathname: string}) {
  let more = pathname === '/more' || (!!place && !TABS.includes(place.id));
  let tab = (href: string, label: string, icon: LineIcon, current: boolean) => (
    <a key={href} href={href} className="fu-railitem" aria-current={current ? 'page' : undefined} onClick={e => go(e, href)}>
      <Line name={icon} /><span>{label}</span>
    </a>
  );
  return (
    <nav aria-label="Main" className="fu-tabbar">
      {TABS.map(id => PLACES.find(p => p.id === id)!).map(p => tab(p.href, p.label, p.icon, place?.id === p.id))}
      {tab('/more', 'More', 'more', more)}
    </nav>
  );
}

function AccountMenu({onAppearance, version}: {onAppearance: () => void; version?: string}) {
  return (
    <ActionMenu isQuiet aria-label="Appearance and account" align="end" onAction={key => {
      if (key === 'signout') {
        post('/api/logout').finally(() => window.location.assign('/'));
      } else if (key === 'look') {
        onAppearance();
      }
    }}>
      <MenuItem id="look" textValue="Appearance"><Contrast /><Text>Appearance…</Text><Text slot="description">Light or dark, accent colour, text size</Text></MenuItem>
      <MenuItem id="signout" textValue="Sign out"><LockIcon /><Text>Sign out of this browser</Text>
        {version ? <Text slot="description">{`Fusion ${version}`}</Text> : null}</MenuItem>
    </ActionMenu>
  );
}

/** The row on top: on a computer the search box and what Fusion is doing; on a phone the space, alerts and the assistant. */
export function TopRow({phone, search, current, onAppearance, version, sections, onSections}: {
  phone: boolean; search: boolean; current: string; onAppearance: () => void; version?: string;
  /** Whether the sections beside the page show; undefined when this page has none to show. */
  sections?: boolean; onSections: () => void;
}) {
  let {pending} = useDock();
  if (phone) {
    return (
      <header className="fu-top" data-phone>
        <a href="/" className="fu-brand" aria-label="Fusion: home" onClick={e => go(e, '/')}><FusionMark size={30} /></a>
        <NamespaceSwitcher />
        <div className="fu-topend">
          {/* (the search box under this row has its own button for it) */}
          {!search && <button type="button" className="fu-iconbtn" aria-label="Find anything" onClick={() => openSpotlight()}><Line name="search" /></button>}
          <JobsButton />
          <CostsButton />
          <NotificationBell />
          <button type="button" className="fu-iconbtn" aria-label={assistantLabel(pending)} onClick={toggleAssistant}>
            <span className="fu-railicon"><Line name="assistant" />{pending > 0 && <span className="fu-railcount" data-n={pending} aria-hidden />}</span>
          </button>
          <AccountMenu onAppearance={onAppearance} version={version} />
        </div>
      </header>
    );
  }
  return (
    <header className="fu-top">
      {sections !== undefined && (
        <button type="button" className="fu-iconbtn fu-sidebtn" aria-label={sections ? 'Hide the sections' : 'Show the sections beside the page'} aria-expanded={sections}
          title={`${sections ? 'Hide' : 'Show'} the sections (${/Mac|iPhone|iPad/.test(navigator.platform) ? '⌘⇧D' : 'Ctrl+Shift+D'})`} onClick={onSections}>
          <svg viewBox="0 0 20 20" width="20" height="20" aria-hidden>
            <rect x="2.5" y="3.5" width="15" height="13" rx="2.5" fill="none" stroke="currentColor" strokeWidth="1.6" />
            <path d="M7.5 3.5v13" stroke="currentColor" strokeWidth="1.6" />
            {sections && <path d="M3.5 4.5h3v11h-3z" fill="currentColor" opacity=".35" />}
          </svg>
        </button>
      )}
      {search && sections === undefined && <a href="/" className="fu-brand" aria-label="Fusion: home" onClick={e => go(e, '/')}><FusionMark size={34} /><b>Fusion</b></a>}
      {search && <SearchBox />}
      <div className="fu-topend">
        <PauseControl />
        <MonitorMeter current={current} />
        <JobsButton />
        <CostsButton />
        <AccountMenu onAppearance={onAppearance} version={version} />
      </div>
    </header>
  );
}

/** A place's sections: a column beside the page, or a row of chips over it (a phone, a narrow window, or the column hidden). */
export function Sections({place, section, column}: {place: Place; section: PlaceSection | null; column: boolean}) {
  let row = useRef<HTMLElement>(null);
  let counts = useCounts(place.id, section?.href || '');
  // the chip of the open section comes into view (the row scrolls sideways)
  useEffect(() => {
    let nav = row.current;
    let on = nav?.querySelector<HTMLElement>('[aria-current]');
    if (nav && on && !column) {
      nav.scrollLeft = on.offsetLeft - (nav.clientWidth - on.offsetWidth) / 2;
    }
  }, [section, column]);
  let link = (s: PlaceSection) => (
    <a key={s.href} href={s.href} className="fu-seclink" aria-current={s === section ? 'page' : undefined} title={s.about} onClick={e => go(e, s.href)}>
      <span>{s.label}</span>
      {column && !!counts[s.href] && <span className="fu-count">{typeof counts[s.href] === 'number' ? counts[s.href].toLocaleString() : counts[s.href]}</span>}
    </a>
  );
  if (!column) {
    return (
      <nav aria-label={`${place.label} sections`} className="fu-secchips" ref={row}>
        {place.groups.flatMap(g => g.sections).map(link)}
      </nav>
    );
  }
  return (
    <div className="fu-secnav">
      <nav aria-label={`${place.label} sections`} ref={row}>
        <p className="fu-secplace">{place.label}</p>
        {place.groups.map((g, i) => (
          <div key={i} className="fu-secgroup" role={g.label ? 'group' : undefined} aria-label={g.label}>
            {g.label && <p className="fu-seclabel" aria-hidden>{g.label}</p>}
            {g.sections.map(link)}
          </div>
        ))}
      </nav>
      {place.id === 'library' && <CollectionsSidebar embedded />}
      {place.id === 'notes' && <NoteTree />}
    </div>
  );
}
