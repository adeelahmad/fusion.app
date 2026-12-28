// Pictures found by what they show (CLIP, GET /api/pictures/search, sorted closest first, by date or by name): the Search page's words, matched against every
// picture the built-in `pictures` workflow has looked at and every video keyframe `video-frames` read (shown at its
// keyframe, with its time), closest first. "Look at my pictures" runs that workflow
// over the pictures already in the library (new ones are looked at as they come in): POST /api/flows/pictures/runs.
// "Show where" asks for boxes too (boxes=1): where the words are in the closest 12, found with OWLv2 (the model the
// Find in picture node uses), so finding a thing in pictures needs no workflow.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ApiError, get, post, qs} from '../api';
import {clock} from '../format';
import {navigate} from '../router';

/** The built-in workflow that looks at each picture. */
export const PICTURES_FLOW = 'pictures';

/** How close a picture must be to the words to be shown (CLIP's cosine; unrelated pictures sit near 0.15). */
export const PICTURE_AT = 0.18;

/** How far below the best match a picture may be and still be shown. */
export const NEAR = 0.06;

export interface PictureHit {
  resource: string;
  key: string;
  title: string;
  name?: string;
  /** `video` when found at one of its keyframes */
  kind?: string;
  /** the keyframe's time (seconds) */
  t?: number | null;
  /** the keyframe's picture */
  image?: string | null;
  similarity: number;
  dated?: number | null;
  /** with Show where: where the words are, boxes as fractions [x, y, w, h] of the picture */
  found?: {label: string; confidence: number; box: [number, number, number, number]}[];
}

/** Where Show where's choice is kept in this browser. */
const SHOW_WHERE = 'fu-pictures-where';

/** The built-in workflow that looks at each video: keyframes, scenes, text, objects, captions, faces. */
export const VIDEOS_FLOW = 'video-frames';

/** Runs the videos workflow over every video already in the library, in the background; the run opens. */
export async function lookAtVideos() {
  try {
    let r = await post<{run: string}>(`/api/flows/${VIDEOS_FLOW}/runs`, {scope: {by: 'all'}, backfill: true});
    ToastQueue.positive('Looking at your videos in the background: keyframes, scenes, text, objects, captions and faces.', {
      timeout: 5000, actionLabel: 'Open the run', onAction: () => navigate(`/workflows/runs/${encodeURIComponent(r.run)}`)
    });
  } catch (e) {
    let err = e as ApiError;
    ToastQueue.negative(err?.status === 503
      ? 'The workflow engine isn’t running. Turn it on in Engine settings on the Workflows page, then restart Fusion.'
      : `Couldn’t start: ${err?.message || String(e)}`);
  }
}

/** Runs the pictures workflow over every picture already in the library, in the background; the run opens. */
export async function lookAtPictures() {
  try {
    let r = await post<{run: string}>(`/api/flows/${PICTURES_FLOW}/runs`, {scope: {by: 'all'}, backfill: true});
    ToastQueue.positive('Looking at your pictures in the background: search, objects, captions and text.', {
      timeout: 5000, actionLabel: 'Open the run', onAction: () => navigate(`/workflows/runs/${encodeURIComponent(r.run)}`)
    });
  } catch (e) {
    let err = e as ApiError;
    ToastQueue.negative(err?.status === 503
      ? 'The workflow engine isn’t running. Turn it on in Engine settings on the Workflows page, then restart Fusion.'
      : `Couldn’t start: ${err?.message || String(e)}`);
  }
}

/** `quiet`: nothing is said when no picture shows the words (or none was looked at yet). */
export function PictureSearch({q, quiet}: {q: string; quiet?: boolean}) {
  let [hits, setHits] = useState<PictureHit[]>([]);
  let [note, setNote] = useState('');
  let [sort, setSort] = useState('closest');
  let [where, setWhere] = useState(() => localStorage.getItem(SHOW_WHERE) === '1');
  let [whereNote, setWhereNote] = useState('');
  useEffect(() => {
    let words = q.trim();
    setHits([]);
    setNote('');
    setWhereNote('');
    if (!words) {
      return;
    }
    let ctl = new AbortController();
    get<{pictures: PictureHit[]; boxes_error?: string}>(`/api/pictures/search${qs({q: words, limit: 24,
      sort: sort === 'closest' ? undefined : sort, boxes: where ? 1 : undefined})}`, ctl.signal)
      .then(r => {
        setWhereNote(r.boxes_error || '');
        let all = r.pictures || [];
        // CLIP's scores bunch together: keep those near the best, and never the plainly unrelated
        let best = all.reduce((m, p) => Math.max(m, p.similarity), 0);
        setHits(all.filter(p => p.similarity >= Math.max(PICTURE_AT, best - NEAR)));
      })
      .catch(e => {
        if (!ctl.signal.aborted) {
          // the picture model not downloaded yet, or downloads off: say so once, quietly
          setNote((e as ApiError)?.message || '');
        }
      });
    return () => ctl.abort();
  }, [q, sort, where]);
  if (!q.trim() || (!hits.length && (quiet || !note))) {
    return null;
  }
  return (
    <section className="fu-section" data-attn="medium" aria-label="Pictures">
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap'})}>
        <h2 className="fu-h3">{hits.length ? `Pictures that show “${q.trim()}”` : 'Pictures'}</h2>
        <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
          <Picker aria-label="Sort" size="S" value={sort} onChange={k => setSort(String(k))} styles={style({width: 150})}>
            <PickerItem id="closest">Closest first</PickerItem>
            <PickerItem id="date">Oldest first</PickerItem>
            <PickerItem id="name">By name</PickerItem>
          </Picker>
          <Switch isSelected={where} onChange={on => {
            localStorage.setItem(SHOW_WHERE, on ? '1' : '0');
            setWhere(on);
          }}>Show where</Switch>
          <ActionButton size="S" onPress={lookAtPictures}><Text>Look at my pictures</Text></ActionButton>
          <ActionButton size="S" onPress={lookAtVideos}><Text>Look at my videos</Text></ActionButton>
        </div>
      </div>
      {note && !hits.length && <p className={style({font: 'ui-sm', color: 'neutral-subdued'})}>Picture search isn’t ready: {note}</p>}
      {where && whereNote && <p className={style({font: 'ui-sm', color: 'neutral-subdued'})}>Couldn’t show where: {whereNote}</p>}
      <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
        {hits.map(p => {
          let label = p.title || p.name || p.resource;
          let at = p.t != null ? ` at ${clock(p.t)}` : '';
          return (
            <a key={p.resource} href={`/resource/${p.resource}`} title={`${label}${at} · ${Math.round(p.similarity * 100)}% close`}
              onClick={e => {
                if (!e.metaKey && !e.ctrlKey) {
                  e.preventDefault();
                  navigate(`/resource/${p.resource}`);
                }
              }}
              style={{position: 'relative', display: 'block'}}>
              <img src={p.image || `/api/resources/${p.resource}/file`} alt={`${label}${at}`} loading="lazy"
                style={where
                  // the whole picture, so the boxes sit where the words are
                  ? {height: 132, width: 'auto', maxWidth: 264, borderRadius: 6, display: 'block'}
                  : {width: 132, height: 132, objectFit: 'cover', borderRadius: 6, display: 'block'}} />
              {where && (p.found || []).map((f, i) => (
                <span key={i} title={`${f.label} · ${Math.round(f.confidence * 100)}% sure`} data-found={f.label}
                  style={{position: 'absolute', left: `${f.box[0] * 100}%`, top: `${f.box[1] * 100}%`,
                    width: `${f.box[2] * 100}%`, height: `${f.box[3] * 100}%`, border: '2px solid #ffd400',
                    boxShadow: '0 0 0 1px rgba(0,0,0,0.6)', borderRadius: 3, pointerEvents: 'none'}} />
              ))}
              {p.kind === 'video' && (
                <span style={{position: 'absolute', left: 4, bottom: 4, padding: '1px 6px', borderRadius: 4, fontSize: 11,
                  background: 'rgba(0,0,0,0.65)', color: 'white'}}>{`Video${at}`}</span>
              )}
            </a>
          );
        })}
      </div>
    </section>
  );
}
