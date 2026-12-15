// The app shell: sign-in, the header (the app's places as tabs, pause, settings, appearance), the routes and the
// player bar. One scrolling page: the header sticks to the top, the player to the bottom.
import {createContext, lazy, ReactNode, Suspense, useCallback, useContext, useEffect, useRef, useState} from 'react';
import {Provider} from '@react-spectrum/s2/Provider';
import {PausedBanner, PauseControl} from './components/Pause';
import {UsageConsent} from './components/UsageStats';
import {Text} from '@react-spectrum/s2/Text';
import {ToastContainer} from '@react-spectrum/s2/Toast';
import {ActionMenu} from '@react-spectrum/s2/ActionMenu';
import {Header, Heading, Menu, MenuItem, MenuSection, MenuTrigger} from '@react-spectrum/s2/Menu';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import ChevronDown from '@react-spectrum/s2/icons/ChevronDown';
import MenuIcon from '@react-spectrum/s2/icons/MenuHamburger';
import SearchIcon from '@react-spectrum/s2/icons/Search';
import CollectionIcon from '@react-spectrum/s2/icons/Collection';
import UserGroup from '@react-spectrum/s2/icons/UserGroup';
import UserAvatar from '@react-spectrum/s2/icons/UserAvatar';
import TagIcon from '@react-spectrum/s2/icons/Tag';
import PreferIcon from '@react-spectrum/s2/icons/ThumbUp';
import SocialNetwork from '@react-spectrum/s2/icons/SocialNetwork';
import ChatIcon from '@react-spectrum/s2/icons/Chat';
import ChartBarVert from '@react-spectrum/s2/icons/ChartBarVert';
import FolderClock from '@react-spectrum/s2/icons/FolderClock';
import InboxIcon from '@react-spectrum/s2/icons/Email';
import CloudIcon from '@react-spectrum/s2/icons/Cloud';
import NodesIcon from '@react-spectrum/s2/icons/DeviceDesktop';
import SettingsIcon from '@react-spectrum/s2/icons/Settings';
import BugIcon from '@react-spectrum/s2/icons/Bug';
import MonitorIcon from '@react-spectrum/s2/icons/ChartTrend';
import Contrast from '@react-spectrum/s2/icons/Contrast';
import LockIcon from '@react-spectrum/s2/icons/Lock';
import DuplicateIcon from '@react-spectrum/s2/icons/Duplicate';
import SandboxesIcon from '@react-spectrum/s2/icons/Layers';
import FunctionsIcon from '@react-spectrum/s2/icons/Code';
import MarketplaceIcon from '@react-spectrum/s2/icons/Apps';
import FlowsIcon from '@react-spectrum/s2/icons/Prototyping';
import DataIcon from '@react-spectrum/s2/icons/Data';
import FilesIcon from '@react-spectrum/s2/icons/FileText';
import HomesIcon from '@react-spectrum/s2/icons/Home';
import KindsIcon from '@react-spectrum/s2/icons/Shapes';
import DayIcon from '@react-spectrum/s2/icons/Calendar';
import ApprovalsIcon from '@react-spectrum/s2/icons/CheckmarkCircle';
import CompareIcon from '@react-spectrum/s2/icons/Compare';
import BenchIcon from '@react-spectrum/s2/icons/Target';
import ScenesIcon from '@react-spectrum/s2/icons/Video';
import MakeDataIcon from '@react-spectrum/s2/icons/AddContent';
import PlaygroundIcon from '@react-spectrum/s2/icons/Chat';
import TopicsIcon from '@react-spectrum/s2/icons/MagicWand';
import LearningIcon from '@react-spectrum/s2/icons/DataRefresh';
import RankIcon from '@react-spectrum/s2/icons/ListBulleted';
import {get, post, whenSignedOut, Info} from './api';
import {match, navigate, useHref, useLocation} from './router';
import {useSettingsShortcut} from './shortcuts';
import {ThemeProvider, useTheme} from './theme';
import {AppearanceDialog, AttentionLegend} from './components/Appearance';
import {CollectionsSidebar} from './components/CollectionsSidebar';
import {NamespaceSwitcher} from './components/NamespaceSwitcher';
import {NotificationBell} from './notify/NotificationBell';
import {JobsButton} from './components/BackgroundJobs';
import {MonitorMeter} from './components/MonitorMeter';
import {AssistantDock} from './assistant/AssistantDock';
import {CostsButton} from './components/CostsSettings';
import {usePopups} from './notify/notes';
import {MiniPlayer, PlayerProvider} from './player';
import {Loading} from './components/Page';
import {FindAnything} from './components/FindAnything';
import {LoginPage} from './pages/LoginPage';
import {FusionMark, FusionStartup} from './ui/FusionMark';
import {keep, kept} from './kept';

declare module '@react-spectrum/s2/Provider' {
  interface RouterConfig {
    routerOptions: {replace?: boolean};
  }
}

const SearchPage = lazy(() => import('./pages/SearchPage'));
const FilePage = lazy(() => import('./pages/FilePage'));
const ReadPage = lazy(() => import('./pages/ReadPage'));
const CollectionsPage = lazy(() => import('./pages/CollectionsPage'));
const HomesPage = lazy(() => import('./pages/HomesPage'));
const KindsPage = lazy(() => import('./pages/KindsPage'));
const DayPage = lazy(() => import('./pages/DayPage'));
const CollectionPage = lazy(() => import('./pages/CollectionPage'));
const PeoplePage = lazy(() => import('./pages/PeoplePage'));
const FacesPage = lazy(() => import('./pages/FacesPage'));
const SamePage = lazy(() => import('./pages/SamePage'));
const BenchPage = lazy(() => import('./pages/BenchPage'));
const LearningPage = lazy(() => import('./pages/LearningPage'));
const PreferPage = lazy(() => import('./pages/PreferPage'));
const RankPage = lazy(() => import('./pages/RankPage'));
const MakeDataPage = lazy(() => import('./pages/MakeDataPage'));
const PlaygroundPage = lazy(() => import('./pages/PlaygroundPage'));
const TagsPage = lazy(() => import('./resources/Tags').then(m => ({default: m.TagsPage})));
const ApprovalsPage = lazy(() => import('./pages/ApprovalsPage'));
const InboxPage = lazy(() => import('./pages/InboxPage'));
const PersonPage = lazy(() => import('./pages/PersonPage'));
const GraphPage = lazy(() => import('./pages/GraphPage'));
const NodePage = lazy(() => import('./pages/NodePage'));
const NotesRoute = lazy(() => import('./pages/NotesRoute'));
const AskPage = lazy(() => import('./pages/AskPage'));
const DashboardPage = lazy(() => import('./pages/DashboardPage'));
const WatchPage = lazy(() => import('./pages/WatchPage'));
const SettingsPage = lazy(() => import('./pages/SettingsPage'));
const MusicPage = lazy(() => import('./pages/MusicPage'));
const NotificationsPage = lazy(() => import('./notify/NotificationsPage'));
const PluginsPage = lazy(() => import('./plugins/PluginsPage'));
const BackupsPage = lazy(() => import('./pages/BackupsPage'));
const DuplicatesPage = lazy(() => import('./pages/DuplicatesPage'));
const ScenesPage = lazy(() => import('./pages/ScenesPage'));
const SystemPage = lazy(() => import('./pages/SystemPage'));
const MonitorPage = lazy(() => import('./pages/MonitorPage'));
const StoragePage = lazy(() => import('./pages/StoragePage'));
const SandboxesPage = lazy(() => import('./pages/SandboxesPage'));
const FunctionsPage = lazy(() => import('./pages/FunctionsPage'));
const MarketplacePage = lazy(() => import('./market/MarketplacePage'));
const NodesPage = lazy(() => import('./pages/NodesPage'));
const FlowsPage = lazy(() => import('./pages/FlowsPage'));
const WorkflowPage = lazy(() => import('./pages/WorkflowPage'));
const FlowEditorPage = lazy(() => import('./pages/FlowEditorPage'));
const FlowRunPage = lazy(() => import('./pages/FlowRunPage'));
const DatasetsPage = lazy(() => import('./pages/DatasetsPage'));
const TopicPage = lazy(() => import('./pages/TopicPage'));
const TopicRunPage = lazy(() => import('./pages/TopicRunPage'));
const ResourcePage = lazy(() => import('./pages/ResourcePage'));
const ResourcesPage = lazy(() => import('./pages/ResourcesPage'));

interface AppInfo {
  info: Info | null;
  refresh: () => void;
}
const InfoContext = createContext<AppInfo>({info: null, refresh: () => {}});
export function useInfo() {
  return useContext(InfoContext);
}

export function App() {
  useSettingsShortcut();
  return (
    <ThemeProvider>
      {scheme => (
        <Provider locale="en-US" colorScheme={scheme} router={{navigate: (href, opts) => navigate(href, opts), useHref}}>
          <PlayerProvider>
            <Gate />
          </PlayerProvider>
          <ToastContainer placement="bottom end" />
        </Provider>
      )}
    </ThemeProvider>
  );
}

function Gate() {
  let [state, setState] = useState<'checking' | 'in' | 'out'>('checking');
  let [info, setInfo] = useState<Info | null>(null);
  let [bad, setBad] = useState('');

  let check = async () => {
    try {
      setInfo(await get<Info>('/api/info'));
      setState('in');
    } catch (e: any) {
      setState(e?.status === 401 ? 'out' : 'in');
      if (e?.status !== 401) {
        setBad(e?.message || '');
      }
    }
  };

  useEffect(() => {
    whenSignedOut(() => setState('out'));
    let params = new URLSearchParams(window.location.search);
    let token = params.get('token');
    (async () => {
      if (token) {
        params.delete('token');
        let rest = params.toString();
        window.history.replaceState(null, '', window.location.pathname + (rest ? '?' + rest : ''));
        try {
          await post('/api/login', {token});
        } catch {
          setBad('That sign-in link has an old or wrong token.');
        }
      }
      await check();
    })();
  }, []);

  if (state === 'checking') {
    return <FusionStartup />;
  }
  if (state === 'out') {
    return <LoginPage note={bad} onSignedIn={() => check()} />;
  }
  let embedded = match('/embed/:id', window.location.pathname);
  return (
    <InfoContext.Provider value={{info, refresh: check}}>
      {embedded ? (
        <Suspense fallback={<Loading />}><ReadPage id={Number(embedded.id)} embed /></Suspense>
      ) : <Shell />}
    </InfoContext.Provider>
  );
}

/** The app's places, in a few groups so the header never crowds (Dashboard alone, the rest as menus). */
interface Place {href: string; label: string; icon: typeof SearchIcon}
const NAV_GROUPS: {label: string; places: Place[]}[] = [
  {label: 'Find', places: [
    {href: '/search', label: 'Search', icon: SearchIcon},
    {href: '/scenes', label: 'Scene search', icon: ScenesIcon},
    {href: '/ask', label: 'Ask', icon: ChatIcon},
    {href: '/graph', label: 'Graph', icon: SocialNetwork},
    {href: '/tags', label: 'Tags', icon: TagIcon}
  ]},
  {label: 'Library', places: [
    {href: '/homes', label: 'Homes', icon: HomesIcon},
    {href: '/kinds', label: 'Kinds', icon: KindsIcon},
    {href: '/day', label: 'Day', icon: DayIcon},
    {href: '/inbox', label: 'Inbox', icon: InboxIcon},
    {href: '/resources', label: 'Files', icon: FilesIcon},
    {href: '/collections', label: 'Collections', icon: CollectionIcon},
    {href: '/watch', label: 'Watched folders', icon: FolderClock},
    {href: '/duplicates', label: 'Duplicates', icon: DuplicateIcon},
    {href: '/storage', label: 'Storage', icon: CloudIcon}
  ]},
  {label: 'People', places: [
    {href: '/people', label: 'People', icon: UserGroup},
    {href: '/faces', label: 'Faces', icon: UserAvatar},
    {href: '/same', label: 'Same or not?', icon: CompareIcon}
  ]},
  {label: 'Data', places: [
    {href: '/datasets', label: 'Datasets', icon: DataIcon},
    {href: '/datasets/topics', label: 'Topics', icon: TopicsIcon},
    {href: '/make-data', label: 'Make data', icon: MakeDataIcon},
    {href: '/prefer', label: 'Better answer?', icon: PreferIcon},
    {href: '/rank', label: 'Which passage answers?', icon: RankIcon},
    {href: '/learning', label: 'Learning', icon: LearningIcon},
    {href: '/benchmarks', label: 'Benchmarks', icon: BenchIcon},
    {href: '/playground', label: 'Playground', icon: PlaygroundIcon}
  ]},
  {label: 'Workflows', places: [
    {href: '/workflows', label: 'Workflows', icon: FlowsIcon},
    {href: '/marketplace', label: 'Marketplace', icon: MarketplaceIcon},
    {href: '/approvals', label: 'Approvals', icon: ApprovalsIcon},
    {href: '/functions', label: 'Functions', icon: FunctionsIcon},
    {href: '/nodes', label: 'Nodes', icon: NodesIcon},
    {href: '/sandboxes', label: 'Sandboxes', icon: SandboxesIcon},
    {href: '/monitor', label: 'Monitor', icon: MonitorIcon},
    {href: '/system', label: 'System', icon: BugIcon}
  ]}
];
const DASHBOARD: Place = {href: '/', label: 'Dashboard', icon: ChartBarVert};
const SETTINGS: Place = {href: '/settings', label: 'Settings', icon: SettingsIcon};
const NAV: Place[] = [DASHBOARD, ...NAV_GROUPS.flatMap(g => g.places), SETTINGS];

/** The app opens on the Dashboard; an old link to a search on '/' (?q=, f.…) still opens Search. */
function oldSearch(pathname: string) {
  return pathname === '/' && /(^|[?&])(q|f\.[^=]*|sort|page)=/.test(window.location.search);
}

function section(pathname: string) {
  if (pathname === '/dashboard' || (pathname === '/' && !oldSearch(pathname))) {
    return '/';
  }
  if (pathname === '/' || pathname.startsWith('/file/') || pathname === '/search') {
    return '/search';
  }
  let top = '/' + pathname.split('/')[1];
  if (top === '/flows') {
    return '/workflows'; // (the old address of Workflows)
  }
  return NAV.some(n => n.href === top) ? top : null;
}

function go(e: React.MouseEvent, href: string) {
  if (e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) {
    e.preventDefault();
    navigate(href);
  }
}

/** Whether a media query matches now (and follows it). */
function useMedia(query: string) {
  let [on, setOn] = useState(() => window.matchMedia?.(query).matches ?? false);
  useEffect(() => {
    let mq = window.matchMedia?.(query);
    if (!mq) {
      return;
    }
    let change = () => setOn(mq.matches);
    mq.addEventListener('change', change);
    return () => mq.removeEventListener('change', change);
  }, [query]);
  return on;
}

/** Whether the header's tabs no longer fit beside the rest of the bar (then they fold into one Menu). The tabs stay
 * laid out but hidden while folded, so their width can still be measured and they come back once there is room. */
function useCrowded() {
  let ref = useRef<HTMLElement>(null);
  let [crowded, setCrowded] = useState(false);
  useEffect(() => {
    let nav = ref.current;
    if (!nav || typeof ResizeObserver === 'undefined') {
      return;
    }
    let measure = () => setCrowded(nav.scrollWidth > nav.clientWidth + 1);
    let ro = new ResizeObserver(measure);
    ro.observe(nav);
    if (nav.firstElementChild) {
      ro.observe(nav.firstElementChild);
    }
    measure();
    return () => ro.disconnect();
  }, []);
  return [ref, crowded] as const;
}

/** The header: Dashboard and the app's places in a few menus (Find, Library, People, Data, Workflows), and on the
 * right what Fusion is doing (pause), Settings and the account menu (Appearance, sign out). When the tabs don't fit
 * (a narrow window, a long namespace name) they fold into one Menu, so nothing overlaps at any width. */
function TopBar({pathname, onAppearance, side, onSide}: {pathname: string; onAppearance: () => void; side: boolean; onSide: () => void}) {
  let narrow = useMedia('(max-width: 560px)');  // a phone: the bar's buttons without their words (no sideways scroll)
  let {info} = useInfo();
  let current = section(pathname);
  let [navRef, crowded] = useCrowded();
  return (
    <header className="fu-top">
      <button type="button" className="fu-iconbtn fu-sidebtn" aria-label={side ? 'Hide the collections' : 'Show the collections'}
        aria-expanded={side} title={`${side ? 'Hide' : 'Show'} the collections (${/Mac|iPhone|iPad/.test(navigator.platform) ? '⌘⇧D' : 'Ctrl+Shift+D'})`} onClick={onSide}>
        <svg viewBox="0 0 20 20" width="20" height="20" aria-hidden>
          <rect x="2.5" y="3.5" width="15" height="13" rx="2.5" fill="none" stroke="currentColor" strokeWidth="1.6" />
          <path d="M7.5 3.5v13" stroke="currentColor" strokeWidth="1.6" />
          {side && <path d="M3.5 4.5h3v11h-3z" fill="currentColor" opacity=".35" />}
        </svg>
      </button>
      <a href="/" className="fu-brand" aria-label="Fusion: dashboard" onClick={e => go(e, '/')}>
        <FusionMark size={32} />
        <b>Fusion</b>
      </a>
      <NamespaceSwitcher />
      <nav aria-label="Main" className="fu-toptabs" ref={navRef} data-crowded={crowded || undefined} aria-hidden={crowded || undefined}>
        <div className="fu-toptabs-in">
          <a href="/" className="fu-toptab" aria-current={current === '/' ? 'page' : undefined}
            onClick={e => go(e, '/')}>{DASHBOARD.label}</a>
          {NAV_GROUPS.map(g => {
            let here = g.places.find(n => n.href === current);
            return (
              <MenuTrigger key={g.label}>
                <ActionButton isQuiet UNSAFE_className={'fu-toptab fu-tabbtn' + (here ? ' fu-current' : '')}
                  aria-label={here ? `${g.label}: ${here.label}` : g.label}>
                  <Text>{g.label}</Text><ChevronDown />
                </ActionButton>
                <Menu onAction={k => navigate(String(k))}>
                  {g.places.map(n => <MenuItem key={n.href} id={n.href} textValue={n.label}><n.icon /><Text>{n.label}</Text></MenuItem>)}
                </Menu>
              </MenuTrigger>
            );
          })}
        </div>
      </nav>
      <div className="fu-topend">
        <MenuTrigger>
          <ActionButton isQuiet UNSAFE_className={'fu-menubtn' + (crowded ? ' fu-shown' : '')} aria-label="Menu"><MenuIcon />{!narrow && <Text>Menu</Text>}</ActionButton>
          <Menu onAction={k => navigate(String(k))}>
            <MenuSection>
              <MenuItem id={DASHBOARD.href} textValue={DASHBOARD.label}><DASHBOARD.icon /><Text>{DASHBOARD.label}</Text></MenuItem>
            </MenuSection>
            {NAV_GROUPS.map(g => (
              <MenuSection key={g.label}>
                <Header><Heading>{g.label}</Heading></Header>
                {g.places.map(n => <MenuItem key={n.href} id={n.href} textValue={n.label}><n.icon /><Text>{n.label}</Text></MenuItem>)}
              </MenuSection>
            ))}
            <MenuSection>
              <MenuItem id={SETTINGS.href} textValue={SETTINGS.label}><SETTINGS.icon /><Text>{SETTINGS.label}</Text></MenuItem>
            </MenuSection>
          </Menu>
        </MenuTrigger>
        <PauseControl collapsed={narrow} />
        <MonitorMeter current={current} />
        <JobsButton />
        <CostsButton />
        <NotificationBell />
        <a href="/settings" className="fu-iconbtn fu-settingsbtn" aria-label="Settings" title="Settings"
          aria-current={current === '/settings' ? 'page' : undefined} onClick={e => go(e, '/settings')}><SettingsIcon /></a>
        <ActionMenu isQuiet aria-label="Appearance and account" align="end" onAction={key => {
          if (key === 'signout') {
            post('/api/logout').finally(() => window.location.assign('/'));
          } else if (key === 'look') {
            onAppearance();
          }
        }}>
          <MenuItem id="look" textValue="Appearance"><Contrast /><Text>Appearance…</Text><Text slot="description">Light or dark, accent colour, text size</Text></MenuItem>
          <MenuItem id="signout" textValue="Sign out"><LockIcon /><Text>Sign out of this browser</Text>
            {info ? <Text slot="description">{`Fusion ${info.version}`}</Text> : null}</MenuItem>
        </ActionMenu>
      </div>
    </header>
  );
}

const WIDE = '(min-width: 1081px)';

/** The collections bar: shown beside the page on a wide window (as you left it), over the page on a narrow one. */
function useSideBar() {
  let [wide, setWide] = useState(() => window.matchMedia?.(WIDE).matches ?? true);
  let [shown, setShown] = useState(() => {
    try {
      return kept('side') !== 'shut';
    } catch {
      return true;
    }
  });
  let [drawer, setDrawer] = useState(false);
  useEffect(() => {
    let mq = window.matchMedia?.(WIDE);
    if (!mq) {
      return;
    }
    let on = () => {
      setWide(mq.matches);
      setDrawer(false);
    };
    mq.addEventListener('change', on);
    return () => mq.removeEventListener('change', on);
  }, []);
  let toggle = useCallback(() => {
    if (!wide) {
      setDrawer(d => !d);
      return;
    }
    setShown(s => {
      keep('side', s ? 'shut' : 'open');  // (refused: not remembered)
      return !s;
    });
  }, [wide]);
  useEffect(() => {  // ⌘⇧D / Ctrl+Shift+D, as in a chat app
    let key = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === 'd') {
        e.preventDefault();
        toggle();
      } else if (e.key === 'Escape') {
        setDrawer(false);
      }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, [toggle]);
  // the drawer over the page (narrow windows) is an overlay: focus goes back to what opened it when it shuts
  let opener = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (drawer) {
      opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      return;
    }
    let was = opener.current;
    opener.current = null;
    if (was && was.isConnected && (document.activeElement === document.body || document.querySelector('.fu-sidewrap')?.contains(document.activeElement))) {
      was.focus();
    }
  }, [drawer]);
  return {open: wide ? shown : drawer, wide, toggle, close: () => setDrawer(false)};
}

/** A new page moves keyboard focus to the page itself, so Tab starts from the top of what changed and a screen reader
 * reads the new page (docs/ACCESSIBILITY.md). Not on the first page, and not when the page is a search typed in place. */
function useFocusOnNavigate(pathname: string) {
  let first = useRef(true);
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    let a = document.activeElement;
    if (a && a !== document.body && a.closest('[role=dialog],[role=search],input,textarea')) {
      return;
    }
    document.getElementById('main')?.focus({preventScroll: true});
  }, [pathname]);
}

function Shell() {
  let {pathname} = useLocation();
  let [looking, setLooking] = useState(false);
  let {look} = useTheme();
  let side = useSideBar();
  useEffect(() => side.close(), [pathname]);  // (the bar over the page closes as you go somewhere)
  useFocusOnNavigate(pathname);
  usePopups();
  return (
    <div className="fu-shell" data-side={side.open ? 'open' : 'shut'} data-wide={side.wide || undefined}>
      <a className="fu-skip" href="#main" onClick={e => {
        e.preventDefault();
        document.getElementById('main')?.focus();
      }}>Skip to the page</a>
      <TopBar pathname={pathname} onAppearance={() => setLooking(true)} side={side.open} onSide={side.toggle} />
      <PausedBanner />
      <UsageConsent />
      <div className="fu-body">
        {side.open && (
          <div className="fu-sidewrap">
            <CollectionsSidebar onNavigate={side.close} />
          </div>
        )}
        {side.open && !side.wide && <div className="fu-scrim" onClick={side.close} aria-hidden />}
        <main id="main" className="fu-main" tabIndex={-1}>
          <FindAnything />
          <div className="fu-routes">
            <Suspense fallback={<Loading />}>
              <Routes pathname={pathname} />
            </Suspense>
          </div>
          <MiniPlayer />
        </main>
      </div>
      <DialogContainer onDismiss={() => setLooking(false)}>
        {looking && <AppearanceDialog />}
      </DialogContainer>
      {look.map && <AttentionLegend />}
      <AssistantDock />
    </div>
  );
}

function Routes({pathname}: {pathname: string}): ReactNode {
  let m: Record<string, string> | null;
  if (pathname === '/search' || oldSearch(pathname)) {
    return <SearchPage />;
  }
  if (pathname === '/' || pathname === '/dashboard') {
    return <DashboardPage />;
  }
  if ((m = match('/file/:id', pathname))) {
    return <FilePage key={m.id} id={Number(m.id)} />;
  }
  if ((m = match('/file/:id/page', pathname))) {
    return <ReadPage key={m.id} id={Number(m.id)} />;
  }
  if (pathname === '/resources') {
    return <ResourcesPage />;
  }
  if ((m = match('/resource/:ref', pathname))) {
    return <ResourcePage key={m.ref} target={m.ref} />;
  }
  if (pathname === '/homes' || pathname === '/homes/needs' || pathname === '/homes/review') {
    let view = pathname.split('/')[2] as 'needs' | 'review' | undefined;
    return <HomesPage view={view} />;
  }
  if ((m = match('/homes/:id', pathname)) && /^\d+$/.test(m.id)) {
    return <HomesPage key={m.id} id={Number(m.id)} />;
  }
  if (pathname === '/kinds' || pathname === '/kinds/needs' || pathname === '/kinds/relations') {
    let view = pathname.split('/')[2] as 'needs' | 'relations' | undefined;
    return <KindsPage view={view} />;
  }
  if ((m = match('/kinds/:id', pathname)) && /^\d+$/.test(m.id)) {
    return <KindsPage key={m.id} id={Number(m.id)} />;
  }
  if (pathname === '/day') {
    return <DayPage />;
  }
  if ((m = match('/day/:date', pathname))) {
    return <DayPage key={m.date} date={m.date} />;
  }
  if (pathname === '/collections') {
    return <CollectionsPage />;
  }
  if ((m = match('/collections/:id', pathname))) {
    return <CollectionPage key={m.id} id={m.id} />;
  }
  if (pathname === '/people') {
    return <PeoplePage />;
  }
  if (pathname === '/faces') {
    return <FacesPage />;
  }
  if (pathname === '/same') {
    return <SamePage />;
  }
  if (pathname === '/learning') {
    return <LearningPage />;
  }
  if (pathname === '/benchmarks') {
    return <BenchPage />;
  }
  if (pathname === '/prefer') {
    return <PreferPage />;
  }
  if (pathname === '/rank') {
    return <RankPage />;
  }
  if (pathname === '/make-data') {
    return <MakeDataPage />;
  }
  if (pathname === '/playground') {
    return <PlaygroundPage />;
  }
  if (pathname === '/tags') {
    return <TagsPage />;
  }
  if ((m = match('/tags/:tag', pathname))) {
    return <TagsPage key={m.tag} tag={m.tag} />;
  }
  if (pathname === '/inbox') {
    return <InboxPage />;
  }
  if (pathname === '/approvals') {
    return <ApprovalsPage />;
  }
  if ((m = match('/people/:name', pathname))) {
    return <PersonPage key={m.name} name={m.name} />;
  }
  if (pathname === '/graph') {
    return <GraphPage />;
  }
  if ((m = match('/notes/:target', pathname))) {
    return <NotesRoute key={m.target} target={m.target} />;
  }
  if ((m = match('/graph/node/:nid', pathname))) {
    return <NodePage key={m.nid} nid={m.nid} />;
  }
  if (pathname === '/ask') {
    return <AskPage />;
  }
  if (pathname === '/watch') {
    return <WatchPage />;
  }
  if (pathname === '/nodes') {
    return <NodesPage />;
  }
  // Workflows (its own menu): the list, the runs, the webhooks; a run; a workflow's page and its canvas. The old
  // /flows… addresses still open the same pages.
  if (pathname === '/workflows' || pathname === '/workflows/runs' || pathname === '/workflows/hooks' || pathname === '/workflows/dashboard' || pathname === '/workflows/compare' || pathname === '/workflows/events' || pathname === '/flows' || pathname === '/flows/runs') {
    return <FlowsPage />;
  }
  if ((m = match('/workflows/runs/:run', pathname)) || (m = match('/flows/runs/:run', pathname))) {
    return <FlowRunPage key={m.run} run={m.run} />;
  }
  if ((m = match('/workflows/:id/edit', pathname))) {
    return <FlowEditorPage key={m.id} id={m.id} />;
  }
  if ((m = match('/workflows/:id', pathname))) {
    return <WorkflowPage key={m.id} id={m.id} />;
  }
  if (pathname === '/datasets' || pathname === '/datasets/topics' || pathname === '/datasets/refine' || pathname === '/datasets/tune') {
    return <DatasetsPage />;
  }
  if ((m = match('/datasets/topic/:id', pathname))) {
    return <TopicPage key={m.id} id={m.id} />;
  }
  if ((m = match('/datasets/make/:id', pathname))) {
    return <TopicRunPage key={m.id} id={m.id} />;
  }
  if ((m = match('/datasets/:id', pathname))) {
    return <DatasetsPage id={m.id} />;
  }
  if ((m = match('/flows/:id', pathname))) {
    return <FlowEditorPage key={m.id} id={m.id} />;
  }
  if (pathname === '/storage') {
    return <StoragePage />;
  }
  if (pathname === '/sandboxes') {
    return <SandboxesPage />;
  }
  if (pathname === '/functions') {
    return <FunctionsPage />;
  }
  if (pathname === '/marketplace') {
    return <MarketplacePage />;
  }
  if (pathname === '/monitor') {
    return <MonitorPage />;
  }
  if (pathname === '/system') {
    return <SystemPage />;
  }
  if (pathname === '/system/backups') {
    return <BackupsPage />;
  }
  if (pathname === '/duplicates') {
    return <DuplicatesPage />;
  }
  if (pathname === '/scenes') {
    return <ScenesPage />;
  }
  if (pathname === '/settings') {
    return <SettingsPage />;
  }
  if (pathname === '/settings/music') {
    return <MusicPage />;
  }
  if (pathname === '/settings/notifications') {
    return <NotificationsPage />;
  }
  if (pathname === '/settings/plugins') {
    return <PluginsPage />;
  }
  return <SearchPage />;
}

/** Tell the shell the collections changed (so the side list updates). */
export function collectionsChanged() {
  window.dispatchEvent(new Event('fusion:collections'));
}
