// The app: sign-in, the frame around every page (shell/Shell.tsx: the places, the search box, a place's sections), the
// routes and the player bar. One scrolling page: the row on top sticks there, the player to the bottom.
import {createContext, lazy, ReactNode, Suspense, useCallback, useContext, useEffect, useRef, useState} from 'react';
import {Provider} from '@react-spectrum/s2/Provider';
import {EaseBanner} from './components/Ease';
import {PausedBanner} from './components/Pause';
import {HomeAwayScreen} from './storage/HomeAway';
import {OffHere} from './storage/Off';
import {UsageConsent} from './components/UsageStats';
import {ToastContainer} from '@react-spectrum/s2/Toast';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {get, post, whenSignedOut, Info} from './api';
import {match, navigate, useHref, useLocation} from './router';
import {useSettingsShortcut} from './shortcuts';
import {ThemeProvider, useTheme} from './theme';
import {TOPICS, topicOf} from './settings/topics';
import {AppearanceDialog, AttentionLegend} from './components/Appearance';
import {AssistantDock} from './assistant/AssistantDock';
import {usePopups} from './notify/notes';
import {PhoneOffer} from './notify/PhoneNotices';
import {MiniPlayer} from './floating';
import {PlayerProvider} from './player';
import {Loading} from './components/Page';
import {PageGuard} from './components/PageGuard';
import {Spotlight} from './spotlight/Spotlight';
import {LoginPage} from './pages/LoginPage';
import {FusionStartup} from './ui/FusionMark';
import {SearchBox} from './search/SearchBox';
import {RecordBar} from './capture/record';
import {TryBar} from './tryout/TryBar';
import {RecorderBar} from './capture/RecorderBar';
import './capture/capture.css';
import {useOpened} from './shell/opened';
import {PHONE, Rail, ROOMY, hasColumn, hasSections, Sections, Tabs, TopRow, useMedia} from './shell/Shell';
import {BarDialog} from './shell/BarDialog';
import {whereIs} from './shell/places';
import {keep, kept} from './kept';
import {PluginTheme} from './plugins/PluginFrame';

declare module '@react-spectrum/s2/Provider' {
  interface RouterConfig {
    routerOptions: {replace?: boolean};
  }
}

const HomePage = lazy(() => import('./pages/HomePage'));
const FindPage = lazy(() => import('./search/FindPage'));
const AdvancedPage = lazy(() => import('./search/AdvancedPage'));
const FoldersPage = lazy(() => import('./search/FoldersPage'));
const ReviewPage = lazy(() => import('./review/ReviewPage'));
const GamesPage = lazy(() => import('./games/GamesPage'));
const MorePage = lazy(() => import('./shell/MorePage'));
const SearchPage = lazy(() => import('./pages/SearchPage'));
const FilePage = lazy(() => import('./pages/FilePage'));
const ReadPage = lazy(() => import('./pages/ReadPage'));
const FilesPage = lazy(() => import('./files/FilesPage'));
const CollectionsPage = lazy(() => import('./pages/CollectionsPage'));
const HomesPage = lazy(() => import('./pages/HomesPage'));
const CalendarPage = lazy(() => import('./calendar/CalendarPage'));
const BriefingPage = lazy(() => import('./briefing/BriefingPage'));
const AgentsPage = lazy(() => import('./agents/AgentsPage'));
const NewAgentPage = lazy(() => import('./agents/AgentsPage').then(m => ({default: m.NewAgentPage})));
const AgentPage = lazy(() => import('./agents/AgentPage'));
const TodosPage = lazy(() => import('./pages/TodosPage'));
const TodoPage = lazy(() => import('./pages/TodosPage').then(m => ({default: m.TodoPage})));
const DataPage = lazy(() => import('./data/DataPage'));
const KindsPage = lazy(() => import('./pages/KindsPage'));
const DictionaryPage = lazy(() => import('./pages/DictionaryPage'));
const ClipboardPage = lazy(() => import('./pages/ClipboardPage'));
const DayPage = lazy(() => import('./pages/DayPage'));
const CollectionPage = lazy(() => import('./pages/CollectionPage'));
const PeoplePlace = lazy(() => import('./people/PeoplePlace'));
const CatchUp = lazy(() => import('./people/CatchUp'));
const NoticedPage = lazy(() => import('./noticed/Noticed'));
const TryPage = lazy(() => import('./tryout/TryPage'));
const FamilyPage = lazy(() => import('./people/Family'));
const PaperSetup = lazy(() => import('./people/PaperSetup'));
const Birthdays = lazy(() => import('./people/Birthdays'));
const Contacts = lazy(() => import('./people/Contacts'));
const SameContacts = lazy(() => import('./people/Contacts').then(m => ({default: m.SameContacts})));
const AddressBooks = lazy(() => import('./people/AddressBooks'));
const DeletedContacts = lazy(() => import('./people/Contacts').then(m => ({default: m.DeletedContacts})));
const Papers = lazy(() => import('./people/Papers'));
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
const MailPage = lazy(() => import('./mail/MailPage'));
const FeedsPage = lazy(() => import('./feeds/FeedsPage'));
const PersonPage = lazy(() => import('./pages/PersonPage'));
const GraphPage = lazy(() => import('./pages/GraphPage'));
const NodePage = lazy(() => import('./pages/NodePage'));
const NotesRoute = lazy(() => import('./pages/NotesRoute'));
const NotesHome = lazy(() => import('./pages/NotesHome'));
const ChatsPage = lazy(() => import('./chats/ChatsPage'));
const DashboardPage = lazy(() => import('./pages/DashboardPage'));
const SharePage = lazy(() => import('./share/SharePage'));
const MakePage = lazy(() => import('./make/MakePage'));
const CheckPage = lazy(() => import('./check/CheckPage'));
const CapturePage = lazy(() => import('./capture/CapturePage'));
const LivePage = lazy(() => import('./capture/LivePage').then(m => ({default: m.LivePage})));
const UseAppsPage = lazy(() => import('./automate/AppsPage').then(m => ({default: m.AppsPage})));
const RecorderPage = lazy(() => import('./capture/RecorderPage').then(m => ({default: m.RecorderPage})));
const CapturePart = lazy(() => import('./capture/CapturePage').then(m => ({default: m.CapturePart})));
const SendPage = lazy(() => import('./send/SendPage'));
const ClipsPage = lazy(() => import('./pages/ClipsPage').then(m => ({default: m.ClipsPage})));
const BrowserPage = lazy(() => import('./capture/BrowserPage').then(m => ({default: m.BrowserPage})));
const AppsPage = lazy(() => import('./settings/AppsPage').then(m => ({default: m.AppsPage})));
const PhotosPage = lazy(() => import('./photos/PhotosPage'));
const LibraryPage = lazy(() => import('./library/LibraryPage'));
const WatchPage = lazy(() => import('./pages/WatchPage'));
const SettingsHome = lazy(() => import('./settings/SettingsHome'));
const PasswordsPage = lazy(() => import('./logins/PasswordsPage'));
const UsePage = lazy(() => import('./settings/UsePage'));
const ExportEverythingPage = lazy(() => import('./settings/ExportEverythingPage'));
const TeachPage = lazy(() => import('./teach/TeachPage'));
const TrainPage = lazy(() => import('./teach/AgentPage'));
const ModelsPage = lazy(() => import('./teach/ModelsPage'));
const ModelPage = lazy(() => import('./teach/ModelsPage').then(m => ({default: m.ModelPage})));
const WorkflowsPlace = lazy(() => import('./automate/WorkflowsPlace'));
const SettingsPage = lazy(() => import('./pages/SettingsPage'));
const MusicPage = lazy(() => import('./pages/MusicPage'));
const NotificationsPage = lazy(() => import('./notify/NotificationsPage'));
const PluginsPage = lazy(() => import('./plugins/PluginsPage'));
const PluginPages = lazy(() => import('./plugins/PluginPages'));
const BackupsPage = lazy(() => import('./pages/BackupsPage'));
const DuplicatesPage = lazy(() => import('./pages/DuplicatesPage'));
const ScenesPage = lazy(() => import('./pages/ScenesPage'));
const SystemPage = lazy(() => import('./pages/SystemPage'));
const MonitorPage = lazy(() => import('./pages/MonitorPage'));
const StoragePage = lazy(() => import('./pages/StoragePage'));
const StoragePlacesPage = lazy(() => import('./pages/StoragePlacesPage'));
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

/** A page starts afresh at each address, but for Chats: a new chat gets its address while its first answer is being written. */
const pageOf = (pathname: string) => pathname === '/ask' || pathname.startsWith('/chats/') ? '/chats' : pathname;

export function App() {
  useSettingsShortcut();
  return (
    <ThemeProvider>
      {scheme => (
        <Provider locale="en-US" colorScheme={scheme} router={{navigate: (href, opts) => navigate(href, opts), useHref}}>
          <PlayerProvider>
            <Gate />
            <HomeAwayScreen />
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

/** An old link to a search on '/' (?q=, f.…) still opens the recordings table. */
function oldSearch(pathname: string) {
  return pathname === '/' && /(^|[?&])(q|f\.[^=]*|sort|page)=/.test(window.location.search);
}

/** Home shows the Dashboard, for whoever picked that in Appearance (it was the front page before the search box). */
const homeIsDashboard = () => kept('home') === 'dashboard';

/** Whether a place's sections show beside the page (as you left it), and ⌘⇧D / Ctrl+Shift+D to hide them. */
function useSections() {
  let [shown, setShown] = useState(() => kept('sections') !== 'shut');
  let toggle = useCallback(() => setShown(s => {
    keep('sections', s ? 'shut' : 'open');
    return !s;
  }), []);
  useEffect(() => {
    let key = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === 'd') {
        e.preventDefault();
        toggle();
      }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, [toggle]);
  return [shown, toggle] as const;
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
  let {pathname, params} = useLocation();
  let [looking, setLooking] = useState(false);
  let {look} = useTheme();
  let {info} = useInfo();
  let phone = useMedia(PHONE);
  let roomy = useMedia(ROOMY);
  let [shown, toggle] = useSections();
  let {place, section, whole} = whereIs(oldSearch(pathname) ? '/search' : pathname, params);
  let sections = !whole && place && hasSections(place) ? place : null;
  let foldable = !!sections && roomy && hasColumn(sections);
  let column = foldable && shown;
  let front = pathname === '/' && !oldSearch(pathname) && !homeIsDashboard();
  // on a phone the search box has a row of its own, except on pages that take the whole screen
  let phoneSearch = phone && !front && (!whole || pathname.startsWith('/find'));
  useFocusOnNavigate(pathname);
  useOpened(pathname, params);
  usePopups();
  return (
    <div className="fu-shell" data-phone={phone || undefined} data-sections={sections ? (column ? 'column' : 'chips') : undefined}>
      <a className="fu-skip" href="#main" onClick={e => {
        e.preventDefault();
        document.getElementById('main')?.focus();
      }}>Skip to the page</a>
      {!phone && <Rail place={place} section={section} all={pathname === '/more'} />}
      <TopRow phone={phone} search={phone ? phoneSearch || front : !front} current={section?.href || pathname} onAppearance={() => setLooking(true)} version={info?.version}
        sections={foldable ? shown : undefined} onSections={toggle} />
      {phoneSearch && <div className="fu-phonesearch"><SearchBox /></div>}
      <PausedBanner />
      <EaseBanner />
      <UsageConsent />
      <PhoneOffer />
      <div className="fu-body">
        {column && <Sections place={sections!} section={section} column />}
        <main id="main" className="fu-main" tabIndex={-1}>
          {sections && !column && <Sections place={sections} section={section} column={false} />}
          <TryBar pathname={pathname} />
          <OffHere pathname={pathname} />
          <div className="fu-routes">
            <PageGuard key={pageOf(pathname)}>
              <Suspense fallback={<Loading />}>
                <Routes pathname={pathname} />
              </Suspense>
            </PageGuard>
          </div>
          <MiniPlayer />
        </main>
      </div>
      {phone && <Tabs place={place} section={section} pathname={pathname} />}
      <DialogContainer onDismiss={() => setLooking(false)}>
        {looking && <AppearanceDialog />}
      </DialogContainer>
      {look.map && <AttentionLegend />}
      <RecordBar />
      <Spotlight />
      <BarDialog />
      <RecorderBar />
      <AssistantDock />
      <PluginTheme />
    </div>
  );
}

function Routes({pathname}: {pathname: string}): ReactNode {
  let m: Record<string, string> | null;
  if (pathname === '/search' || oldSearch(pathname)) {
    return <SearchPage />;
  }
  if (pathname === '/') {
    return homeIsDashboard() ? <DashboardPage /> : <HomePage />;
  }
  if (pathname === '/find') {
    return <FindPage />;
  }
  if (pathname === '/find/advanced') {
    return <AdvancedPage />;
  }
  if (pathname === '/find/folders') {
    return <FoldersPage />;
  }
  if (pathname === '/review') {
    return <ReviewPage />;
  }
  if (pathname === '/more') {
    return <MorePage />;
  }
  if (pathname === '/dashboard') {
    return <DashboardPage />;
  }
  if ((m = match('/file/:id', pathname))) {
    return <FilePage key={m.id} id={Number(m.id)} />;
  }
  if ((m = match('/file/:id/page', pathname))) {
    return <ReadPage key={m.id} id={Number(m.id)} />;
  }
  if (pathname === '/capture') {
    return <CapturePage />;
  }
  if (pathname === '/send') {
    return <SendPage />;
  }
  if (pathname === '/capture/new') {
    return <LibraryPage added />;
  }
  if (pathname === '/capture/live') {
    return <LivePage />;
  }
  if (pathname === '/capture/record') {
    return <RecorderPage />;
  }
  if (pathname === '/capture/browser') {
    return <BrowserPage />;
  }
  if ((m = match('/capture/:part', pathname))) {
    return <CapturePart part={m.part} />;
  }
  if (pathname === '/photos') {
    return <PhotosPage />;
  }
  if (pathname === '/resources' && new URLSearchParams(window.location.search).get('tab') === 'all') {
    return <LibraryPage />;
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
  if (pathname === '/data') {
    return <DataPage />;
  }
  if (pathname === '/calendar') {
    return <CalendarPage />;
  }
  if (pathname === '/games') {
    return <GamesPage />;
  }
  if (pathname === '/briefing') {
    return <BriefingPage />;
  }
  if (pathname === '/agents') {
    return <AgentsPage />;
  }
  if (pathname === '/agents/new') {
    return <NewAgentPage />;
  }
  if ((m = match('/agents/:id', pathname))) {
    return <AgentPage key={m.id} id={m.id} />;
  }
  if (pathname === '/todos') {
    return <TodosPage />;
  }
  if ((m = match('/todos/:id', pathname)) && /^\d+$/.test(m.id)) {
    return <TodoPage key={m.id} id={Number(m.id)} />;
  }
  if (pathname === '/kinds' || pathname === '/kinds/needs' || pathname === '/kinds/relations') {
    let view = pathname.split('/')[2] as 'needs' | 'relations' | undefined;
    return <KindsPage view={view} />;
  }
  if ((m = match('/kinds/:id', pathname)) && /^\d+$/.test(m.id)) {
    return <KindsPage key={m.id} id={Number(m.id)} />;
  }
  if (pathname === '/dictionary' || pathname === '/dictionary/ideas' || pathname === '/dictionary/writing') {
    return <DictionaryPage view={pathname.split('/')[2] as 'ideas' | 'writing' | undefined} />;
  }
  if (pathname === '/clipboard') {
    return <ClipboardPage />;
  }
  if (pathname === '/day') {
    return <DayPage />;
  }
  if ((m = match('/day/:date', pathname))) {
    return <DayPage key={m.date} date={m.date} />;
  }
  if (pathname === '/files') {
    return <FilesPage />;
  }
  if (pathname === '/clips') {
    return <ClipsPage />;
  }
  if (pathname === '/collections') {
    return <CollectionsPage />;
  }
  if ((m = match('/collections/:id', pathname))) {
    return <CollectionPage key={m.id} id={m.id} />;
  }
  if (pathname === '/catch-up') {
    return <CatchUp />;
  }
  if ((m = match('/catch-up/:name', pathname))) {
    return <CatchUp name={m.name} />;
  }
  if (pathname === '/noticed') {
    return <NoticedPage />;
  }
  if (pathname === '/try') {
    return <TryPage />;
  }
  if (pathname === '/family') {
    return <FamilyPage />;
  }
  if (pathname === '/papers/setup') {
    return <PaperSetup />;
  }
  if (pathname === '/contacts') {
    return <Contacts />;
  }
  if (pathname === '/contacts/books') {
    return <AddressBooks />;
  }
  if (pathname === '/contacts/same') {
    return <SameContacts />;
  }
  if (pathname === '/contacts/deleted') {
    return <DeletedContacts />;
  }
  if ((m = match('/contacts/:id', pathname))) {
    return <Contacts open={m.id} />;
  }
  if (pathname === '/birthdays') {
    return <Birthdays />;
  }
  if ((m = match('/birthdays/:id', pathname))) {
    return <Birthdays open={m.id} />;
  }
  if (pathname === '/papers') {
    return <Papers />;
  }
  if (pathname === '/people') {
    return new URLSearchParams(window.location.search).get('view') === 'table' ? <PeoplePage /> : <PeoplePlace />;
  }
  if (pathname === '/faces') {
    return <FacesPage />;
  }
  if (pathname === '/same') {
    return <SamePage />;
  }
  if (pathname === '/teach') {
    return <TeachPage />;
  }
  if (pathname === '/train-agent') {
    return <TrainPage />;
  }
  if (pathname === '/models') {
    return <ModelsPage />;
  }
  if ((m = match('/models/:id', pathname))) {
    return <ModelPage key={m.id} id={m.id} />;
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
  if (pathname === '/feeds') {
    return <FeedsPage />;
  }
  if (pathname === '/inbox') {
    return <MailPage />;
  }
  if (pathname === '/plugin-pages') {
    return <PluginPages />;
  }
  if ((m = match('/plugin-pages/:plugin/:page', pathname))) {
    return <PluginPages plugin={m.plugin} page={m.page} />;
  }
  if (pathname === '/apps') {
    return <UseAppsPage />;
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
  if (pathname === '/notes' || pathname === '/notes/all' || pathname === '/notes/templates' || pathname === '/notes/trash') {
    return <NotesHome key={pathname} what={pathname === '/notes' ? 'notes' : pathname.slice(7) as 'trash'} />;
  }
  if ((m = match('/notes/:target', pathname))) {
    return <NotesRoute key={m.target} target={m.target} />;
  }
  if ((m = match('/graph/node/:nid', pathname))) {
    return <NodePage key={m.nid} nid={m.nid} />;
  }
  // (/ask is where it was before December 2026: links in saved notes and notifications still say it)
  if (pathname === '/chats' || pathname === '/ask') {
    return <ChatsPage />;
  }
  if ((m = match('/chats/:id', pathname))) {
    return <ChatsPage id={Number(m.id)} />;
  }
  if (pathname === '/watch') {
    return <WatchPage />;
  }
  if (pathname === '/nodes') {
    return <NodesPage />;
  }
  // Workflows (its own menu): the list, the runs, the webhooks; a run; a workflow's page and its canvas. The old
  // /flows… addresses still open the same pages.
  if ((pathname === '/workflows' || pathname === '/flows') && new URLSearchParams(window.location.search).get('tab') !== 'runs') {
    return <WorkflowsPlace />;
  }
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
  if (pathname === '/storage/places') {
    return <StoragePlacesPage />;
  }
  if (pathname === '/storage' || (m = match('/storage/:id', pathname))) {
    return <StoragePage id={m?.id} />;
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
  if (pathname === '/share') {
    return <SharePage />;
  }
  if (pathname === '/make') {
    return <MakePage />;
  }
  if (pathname === '/check') {
    return <CheckPage />;
  }
  if (pathname === '/scenes') {
    return <ScenesPage />;
  }
  if (pathname === '/settings') {
    // (an address from before the topics: a part of the page by its name, a search, or Set up AI)
    let {hash, search} = window.location;
    let topic = topicOf(hash.slice(1)) || (new URLSearchParams(search).get('section') === 'ai' ? 'models' : null);
    return topic ? <SettingsPage key={topic} topic={topic} /> : new URLSearchParams(search).has('q') ? <SettingsPage /> : <SettingsHome />;
  }
  if (pathname === '/settings/all') {
    return <SettingsPage key="all" />;
  }
  if (pathname === '/settings/apps') {
    return <AppsPage />;
  }
  if (pathname === '/settings/music') {
    return <MusicPage />;
  }
  if (pathname === '/settings/notifications') {
    return <NotificationsPage />;
  }
  if (pathname === '/settings/passwords') {
    return <PasswordsPage />;
  }
  if (pathname === '/settings/export') {
    return <ExportEverythingPage />;
  }
  if (pathname === '/settings/use') {
    return <UsePage />;
  }
  if (pathname === '/settings/plugins') {
    return <PluginsPage />;
  }
  if ((m = match('/settings/:topic', pathname)) && TOPICS.some(t => t.id === m!.topic && !t.href)) {
    return <SettingsPage key={m.topic} topic={m.topic} />;
  }
  return <SearchPage />;
}

/** Tell the shell the collections changed (so the side list updates). */
export function collectionsChanged() {
  window.dispatchEvent(new Event('fusion:collections'));
}
