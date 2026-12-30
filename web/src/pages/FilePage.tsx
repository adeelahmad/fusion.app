// A recording: chapters | the player with who-speaks-when and the transcript to read (or edit) | its summary,
// speakers, what's mentioned, recordings like it, AI chat, notes, and more (history, files, the archival
// description, IIIF, details, words, activity).
import {RefObject, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState} from 'react';
import type {ReactNode} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {MenuTrigger, Menu, MenuItem, MenuSection, Header, Heading as MenuHeading} from '@react-spectrum/s2/Menu';
import {Link} from '@react-spectrum/s2/Link';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Switch} from '@react-spectrum/s2/Switch';
import {ToggleButton} from '@react-spectrum/s2/ToggleButton';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {Dialog, DialogContainer, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {KnownOnly, KnownOnlyBadge, PrepMarks, prepMarks} from '../components/PrepSteps';
import {FailureDialog, retry} from '../components/Failure';
import Play from '@react-spectrum/s2/icons/Play';
import Pause from '@react-spectrum/s2/icons/Pause';
import StepBackward from '@react-spectrum/s2/icons/StepBackward';
import StepForward from '@react-spectrum/s2/icons/StepForward';
import Download from '@react-spectrum/s2/icons/Download';
import Refresh from '@react-spectrum/s2/icons/Refresh';
import More from '@react-spectrum/s2/icons/More';
import Edit from '@react-spectrum/s2/icons/Edit';
import Share from '@react-spectrum/s2/icons/Share';
import FileText from '@react-spectrum/s2/icons/FileText';
import Folder from '@react-spectrum/s2/icons/Folder';
import Calendar from '@react-spectrum/s2/icons/Calendar';
import Clock from '@react-spectrum/s2/icons/Clock';
import Lock from '@react-spectrum/s2/icons/Lock';
import GlobeGrid from '@react-spectrum/s2/icons/GlobeGrid';
import Chat from '@react-spectrum/s2/icons/Chat';
import Code from '@react-spectrum/s2/icons/Code';
import {logActivity, patch, post, useApi, FileDoc} from '../api';
import {Linked} from '../mention/Linked';
import {ago, clock, dateTime, language, plural, stem} from '../format';
import {navigate, useLocation} from '../router';
import {ClipForm} from '../collections/clips';
import {Subtitles} from './file/Subtitles';
import {usePlayer, VoiceControls} from '../player';
import {personSlots} from '../theme';
import {useJob} from '../jobs';
import {transcribeRest} from '../components/TranscribeRest';
import {useInfo} from '../App';
import {AskPanel} from '../components/AskPanel';
import {WordCloud} from '../components/WordCloud';
import {useBatch} from '../components/Batch';
import {BehindVault, VaultButton} from '../components/Vault';
import {ErrorNote, Loading} from '../components/Page';
import {JobProgress} from '../components/bits';
import {Transcript} from './file/Transcript';
import {FixDialog} from './file/FixDialog';
import {Details, FieldValue, Note, NoteDialog} from './file/Details';
import {HighlightDialog} from './file/Highlights';
import {ScopedGraph} from './graph/ScopedGraph';
import {NotesPage} from '../notes/NotesPage';
import {FieldsPanel} from '../fields/fields';
import type {HLColor, Selected} from './file/Highlights';
import {History} from './file/History';
import {AINotes, runOnFile} from './file/AINotes';
import {Insights, useAnalysis, LineInfo} from './file/Insights';
import {Timeline} from './file/Timeline';
import {PlayerWave} from './file/Wave';
import {ChapterList, Chapters, currentChapter} from './file/Chapters';
import {Reading, Matches, SpeakerAction, activeIndex, findLines} from './file/Reading';
import {usePluginPanels} from '../plugins/PluginFrame';
import {AnalysisView} from '../resources/AnalysisView';
import {Recorded} from '../resources/Recorded';
import {StepsReview} from '../resources/StepsReview';
import {SummaryPanel, SpeakersPanel, EntitiesPanel, SimilarPanel, NotesPanel, FilesPanel, IIIFPanel, parseSummary} from './file/Side';
import {Describe} from './file/Describe';
import {ShareDialog} from './file/Share';
import {Garbled, GarbledNotice, RepairDialog} from './file/Repair';
import {CopiesPanel, CopyDialog, CopyKind, CopyMenu, CopyProgress, useCopies} from './file/Copies';
import {download} from '../download';
import {PanelDeck, PanelTab} from '../components/PanelDeck';
import {ClassControl, CoverArt, TagsPanel} from './file/Library';
import {Screen} from './file/Screen';
import {Tracks} from './file/Tracks';
import {DatasetsPanel, FacesPanel} from './file/UsedBy';
import {FactsPanel} from './file/Facts';
import {ObjectsPanel} from './file/Objects';
import {FoundPanel} from '../found/Found';
import {HearMenu} from '../listen/HearMenu';

type Doc = FileDoc & {fields?: FieldValue[]; notes?: Note[]; line_tags?: Record<number, {emotion: string | null; events: string[]}>};

const EXPORTS: [string, string][] = [['txt', 'Text'], ['dialog', 'Text with speakers'], ['srt', 'Subtitles (SRT)'], ['vtt', 'Subtitles (WebVTT)'],
  ['md', 'Markdown'], ['pdf', 'PDF'], ['json', 'JSON (everything)'], ['iiif', 'IIIF manifest'], ['notes', 'AI notes'], ['wav', 'Audio as WAV'], ['audio', 'The original file']];
// every panel about a recording: each panel beside the transcript can show any of them
const PANELS: PanelTab[] = [['summary', 'Summary'], ['speakers', 'Speakers'], ['entities', 'Entities'], ['notes', 'Notes'], ['similar', 'Similar'],
  ['chat', 'Chats'], ['graph', 'Graph'], ['links', 'Links'], ['tags', 'Tags'], ['page', 'Page'], ['fields', 'Fields'], ['history', 'History'], ['files', 'Files'], ['copies', 'Copies'],
  ['found', 'What’s in it'], ['faces', 'Faces'], ['objects', 'Objects'], ['facts', 'Facts'], ['questions', 'Questions'], ['datasets', 'Datasets'], ['metadata', 'Metadata'], ['iiif', 'IIIF'], ['details', 'Details'], ['ai', 'All AI notes'], ['mood', 'Mood and sounds'], ['words', 'Words'],
  ['activity', 'Activity'], ['analysis', 'What the nodes found'], ['steps', 'Steps on screen']].map(([key, label]) => ({key, label}));
const FIRST_PANELS = ['summary', 'speakers', 'entities', 'notes', 'similar', 'links', 'tags'];

/** How the page uses its width: the chapters' column, the transcript, and how many panels beside it (a column
 * of two panels each); narrow, the panels go below the transcript. */
function pageLayout(width: number) {
  if (width < 980) {
    let cols = width >= 760 ? 2 : 1;
    return {chapters: false, below: true, columns: cols, slots: cols, side: 0};
  }
  let chapters = width >= 1480;
  let fixed = (chapters ? 220 + 24 : 0) + 24;
  let avail = width - fixed - 680;
  let columns = Math.max(1, Math.min(3, Math.floor((avail + 16) / (400 + 16))));
  let side = columns === 1 ? Math.min(480, Math.max(380, avail)) : columns * 400 + (columns - 1) * 16;
  return {chapters, below: false, columns, slots: columns * 2, side};
}
const SPEEDS = [1, 1.25, 1.5, 2, 0.75];
const STATUS: Record<string, [string, 'positive' | 'informative' | 'negative' | 'notice' | 'neutral']> = {
  ok: ['Transcribed', 'positive'], english: ['Transcribed (English)', 'positive'], voices: ['Voices only', 'informative'],
  skipped: ['Skipped', 'neutral'], 'no speech': ['No speech', 'neutral'], failed: ['Failed', 'negative'], invalid: ['Invalid source file', 'neutral'], unprocessed: ['Not processed yet', 'notice']
};


export default function FilePage({id}: {id: number}) {
  return <BehindVault id={`m${id}`}><TheFile id={id} /></BehindVault>;
}

function TheFile({id}: {id: number}) {
  let {params} = useLocation();
  let res = useApi<Doc>(`/api/files/${id}`);
  let player = usePlayer();
  let {controls} = player;
  let ownPlayer = useCallback((n: HTMLElement | null) => (n ? controls(id, n) : undefined), [id, controls]);
  let {info} = useInfo();
  let [tick, setTick] = useState(0);
  let chapters = useApi<Chapters>(`/api/files/${id}/chapters?v=${tick}`);
  let matches = useApi<Matches>(`/api/files/${id}/speakers/matches?v=${tick}`);
  let described = useApi<{access: string; published: string | null}>(`/api/files/${id}/description?v=${tick}`);
  let analysis = useAnalysis(id, tick);
  let garbled = useApi<Garbled>(`/api/files/${id}/garbled?v=${tick}`);
  // only some voices' parts transcribed (known voices only, a voice rule): said with a badge
  let [known, setKnown] = useState<KnownOnly | null>(null);
  useEffect(() => {
    let stop = false;
    post<{items: Record<string, {voices?: KnownOnly | null}>} | null>('/api/files/prep', {ids: [id]})
      .then(d => !stop && setKnown(d?.items?.[String(id)]?.voices ?? null), () => {});
    return () => {
      stop = true;
    };
  }, [id, tick, res.data?.media?.status]);
  let [repairing, setRepairing] = useState(false);
  let [hideGarbled, setHideGarbled] = useState(false);
  let [want, setWant] = useState<{key: string; n: number} | null>(params.get('tab') ? {key: params.get('tab')!, n: 0} : null);
  let [shownPanels, setShownPanels] = useState<string[]>([]);
  let page = useRef<HTMLDivElement>(null);
  let [width, setWidth] = useState(() => Math.max(320, window.innerWidth - 300));
  let [editMode, setEditMode] = useState(false);
  let [find, setFind] = useState(params.get('q') || '');
  let [findAt, setFindAt] = useState(0);
  let [follow, setFollow] = useState(true);
  let [tags, setTags] = useState(true);
  let [translation, setTranslation] = useState(false);
  let [skipSilence, setSkipSilence] = useState(false);
  let [fix, setFix] = useState<number[] | null | false>(false);
  let [noteFor, setNoteFor] = useState<number | null>(null);
  let [hlFor, setHlFor] = useState<{id: number; comment: boolean} | null>(null);
  let [renaming, setRenaming] = useState<string | null>(null);
  let [subtitles, setSubtitles] = useState(false);
  let [clip, setClip] = useState<{t0: number; t1: number; key: number} | null>(null);
  let [titleEdit, setTitleEdit] = useState<string | null>(null);
  let batch = useBatch(() => res.reload());
  let work = useJob(() => changed());
  let copies = useCopies(id, () => {
    setTick(t => t + 1);
    openTab('copies');
  });
  let [copyKind, setCopyKind] = useState<CopyKind | null>(null);
  let side = useRef<HTMLDivElement>(null);
  let findBox = useRef<HTMLDivElement>(null);
  let doc = res.data;
  useLayoutEffect(() => {
    let el = page.current;
    if (!el) {
      return;
    }
    let ro = new ResizeObserver(([e]) => setWidth(e.contentRect.width));
    ro.observe(el);
    return () => ro.disconnect();
  }, [!!doc]);

  useEffect(() => {
    logActivity('view', id);
  }, [id]);
  // (a video plays its picture too, on the screen above the transcript)
  let plugged = usePluginPanels(doc?.media.has_video ? 'video' : 'audio', `m${id}`);
  let track = useMemo(() => doc ? {id, name: doc.media.name, duration: doc.media.duration, video: !!doc.media.has_video} : null, [doc, id]);
  useEffect(() => {
    let t = params.get('t');
    if (track && t != null && player.track?.id !== id) {
      player.play(track, Math.max(0, Number(t) - 0.5));
    }
  }, [track]);
  // "/" finds in the transcript
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      let el = e.target as HTMLElement;
      if (e.key === '/' && !['INPUT', 'TEXTAREA'].includes(el.tagName) && !el.isContentEditable) {
        e.preventDefault();
        findBox.current?.querySelector('input')?.focus();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  let here = player.track?.id === id;
  let time = here ? player.time : Number(params.get('t') || 0);
  // skip silence: jump over gaps between lines (more than a second) while playing
  useEffect(() => {
    if (!skipSilence || !here || !player.playing || !doc) {
      return;
    }
    if (activeIndex(doc.segments, time) >= 0) {
      return;
    }
    let next = doc.segments.find(s => s.t0 > time);
    if (next && next.t0 - time > 1.0) {
      player.seek(next.t0 - 0.2);
    }
  }, [time, skipSilence, here, player.playing, doc]);

  // one colour per person: two speakers named as the same person share it (ADR-093)
  let slots = useMemo(() => {
    let voice = new Map((doc?.speakers || []).map(s => [s.label, s.voice]));
    return personSlots(doc ? [...doc.speakers.map(s => s.label), ...doc.segments.map(s => s.speaker)] : [], l => voice.get(l));
  }, [doc]);
  let names = useMemo(() => new Map((doc?.speakers || []).map(s => [s.label, s.voice || s.label])), [doc]);
  let lines = useMemo(() => new Map((analysis.data?.lines || []).map(l => [l.idx, l] as [number, LineInfo])), [analysis.data]);
  let found = useMemo(() => (doc ? findLines(doc.segments, find) : []), [doc, find]);
  let summaryDoc = doc?.ai_docs.find(d => d.workflow === 'summary');
  let summary = useApi<{content: string}>(summaryDoc ? `/api/docs/${summaryDoc.id}` : null);
  let tldr = useMemo(() => (summary.data ? parseSummary(summary.data.content).tldr.replace(/\*\*/g, '') : ''), [summary.data]);
  // the floating Ask button opens the chat; once the chat is open and on screen it would only cover its prompt
  let sideSeen = useInView(side, !!doc && !!track);

  if (res.error) {
    return <div className="fu-page"><ErrorNote error={res.error} onRetry={res.reload} /></div>;
  }
  if (!doc || !track) {
    return <Loading />;
  }
  let m = doc.media;
  let dur = m.duration || 0;
  let items = chapters.data?.items || [];
  let at = currentChapter(items, time);
  let aiReady = !!info?.ai.ready;
  let seek = (t: number) => {
    if (here) {
      player.seek(t);
    } else {
      player.play(track!, t);
    }
  };
  function changed() {
    res.reload();
    setTick(t => t + 1);
  }
  async function mark(sel: Selected, color: HLColor, comment: boolean) {
    try {
      let r = await post<{id: number}>(`/api/files/${id}/highlights`, {idx0: sel.idx0, off0: sel.off0, idx1: sel.idx1, off1: sel.off1, color});
      changed();
      if (comment) {
        setHlFor({id: r.id, comment: true});
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  }
  // a clip of these lines, or of the line being said (ten seconds where nobody speaks)
  let clipOf = (i0?: number, i1 = i0) => {
    let segs = doc!.segments;
    let now = activeIndex(segs, time);
    let a = segs.find(s => s.idx === (i0 ?? now));
    let b = segs.find(s => s.idx === (i1 ?? now));
    setClip(a && b ? {t0: a.t0, t1: b.t1, key: Date.now()} : {t0: time, t1: dur ? Math.min(dur, time + 10) : time + 10, key: Date.now()});
  };
  let openTab = (k: string) => setWant({key: k, n: Date.now()});
  let onSpeaker = async (label: string, a: SpeakerAction) => {
    let sp = doc!.speakers.find(s => s.label === label);
    if (!sp) {
      return;
    }
    if (a.kind === 'profile' && sp.voice) {
      navigate(`/people/${encodeURIComponent(sp.voice)}`);
    } else if (a.kind === 'rename') {
      setRenaming(label);
    } else {
      try {
        if (a.kind === 'is') {
          await post('/api/speakers/name', {ids: [sp.id], name: a.name});
          ToastQueue.positive(`${label} is ${a.name}`, {timeout: 3000});
        } else if (a.kind === 'unname') {
          await post('/api/speakers/unname', {ids: [sp.id]});
          ToastQueue.positive(`No longer ${sp.voice}`, {timeout: 3000});
        }
        changed();
      } catch (e: any) {
        ToastQueue.negative(e.message);
      }
    }
  };
  let [statusLabel, statusTone] = STATUS[m.kind || 'unprocessed'] || [m.kind || 'Unknown', 'neutral'];
  let access = described.data?.access || 'private';
  let lay = pageLayout(width);
  let panel = (k: string): ReactNode => {
    switch (k) {
      case 'summary':
        return <SummaryPanel doc={doc} onSeek={seek} onChanged={changed} aiReady={aiReady} />;
      case 'speakers':
        return <SpeakersPanel doc={doc} slots={slots} matches={matches.data ?? null} onSeek={seek} onChanged={changed} />;
      case 'entities':
        return <EntitiesPanel analysis={analysis.data ?? null} onFind={t => {
          setEditMode(false);
          setFind(t);
          setFindAt(0);
        }} />;
      case 'facts':
      case 'questions':
        return <FactsPanel target={`m${id}`} kind={k} tick={tick} onSeek={seek} />;
      case 'graph':
        return (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
            <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
              <Button size="S" variant="secondary" onPress={() => batch.open('graph', {ids: [id]}, 1)}>Refine with AI…</Button>
              <Link href={`/graph?scope=file&ref=${id}`}>Open in the graph</Link>
            </div>
            <ScopedGraph scope="file" refId={id} height={380} compact />
          </div>
        );
      case 'similar':
        return <SimilarPanel fileId={id} />;
      case 'chat':
        // Ask, kept to this recording: its own conversations, each with its own sources and settings
        return (
          <AskPanel
            scope={{file_id: id}}
            suggestions={['What is this conversation about?', 'What was decided, and who will do what?', 'What dates and amounts come up?']}
            placeholder="Ask about this recording"
            height="fit" />
        );
      case 'notes':
        return <NotesPanel doc={doc} onSeek={seek} onChanged={changed} onNote={idx => setNoteFor(idx)} onOpenHighlight={hid => setHlFor({id: hid, comment: false})} />;
      case 'page':
        return <NotesPage target={`m${id}`} title={m.title || stem(m.name)} height={560} compact />;
      case 'links':
        return <Linked of={`m${id}`} heading={false} />;
      case 'tags':
        return <TagsPanel fileId={id} onChanged={changed} />;
      case 'fields':
        return <FieldsPanel target={`m${id}`} onChanged={changed} />;
      case 'history':
        return <History fileId={id} onChanged={changed} />;
      case 'files':
        return <FilesPanel doc={doc} />;
      case 'copies':
        return <CopiesPanel fileId={id} name={m.title || m.name} original={m.has_video ? `/media/${id}?video=1` : undefined} tick={tick} copies={copies} onMake={setCopyKind} />;
      case 'faces':
        return <FacesPanel fileId={id} tick={tick} onSeek={seek} />;
      case 'found':
        return <FoundPanel target={`m${id}`} kind={m.has_video ? 'video' : 'audio'} onSeek={seek} />;
      case 'objects':
        return <ObjectsPanel target={`m${id}`} kind={m.has_video ? 'video' : 'audio'} tick={tick} onSeek={seek} />;
      case 'datasets':
        return <DatasetsPanel target={`m${id}`} tick={tick} onSeek={seek} />;
      case 'metadata':
        return <Describe doc={doc} analysis={analysis.data ?? null} tldr={tldr} onSaved={changed} />;
      case 'analysis':
        return <AnalysisView target={`m${id}`} onSeek={seek} />;
      case 'steps':
        return <StepsReview target={`m${id}`} onSeek={seek} />;
      case 'iiif':
        return <IIIFPanel fileId={id} published={described.data?.published || null} onAccess={() => openTab('metadata')} />;
      case 'details':
        return <Details doc={doc} onChanged={changed} onSeek={seek} />;
      case 'ai':
        return <AINotes run={runOnFile(id)} listUrl={`/api/docs?file=${id}`} onRan={changed} />;
      case 'mood':
        return <Insights fileId={id} analysis={analysis} onSeek={seek} onChanged={changed} />;
      case 'words':
        return (
          <WordCloud source={`/api/words?file=${id}`} caption="Pick a word to find it in the transcript." onWord={w => {
            setEditMode(false);
            setFind(w);
            setFindAt(0);
          }} />
        );
      case 'activity':
        return <Activity id={id} />;
    }
    return null;
  };
  let saveTitle = async () => {
    try {
      await patch(`/api/files/${id}/meta`, {title: (titleEdit || '').trim()});
      setTitleEdit(null);
      changed();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };

  return (
    <div className="fu-page fu-filepage" data-width="full" ref={page}>
      <nav aria-label="Where it is" className={style({display: 'flex', gap: 8, alignItems: 'center', font: 'ui-sm', color: 'neutral-subdued', flexWrap: 'wrap'})}>
        <Link href="/search" isQuiet variant="secondary">Library</Link>
        <span aria-hidden>›</span>
        <Link href={`/search?f.folder=${encodeURIComponent(m.dir)}`} isQuiet variant="secondary">{m.dir.split('/').filter(Boolean).pop() || m.dir}</Link>
        <span aria-hidden>›</span>
        <span aria-current="page">{m.title || stem(m.name)}</span>
      </nav>

      {m.kind === 'failed' && <FailedNote id={id} status={m.status} />}
      <header className={style({display: 'flex', flexWrap: 'wrap', gap: 16, alignItems: 'start', justifyContent: 'space-between'})}>
        <div className={style({display: 'flex', gap: 16, alignItems: 'start', minWidth: 0, flexGrow: 1, flexBasis: 480})}>
        <CoverArt fileId={id} tick={tick} />
        <div className={style({display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0, flexGrow: 1})}>
          {titleEdit == null ? (
            <div className={style({display: 'flex', alignItems: 'center', gap: 8, minWidth: 0})}>
              <h1 className={style({font: 'title-2xl', margin: 0, overflowWrap: 'anywhere'})}>{m.title || stem(m.name)}</h1>
              <ActionButton isQuiet aria-label="Rename" onPress={() => setTitleEdit(m.title || stem(m.name))}><Edit /></ActionButton>
            </div>
          ) : (
            <div className={style({display: 'flex', alignItems: 'end', gap: 8})}>
              <TextField aria-label="Title" value={titleEdit} onChange={setTitleEdit} autoFocus size="L" styles={style({flexGrow: 1, maxWidth: 720})}
                onKeyDown={e => {
                  if (e.key === 'Enter') {
                    saveTitle();
                  } else if (e.key === 'Escape') {
                    setTitleEdit(null);
                  }
                }} />
              <Button variant="accent" onPress={saveTitle}>Save</Button>
              <Button variant="secondary" onPress={() => setTitleEdit(null)}>Cancel</Button>
            </div>
          )}
          <div className={style({display: 'flex', flexWrap: 'wrap', gap: 16, alignItems: 'center', font: 'ui-sm', color: 'neutral-subdued'})}>
            <span className={metaItem}><Folder />{m.dir.split('/').filter(Boolean).pop() || m.dir}</span>
            {m.dated && <span className={metaItem} title={dateTime(m.dated)}><Calendar />{dateTime(m.dated)}</span>}
            <span className={metaItem}><Clock />{clock(dur)}</span>
            <span className={metaItem} title={m.path} style={{maxWidth: '100%', minWidth: 0}}><FileText /><code className={style({font: 'code-xs', maxWidth: 320, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap'})}>{m.path}</code></span>
            {m.model && <span className={metaItem}><Code />{String(m.model)}{m.language ? ` · ${language(m.language)}` : ''}</span>}
            <span className={statusBadge({tone: statusTone})}>{statusLabel}</span>
            <KnownOnlyBadge voices={known} />
            {known && (
              <ActionButton size="S" onPress={() => transcribeRest(id, m.title || m.name, changed)}>
                <Text>Transcribe the rest</Text>
              </ActionButton>
            )}
            <PrepMarks labels marks={prepMarks({restore: m.restore?.steps || [], measured: m.quality || {}, reused_from: null, reused_from_name: null, reused_parts: 0, reused_s: 0}, m.speech, false)} />
            <ClassControl fileId={id} tick={tick} onChanged={changed} onJob={j => work.follow(j)} />
            {m.reused_from && (
              <span className={metaItem} title="The same recording was transcribed before as another file: its transcript became this one's, and nothing was transcribed. Changing one leaves the other as it is.">
                Transcript from&nbsp;<Link href={`/file/${m.reused_from}`} isQuiet>{stem(m.reused_from_name || `#${m.reused_from}`)}</Link>
              </span>
            )}
            {!!m.reused_parts?.length && m.reused_parts.map(p => (
              <span key={`${p.media_id}-${p.start}`} className={metaItem} title={`The sound from ${clock(p.start)} to ${clock(p.end)} is the same as in ${p.name} from ${clock(p.at)}: its ${plural(p.lines, 'line')} there were taken from it, not transcribed again.`}>
                {clock(p.start)}–{clock(p.end)} from&nbsp;<Link href={`/file/${p.media_id}?t=${Math.floor(p.at)}`} isQuiet>{stem(p.name)}</Link>
              </span>
            ))}
            <button type="button" className={accessBadge} onClick={() => openTab('metadata')} title="Who sees it">
              {access === 'public' ? <GlobeGrid /> : <Lock />}{access === 'public' ? 'Public' : access === 'restricted' ? 'Restricted' : 'Private'}
            </button>
          </div>
          <Recorded target={`m${id}`} />
        </div>
        </div>
        <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center'})}>
          <HearMenu target={`m${id}`} name={m.title || stem(m.name)} />
          <ActionButton onPress={() => navigate(`/file/${id}/page`)}><FileText /><Text>Page</Text></ActionButton>
          <DialogTrigger>
            <ActionButton><Share /><Text>Share / Embed</Text></ActionButton>
            <ShareDialog fileId={id} time={time} published={described.data?.published || null} />
          </DialogTrigger>
          <MenuTrigger>
            <ActionButton><Download /><Text>Export</Text></ActionButton>
            <Menu onAction={k => download(`/api/files/${id}/export?format=${k}`)}>
              <MenuSection>
                <Header><MenuHeading>Transcript</MenuHeading></Header>
                {EXPORTS.slice(0, 7).map(([k, label]) => <MenuItem key={k} id={k}>{label}</MenuItem>)}
              </MenuSection>
              <MenuSection>
                <Header><MenuHeading>More</MenuHeading></Header>
                {EXPORTS.slice(7).map(([k, label]) => <MenuItem key={k} id={k}>{label}</MenuItem>)}
              </MenuSection>
            </Menu>
          </MenuTrigger>
          <CopyMenu video={!!m.has_video} stereo={!!m.channels && !['1', 'mono'].includes(String(m.channels))} busy={!!copies.now} onPick={setCopyKind} />
          <MenuTrigger>
            <ActionButton><Refresh /><Text>Reprocess</Text></ActionButton>
            <Menu onAction={k => {
              if (k === 'reprocess') {
                batch.open('reprocess', {ids: [id]}, 1);
              } else if (k === 'listen') {
                work.start(() => post(`/api/files/${id}/listen`));
              } else if (k === 'chapters' || k === 'summary') {
                work.start(() => runOnFile(id)(String(k)));
              } else if (k === 'files') {
                work.start(() => post('/api/reprocess', {ids: [id], actions: ['files']}));
              } else if (k === 'repair') {
                setRepairing(true);
              } else if (k === 'subtitles') {
                setSubtitles(true);
              } else if (k === 'rest') {
                transcribeRest(id, m.title || m.name, changed);
              }
            }}>
              <MenuItem id="reprocess"><Text>Transcribe again, speakers, voices…</Text></MenuItem>
              <MenuItem id="rest" isDisabled={m.kind !== 'ok'}><Text>{known ? 'Transcribe the rest (the parts left out)' : 'Transcribe the rest'}</Text></MenuItem>
              <MenuItem id="subtitles"><Text>Use subtitles made elsewhere…</Text></MenuItem>
              <MenuItem id="listen"><Text>Listen for moods and sounds</Text></MenuItem>
              <MenuItem id="summary" isDisabled={!aiReady}><Text>Summarize with AI</Text></MenuItem>
              <MenuItem id="chapters" isDisabled={!aiReady}><Text>Make chapters with AI</Text></MenuItem>
              <MenuItem id="files"><Text>Rewrite the files next to it</Text></MenuItem>
              <MenuItem id="repair" isDisabled={!garbled.data?.lines.length}><Text>{`Repair garbled lines${garbled.data?.lines.length ? ` (${garbled.data.lines.length})` : ''}…`}</Text></MenuItem>
            </Menu>
          </MenuTrigger>
          {m.exists && <VaultButton id={`m${id}`} name={m.title || m.name} onChanged={changed} />}
          <MenuTrigger>
            <ActionButton aria-label="More"><More /></ActionButton>
            <Menu onAction={k => {
              if (k === 'collection') {
                batch.open('collection', {ids: [id]}, 1);
              } else if (k === 'forget') {
                batch.open('forget', {ids: [id]}, 1);
              } else {
                openTab(String(k));
              }
            }}>
              <MenuItem id="collection"><Text>Add to a collection…</Text></MenuItem>
              <MenuItem id="metadata"><Text>Archival description…</Text></MenuItem>
              <MenuItem id="history"><Text>History</Text></MenuItem>
              <MenuItem id="forget"><Text>Forget this recording…</Text></MenuItem>
            </Menu>
          </MenuTrigger>
        </div>
      </header>

      <JobProgress job={work} title="Working on it" onCancel={work.cancel} />
      {!shownPanels.includes('copies') && <CopyProgress copies={copies} />}
      {!!doc.collections.length && (
        <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', font: 'ui-sm', alignItems: 'center'})}>
          <span className={style({color: 'neutral-subdued'})}>In</span>
          {doc.collections.map(c => <ActionButton key={c.id} size="S" isQuiet onPress={() => navigate(`/collections/${c.id}`)}><Text>{c.name}</Text></ActionButton>)}
        </div>
      )}
      <DuplicateNote fileId={id} onChanged={changed} />
      {doc.names_changed && (
        <InlineAlert variant="informative">
          <Heading>Speaker names changed since its files were written</Heading>
          <Content>
            <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
              <span>The transcript and subtitles next to the recording still have the old names.</span>
              <Button size="S" variant="secondary" isPending={work.running}
                onPress={() => work.start(() => post('/api/reprocess', {ids: [id], actions: ['files']}))}>Rewrite them</Button>
            </div>
          </Content>
        </InlineAlert>
      )}
      {!m.exists && m.plays_from !== 'copy' && <ErrorNote error="The recording's file isn't where it was: it can't be played or re-processed until it's back." />}
      {!m.exists && m.plays_from === 'copy' && (
        <InlineAlert variant="informative">
          <Heading>Playing the copy</Heading>
          <Content>The file isn't on this computer, so it plays from its copy in your storage, streamed as it plays. Its transcript, people and notes are all here as before.</Content>
        </InlineAlert>
      )}

      <div className={style({display: 'grid', gap: 24, alignItems: 'start'})} style={{gridTemplateColumns: lay.below
        ? 'minmax(0, 1fr)' : `${lay.chapters ? '220px ' : ''}minmax(0, 1fr) ${lay.side}px`}}>
        {lay.chapters && (
          <aside className={style({alignSelf: 'start'})}>
            <ChapterList fileId={id} chapters={chapters.data ?? null} time={time} onSeek={seek} onChanged={changed} aiReady={aiReady}
              onMakeWithAI={() => work.start(() => runOnFile(id)('chapters'))} />
          </aside>
        )}

        <div className={style({display: 'flex', flexDirection: 'column', gap: 16, minWidth: 0})}>
          {!lay.chapters && (
            <ChapterList fileId={id} chapters={chapters.data ?? null} time={time} onSeek={seek} onChanged={changed} aiReady={aiReady} compact
              onMakeWithAI={() => work.start(() => runOnFile(id)('chapters'))} />
          )}
          <Tracks fileId={id} speakers={doc.speakers.length > 1} main={!!m.has_video && (
            <Screen fileId={id} captionQuery={`?v=${tick}-${doc.edits}${translation ? '&translation=1' : ''}`}
              onPlay={() => (here ? player.toggle() : player.play(track!, time))} />
          )} />
          <section aria-label="Player" className="fu-section" data-attn="medium" ref={ownPlayer}>
            <div className={style({display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap'})}>
              <button type="button" className={bigPlay} style={{'--iconPrimary': 'white'} as any} aria-label={here && player.playing ? 'Pause' : 'Play'} disabled={!m.playable && !m.has_video}
                onClick={() => (here ? player.toggle() : player.play(track!, time))}>
                {here && player.playing ? <Pause /> : <Play />}
              </button>
              <ActionButton isQuiet aria-label="Back 10 seconds" onPress={() => seek(Math.max(0, time - 10))}><StepBackward /></ActionButton>
              <ActionButton isQuiet aria-label="Forward 10 seconds" onPress={() => seek(Math.min(dur || time + 10, time + 10))}><StepForward /></ActionButton>
              <span className={style({font: 'ui', fontWeight: 'bold'})}>{clock(time)} <span className={style({fontWeight: 'normal', color: 'neutral-subdued'})}>/ {clock(dur)}</span></span>
              {at >= 0 && <span className={style({font: 'ui-sm', color: 'neutral-subdued', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', minWidth: 0})}>{at + 1} · {items[at].title}</span>}
              <span className={style({flexGrow: 1})} />
              <ActionButton size="S" aria-label={`Speed ${player.rate}×`} onPress={() => player.setRate(SPEEDS[(SPEEDS.indexOf(player.rate) + 1) % SPEEDS.length] || 1)}>
                <Text>{`${player.rate}×`}</Text>
              </ActionButton>
              <ActionButton size="S" onPress={() => clipOf()}><Text>Keep a clip</Text></ActionButton>
              <Switch isSelected={skipSilence} onChange={setSkipSilence} size="S">Skip silence</Switch>
              <VoiceControls />
            </div>
            <PlayerWave fileId={id} tick={tick} duration={dur || doc.segments[doc.segments.length - 1]?.t1 || 1} turns={doc.turns}
              slots={slots} names={names} time={time} audio={here ? player.audio : null} playing={here && player.playing} onSeek={seek} />
            <Timeline turns={doc.turns} duration={dur || doc.segments[doc.segments.length - 1]?.t1 || 1} slots={slots} names={names}
              chapters={items} time={time} onSeek={seek} />
          </section>

          <section aria-label="Transcript" className="fu-section" data-attn="high">
            <div className={style({display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap'})}>
              <span className={style({font: 'title'})}>Transcript</span>
              <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>
                {[plural(doc.segments.length, 'line'), m.model, m.language ? language(m.language) : ''].filter(Boolean).join(' · ')}
              </span>
              <span className={style({flexGrow: 1})} />
              {!editMode && (
                <div ref={findBox} className={style({display: 'flex', alignItems: 'center', gap: 4})}>
                  <SearchField aria-label="Find in the transcript (/)" placeholder="Find  /" value={find} onChange={v => {
                    setFind(v);
                    setFindAt(0);
                  }} onSubmit={() => setFindAt(a => a + 1)} size="S" styles={style({width: 200})} />
                  {find.trim().length >= 2 && (
                    <>
                      <span className={style({font: 'ui-xs', color: 'neutral-subdued', minWidth: 48, textAlign: 'center'})}>
                        {found.length ? `${(((findAt % found.length) + found.length) % found.length) + 1} of ${found.length}` : 'none'}
                      </span>
                      <ActionButton size="S" isQuiet aria-label="Previous" isDisabled={!found.length} onPress={() => setFindAt(a => a - 1)}><Text>↑</Text></ActionButton>
                      <ActionButton size="S" isQuiet aria-label="Next" isDisabled={!found.length} onPress={() => setFindAt(a => a + 1)}><Text>↓</Text></ActionButton>
                    </>
                  )}
                </div>
              )}
              {!editMode && <ToggleButton size="S" isSelected={follow} onChange={setFollow}><Text>Follow playback</Text></ToggleButton>}
              {!editMode && <ToggleButton size="S" isSelected={tags} onChange={setTags}><Text>Tags</Text></ToggleButton>}
              {!editMode && doc.segments.some(s => s.translation) && <ToggleButton size="S" isSelected={translation} onChange={setTranslation}><Text>Translation</Text></ToggleButton>}
              <ToggleButton size="S" isSelected={editMode} onChange={setEditMode}><Edit /><Text>Edit</Text></ToggleButton>
            </div>
            {!editMode && !hideGarbled && garbled.data && (
              <GarbledNotice g={garbled.data} onRepair={() => setRepairing(true)} onDismiss={() => setHideGarbled(true)} />
            )}
            {editMode ? (
              <Transcript doc={doc} slots={slots} names={names} time={time} playing={here && player.playing} onPlay={seek}
                onChanged={changed} onFix={l => setFix(l)} initialFilter={find} onNote={idx => setNoteFor(idx)} />
            ) : (
              <Reading doc={doc} slots={slots} names={names} lines={lines} matches={matches.data ?? null} chapters={items}
                time={time} playing={here && player.playing} follow={follow} find={find} findAt={findAt} tags={tags} translation={translation}
                onSeek={seek} onSpeaker={onSpeaker} onNote={idx => setNoteFor(idx)}
                highlights={doc.highlights} onMark={mark} onClip={sel => clipOf(sel.idx0, sel.idx1)} onOpenHighlight={hid => setHlFor({id: hid, comment: false})}
                garbled={new Map((garbled.data?.lines || []).map(l => [l.idx, l.reasons.join('; ') || 'reads garbled']))} />
            )}
          </section>
        </div>

        <div ref={side} className={style({alignSelf: 'start', minWidth: 0})}>
          <PanelDeck key={plugged.tabs.length} tabs={[...PANELS, ...plugged.tabs]} render={k => panel(k) ?? plugged.panel(k)} columns={lay.columns} slots={lay.slots} defaults={FIRST_PANELS} want={want}
            storageKey="fusion.file.panels" label="About this recording" onShown={setShownPanels} />
        </div>
      </div>

      {!(shownPanels.includes('chat') && sideSeen) && (
        <button type="button" className={askButton} style={{'--iconPrimary': 'white'} as any} onClick={() => openTab('chat')}>
          <Chat /> Ask
        </button>
      )}

      <DialogContainer onDismiss={() => setFix(false)}>
        {fix !== false && <FixDialog fileId={id} lines={fix} count={fix ? fix.length : doc.segments.length} onApplied={changed} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setSubtitles(false)}>
        {subtitles && <Subtitles fileId={id} onDone={changed} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setClip(null)}>
        {/* (the container keeps the one that closed: a new clip starts afresh) */}
        {clip && <ClipForm key={clip.key} media={id} t0={clip.t0} t1={clip.t1} now={() => (here ? player.audio?.currentTime ?? time : time)} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setNoteFor(null)}>
        {noteFor != null && <NoteDialog fileId={id} idx={noteFor} line={doc.segments.find(s => s.idx === noteFor)?.text || ''} onDone={changed} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setHlFor(null)}>
        {hlFor != null && doc.highlights?.some(h => h.id === hlFor.id) && (
          <HighlightDialog fileId={id} h={doc.highlights.find(h => h.id === hlFor.id)!} startComment={hlFor.comment} onChanged={changed} onSeek={seek} />
        )}
      </DialogContainer>
      <DialogContainer onDismiss={() => setCopyKind(null)}>
        {copyKind && <CopyDialog kind={copyKind} lines={doc.segments} original={m.has_video ? `/media/${id}?video=1` : undefined} translated={doc.segments.some(l => l.translation)} onCreate={(p, k) => copies.start(k, p)} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setRepairing(false)}>
        {repairing && garbled.data && <RepairDialog fileId={id} g={garbled.data} onDone={changed} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setRenaming(null)}>
        {renaming != null && <NameSpeaker speaker={doc.speakers.find(s => s.label === renaming)!} onDone={changed} />}
      </DialogContainer>
      {batch.dialogs}
    </div>
  );
}

// Whether the element is (at least partly) on screen; `ready` re-attaches once it has rendered.
function useInView(ref: RefObject<HTMLElement | null>, ready: boolean) {
  let [seen, setSeen] = useState(false);
  useEffect(() => {
    let el = ref.current;
    if (!ready || !el) {
      return;
    }
    let observer = new IntersectionObserver(([e]) => setSeen(e.isIntersecting), {threshold: 0.15});
    observer.observe(el);
    return () => observer.disconnect();
  }, [ref, ready]);
  return seen;
}

function NameSpeaker({speaker, onDone}: {speaker: FileDoc['speakers'][number]; onDone: () => void}) {
  let [to, setTo] = useState(speaker.voice && !speaker.voice.startsWith('Unknown ') ? speaker.voice : '');
  // the dialog itself
  return (
    <SpeakerNameDialog label={speaker.label} value={to} onChange={setTo} onSave={async () => {
      try {
        await post('/api/speakers/name', {ids: [speaker.id], name: to.trim()});
        ToastQueue.positive(`Named ${to.trim()}`, {timeout: 3000});
        onDone();
      } catch (e: any) {
        ToastQueue.negative(e.message);
      }
    }} />
  );
}

function SpeakerNameDialog({label, value, onChange, onSave}: {label: string; value: string; onChange: (v: string) => void; onSave: () => void}) {
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">Who is {label}?</Heading>
          <Content>
            <TextField label="Name" value={value} onChange={onChange} autoFocus styles={style({width: 'full'})}
              description="Names them in every recording where this voice speaks." />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!value.trim()} onPress={() => {
              close();
              onSave();
            }}>Save</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function Activity({id}: {id: number}) {
  let a = useApi<{stats: Record<string, number>; feed: {at: number; action: string; detail: any; source: string}[]}>(`/api/files/${id}/activity`);
  if (!a.data) {
    return <Loading />;
  }
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <div className={style({display: 'flex', gap: 24, flexWrap: 'wrap'})}>
        {Object.entries(a.data.stats).map(([k, v]) => (
          <div key={k} className={style({display: 'flex', flexDirection: 'column'})}>
            <span className={style({font: 'heading'})}>{Number(v || 0).toLocaleString()}</span>
            <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{k.replace(/_/g, ' ')}</span>
          </div>
        ))}
      </div>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        {a.data.feed.map((e, i) => (
          <div key={i} className={style({display: 'flex', gap: 12, font: 'body-sm'})}>
            <span className={style({color: 'neutral-subdued', minWidth: 96})}>{ago(e.at)}</span>
            <span>{e.action}{e.detail ? `: ${typeof e.detail === 'string' ? e.detail : Object.entries(e.detail).map(([k, v]) => `${k} ${typeof v === 'object' ? JSON.stringify(v) : v}`).join(', ')}` : ''}</span>
          </div>
        ))}
        {!a.data.feed.length && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Nothing yet.</span>}
      </div>
    </div>
  );
}

const metaItem = style({display: 'inline-flex', alignItems: 'center', gap: 4});

const statusBadge = style({
  font: 'ui-xs',
  fontWeight: 'bold',
  paddingX: 8,
  paddingY: 2,
  borderRadius: 'full',
  color: {tone: {positive: 'positive-1000', informative: 'informative-1000', negative: 'negative-1000', notice: 'notice-1000', neutral: 'neutral'}},
  backgroundColor: {tone: {positive: 'positive-subtle', informative: 'informative-subtle', negative: 'negative-subtle', notice: 'notice-subtle', neutral: 'gray-100'}}
});

const accessBadge = style({
  display: 'inline-flex',
  alignItems: 'center',
  gap: 4,
  font: 'ui-xs',
  color: 'neutral',
  paddingX: 8,
  paddingY: 2,
  borderRadius: 'full',
  borderWidth: 1,
  borderStyle: 'solid',
  borderColor: 'gray-300',
  backgroundColor: 'transparent',
  cursor: 'pointer'
});

const bigPlay = style({
  width: 48,
  height: 48,
  borderRadius: 'full',
  borderWidth: 0,
  display: 'flex',
  alignItems: 'center',
  justifyContent: 'center',
  backgroundColor: 'accent',
  cursor: 'pointer'
});

const askButton = style({
  position: 'fixed',
  insetEnd: 24,
  bottom: 96,
  zIndex: 3,
  display: 'flex',
  alignItems: 'center',
  gap: 8,
  paddingX: 20,
  height: 48,
  borderRadius: 'full',
  borderWidth: 0,
  font: 'ui-lg',
  fontWeight: 'bold',
  color: 'white',
  backgroundColor: 'accent',
  boxShadow: 'elevated',
  cursor: 'pointer'
});

function FailedNote({id, status}: {id: number; status?: string}) {
  let [open, setOpen] = useState(false);
  return (
    <InlineAlert variant="negative">
      <Heading>Its last run failed</Heading>
      <Content>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          {status && <span className={style({overflowWrap: 'anywhere'})}>{status}</span>}
          <div className={style({display: 'flex', gap: 8})}>
            <Button variant="secondary" size="S" onPress={() => setOpen(true)}>Why it failed</Button>
            <Button variant="accent" size="S" onPress={async () => {
              try {
                let msg = await retry({ids: [id]});
                if (msg) {
                  ToastQueue.positive(msg, {timeout: 4000});
                }
              } catch (e: any) {
                ToastQueue.negative(e.message);
              }
            }}>Try again</Button>
          </div>
        </div>
      </Content>
      <DialogContainer onDismiss={() => setOpen(false)}>
        {open && <FailureDialog id={id} />}
      </DialogContainer>
    </InlineAlert>
  );
}

/** A recording hidden as a duplicate: of what, and Undo (it's back in the library as it was). */
function DuplicateNote({fileId, onChanged}: {fileId: number; onChanged: () => void}) {
  let res = useApi<{duplicate: {of_id: number | null; of_name: string | null; of_title: string | null; how: string; score: number | null; by: string; at: number} | null}>(`/api/files/${fileId}/duplicate`);
  let d = res.data?.duplicate;
  if (!d) {
    return null;
  }
  let of = d.of_title || (d.of_name || '').replace(/\.[^.]+$/, '');
  return (
    <InlineAlert variant="notice">
      <Heading>Hidden as a duplicate</Heading>
      <Content>
        <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
          <span>
            {'Of '}
            {d.of_id ? <a href={`/file/${d.of_id}`} onClick={e => {
              e.preventDefault();
              navigate(`/file/${d!.of_id}`);
            }}>{of}</a> : 'a recording that’s gone'}
            {` (${d.how}${d.score != null ? `, ${Math.round(d.score * 1000) / 10}% alike` : ''}). It's kept here, out of the library, search and collections.`}
          </span>
          <ActionButton size="S" onPress={async () => {
            await post('/api/dedup/undo', {ids: [fileId]});
            res.reload();
            onChanged();
          }}><Text>Undo: put it back</Text></ActionButton>
        </div>
      </Content>
    </InlineAlert>
  );
}
