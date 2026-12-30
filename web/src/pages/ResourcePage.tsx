// /resource/:ref - a resource's own page (plan P16, MEMORY 2026-12-03): what Fusion curated about it on top (its
// canonical facts, where it came from, what nodes found), the person's own notes below. A recording's page is
// /file/:id, so m<id> goes there.
import {useEffect} from 'react';
import {useApi} from '../api';
import {dateTime, duration, plural, size} from '../format';
import {navigate} from '../router';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {Among} from './file/Among';
import {BehindVault, VaultButton} from '../components/Vault';
import {NotesPage} from '../notes/NotesPage';
import {AnalysisView} from '../resources/AnalysisView';
import {StepsReview} from '../resources/StepsReview';
import {Recorded} from '../resources/Recorded';
import {Linked} from '../mention/Linked';
import {TagsEditor} from '../resources/Tags';
import {Properties} from '../resources/Properties';
import {CutOut} from '../resources/CutOut';
import {FacesOf} from '../resources/PeopleInPicture';
import {FactsPanel} from './file/Facts';
import {ObjectsOf} from './file/Objects';
import {FoundPanel} from '../found/Found';
import {LikeThis} from '../components/LikeThis';
import {DocumentReader} from './DocumentPage';
import {resourceHref} from '../resources/model';
import {AssignPeople} from '../resources/AssignPeople';
import {PlayHere} from '../components/PlayHere';
import {fileTrack, usePlayer} from '../player';
import {PluginPanels} from '../plugins/PluginFrame';
import {PaperOf} from '../people/PaperCard';
import {EmailOf} from '../resources/EmailOf';
import {HearMenu} from '../listen/HearMenu';
import '../resources/resources.css';

interface Resource {
  ref: string;
  resource_id: number | null;
  kind: string;
  origin: string;
  media_id: number | null;
  parent_id: number | null;
  part: string | null;
  path: string | null;
  name: string | null;
  ext: string | null;
  mime: string | null;
  size: number | null;
  title: string | null;
  description: string | null;
  author: string | null;
  language: string | null;
  language_name?: string | null;
  translations?: string[];
  dated: number | null;
  lat: number | null;
  lon: number | null;
  width: number | null;
  height: number | null;
  duration: number | null;
  pages: number | null;
  items: number | null;
  url: string | null;
  state: string;
  error: string | null;
  first_seen: number | null;
  updated: number | null;
  facts: {source: string; producer: string; data: Record<string, unknown>; confidence: number | null}[];
  derivatives: Record<string, number>;
  parts: number;
  texts: number;
  collections: number[];
}

const KIND: Record<string, string> = {
  audio: 'Audio', video: 'Video', image: 'Picture', sequence: 'Frames', document: 'Document', email: 'Email',
  mailbox: 'Mailbox', webpage: 'Web page', archive: 'Archive', other: 'File',
};
/** The kinds read like a transcript (ADR-121). */
const READ_LIKE_TRANSCRIPTS = ['document', 'email', 'webpage'];
const ORIGIN: Record<string, string> = {found: 'Found', part: 'A part', imported: 'Added by hand', made: 'Made in Fusion'};

function link(href: string) {
  return (e: React.MouseEvent) => {
    if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      navigate(href);
    }
  };
}

export default function ResourcePage({target}: {target: string}) {
  return <BehindVault id={target}><TheFile target={target} /></BehindVault>;
}

function TheFile({target}: {target: string}) {
  let media = /^m(\d+)$/.exec(target);
  useEffect(() => {
    if (media) {
      navigate(`/file/${media[1]}`, {replace: true});
    }
  }, [target]);
  let res = useApi<Resource>(media ? null : `/api/resources/${target}`);
  // a note of your own opens to be written in (`?as=file`: what Fusion read in it, as any document's)
  let asked = new URLSearchParams(window.location.search);
  let maybe = !media && !asked.has('as') && !asked.has('highlight') && /^\.?(md|markdown)$/i.test(res.data?.ext || '');
  let page = useApi<{note?: boolean}>(maybe ? `/api/pages/${target}` : null);
  let note = maybe && !!page.data?.note;
  useEffect(() => {
    if (note) {
      navigate(`/notes/${target}`, {replace: true});
    }
  }, [note]);
  let parts = useApi<{parts: {ref: string; name: string | null; title: string | null; kind: string}[]; total: number}>(
    !media && res.data?.parts ? `/api/resources/${target}/parts?limit=50` : null);
  if (media) {
    return null;
  }
  if (res.error) {
    return <Page><ErrorNote error={res.error} onRetry={res.reload} /></Page>;
  }
  let r = res.data;
  if (!r || note || (maybe && !page.data && !page.error)) {
    return <Page><Loading /></Page>;
  }
  let name = r.title || r.name || r.ref;
  let vault = r.path && !r.parent_id && r.ref.startsWith('x')
    ? <VaultButton id={r.ref} name={name} onChanged={res.reload} /> : undefined;
  let curated: [string, React.ReactNode][] = [
    ['Kind', KIND[r.kind] || r.kind],
    ['Language', r.language ? `${r.language_name || r.language} (${r.language})` : null],
    ['Translated into', r.translations?.length ? r.translations.join(', ') : null],
    ['Size', r.size != null ? size(r.size) : null],
    ['Length', r.duration ? duration(r.duration) : null],
    ['Dimensions', r.width && r.height ? `${r.width} × ${r.height}` : null],
    ['Pages', r.pages],
    ['Items', r.items],
    ['Type', r.mime],
    ['Came from', ORIGIN[r.origin] || r.origin],
    ['File', r.path],
    ['Address', r.url],
    ['First seen', r.first_seen ? dateTime(r.first_seen) : null],
    ['State', r.state !== 'ok' ? `${r.state}${r.error ? `: ${r.error}` : ''}` : null],
  ];
  let derived = Object.entries(r.derivatives || {});
  let aboutIt = (
    <>
      <Properties target={r.ref} facts={r.facts} onChanged={res.reload} />
      <dl className="fu-meta-grid">
        {curated.filter(([, v]) => v != null && v !== '').map(([k, v]) => (
          <div key={k}><dt>{k}</dt><dd>{v}</dd></div>
        ))}
      </dl>
    </>
  );
  // documents, email and web pages read like a recording's transcript, with the same panels beside them
  if (READ_LIKE_TRANSCRIPTS.includes(r.kind)) {
    return (
      <Page width="full">
        <PageHeader title={name} description={`${KIND[r.kind] || r.kind} · ${r.ref}`}
          before={r.parent_id ? <a href={`/resource/x${r.parent_id}`} onClick={link(`/resource/x${r.parent_id}`)}>‹ Part of x{r.parent_id}</a> : undefined} actions={<><HearMenu target={r.ref} name={name} text />{vault}</>} />
        <DocumentReader target={r.ref} about={aboutIt} />
        <Among target={r.ref} />
        {r.parts > 0 && (
          <Section title={`Parts (${r.parts})`}>
            <ul className="fu-hits">
              {(parts.data?.parts || []).map(p => (
                <li key={p.ref} className="fu-hit" style={{gridTemplateColumns: '1fr auto'}}>
                  <a href={resourceHref(p.ref)} onClick={link(resourceHref(p.ref))}>{p.title || p.name || p.ref}</a>
                  <span className="fu-muted">{KIND[p.kind] || p.kind}</span>
                </li>
              ))}
            </ul>
          </Section>
        )}
      </Page>
    );
  }
  return (
    <Page width="wide">
      <PageHeader title={name} description={`${KIND[r.kind] || r.kind} · ${r.ref}`}
        before={r.parent_id ? <a href={`/resource/x${r.parent_id}`} onClick={link(`/resource/x${r.parent_id}`)}>‹ Part of x{r.parent_id}</a> : undefined} actions={vault} />
      {r.kind === 'email' ? <EmailOf target={r.ref} /> : r.path && <Viewer r={r} />}
      <Among target={r.ref} />
      {r.kind !== 'email' && r.resource_id != null && (
        <Section title="People" description="Who it’s about. Each person’s page lists it under Resources.">
          <AssignPeople target={r.ref} />
        </Section>
      )}
      {['document', 'email', 'image'].includes(r.kind) && r.resource_id != null && (
        <Section title="Document" description="A passport, a report, a lease: filed under whoever it belongs to, with its number and dates.">
          <PaperOf target={r.ref} />
        </Section>
      )}
      <Section title="About it" description="What Fusion found out about it. Change anything, or add properties of your own: yours always win, and search and workflows use them.">
        {aboutIt}
        <Recorded target={r.ref} />
        {(derived.length > 0 || r.texts > 0 || r.collections.length > 0) && (
          <p className="fu-muted" style={{marginTop: 12}}>
            {[derived.map(([k, n]) => `${k} ${n}`).join(', '), r.texts ? plural(r.texts, 'piece') + ' of text' : '',
              r.collections.length ? `in ${plural(r.collections.length, 'collection')}` : ''].filter(Boolean).join(' · ')}
            {r.collections.map(c => <span key={c}> · <a href={`/collections/${c}`} onClick={link(`/collections/${c}`)}>{`collection ${c}`}</a></span>)}
          </p>
        )}
      </Section>
      <Section title="Links" description="What mentions it, anywhere in Fusion, and what you link it to.">
        <Linked of={r.ref} heading={false} />
      </Section>
      <Section title="Tags" description="Yours, a flow's or a plugin's. Type one and press Enter; a flow can start when a tag is added.">
        <TagsEditor target={r.ref} />
      </Section>
      <Section title="What’s in it" description="What models found in it, and what you said about it.">
        <FoundPanel target={r.ref} kind={r.kind} />
      </Section>
      {r.kind === 'image' && (
        <Section title="People in this picture" description="Type a name under a face and press Enter to tag them, as with voices.">
          <FacesOf resource={r.ref} />
        </Section>
      )}
      {(r.kind === 'image' || r.kind === 'video') && (
        <Section title="Objects" description={r.kind === 'image' ? 'The things in this picture and where they are. See what else in your library has the same thing.'
          : 'The things seen in this video and when. Press a moment to play from there.'}>
          <ObjectsOf target={r.ref} kind={r.kind} name={name} />
        </Section>
      )}
      {r.kind === 'image' && (
        <Section title="Cut out" description="Draw over a thing to cut it out of the picture. The picture itself stays as it is.">
          <CutOut resource={r.ref} name={r.name || r.title || 'picture'} />
        </Section>
      )}
      {(r.kind === 'image' || r.kind === 'video') && (
        <Section title="Like this" description="Pictures and video moments that look like it, its near-copies, and what was taken near it in time or place.">
          <LikeThis resource={r.ref} />
        </Section>
      )}
      {r.texts > 0 && r.ref.startsWith('x') && (
        <>
          <Section title="Facts in the text" description="Sentences of its text that state something, found by a local model. Change, add or take them out; every change is kept.">
            <FactsPanel target={r.ref} kind="facts" />
          </Section>
          <Section title="Questions it answers" description="Each checked by a second model that finds the same answer in the text.">
            <FactsPanel target={r.ref} kind="questions" />
          </Section>
        </>
      )}
      <Section title="What the nodes found" description="Each node in its own lane. The slider dims results under it.">
        <AnalysisView target={r.ref} />
      </Section>
      {r.kind === 'video' && (
        <Section title="Steps on screen" description="What the person did, as a vision model read it between keyframes. Label the task, check each step; checked steps can become training rows.">
          <StepsReview target={r.ref} />
        </Section>
      )}
      {r.parts > 0 && (
        <Section title={`Parts (${r.parts})`}>
          <ul className="fu-hits">
            {(parts.data?.parts || []).map(p => (
              <li key={p.ref} className="fu-hit" style={{gridTemplateColumns: '1fr auto'}}>
                <a href={resourceHref(p.ref)} onClick={link(resourceHref(p.ref))}>{p.title || p.name || p.ref}</a>
                <span className="fu-muted">{KIND[p.kind] || p.kind}</span>
              </li>
            ))}
          </ul>
          {parts.data && parts.data.total > parts.data.parts.length && <p className="fu-muted">{`The first ${parts.data.parts.length} of ${parts.data.total}.`}</p>}
        </Section>
      )}
      {r.facts.length > 0 && (
        <Section title="Facts, by source" attn="low">
          {r.facts.map((f, i) => (
            <details key={i}>
              <summary className="fu-muted">{`${f.source} · ${f.producer}${f.confidence != null ? ` · ${Math.round(f.confidence * 100)}%` : ''}`}</summary>
              <pre style={{fontSize: 11, maxHeight: 240, overflow: 'auto'}}>{JSON.stringify(f.data, null, 2)}</pre>
            </details>
          ))}
        </Section>
      )}
      <PluginPanels kind={r.kind} resource={r.ref} />
      <Section title="Your notes">
        <NotesPage target={r.ref} title={name} height={520} compact />
      </Section>
    </Page>
  );
}

/** The file itself, streamed as it's read (GET /api/resources/{id}/file: byte ranges; a remote file through the
 * bounded cache): a picture, a video, a recording, a PDF or a page of text; anything else as a link. */
function Viewer({r}: {r: Resource}) {
  let src = `/api/resources/${r.ref}/file`;
  let mime = r.mime || '';
  let {play} = usePlayer();
  // `?t=`: from that moment, as on a recording's page
  useEffect(() => {
    let t = Number(new URLSearchParams(window.location.search).get('t') || NaN);
    if (t >= 0 && (r.kind === 'video' || r.kind === 'audio')) {
      play(fileTrack(r.ref, r.title || r.name || 'The file', src, r.kind === 'video'), t);
    }
  }, [r.ref]); // eslint-disable-line react-hooks/exhaustive-deps
  let box = {maxWidth: '100%', maxHeight: 560, borderRadius: 6} as const;
  let body = r.kind === 'image' || mime.startsWith('image/') ? <img src={src} alt={r.title || r.name || 'The picture'} style={box} />
    : r.kind === 'video' || mime.startsWith('video/') ? <PlayHere track={fileTrack(r.ref, r.title || r.name || 'The video', src, true)} />
    : r.kind === 'audio' || mime.startsWith('audio/') ? <PlayHere track={fileTrack(r.ref, r.title || r.name || 'The recording', src, false)} />
    : mime === 'application/pdf' || mime.startsWith('text/') ? <iframe src={src} title={r.name || 'The document'} style={{width: '100%', height: 560, border: 0}} />
    : null;
  return (
    <Section title="The file" actions={<a href={src} target="_blank" rel="noreferrer">Open it</a>}>
      {body || <p className="fu-muted">This kind of file isn’t shown here: open it.</p>}
    </Section>
  );
}
