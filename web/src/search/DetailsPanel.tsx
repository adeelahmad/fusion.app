// What Fusion knows about one file, beside a list (or over it on a phone): what it is, what you can do with it, a
// player, then everything found in it, each part folded to one line until it's opened. The parts are the same ones the
// file's own page has, so what's changed here is changed there.
import {ReactNode, useMemo, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {DialogContainer, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {useApi, FileDoc} from '../api';
import {Linked} from '../mention/Linked';
import {useInfo} from '../App';
import {useBatch} from '../components/Batch';
import {JobProgress} from '../components/bits';
import {LikeThis} from '../components/LikeThis';
import {ErrorNote} from '../components/Page';
import {buildQa} from '../datasets/buildqa';
import {download} from '../download';
import {clock, date, dateTime, duration, language, plural, size} from '../format';
import {useJob} from '../jobs';
import {NotesPage} from '../notes/NotesPage';
import {FactsPanel} from '../pages/file/Facts';
import {ObjectsOf, ObjectsPanel} from '../pages/file/Objects';
import {FoundPanel} from '../found/Found';
import {FixDialog} from '../pages/file/FixDialog';
import {runOnFile} from '../pages/file/AINotes';
import {ChapterList, Chapters} from '../pages/file/Chapters';
import {History} from '../pages/file/History';
import {Insights, useAnalysis} from '../pages/file/Insights';
import {TagsPanel} from '../pages/file/Library';
import {Matches} from '../pages/file/Reading';
import {ShareDialog} from '../pages/file/Share';
import {EntitiesPanel, FilesPanel, NotesPanel, SimilarPanel, SpeakersPanel, SummaryPanel} from '../pages/file/Side';
import {DatasetsPanel, FacesPanel} from '../pages/file/UsedBy';
import {PlayerWave} from '../pages/file/Wave';
import {PlayHere} from '../components/PlayHere';
import {BOOSTS, fileTrack, usePlayer} from '../player';
import {AnalysisView} from '../resources/AnalysisView';
import {AssignPeople} from '../resources/AssignPeople';
import {PaperOf} from '../people/PaperCard';
import {EmailOf} from '../resources/EmailOf';
import {FacesOf} from '../resources/PeopleInPicture';
import {Recorded} from '../resources/Recorded';
import {TagsEditor} from '../resources/Tags';
import {Act, Fold as PlainFold} from '../place/parts';
import {DocView} from '../preview/DocView';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';
import {personSlots} from '../theme';
import {Card, hrefAt, mediaId, metaOf, TYPE} from './model';
import {RunOnFiles} from './RunOnFiles';
import {AddTo} from '../collections/AddTo';
import {navigate} from '../router';

const Fold = (p: {id: string; title: string; note?: ReactNode; children: () => ReactNode}) => <PlainFold {...p} first={['summary', 'speakers', 'people', 'email', 'picture']} />;

function Head({c, children}: {c: Card; children: ReactNode}) {
  return (
    <div className="fu-dethead">
      <span className="fu-dettype">{TYPE[c.type]?.label}</span>
      <h2>{c.title}</h2>
      <p>{metaOf(c, false)}</p>
      <div className="fu-detacts">{children}</div>
    </div>
  );
}

export function DetailsPanel({c}: {c: Card}) {
  let id = mediaId(c);
  return id != null ? <RecordingDetails key={c.ref} c={c} id={id} /> : <OtherDetails key={c.ref} c={c} />;
}

function RecordingDetails({c, id}: {c: Card; id: number}) {
  let [tick, setTick] = useState(0);
  let res = useApi<FileDoc & {notes?: any[]}>(`/api/files/${id}?v=${tick}`);
  let chapters = useApi<Chapters>(`/api/files/${id}/chapters?v=${tick}`);
  let matches = useApi<Matches>(`/api/files/${id}/speakers/matches?v=${tick}`);
  let analysis = useAnalysis(id, tick);
  let player = usePlayer();
  let {info} = useInfo();
  let work = useJob(() => changed());
  let batch = useBatch(() => changed());
  let [dialog, setDialog] = useState<'fix' | 'run' | null>(null);
  function changed() {
    setTick(t => t + 1);
  }
  let doc = res.data;
  let slots = useMemo(() => {
    let voice = new Map((doc?.speakers || []).map(s => [s.label, s.voice]));
    return personSlots(doc ? [...doc.speakers.map(s => s.label), ...doc.segments.map(s => s.speaker)] : [], l => voice.get(l));
  }, [doc]);
  let names = useMemo(() => new Map((doc?.speakers || []).map(s => [s.label, s.voice || s.label])), [doc]);
  if (res.error) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  let m = doc?.media;
  let track = {id, name: m?.name || c.name, duration: m?.duration ?? c.duration, video: !!m?.has_video};
  let here = player.track?.id === id;
  let time = here ? player.time : c.moment?.t0 || 0;
  let seek = (t: number) => (here ? player.seek(t) : player.play(track, t));
  let aiReady = !!info?.ai.ready;
  let toName = doc?.speakers.filter(s => !s.voice || s.auto).length || 0;
  let mentioned = analysis.data?.mentioned.flatMap(g => g.items) || [];
  let moods = [...(analysis.data?.emotions || []).map(e => e.emotion), ...(analysis.data?.sounds || []).map(s => s.event)].slice(0, 2).join(', ');
  let translated = !!doc?.segments.some(s => s.translation);
  let notes = (doc?.highlights?.length || 0) + (doc?.notes?.length || 0);
  return (
    <>
      <Head c={c}>
        <Act icon="go" href={hrefAt(c)} main>Open</Act>
        <MenuTrigger>
          <ActionButton UNSAFE_className="fu-actmenu"><Text>Add to dataset</Text></ActionButton>
          <Menu onAction={k => (k === 'qa' ? buildQa([`m${id}`]) : navigate(`/make-data?q=${encodeURIComponent(c.title)}`))}>
            <MenuItem id="qa"><Text>Questions and answers from it</Text></MenuItem>
            <MenuItem id="more"><Text>Choose what to make…</Text></MenuItem>
          </Menu>
        </MenuTrigger>
        <Act icon="automate" onPress={() => setDialog('run')}>Run a workflow</Act>
        {!!doc?.segments.length && <Act icon="teach" onPress={() => setDialog('fix')}>Fix with AI</Act>}
        <DialogTrigger>
          <ActionButton UNSAFE_className="fu-actmenu"><Text>Share</Text></ActionButton>
          <ShareDialog fileId={id} time={time} published={null} />
        </DialogTrigger>
        <Act icon="share" onPress={() => batch.open('export', {ids: [id]}, 1)}>Export</Act>
        <Act icon="folder" onPress={() => batch.open('collection', {ids: [id]}, 1)}>Collections</Act>
      </Head>
      <JobProgress job={work} title="Working on it" onCancel={work.cancel} />
      {doc && (
        <div className="fu-detplayer">
          <div className="fu-detplayrow">
            <button type="button" className="fu-bigplay" aria-label={here && player.playing ? 'Pause' : `Play ${c.title}`} disabled={!m?.playable && !m?.has_video}
              onClick={() => (here ? player.toggle() : player.play(track, time))}><Line name={here && player.playing ? 'pause' : 'play'} size={22} /></button>
            <div className="fu-detwave">
              <PlayerWave fileId={id} tick={tick} duration={track.duration || doc.segments[doc.segments.length - 1]?.t1 || 1} turns={doc.turns}
                slots={slots} names={names} time={time} audio={here ? player.audio : null} playing={here && player.playing} onSeek={seek} />
            </div>
          </div>
          <div className="fu-detplayopts">
            <span>{`${clock(time)} of ${clock(track.duration)}`}</span>
            <button type="button" aria-pressed={player.boost !== 'off'} onClick={() => player.setBoost(player.boost === 'off' ? BOOSTS[1][0] : 'off')}>Voice boost</button>
            <button type="button" aria-pressed={player.clean === 'on'} onClick={() => player.setClean(player.clean === 'off' || player.clean === 'error')}>{player.clean === 'making' ? 'Cleaning…' : 'Clean noise'}</button>
            <button type="button" onClick={() => player.setRate(player.rate >= 2 ? 0.75 : player.rate + 0.25)}>{`Speed ${player.rate}×`}</button>
          </div>
        </div>
      )}
      <Recorded target={`m${id}`} />
      {doc && m && (
        <div className="fu-folds">
          <Fold id="summary" title="Summary" note={doc.ai_docs.some(d => d.workflow === 'summary') ? 'by AI' : 'not made yet'}>
            {() => <SummaryPanel doc={doc!} onSeek={seek} onChanged={changed} aiReady={aiReady} />}</Fold>
          <Fold id="speakers" title="Speakers" note={toName ? `${toName} to name` : doc.speakers.length || 'none'}>
            {() => <SpeakersPanel doc={doc!} slots={slots} matches={matches.data ?? null} onSeek={seek} onChanged={changed} />}</Fold>
          <Fold id="mentioned" title="Mentioned" note={mentioned.length || ''}>
            {() => <EntitiesPanel analysis={analysis.data ?? null} onFind={t => navigate(`/file/${id}?q=${encodeURIComponent(t)}`)} />}</Fold>
          <Fold id="facts" title="Facts">{() => <FactsPanel target={`m${id}`} kind="facts" tick={tick} onSeek={seek} />}</Fold>
          <Fold id="questions" title="Questions it answers">{() => <FactsPanel target={`m${id}`} kind="questions" tick={tick} onSeek={seek} />}</Fold>
          <Fold id="chapters" title="Chapters" note={chapters.data?.items.length || ''}>
            {() => <ChapterList fileId={id} chapters={chapters.data ?? null} time={time} onSeek={seek} onChanged={changed} aiReady={aiReady}
              onMakeWithAI={() => work.start(() => runOnFile(id)('chapters'))} />}</Fold>
          <Fold id="notes" title="Highlights and notes" note={notes || ''}>
            {() => <NotesPanel doc={doc!} onSeek={seek} onChanged={changed} onNote={i => navigate(`/file/${id}?tab=notes&line=${i}`)} onOpenHighlight={() => navigate(`/file/${id}?tab=notes`)} />}</Fold>
          <Fold id="moods" title="Moods and sounds" note={moods}>
            {() => <Insights fileId={id} analysis={analysis} onSeek={seek} onChanged={changed} />}</Fold>
          <Fold id="found" title="What’s in it">{() => <FoundPanel target={`m${id}`} kind={m!.has_video ? 'video' : 'audio'} onSeek={seek} />}</Fold>
          {!!m.has_video && <Fold id="faces" title="Faces">{() => <FacesPanel fileId={id} tick={tick} onSeek={seek} />}</Fold>}
          {!!m.has_video && <Fold id="objects" title="Objects">{() => <ObjectsPanel target={`m${id}`} kind="video" tick={tick} onSeek={seek} />}</Fold>}
          <Fold id="similar" title="Similar">{() => <SimilarPanel fileId={id} />}</Fold>
          <Fold id="tags" title="Tags">{() => <><TagsEditor target={`m${id}`} /><TagsPanel fileId={id} onChanged={changed} /></>}</Fold>
          <Fold id="links" title="Links">{() => <Linked of={`m${id}`} heading={false} />}</Fold>
          <Fold id="collections" title="Collections" note={doc.collections.length ? doc.collections.map(x => x.name).slice(0, 2).join(', ') : 'none'}>
            {() => (
              <ul className="fu-plainlist">
                {doc!.collections.map(x => <li key={x.id}><a href={`/collections/${x.id}`} onClick={e => go(e, `/collections/${x.id}`)}>{x.name}</a></li>)}
                <li><button type="button" className="fu-link" onClick={() => batch.open('collection', {ids: [id]}, 1)}>Add to a collection</button></li>
              </ul>
            )}</Fold>
          <Fold id="datasets" title="Datasets">{() => <DatasetsPanel target={`m${id}`} tick={tick} onSeek={seek} />}</Fold>
          <Fold id="history" title="History" note={doc.edits ? plural(doc.edits, 'edit') : ''}>{() => <History fileId={id} onChanged={changed} />}</Fold>
          <Fold id="file" title="File and details" note={[m.ext ? String(m.ext).replace('.', '').toUpperCase() : '', size(m.size)].filter(Boolean).join(', ')}>
            {() => (
              <>
                <Facts rows={[['Language', m!.language ? `${language(m!.language)}${translated ? ', translated' : ''}` : ''], ['Recorded', m!.dated ? dateTime(m!.dated) : ''], ['Length', duration(m!.duration)],
                  ['Transcribed by', m!.model], ['Lines', doc!.segments.length], ['Folder', m!.dir]]} />
                <FilesPanel doc={doc!} />
              </>
            )}</Fold>
        </div>
      )}
      {batch.dialogs}
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog === 'fix' && doc && <FixDialog fileId={id} lines={null} count={doc.segments.length} onApplied={changed} />}
        {dialog === 'run' && <RunOnFiles refs={async () => [`m${id}`]} title={c.title} />}
      </DialogContainer>
    </>
  );
}

function Facts({rows}: {rows: [string, ReactNode][]}) {
  return <dl className="fu-detfacts">{rows.filter(([, v]) => v != null && v !== '').map(([k, v]) => <div key={k}><dt>{k}</dt><dd>{v}</dd></div>)}</dl>;
}

interface Resource {
  ref: string; resource_id: number | null; kind: string; name: string | null; ext: string | null; mime: string | null; size: number | null; description: string | null; author: string | null;
  language: string | null; language_name?: string | null; translations?: string[]; dated: number | null; lat: number | null; lon: number | null; width: number | null; height: number | null;
  duration: number | null; pages: number | null; path: string | null; url: string | null; first_seen: number | null; derivatives: Record<string, number>; parts: number; texts: number; collections: number[];
}
interface ReaderBit {blocks: {id: number; page: number | null; text: string}[]; names: {key: string; type: string; name: string; said: number}[]; total: number}

function OtherDetails({c}: {c: Card}) {
  let res = useApi<Resource>(`/api/resources/${c.ref}`);
  let r = res.data;
  let reads = c.type === 'document' || c.type === 'email' || c.type === 'page';
  let reader = useApi<ReaderBit>(reads ? `/api/resources/${c.ref}/reader?limit=3` : null);
  let [running, setRunning] = useState(false);
  let [collecting, setCollecting] = useState(false);
  let file = `/api/resources/${c.ref}/file`;
  if (res.error) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  let names = reader.data?.names || [];
  let found = Object.values(r?.derivatives || {}).reduce((a, b) => a + b, 0);
  return (
    <>
      <Head c={c}>
        <Act icon="go" href={hrefAt(c)} main>Open</Act>
        {reads && <Act icon="data" onPress={() => buildQa([c.ref])}>Add to dataset</Act>}
        <Act icon="folder" onPress={() => setCollecting(true)}>Collections</Act>
        <Act icon="automate" onPress={() => setRunning(true)}>Run a workflow</Act>
        {r?.path && <Act icon="share" onPress={() => download(file, r!.name || c.name)}>Download</Act>}
      </Head>
      {c.type === 'picture' && <a className="fu-detpicture" href={c.href} onClick={e => go(e, c.href)}><img onError={e => { e.currentTarget.parentElement!.hidden = true; }} src={c.image || file} alt={c.description || c.title} loading="lazy" /></a>}
      {c.type === 'document' && <DocView d={{ref: c.ref, kind: c.type, name: c.name, title: c.title}} />}
      {c.type === 'video' && r?.path && <PlayHere track={fileTrack(c.ref, c.title, file, true, c.href)} />}
      {(c.type === 'video' || c.type === 'recording') && <Recorded target={c.ref} />}
      {r && (
        <div className="fu-folds">
          {c.type === 'email' && <Fold id="email" title="The message">{() => <EmailOf target={c.ref} />}</Fold>}
          {c.type === 'page' && (
            <Fold id="summary" title="How it starts" note={reader.data ? plural(reader.data.total, 'piece') + ' of text' : ''}>
              {() => <div className="fu-detstart">{(reader.data?.blocks || []).map(b => <p key={b.id}>{b.text.slice(0, 400)}</p>)}{reader.data && !reader.data.blocks.length && <p>No text read in it yet.</p>}</div>}</Fold>
          )}
          {r.resource_id != null && <Fold id="people" title="People">{() => <AssignPeople target={c.ref} />}</Fold>}
          {r.resource_id != null && ['document', 'email', 'picture'].includes(c.type) && <Fold id="paper" title="File under a person">{() => <PaperOf target={c.ref} />}</Fold>}
          {r.resource_id != null && <Fold id="found" title="What’s in it">{() => <FoundPanel target={c.ref} kind={r!.kind} />}</Fold>}
          {c.type === 'picture' && <Fold id="faces" title="Faces">{() => <FacesOf resource={c.ref} />}</Fold>}
          {(c.type === 'picture' || c.type === 'video') && (
            <Fold id="objects" title="Objects">{() => <ObjectsOf target={c.ref} kind={c.type === 'picture' ? 'image' : 'video'} name={c.title} />}</Fold>
          )}
          {names.length > 0 && (
            <Fold id="mentioned" title="Mentioned" note={names.length}>
              {() => <div className="fu-detnames">{names.slice(0, 40).map(n => <a key={n.key} href={`${c.href}?q=${encodeURIComponent(n.name)}`} onClick={e => go(e, `${c.href}?q=${encodeURIComponent(n.name)}`)}>{n.name}</a>)}</div>}</Fold>
          )}
          {r.texts > 0 && <Fold id="facts" title="Facts">{() => <FactsPanel target={c.ref} kind="facts" />}</Fold>}
          {r.texts > 0 && <Fold id="questions" title="Questions it answers">{() => <FactsPanel target={c.ref} kind="questions" />}</Fold>}
          <Fold id="links" title="Links">{() => <Linked of={c.ref} heading={false} />}</Fold>
          <Fold id="tags" title="Tags">{() => <TagsEditor target={c.ref} />}</Fold>
          {(c.type === 'picture' || c.type === 'video') && <Fold id="similar" title="Similar">{() => <LikeThis resource={c.ref} />}</Fold>}
          {found > 0 && <Fold id="analysis" title="What was found in it" note={found}>{() => <AnalysisView target={c.ref} />}</Fold>}
          <Fold id="datasets" title="Datasets">{() => <DatasetsPanel target={c.ref} tick={0} onSeek={() => navigate(c.href)} />}</Fold>
          <Fold id="page" title="Notes">{() => <NotesPage target={c.ref} title={c.title} height={320} compact />}</Fold>
          <Fold id="file" title="File and details" note={[r.ext ? r.ext.replace('.', '').toUpperCase() : '', r.size != null ? size(r.size) : ''].filter(Boolean).join(', ')}>
            {() => <Facts rows={[['Dated', r!.dated ? date(r!.dated) : ''], ['Author', r!.author], ['Language', r!.language ? r!.language_name || r!.language : ''],
              ['Translated into', r!.translations?.join(', ')], ['Description', r!.description], ['Dimensions', r!.width && r!.height ? `${r!.width} × ${r!.height}` : ''],
              ['Length', r!.duration ? duration(r!.duration) : ''], ['Pages', r!.pages], ['Where', r!.lat != null && r!.lon != null ? `${r!.lat.toFixed(4)}, ${r!.lon.toFixed(4)}` : ''],
              ['File', r!.path], ['Address', r!.url], ['First seen', r!.first_seen ? dateTime(r!.first_seen) : ''], ['Parts', r!.parts || '']]} />}</Fold>
        </div>
      )}
      <DialogContainer onDismiss={() => setRunning(false)}>
        {running && <RunOnFiles refs={async () => [c.ref]} title={c.title} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setCollecting(false)}>
        {collecting && <AddTo refs={async () => [c.ref]} title={c.title} onDone={res.reload} />}
      </DialogContainer>
    </>
  );
}
