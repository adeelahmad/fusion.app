// Stretches of sound found by what they sound like (CLAP, GET /api/sounds/search, closest first): the Search page's words,
// such as "dog barking" or "rain", matched against every ten seconds of audio the built-in `sounds` workflow has listened
// to. Each hit opens the recording at that moment. "Listen to my recordings" runs that workflow over the recordings and
// videos already in the library (new ones are listened to as they come in): POST /api/flows/sounds/runs.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ApiError, get, post, qs} from '../api';
import {clock} from '../format';
import {navigate} from '../router';

/** The built-in workflow that listens to each recording. */
export const SOUNDS_FLOW = 'sounds';

/** How close a stretch must be to the words to be shown (CLAP's cosine; unrelated sounds sit near 0). */
export const SOUND_AT = 0.2;

/** How far below the best match a stretch may be and still be shown. */
export const NEAR = 0.12;

export interface SoundHit {
  resource: string;
  media_id?: number | null;
  title: string;
  name?: string;
  kind?: string;
  t0: number;
  t1: number;
  similarity: number;
}

/** Runs the sounds workflow over every recording and video already in the library, in the background; the run opens. */
export async function listenToRecordings() {
  try {
    let r = await post<{run: string}>(`/api/flows/${SOUNDS_FLOW}/runs`, {scope: {by: 'all'}, backfill: true});
    ToastQueue.positive('Listening to your recordings in the background, ten seconds at a time.', {
      timeout: 5000, actionLabel: 'Open the run', onAction: () => navigate(`/workflows/runs/${encodeURIComponent(r.run)}`)
    });
  } catch (e) {
    let err = e as ApiError;
    ToastQueue.negative(err?.status === 503
      ? 'The workflow engine isn’t running. Turn it on in Engine settings on the Workflows page, then restart Fusion.'
      : `Couldn’t start: ${err?.message || String(e)}`);
  }
}

/** Where a hit opens: the recording at that moment, or the resource page when it has no recording. */
export function soundHref(h: SoundHit) {
  return h.media_id != null ? `/file/${h.media_id}?t=${Math.floor(h.t0)}` : `/resource/${h.resource}`;
}

/** `quiet`: nothing is said when nothing sounds like the words (or nothing was listened to yet). */
export function SoundSearch({q, quiet}: {q: string; quiet?: boolean}) {
  let [hits, setHits] = useState<SoundHit[]>([]);
  let [note, setNote] = useState('');
  useEffect(() => {
    let words = q.trim();
    setHits([]);
    setNote('');
    if (!words) {
      return;
    }
    let ctl = new AbortController();
    get<{sounds: SoundHit[]}>(`/api/sounds/search${qs({q: words, limit: 24})}`, ctl.signal)
      .then(r => {
        let all = r.sounds || [];
        let best = all.reduce((m, s) => Math.max(m, s.similarity), 0);
        setHits(all.filter(s => s.similarity >= Math.max(SOUND_AT, best - NEAR)));
      })
      .catch(e => {
        if (!ctl.signal.aborted) {
          setNote((e as ApiError)?.message || '');
        }
      });
    return () => ctl.abort();
  }, [q]);
  if (!q.trim() || (!hits.length && (quiet || !note))) {
    return null;
  }
  return (
    <section className="fu-section" data-attn="medium" aria-label="Sounds">
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap'})}>
        <h2 className="fu-h3">{hits.length ? `Moments that sound like “${q.trim()}”` : 'Sounds'}</h2>
        <ActionButton size="S" onPress={listenToRecordings}><Text>Listen to my recordings</Text></ActionButton>
      </div>
      {note && !hits.length && <p className={style({font: 'ui-sm', color: 'neutral-subdued'})}>Sound search isn’t ready: {note}</p>}
      <ul className={style({display: 'flex', flexDirection: 'column', gap: 4, padding: 0, margin: 0})} style={{listStyle: 'none'}}>
        {hits.map(h => {
          let label = h.title || h.name || h.resource;
          let href = soundHref(h);
          return (
            <li key={`${h.resource}-${h.t0}`}>
              <a href={href} onClick={e => {
                if (!e.metaKey && !e.ctrlKey) {
                  e.preventDefault();
                  navigate(href);
                }
              }}>{label}</a>
              <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>
                {` at ${clock(h.t0)}–${clock(h.t1)} · ${Math.round(h.similarity * 100)}% close`}
              </span>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
