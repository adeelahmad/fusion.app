// The keyboard's media keys, the buttons on headphones and what the system says is playing (macOS's Now Playing,
// Windows' media controls, a Linux desktop's, a phone's lock screen), through the web's Media Session. What started
// playing last has them, and only one thing plays at a time: the app's player, a text read aloud, or a page's own
// small player (one with the browser's controls). When it goes away, what had them before gets them back.

export interface NowPlaying {
  title: string;
  /** A picture for it (an address in the app); the app's own otherwise. */
  picture?: string;
}

export interface Keys {
  play: () => void;
  pause: () => void;
  stop?: () => void;
  next?: () => void;
  previous?: () => void;
  seek?: (t: number) => void;
  skip?: (by: number) => void;
}

/** How far the skip buttons go when the system doesn't say (seconds). */
export const SKIP_BACK = 15;
export const SKIP_FORWARD = 30;

interface Held {who: object; what: NowPlaying; keys: Keys; playing: boolean; at?: MediaPositionState}

/** Who asked for the keys; the last one has them. */
const held: Held[] = [];

const session = () => (typeof navigator !== 'undefined' && 'mediaSession' in navigator ? navigator.mediaSession : null);

function handle(action: MediaSessionAction, f: MediaSessionActionHandler | null) {
  try {
    session()?.setActionHandler(action, f);
  } catch {
    // (an action this browser doesn't know)
  }
}

function showPosition(h: Held | undefined) {
  try {
    session()?.setPositionState(h?.at);
  } catch {
    // (a length it doesn't take, a live stream's say)
  }
}

/** Tell the system about whoever has the keys now. */
function show() {
  let s = session();
  if (!s) {
    return;
  }
  let h = held[held.length - 1];
  if (!h) {
    s.metadata = null;
    s.playbackState = 'none';
    (['play', 'pause', 'stop', 'nexttrack', 'previoustrack', 'seekto', 'seekforward', 'seekbackward'] as const).forEach(a => handle(a, null));
    showPosition(undefined);
    return;
  }
  let {what, keys} = h;
  s.metadata = new MediaMetadata({
    title: what.title, artist: 'Fusion',
    artwork: what.picture ? [{src: what.picture}] : [{src: '/icon-512.png', sizes: '512x512', type: 'image/png'}]
  });
  s.playbackState = h.playing ? 'playing' : 'paused';
  let {seek, skip} = keys;
  handle('play', keys.play);
  handle('pause', keys.pause);
  handle('stop', keys.stop ?? null);
  handle('seekto', seek ? d => d.seekTime != null && seek!(d.seekTime) : null);
  handle('seekbackward', skip ? d => skip!(-(d.seekOffset || SKIP_BACK)) : null);
  handle('seekforward', skip ? d => skip!(d.seekOffset || SKIP_FORWARD) : null);
  // (a keyboard has Next and Previous and no skip keys: with nothing next, they skip)
  handle('previoustrack', keys.previous ?? (skip ? () => skip!(-SKIP_BACK) : null));
  handle('nexttrack', keys.next ?? (skip ? () => skip!(SKIP_FORWARD) : null));
  showPosition(h);
}

/** `who` started playing (or what it plays changed): it has the keys now, and what had them stops. */
export function holdKeys(who: object, what: NowPlaying, keys: Keys) {
  let top = held[held.length - 1];
  let mine = held.find(h => h.who === who);
  if (mine) {
    held.splice(held.indexOf(mine), 1);
  }
  held.push({who, what, keys, playing: true, at: mine?.at});
  if (top && top.who !== who && top.playing) {
    top.playing = false;
    top.keys.pause();
  }
  show();
}

/** What `who` plays, and what its keys do, changed without it starting. */
export function changeKeys(who: object, what: NowPlaying, keys: Keys) {
  let h = held.find(x => x.who === who);
  if (h) {
    h.what = what;
    h.keys = keys;
    if (h === held[held.length - 1]) {
      show();
    }
  }
}

/** `who` paused, or plays on. */
export function keysPlaying(who: object, playing: boolean) {
  let h = held.find(x => x.who === who);
  if (h) {
    h.playing = playing;
    let s = session();
    if (s && h === held[held.length - 1]) {
      s.playbackState = playing ? 'playing' : 'paused';
    }
  }
}

/** Where `who` is in it. Said when it starts, stops, jumps or changes speed: the system counts on from there. */
export function keysAt(who: object, position: number, duration: number, playbackRate: number) {
  let h = held.find(x => x.who === who);
  if (h) {
    h.at = duration > 0 && isFinite(duration) ? {duration, playbackRate, position: Math.min(Math.max(0, position), duration)} : undefined;
    if (h === held[held.length - 1]) {
      showPosition(h);
    }
  }
}

/** `who` is closed: whoever had the keys before has them again. */
export function dropKeys(who: object) {
  let i = held.findIndex(h => h.who === who);
  if (i >= 0) {
    held.splice(i, 1);
    show();
  }
}

/** The small players some pages have (an `<audio>` or `<video>` with the browser's own controls) get the keys while
 * they play too. `mine`: the app's player, which says so itself. */
export function watchPageMedia(mine: HTMLMediaElement) {
  let started = (e: Event) => {
    let el = e.target;
    if (!(el instanceof HTMLMediaElement) || el === mine || !el.controls || el.muted) {
      return;
    }
    let skip = (by: number) => {
      el.currentTime = Math.max(0, el.currentTime + by);
    };
    let at = () => keysAt(el, el.currentTime, el.duration, el.playbackRate);
    let known = held.some(h => h.who === el);
    holdKeys(el, {title: el.getAttribute('aria-label') || document.title}, {
      play: () => void el.play().catch(() => {}), pause: () => el.pause(), skip, seek: t => {
        el.currentTime = t;
      }
    });
    at();
    if (known) {
      return;
    }
    let paused = () => {
      if (el.isConnected) {
        keysPlaying(el, false);
        at();
        return;
      }
      // (its page closed: the browser stops it, and it's gone)
      dropKeys(el);
      el.removeEventListener('pause', paused);
      el.removeEventListener('seeked', at);
      el.removeEventListener('ratechange', at);
    };
    el.addEventListener('pause', paused);
    el.addEventListener('seeked', at);
    el.addEventListener('ratechange', at);
  };
  // (media events don't bubble: caught on the way down)
  document.addEventListener('play', started, true);
  return () => document.removeEventListener('play', started, true);
}
