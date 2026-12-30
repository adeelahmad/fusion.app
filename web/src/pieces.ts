// A video in short pieces (HLS, ADR-212): it starts soon however long it is, jumps anywhere, and gets less sharp on a
// weak connection instead of stopping. Safari plays them by itself; elsewhere hls.js does (Apache 2.0, fetched when
// one is first played).
import type Hls from 'hls.js/light';

const LISTS = 'application/vnd.apple.mpegurl';
/** Above this (kbit/s), a video watched from another device comes in pieces. */
const HEAVY = 1500;

interface Mine {
  /** What plays, by its address (the element itself has another for one in pieces). */
  src: string;
  hls?: Hls;
}
const playing = new WeakMap<HTMLVideoElement, Mine>();

/** This page is open on the computer Fusion is on: a file comes at once, as it is. */
const near = /(^|\.)localhost$|^127\.|^\[::1\]$/.test(location.hostname);

const inPieces = (src: string) => src.includes('.m3u8');

function canPlay() {
  let M = (window as any).ManagedMediaSource || window.MediaSource;
  return !!M?.isTypeSupported?.('video/mp4; codecs="avc1.4d4028,mp4a.40.2"') || ownPlayer();
}

/** Apple's browsers play them by themselves, also on a TV and with the screen locked. */
function ownPlayer() {
  return navigator.vendor.startsWith('Apple') && !!document.createElement('video').canPlayType(LISTS);
}

export const playsPieces = canPlay();

/** A recording's video in pieces, when that's the better way to watch it here: Fusion is on another computer and the
 * video is heavy, or this browser doesn't play it as it is and there's no copy yet. */
export function streamFor(r: {plays: string | null; ready: boolean; stream?: string | null; kbps?: number}): string | null {
  return r.stream && playsPieces && (!r.ready || (!near && (r.kbps || HEAVY + 1) > HEAVY)) ? r.stream : null;
}

/** The same for a video that isn't a recording, by where its file is: `failed` when the file itself didn't play. */
export function streamOf(src: string, failed: boolean): string | null {
  let m = /^\/api\/resources\/([^/?#]+)\/file$/.exec(src);
  return m && playsPieces && (failed || !near) ? `/api/resources/${m[1]}/stream/index.m3u8` : null;
}

/** What the element plays: '' for nothing. */
export const srcOf = (v: HTMLVideoElement) => playing.get(v)?.src ?? '';

/** Have the element play `src`, from `at` seconds. */
export function load(v: HTMLVideoElement, src: string, at = 0) {
  playing.get(v)?.hls?.destroy();
  let mine: Mine = {src};
  playing.set(v, mine);
  if (!src || (inPieces(src) && !ownPlayer())) {
    v.removeAttribute('src');
    v.load();
    if (src) {
      attach(v, mine, at);
    }
    return;
  }
  v.src = src;
  v.load();
}

function attach(v: HTMLVideoElement, mine: Mine, at: number) {
  let failed = () => playing.get(v) === mine && v.dispatchEvent(new Event('error'));
  import('hls.js/light').then(({default: H}) => {
    if (playing.get(v) !== mine) {
      return;  // (something else plays by now)
    }
    let c = H.DefaultConfig;
    let hls = new H({
      startPosition: at,
      // (never sharper than it's shown: a small picture doesn't keep the computer busy)
      capLevelToPlayerSize: true,
      abrEwmaDefaultEstimate: near ? 8_000_000 : 1_500_000,
      maxBufferLength: 24,
      maxMaxBufferLength: 48,
      backBufferLength: 60,
      // a piece is made when it's asked for, which takes a slow computer a while
      fragLoadPolicy: {default: {...c.fragLoadPolicy.default, maxTimeToFirstByteMs: 60_000}}
    });
    mine.hls = hls;
    let mended = false;
    hls.on(H.Events.ERROR, (_e, d) => {
      if (!d.fatal) {
        return;
      }
      if (d.type === H.ErrorTypes.MEDIA_ERROR && !mended) {
        mended = true;
        hls.recoverMediaError();
        return;
      }
      hls.destroy();
      mine.hls = undefined;
      failed();
    });
    hls.loadSource(mine.src);
    hls.attachMedia(v);
  }).catch(failed);
}
