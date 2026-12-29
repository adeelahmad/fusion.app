// Everything close in meaning to words, to a picture you give or to a file already here (ADR-136, /api/search/everything):
// recordings' words, files' text, pictures, moments of videos and sounds, each kind in its own group with the closest
// first. Search shows it when Type is "Everything, by meaning". "Read my pictures, videos and sounds" runs the built-in
// `meaning` workflow over the library. The address holds the search, so it can be shared.
import {useEffect, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {DateRangePicker} from '@react-spectrum/s2/DateRangePicker';
import {FileTrigger} from '@react-spectrum/s2/FileTrigger';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {parseDate} from '@internationalized/date';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ApiError, get, post, qs, useApi} from '../api';
import {clock, date, plural} from '../format';
import {navigate, setParams, useLocation} from '../router';
import {shrink} from '../pages/ScenesPage';
import {wavOf} from '../capture/sound';
import {TypePicker} from './FileSearch';
import {Empty, ErrorNote, Loading, Page, PageHeader, Section} from './Page';
import '../resources/resources.css';

/** The built-in workflow that reads each picture, video and sound. */
export const MEANING_FLOW = 'meaning';

type Kind = 'recordings' | 'files' | 'pictures' | 'videos' | 'sounds';

interface Hit {
  resource?: string;
  media_id?: number | null;
  name?: string;
  title?: string;
  dated?: number | null;
  t0?: number | null;
  t1?: number | null;
  page?: number | null;
  text?: string;
  image?: string | null;
  score: number;
}

interface Found {
  groups: {kind: Kind; hits: Hit[]}[];
  indexed: {pictures: number; videos: number; sounds: number};
  problem?: string;
}

const HEADINGS: Record<Kind, string> = {
  recordings: 'Said in recordings', files: 'Written in files', pictures: 'Pictures', videos: 'Moments of videos', sounds: 'Sounds'
};

/** Runs the workflow over every picture, video and recording in the library, in the background; the run opens. */
export async function readMedia() {
  try {
    let r = await post<{run: string}>(`/api/flows/${MEANING_FLOW}/runs`, {scope: {by: 'all'}, backfill: true});
    ToastQueue.positive('Reading your pictures, videos and sounds in the background.', {
      timeout: 5000, actionLabel: 'Open the run', onAction: () => navigate(`/workflows/runs/${encodeURIComponent(r.run)}`)
    });
  } catch (e) {
    let err = e as ApiError;
    ToastQueue.negative(err?.status === 503
      ? 'The workflow engine isn’t running. Turn it on in Engine settings on the Workflows page, then restart Fusion.'
      : `Couldn’t start: ${err?.message || String(e)}`);
  }
}

/** Where a hit opens: a recording at that moment, else the file's page. */
export function hitHref(h: Hit) {
  return h.media_id != null
    ? `/file/${h.media_id}${h.t0 != null ? `?t=${Math.floor(h.t0)}` : ''}`
    : `/resource/${h.resource}`;
}

function Link({hit, children, block}: {hit: Hit; children: React.ReactNode; block?: boolean}) {
  let href = hitHref(hit);
  return (
    <a href={href} style={block ? {display: 'block'} : undefined} onClick={e => {
      if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
        e.preventDefault();
        navigate(href);
      }
    }}>{children}</a>
  );
}

function when(h: Hit) {
  let span = h.t0 != null ? `${clock(h.t0)}${h.t1 != null && h.t1 > h.t0 ? `–${clock(h.t1)}` : ''}` : '';
  return [span, h.page ? `page ${h.page}` : '', h.dated ? date(h.dated) : ''].filter(Boolean).join(' · ');
}

function Pictures({hits, videos, onLike}: {hits: Hit[]; videos: boolean; onLike: (h: Hit) => void}) {
  return (
    <ul className={style({display: 'flex', gap: 12, flexWrap: 'wrap', padding: 0, margin: 0})} style={{listStyle: 'none'}}>
      {hits.map(h => {
        let label = h.title || h.name || h.resource || '';
        let src = videos ? h.image : `/api/resources/${h.resource}/file`;
        return (
          <li key={`${h.resource}-${h.t0 ?? ''}`} style={{width: 168}}>
            <Link hit={h} block>
              {src
                ? <img src={src} alt={`${label}${h.t0 != null ? ` at ${clock(h.t0)}` : ''}`} loading="lazy"
                  style={{width: 168, height: 126, objectFit: 'cover', borderRadius: 6, display: 'block'}} />
                : <span className="fu-muted">{label}</span>}
            </Link>
            <span className={style({font: 'ui-sm', color: 'neutral-subdued', display: 'block'})}>{[label, when(h)].filter(Boolean).join(' · ')}</span>
            <ActionButton size="S" isQuiet aria-label={`More like ${label}`} onPress={() => onLike(h)}><Text>More like this</Text></ActionButton>
          </li>
        );
      })}
    </ul>
  );
}

export function MeaningSearch() {
  let {params} = useLocation();
  let q = params.get('q') || '';
  let like = params.get('like') || '';
  let only = params.get('only') || 'all';
  let tag = params.get('tag') || '';
  let from = params.get('from');
  let to = params.get('to');
  let [text, setText] = useState(q);
  let [tags, setTags] = useState(tag);
  let [still, setStill] = useState<string | null>(null);
  let [sound, setSound] = useState<{url: string; name: string} | null>(null);
  let [found, setFound] = useState<Found | null>(null);
  let [error, setError] = useState<Error | null>(null);
  let [busy, setBusy] = useState(false);
  let [again, setAgain] = useState(0);
  let asked = useRef(0);
  let collections = useApi<{id: number; name: string}[]>('/api/collections');
  let collection = params.get('collection') || '';
  useEffect(() => setText(q), [q]);
  useEffect(() => setTags(tag), [tag]);
  let given = !!(still || sound);
  let asking = !!(q.trim() || like || given);
  useEffect(() => {
    let n = ++asked.current;
    if (!asking) {
      setFound(null);
      setError(null);
      setBusy(false);
      return;
    }
    let narrow = {kinds: only === 'all' ? undefined : only, from: from || undefined, to: to || undefined,
      tag: tag || undefined, collection: collection || undefined, limit: only === 'all' ? 8 : 40};
    setBusy(true);
    setError(null);
    (given
      ? post<Found>(`/api/search/everything${qs(narrow)}`, {image: still || undefined, sound: sound?.url, text: q.trim() || undefined})
      : get<Found>(`/api/search/everything${qs(like
        ? {...narrow, like, t: params.get('t') || undefined, kind: params.get('kind') || undefined}
        : {...narrow, q: q.trim()})}`))
      .then(r => n === asked.current && setFound(r))
      .catch(e => {
        if (n === asked.current) {
          setError(e as Error);
          setFound(null);
        }
      })
      .finally(() => n === asked.current && setBusy(false));
  }, [q, like, params.get('t'), params.get('kind'), still, sound, only, from, to, tag, collection, again]);
  // words beside a picture or a sound are read together with it: this photo, "but at night"
  let words = (v: string) => {
    setParams({q: v.trim() || null, like: null, t: null, kind: null});
  };
  let picture = async (file: Blob | null | undefined) => {
    if (!file) {
      return;
    }
    try {
      let url = await shrink(file, 896);
      setParams({like: null, t: null, kind: null});
      setStill(url);
    } catch (e) {
      ToastQueue.negative((e as Error).message);
    }
  };
  let hear = async (file: File | null | undefined) => {
    if (!file) {
      return;
    }
    try {
      let url = await wavOf(file, 30);
      setParams({like: null, t: null, kind: null});
      setSound({url, name: file.name});
    } catch {
      ToastQueue.negative('That sound can’t be read here. An MP3, M4A or WAV works.');
    }
  };
  let more = (kind: string) => (h: Hit) => {
    setStill(null);
    setSound(null);
    setParams({q: null, like: h.resource || null, kind, t: h.t0 != null ? String(h.t0) : null});
  };
  let groups = (found?.groups || []).filter(g => g.hits.length > 0);
  let read = found?.indexed;
  let nothingRead = !!read && !read.pictures && !read.videos && !read.sounds;
  return (
    <Page width="wide">
      <PageHeader title="Search"
        description={given ? `What is like the ${[still && 'picture', sound && 'sound'].filter(Boolean).join(' and ')} you gave${q ? `, with “${q}”` : ''}` : like ? 'What is like the file you picked' : q ? `What is close in meaning to “${q}”` : 'Describe what you’re after: words, pictures, moments of videos and sounds are all searched at once'}
        actions={<ActionButton onPress={readMedia}><Text>Read my pictures, videos and sounds</Text></ActionButton>} />
      <section className="fu-section" data-attn="high" aria-label="Search">
        <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}
          onPaste={e => {
            let f = Array.from(e.clipboardData.files).find(x => x.type.startsWith('image/'));
            if (f) {
              e.preventDefault();
              picture(f);
            }
          }}>
          <SearchField aria-label="Search everything by meaning" placeholder="children playing by the sea" value={text} onChange={setText}
            onSubmit={words} onClear={() => words('')} size="L" styles={style({flexGrow: 1, minWidth: 240})} />
          <FileTrigger acceptedFileTypes={['image/*']} onSelect={l => picture(l?.[0])}>
            <Button variant="secondary">Search with a picture</Button>
          </FileTrigger>
          <FileTrigger acceptedFileTypes={['audio/*']} onSelect={l => hear(l?.[0])}>
            <Button variant="secondary">Search with a sound</Button>
          </FileTrigger>
          <TypePicker value="everything" />
        </div>
        <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
          <Picker label="Show" labelPosition="side" value={only} onChange={k => setParams({only: k === 'all' ? null : String(k)})} styles={style({width: 260})}>
            <PickerItem id="all">Every kind</PickerItem>
            {Object.entries(HEADINGS).map(([k, label]) => <PickerItem key={k} id={k}>{label}</PickerItem>)}
          </Picker>
          <DateRangePicker label="Dated" labelPosition="side"
            value={from && to ? {start: parseDate(from), end: parseDate(to)} : null}
            onChange={v => setParams({from: v ? v.start.toString() : null, to: v ? v.end.toString() : null})} />
          <TextField label="Tags" labelPosition="side" value={tags} onChange={setTags} styles={style({width: 240})}
            onBlur={() => setParams({tag: tags.trim() || null})}
            onKeyDown={e => e.key === 'Enter' && setParams({tag: tags.trim() || null})} />
          {!!collections.data?.length && (
            <Picker label="Collection" labelPosition="side" value={collection || 'any'}
              onChange={k => setParams({collection: k === 'any' ? null : String(k)})} styles={style({width: 280})}>
              {[{id: 'any', name: 'Any'}, ...collections.data.map(c => ({id: String(c.id), name: c.name}))]
                .map(c => <PickerItem key={c.id} id={c.id}>{c.name}</PickerItem>)}
            </Picker>
          )}
        </div>
        {still && (
          <div className={style({display: 'flex', gap: 12, alignItems: 'center'})}>
            <img src={still} alt="The picture you’re searching with" style={{height: 72, borderRadius: 6}} />
            <ActionButton size="S" aria-label="Take the picture away" onPress={() => setStill(null)}><Text>Take it away</Text></ActionButton>
          </div>
        )}
        {sound && (
          <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
            <audio src={sound.url} controls aria-label={`The sound you’re searching with: ${sound.name}`} />
            <span>{sound.name}</span>
            <ActionButton size="S" aria-label="Take the sound away" onPress={() => setSound(null)}><Text>Take it away</Text></ActionButton>
          </div>
        )}
        {given && <p className={style({font: 'ui-sm', color: 'neutral-subdued'})}>Add words above to say more, such as “but at night”.</p>}
      </section>
      <ErrorNote error={error} onRetry={() => setAgain(n => n + 1)} />
      {busy && !found && <Loading />}
      {!!found?.problem && <p className={style({font: 'ui-sm'})}>{found.problem}</p>}
      {nothingRead && (
        <p className={style({font: 'ui-sm', color: 'neutral-subdued'})}>
          No picture, video or sound has been read yet, so only words are searched. “Read my pictures, videos and sounds” starts that in the background: a few seconds for each picture, longer for video.
        </p>
      )}
      <div aria-live="polite" aria-busy={busy}>
        {asking && found && !busy && groups.length === 0 && (
          <Empty title="Nothing found">Describe it another way, or widen the dates, tags or collection.</Empty>
        )}
        {groups.map(g => (
          <Section key={g.kind} title={HEADINGS[g.kind]} description={g.kind === 'videos' && read ? `${plural(read.videos, 'video')} read` : undefined}>
            {g.kind === 'pictures' || g.kind === 'videos'
              ? <Pictures hits={g.hits} videos={g.kind === 'videos'} onLike={more(g.kind === 'videos' ? 'video' : 'picture')} />
              : (
                <ul className="fu-hits">
                  {g.hits.map((h, i) => (
                    <li key={i} className="fu-hit" style={{gridTemplateColumns: 'minmax(0, 1fr) minmax(0, 2fr)'}}>
                      <span>
                        <Link hit={h}>{h.title || h.name || h.resource}</Link>
                        <span className="fu-muted" style={{display: 'block'}}>{when(h)}</span>
                      </span>
                      {h.text
                        ? <span style={{display: '-webkit-box', WebkitLineClamp: 3, WebkitBoxOrient: 'vertical', overflow: 'hidden'}}>{h.text}</span>
                        : <span><ActionButton size="S" isQuiet aria-label={`More like ${h.title || h.name}`} onPress={() => more('sound')(h)}><Text>More like this</Text></ActionButton></span>}
                    </li>
                  ))}
                </ul>
              )}
          </Section>
        ))}
      </div>
    </Page>
  );
}
