// Scene search (ADR-089): the shots of every video in the scene index, found by words (CLIP's text side) or by a
// still you drop, paste or pick (CLIP's picture side, the picture shrunk here before it's sent). Each card: the
// shot's frame, how close, the video, the shot's number and its start–end; its caption and labels when those ran;
// Play opens the shot (its own clip when Clip each shot made one, else the video from its start to its end), and
// Like this looks for shots like that frame. GET/POST /api/scenes/search; Index my videos runs the `video-scenes`
// workflow over the videos already in the library.
import {useEffect, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {DropZone} from '@react-spectrum/s2/DropZone';
import {FileTrigger} from '@react-spectrum/s2/FileTrigger';
import {Heading} from '@react-spectrum/s2/Heading';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import PlayIcon from '@react-spectrum/s2/icons/Play';
import ImageIcon from '@react-spectrum/s2/icons/Image';
import SearchIcon from '@react-spectrum/s2/icons/Search';
import {ApiError, get, post, qs} from '../api';
import {navigate, setParams, useLocation} from '../router';
import {Empty, ErrorNote, Page, PageHeader} from '../components/Page';

/** The built-in workflow that puts each video's shots in the scene index. */
export const SCENES_FLOW = 'video-scenes';

export interface SceneHit {
  resource: string;
  title: string;
  name?: string;
  shot: number;
  start: number | null;
  end: number | null;
  key: string;
  image?: string | null;
  caption?: string | null;
  labels?: {group: string; label: string; p: number}[];
  clip?: string | null;
  similarity: number;
}

interface SceneResult {
  scenes: SceneHit[];
  indexed: {videos: number; shots: number};
  q?: string;
}

/** 00:01:05 */
export function timecode(t: number | null | undefined) {
  let s = Math.max(0, Math.floor(t || 0));
  let p = (n: number) => String(n).padStart(2, '0');
  return `${p(Math.floor(s / 3600))}:${p(Math.floor(s / 60) % 60)}:${p(s % 60)}`;
}

/** A picture as a JPEG data URL, its longer side at most `side` px (CLIP reads 224 px; nothing big is sent). */
export function shrink(file: Blob, side = 448): Promise<string> {
  return new Promise((resolve, reject) => {
    let url = URL.createObjectURL(file);
    let img = new Image();
    img.onload = () => {
      let k = Math.min(1, side / Math.max(img.width, img.height));
      let c = document.createElement('canvas');
      c.width = Math.max(1, Math.round(img.width * k));
      c.height = Math.max(1, Math.round(img.height * k));
      c.getContext('2d')?.drawImage(img, 0, 0, c.width, c.height);
      URL.revokeObjectURL(url);
      resolve(c.toDataURL('image/jpeg', 0.9));
    };
    img.onerror = () => {
      URL.revokeObjectURL(url);
      reject(new Error('That file isn’t a picture this browser can read.'));
    };
    img.src = url;
  });
}

/** Runs the scene workflow over every video already in the library, in the background; the run opens. */
export async function indexVideos() {
  try {
    let r = await post<{run: string}>(`/api/flows/${SCENES_FLOW}/runs`, {scope: {by: 'all'}, backfill: true});
    ToastQueue.positive('Indexing your videos’ scenes in the background.', {
      timeout: 5000, actionLabel: 'Open the run', onAction: () => navigate(`/workflows/runs/${encodeURIComponent(r.run)}`)
    });
  } catch (e) {
    let err = e as ApiError;
    ToastQueue.negative(err?.status === 503
      ? 'The workflow engine isn’t running. Turn it on in Engine settings on the Workflows page, then restart Fusion.'
      : `Couldn’t start: ${err?.message || String(e)}`);
  }
}

const grid = style({display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(260px, 1fr))', gap: 16});
const card = style({
  display: 'flex', flexDirection: 'column', borderRadius: 'lg', overflow: 'hidden',
  borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200', backgroundColor: 'layer-1'
});
const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});

function SceneCard({hit, onPlay, onLike}: {hit: SceneHit; onPlay: () => void; onLike: () => void}) {
  let label = hit.title || hit.name || hit.resource;
  return (
    <article className={card} aria-label={`${label}, shot ${hit.shot}`}>
      <button type="button" onClick={onPlay} title="Play this shot"
        style={{position: 'relative', display: 'block', border: 0, padding: 0, background: '#000', cursor: 'pointer', aspectRatio: '16 / 9'}}>
        {hit.image
          ? <img src={hit.image} alt={hit.caption || `${label}, shot ${hit.shot}`} loading="lazy"
            style={{width: '100%', height: '100%', objectFit: 'cover', display: 'block'}} />
          : <span style={{color: 'white', fontSize: 12}}>No frame</span>}
        <span style={{position: 'absolute', right: 8, top: 8, padding: '2px 8px', borderRadius: 999, fontSize: 12, fontWeight: 600,
          background: 'var(--fu-accent, #3b63fb)', color: 'white'}}>{`${Math.round(hit.similarity * 100)}% match`}</span>
      </button>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 4, padding: 12})}>
        <a href={`/resource/${hit.resource}`} className={style({font: 'title-sm', color: 'neutral', textDecoration: 'none', overflowWrap: 'anywhere'})}
          onClick={e => {
            if (!e.metaKey && !e.ctrlKey) {
              e.preventDefault();
              navigate(`/resource/${hit.resource}`);
            }
          }}>{label}</a>
        <span className={style({font: 'code-sm', color: 'neutral-subdued'})}>
          {`#${hit.shot} · ${timecode(hit.start)} – ${hit.end != null ? timecode(hit.end) : 'end'}`}
        </span>
        {hit.caption && <span className={style({font: 'body-sm', color: 'neutral'})}>{hit.caption}</span>}
        {!!hit.labels?.length && (
          <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>{hit.labels.map(l => l.label).join(' · ')}</span>
        )}
        <div className={style({display: 'flex', gap: 4, justifyContent: 'end', marginTop: 4})}>
          {hit.key && <ActionButton size="S" isQuiet onPress={onLike}><ImageIcon /><Text>Like this</Text></ActionButton>}
          <ActionButton size="S" isQuiet onPress={onPlay}><PlayIcon /><Text>{hit.clip ? 'Open clip' : 'Play shot'}</Text></ActionButton>
        </div>
      </div>
    </article>
  );
}

function Player({hit}: {hit: SceneHit}) {
  // its own clip; else the video itself, from the shot's start to its end (a media fragment)
  let src = hit.clip || `/api/resources/${hit.resource}/file#t=${hit.start || 0}${hit.end != null ? `,${hit.end}` : ''}`;
  return (
    <Dialog size="L" isDismissible>
      <Heading>{`${hit.title || hit.name || hit.resource} · shot ${hit.shot}`}</Heading>
      <Content>
        <video src={src} controls autoPlay style={{width: '100%', maxHeight: '60vh', background: '#000', borderRadius: 8}} />
        <div className={row}>
          <Text>{`${timecode(hit.start)} – ${hit.end != null ? timecode(hit.end) : 'end'}`}</Text>
          {hit.caption && <Text>{hit.caption}</Text>}
          <ActionButton size="S" onPress={() => navigate(`/resource/${hit.resource}`)}><Text>Open the video</Text></ActionButton>
        </div>
      </Content>
    </Dialog>
  );
}

export default function ScenesPage() {
  let loc = useLocation();
  let q = loc.params.get('q') || '';
  let [mode, setMode] = useState<'text' | 'image'>(loc.params.get('by') === 'image' ? 'image' : 'text');
  let [words, setWords] = useState(q);
  let [still, setStill] = useState<{name: string; url: string} | null>(null);
  let [like, setLike] = useState<{resource: string; key: string; label: string} | null>(null);
  let [result, setResult] = useState<SceneResult | null>(null);
  let [error, setError] = useState<Error | null>(null);
  let [busy, setBusy] = useState(false);
  let [playing, setPlaying] = useState<SceneHit | null>(null);
  let asked = useRef(0);

  let ask = async (make: () => Promise<SceneResult>) => {
    let n = ++asked.current;
    setBusy(true);
    setError(null);
    try {
      let r = await make();
      if (n === asked.current) {
        setResult(r);
      }
    } catch (e) {
      if (n === asked.current) {
        setError(e as Error);
      }
    } finally {
      if (n === asked.current) {
        setBusy(false);
      }
    }
  };

  // what's indexed (the empty state), and the words in the address, searched as the page opens
  useEffect(() => {
    if (q.trim()) {
      ask(() => get<SceneResult>(`/api/scenes/search${qs({q: q.trim(), limit: 48})}`));
    } else {
      ask(() => get<SceneResult>('/api/scenes/search'));
    }
  }, [q]);

  let byWords = (w: string) => {
    setLike(null);
    setParams({q: w.trim() || null, by: null}, {replace: true});
  };
  let byPicture = async (file: Blob | null | undefined, name: string) => {
    if (!file) {
      return;
    }
    try {
      let url = await shrink(file);
      setStill({name, url});
      setLike(null);
      ask(() => post<SceneResult>(`/api/scenes/search${qs({limit: 48})}`, {image: url}));
    } catch (e) {
      ToastQueue.negative((e as Error).message);
    }
  };
  let byFrame = (hit: SceneHit) => {
    setMode('image');
    setStill(null);
    setLike({resource: hit.resource, key: hit.key, label: `${hit.title || hit.resource}, shot ${hit.shot}`});
    ask(() => get<SceneResult>(`/api/scenes/search${qs({resource: hit.resource, key: hit.key, limit: 48})}`));
  };

  let hits = result?.scenes || [];
  let indexed = result?.indexed;
  return (
    <Page width="full">
      <PageHeader title="Scene search"
        description="Find the shots of your videos by words or by an example picture. Each one comes with its frame, how close it is, its time, and its clip."
        actions={<ActionButton onPress={indexVideos}><Text>Index my videos</Text></ActionButton>} />
      <section className="fu-section" data-attn="medium" aria-label="Search for scenes"
        onPaste={e => {
          let f = Array.from(e.clipboardData.files).find(x => x.type.startsWith('image/'));
          if (f) {
            setMode('image');
            byPicture(f, 'pasted picture');
          }
        }}>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
          <SegmentedControl aria-label="Search by" selectedKey={mode} onSelectionChange={k => setMode(k as 'text' | 'image')}>
            <SegmentedControlItem id="text"><SearchIcon /><Text>Text</Text></SegmentedControlItem>
            <SegmentedControlItem id="image"><ImageIcon /><Text>Image</Text></SegmentedControlItem>
          </SegmentedControl>
          {mode === 'text' ? (
            <SearchField aria-label="What happens in the scene" autoFocus value={words} onChange={setWords}
              onSubmit={byWords} onClear={() => byWords('')} placeholder="a dog running on a beach, slides with a chart…"
              description="Press Enter to search. Words in any order; describe what you'd see." styles={style({width: 'full'})} />
          ) : (
            <DropZone styles={style({width: 'full'})} getDropOperation={() => 'copy'}
              onDrop={async e => {
                for (let item of e.items) {
                  if (item.kind === 'file') {
                    let f = await item.getFile();
                    byPicture(f, f.name);
                    return;
                  }
                }
              }}>
              <div className={style({display: 'flex', gap: 16, alignItems: 'center', padding: 16, flexWrap: 'wrap'})}>
                {still && <img src={still.url} alt={still.name} style={{height: 72, borderRadius: 6}} />}
                <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
                  <FileTrigger acceptedFileTypes={['image/*']} onSelect={fl => fl?.[0] && byPicture(fl[0], fl[0].name)}>
                    <Button variant="secondary"><ImageIcon /><Text>{still ? 'Choose another picture' : 'Choose a picture'}</Text></Button>
                  </FileTrigger>
                  <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>
                    {like ? `Shots like a frame of ${like.label}.` : still ? `Shots like ${still.name}.` : 'Drop or paste a still here, or choose one, to find scenes that look like it.'}
                  </span>
                </div>
              </div>
            </DropZone>
          )}
        </div>
      </section>
      {error && <ErrorNote error={error} />}
      {!error && !busy && result && !hits.length && (
        indexed && indexed.shots > 0
          ? (q || still || like) && <Empty title="No scenes found">{`Nothing close among ${indexed.shots} shots of ${indexed.videos} videos. Try other words.`}</Empty>
          : (
            <Empty title="No scenes indexed yet">
              New videos are indexed as they come in. Index my videos does the ones already in your library.
              <div style={{marginTop: 12}}><Button variant="accent" onPress={indexVideos}>Index my videos</Button></div>
            </Empty>
          )
      )}
      {!!hits.length && (
        <>
          <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>
            {`${hits.length} closest of ${indexed?.shots ?? '?'} shots in ${indexed?.videos ?? '?'} videos`}
          </span>
          <div className={grid}>
            {hits.map(h => (
              <SceneCard key={`${h.resource}-${h.shot}`} hit={h} onPlay={() => setPlaying(h)} onLike={() => byFrame(h)} />
            ))}
          </div>
        </>
      )}
      <DialogContainer onDismiss={() => setPlaying(null)}>
        {playing && <Player hit={playing} />}
      </DialogContainer>
    </Page>
  );
}
