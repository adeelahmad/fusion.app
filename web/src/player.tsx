// One audio element for the whole app: search results, people's feeds and the recording page all play
// through it, so a clip keeps playing while you move around, in the player that floats over the page (floating.tsx)
// whenever the page's own player is out of sight. The keyboard's media keys and the system's Now Playing work it
// (mediakeys.ts).
// Two helps for hard-to-hear recordings, kept per viewer: Voice boost (in the browser, on the way out: the speech
// band lifted and evened out so quiet and far voices come up, a limiter so nothing clips) and Clean noise (a
// copy Fusion makes with the noise taken down; played from where you are once it's ready).
// The element is a video element (it plays sound as an audio element does): a video recording played on its page
// shows its picture there, the same element moved into the page's screen so it plays on; elsewhere the picture is in
// the floating player until it's closed (the sound goes on). Lists and search results play a video's sound, as before.
import {createContext, ReactNode, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState} from 'react';
import {get, logActivity} from './api';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {ToggleButton} from '@react-spectrum/s2/ToggleButton';
import {Tooltip, TooltipTrigger} from '@react-spectrum/s2/Tooltip';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {stem} from './format';
import {load, playsPieces, srcOf, streamFor, streamOf} from './pieces';
import {changeKeys, dropKeys, holdKeys, keysAt, keysPlaying, watchPageMedia, type Keys} from './mediakeys';

export interface Track {
  id: number;
  name: string;
  duration?: number | null;
  /** A video recording played on its page: its picture plays too (lists and search results play its sound). */
  video?: boolean;
  /** Anything else that plays (a file nobody transcribed, something Fusion made): where its sound or video is. It has
   * no waveform, captions or clean copy, and its id is below zero (`fileTrack`). */
  src?: string;
  /** The page it's on, when that isn't a recording's. */
  href?: string;
  /** Only this moment of it (a clip, ADR-209): it starts there, and stops or goes to the next one at its end. */
  clip?: {id: number; t0: number; t1: number; title: string};
}

/** A track in a list: two clips of one recording are two. */
const keyOf = (t: Track) => (t.clip ? `${t.id}k${t.clip.id}` : String(t.id));

/** A file that isn't a recording in the catalogue, to play: `ref` is its resource (x12). */
export function fileTrack(ref: string, name: string, src: string, video: boolean, href = `/resource/${ref}`): Track {
  let n = Number(ref.slice(1)) || 0;
  return {id: -(n * 2 + (ref[0] === 'm' ? 1 : 2)), name, src, video, href};
}

/** The page a track is on, at the moment it's at. */
export function hrefOf(t: Track, at: number) {
  return t.href ?? `/file/${t.id}?t=${Math.floor(at)}`;
}

/** What a track is called (a file's name without its ending). */
export const titleOf = (t: Track) => (t.clip ? t.clip.title : t.src ? t.name : stem(t.name));

/** What plays a video recording's picture (GET /api/files/{id}/video): the original as it is, or a copy the browser
 * plays, made once in the background (`making`, how far in `progress`); `ready` when it plays now, `error` why not. */
export interface Picture {
  video: boolean;
  plays: 'original' | 'copy' | null;
  ready: boolean;
  making: boolean;
  progress: number | null;
  error: string | null;
  /** Where it plays in pieces (pieces.ts), and what the original takes (kbit/s). */
  stream?: string | null;
  kbps?: number;
  /** It plays in pieces here. */
  streams?: boolean;
}

/** The app's player, to the media keys. */
const PLAYER = {};
const nowPlaying = (t: Track) => ({title: titleOf(t), picture: t.video && !t.src ? `/api/files/${t.id}/poster.jpg` : undefined});

let theElement: HTMLVideoElement | null = null;

/** The one media element, made the first time it's needed and never again. */
function mediaElement(): HTMLVideoElement {
  if (!theElement) {
    theElement = document.createElement('video');
    theElement.preload = 'metadata';
    theElement.playsInline = true;
    theElement.className = 'fu-video';
  }
  return theElement;
}

/** Whether this browser plays HEVC (Safari, and Chrome or Edge where the computer decodes it). */
function playsHevc(v: HTMLVideoElement) {
  try {
    return v.canPlayType('video/mp4; codecs="hvc1.1.6.L93.B0"') === 'probably';
  } catch {
    return false;
  }
}

export type Boost = 'off' | 'boost' | 'strong' | 'whisper';
export const BOOSTS: [Boost, string, string][] = [
  ['off', 'Off', 'As recorded'],
  ['boost', 'Boost', 'Voices lifted and evened out'],
  ['strong', 'Strong', 'For far or quiet voices'],
  ['whisper', 'Whisper', 'As loud as it goes: whispers come up (and so does the noise)']
];
// per mode: high-pass and low-pass (Hz), presence lift at 3 kHz (dB), compressor threshold (dB) and ratio, makeup (dB)
const SHAPE: Record<Exclude<Boost, 'off'>, {hp: number; lp: number; presence: number; threshold: number; ratio: number; makeup: number}> = {
  boost: {hp: 80, lp: 9000, presence: 4, threshold: -28, ratio: 4, makeup: 6},
  strong: {hp: 100, lp: 8000, presence: 6, threshold: -40, ratio: 8, makeup: 13},
  whisper: {hp: 120, lp: 7000, presence: 8, threshold: -52, ratio: 14, makeup: 22}
};
/** Clean noise: off; asked for, Fusion making the copy; playing the clean copy; or why it couldn't. */
export type Clean = 'off' | 'making' | 'on' | 'error';

function kept(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function keep(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // (for this page only)
  }
}

interface Graph {
  ctx: AudioContext;
  src: MediaElementAudioSourceNode;
  hp: BiquadFilterNode;
  lp: BiquadFilterNode;
  presence: BiquadFilterNode;
  comp: DynamicsCompressorNode;
  gain: GainNode;
  limiter: DynamicsCompressorNode;
}

interface PlayerValue {
  track: Track | null;
  playing: boolean;
  time: number;
  duration: number;
  rate: number;
  error: string;
  audio: HTMLVideoElement | null;
  play: (track: Track, at?: number) => void;
  /** One after the other, from the one at `from` (the first). */
  playAll: (tracks: Track[], from?: number) => void;
  toggle: () => void;
  pause: () => void;
  seek: (t: number) => void;
  skip: (by: number) => void;
  setRate: (r: number) => void;
  stop: () => void;
  boost: Boost;
  setBoost: (b: Boost) => void;
  clean: Clean;
  cleanError: string;
  setClean: (on: boolean) => void;
  /** The playing video's picture: what plays it (null: no video playing with its picture). */
  picture: Picture | null;
  /** Neither the video nor its copy played in this browser: the sound plays. */
  pictureBroken: boolean;
  /** Ask what would play a video recording's picture, before it plays (its page asks as it opens). */
  peek: (id: number) => void;
  /** The recording playing plays its picture too (its page opened while its sound played). */
  watch: () => void;
  /** A video page's screen for the picture while that recording plays (a ref callback: the cleanup takes it out). */
  screen: (id: number, node: HTMLElement) => () => void;
  /** A page's own player for a recording (a ref callback): while it's in sight, nothing floats. */
  controls: (id: number, node: HTMLElement) => () => void;
  /** What's playing has its own player or screen in sight on this page. */
  inSight: boolean;
  /** The floating player's place for the picture (a ref callback). */
  corner: (node: HTMLElement | null) => (() => void) | undefined;
  /** The corner's picture was closed (the sound goes on). */
  pictureHidden: boolean;
  hidePicture: () => void;
  retryPicture: () => void;
  captions: boolean;
  setCaptions: (on: boolean) => void;
  /** What the captions are made from, as a query (the page's edits and its Translation switch). */
  setCaptionQuery: (q: string) => void;
  fullscreen: () => void;
  /** The picture in a window of its own, over every app: whether this browser can, whether it is, and turn it. */
  canPop: boolean;
  popped: boolean;
  pop: () => void;
  /** The list a page shows, so Next and Previous go through it once something in it plays (`usePlayList`). */
  list: (tracks: Track[]) => () => void;
  /** To the next or the one before in the list it was played from (null: there's none). */
  next: (() => void) | null;
  previous: (() => void) | null;
}

const PlayerContext = createContext<PlayerValue | null>(null);

export function usePlayer() {
  let v = useContext(PlayerContext);
  if (!v) {
    throw new Error('usePlayer outside PlayerProvider');
  }
  return v;
}

/** Next and Previous (the media keys and the floating player's) go through these once one of them plays. */
export function usePlayList(tracks: Track[]) {
  let {list} = usePlayer();
  let key = tracks.map(keyOf).join();
  useEffect(() => list(tracks), [list, key]);
}

export function PlayerProvider({children}: {children: ReactNode}) {
  let ref = useRef<HTMLVideoElement | null>(null);
  if (!ref.current) {
    ref.current = mediaElement();
  }
  let home = useRef<HTMLDivElement>(null);  // out of sight: where the element is while no picture shows
  let [track, setTrack] = useState<Track | null>(null);
  let [playing, setPlaying] = useState(false);
  let [time, setTime] = useState(0);
  let [duration, setDuration] = useState(0);
  let [rate, setRateState] = useState(1);
  let [error, setError] = useState('');
  let pendingSeek = useRef<number | null>(null);
  let logged = useRef<number | null>(null);
  let graph = useRef<Graph | null>(null);
  let [boost, setBoostState] = useState<Boost>(() => {
    let b = kept('fu-voice-boost') as Boost | null;
    return b && b in SHAPE ? b : 'off';
  });
  let [cleanWanted, setCleanWanted] = useState(() => kept('fu-clean-noise') === '1');
  let [clean, setCleanState] = useState<Clean>('off');
  let [cleanError, setCleanError] = useState('');
  let cleanAgain = useRef(false);  // turned on by hand: a copy that failed before is tried again
  // a video's picture: what plays it (`key`: the recording and whether its copy was asked for), the recording whose
  // original didn't play here (its copy asked for), and whether nothing played at all (the sound only)
  let [picture, setPicture] = useState<(Picture & {key: string}) | null>(null);
  let [copyFor, setCopyFor] = useState<number | null>(null);
  let [pictureBroken, setPictureBroken] = useState(false);
  let [pictureTick, setPictureTick] = useState(0);
  let pictureAgain = useRef(false);  // Try again: a copy that failed before is tried again
  let peeked = useRef(new Map<number, Picture>());  // what video pages found out before playing
  let [pictureHidden, setPictureHidden] = useState(false);
  let [captions, setCaptionsState] = useState(() => kept('fu-captions') !== '0');
  let [captionQuery, setCaptionQuery] = useState('');
  let hevc = useMemo(() => !!ref.current && playsHevc(ref.current), []);
  // the list on the page now, and the one that what's playing was played from
  let listed = useRef<Track[]>([]);
  let [queue, setQueue] = useState<Track[]>([]);
  // the pages' own players and screens, and which are in sight
  let [sights, setSights] = useState<{node: HTMLElement; id: number; seen: boolean}[]>([]);
  let [popped, setPopped] = useState(false);

  /** The voice boost on the way out (made the first time it's wanted, from a click: browsers start sound then). */
  let shape = useCallback((b: Boost) => {
    let a = ref.current;
    if (!a || (b === 'off' && !graph.current)) {
      return;
    }
    try {
      if (!graph.current) {
        let ctx = new AudioContext();
        let src = ctx.createMediaElementSource(a);
        let hp = ctx.createBiquadFilter();
        hp.type = 'highpass';
        let lp = ctx.createBiquadFilter();
        lp.type = 'lowpass';
        let presence = ctx.createBiquadFilter();
        presence.type = 'peaking';
        presence.frequency.value = 3000;
        presence.Q.value = 0.9;
        let comp = ctx.createDynamicsCompressor();
        comp.knee.value = 10;
        comp.attack.value = 0.003;
        comp.release.value = 0.25;
        let gain = ctx.createGain();
        let limiter = ctx.createDynamicsCompressor();
        limiter.threshold.value = -2;
        limiter.knee.value = 0;
        limiter.ratio.value = 20;
        limiter.attack.value = 0.001;
        limiter.release.value = 0.08;
        hp.connect(lp).connect(presence).connect(comp).connect(gain).connect(limiter).connect(ctx.destination);
        graph.current = {ctx, src, hp, lp, presence, comp, gain, limiter};
      }
      let g = graph.current;
      g.ctx.resume().catch(() => {});
      g.src.disconnect();
      if (b === 'off') {
        g.src.connect(g.ctx.destination);
        return;
      }
      let k = SHAPE[b];
      g.hp.frequency.value = k.hp;
      g.lp.frequency.value = k.lp;
      g.presence.gain.value = k.presence;
      g.comp.threshold.value = k.threshold;
      g.comp.ratio.value = k.ratio;
      g.gain.gain.value = Math.pow(10, k.makeup / 20);
      g.src.connect(g.hp);
    } catch {
      // (no Web Audio here: plays as recorded)
    }
  }, []);

  /** Play from another source of the same recording (its clean copy, or back), from where it is. */
  let swap = useCallback((src: string) => {
    let a = ref.current;
    if (!a || srcOf(a) === src) {
      return;
    }
    let was = !a.paused;
    pendingSeek.current = pendingSeek.current ?? a.currentTime;  // (a place asked for and not reached yet stays)
    load(a, src, pendingSeek.current ?? 0);
    if (was) {
      a.play().catch(() => {});
    }
  }, []);

  // Clean noise: once Fusion has the copy (made on the first ask, a minute or so), play it from here on
  let trackId = track?.id;
  let file = track?.src;
  let pictureId = track?.video && !file ? track.id : null;  // (a recording's; another file's video is just played)
  let shownId = track?.video ? track.id : null;
  useEffect(() => {
    if (trackId == null) {
      return;
    }
    if (file) {
      setCleanState('off');
      return;
    }
    if (pictureId != null) {
      setCleanState('off');  // (a video playing with its picture: Clean noise is for the sound alone)
      return;
    }
    if (!cleanWanted) {
      setCleanState('off');
      swap(`/media/${trackId}`);
      return;
    }
    let stop = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let check = async () => {
      try {
        let again = cleanAgain.current;
        cleanAgain.current = false;
        let r = await get<{ready: boolean; making: boolean; error?: string | null}>(`/api/files/${trackId}/clean${again ? '?again=1' : ''}`);
        if (stop) {
          return;
        }
        if (r.ready) {
          setCleanState('on');
          swap(`/media/${trackId}?clean=1`);
        } else if (r.error) {
          setCleanState('error');
          setCleanError(r.error);
        } else {
          setCleanState('making');
          timer = setTimeout(check, 3000);
        }
      } catch (e: any) {
        if (!stop) {
          setCleanState('error');
          setCleanError(e?.message || 'the clean copy could not be made');
        }
      }
    };
    setCleanError('');
    check();
    return () => {
      stop = true;
      clearTimeout(timer);
    };
  }, [trackId, cleanWanted, swap, pictureId, file]);

  // A video's picture: what plays it, asked when it starts playing with its picture (which starts the copy a
  // browser plays when the original isn't one; asked again every 2 s while that's made)
  let forCopy = pictureId != null && copyFor === pictureId;
  let pictureKey = pictureId == null ? '' : `${pictureId}${forCopy ? '+copy' : ''}`;
  useEffect(() => {
    if (pictureId == null) {
      return;
    }
    let stop = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let check = async () => {
      let q = new URLSearchParams();
      if (playsPieces) {
        q.set('stream', '1');  // (no copy is made of one that plays in pieces)
      }
      if (hevc) {
        q.set('hevc', '1');
      }
      if (forCopy) {
        q.set('copy', '1');
      }
      if (pictureAgain.current) {
        q.set('again', '1');
        pictureAgain.current = false;
      }
      try {
        let query = q.toString();
        let r = await get<Picture>(`/api/files/${pictureId}/video${query ? `?${query}` : ''}`);
        if (stop) {
          return;
        }
        setPicture({...r, key: pictureKey});
        if (r.video && !r.ready && r.making && !streamFor(r)) {
          timer = setTimeout(check, 2000);
        }
      } catch (e: any) {
        if (!stop) {
          setPicture({video: true, plays: null, ready: false, making: false, progress: null,
            error: e?.message || 'the video could not be prepared', key: pictureKey});
        }
      }
    };
    check();
    return () => {
      stop = true;
      clearTimeout(timer);
    };
  }, [pictureKey, pictureTick, hevc]);
  // (what its page found out before it played, until the answer comes)
  let known = pictureId != null && !forCopy ? peeked.current.get(pictureId) : undefined;
  let shown: Picture | null = pictureId == null ? null : picture?.key === pictureKey ? picture : known ?? null;
  let stream = shown && !forCopy ? streamFor(shown) : null;
  if (shown && stream) {
    shown = {...shown, streams: true};
  }
  let pictureSrc = pictureId != null && shown?.video && stream && !pictureBroken ? stream
    : pictureId != null && shown?.video && shown.ready && !pictureBroken
    ? `/media/${pictureId}?video=1${hevc ? '&hevc=1' : ''}${forCopy ? '&copy=1' : ''}` : null;
  // the picture when it plays, else the sound (as before) while its copy is made, or when it can't be shown
  useEffect(() => {
    if (pictureId != null) {
      swap(pictureSrc ?? `/media/${pictureId}`);
    }
  }, [pictureId, pictureSrc, swap]);
  /** The video or its copy didn't play here: its copy is asked for; when that doesn't either, the sound plays. */
  let pictureFailed = (src: string) => {
    if (src.includes('copy=1')) {
      setPictureBroken(true);
    } else if (pictureId != null) {
      setCopyFor(pictureId);
    }
  };

  // Where the element is: the floating player's place for it (there only while the page's own screen is out of sight,
  // and unless the picture was closed), else the playing video's page screen, else out of sight (also while it has a
  // window of its own: taking it out of the page would close that). It's moved with appendChild, which keeps it
  // playing; never made again.
  let slots = useRef<{shown: number | null; page: {id: number; node: HTMLElement} | null; corner: HTMLElement | null; popped: boolean}>(
    {shown: null, page: null, corner: null, popped: false});
  let place = useCallback(() => {
    let v = ref.current;
    let s = slots.current;
    let to = s.shown == null || s.popped ? home.current : s.corner ?? (s.page?.id === s.shown ? s.page.node : home.current);
    if (v && to && v.parentElement !== to) {
      to.appendChild(v);
    }
    if (v && !document.fullscreenElement) {
      v.controls = s.shown != null && s.shown < 0 && !!to && to === s.page?.node;  // (a plain file's page has no others)
    }
  }, []);
  useLayoutEffect(() => {
    slots.current.shown = shownId;
    place();
  }, [shownId, place]);
  let watchSight = useCallback((id: number, node: HTMLElement) => {
    setSights(l => [...l, {node, id, seen: true}]);
    // (under the row on top counts as out of sight; a third of it is enough to see it by)
    let o = new IntersectionObserver(es => {
      let seen = es[es.length - 1].intersectionRatio >= 0.3;
      setSights(l => (l.some(s => s.node === node && s.seen !== seen) ? l.map(s => (s.node === node ? {...s, seen} : s)) : l));
    }, {threshold: [0, 0.3], rootMargin: '-64px 0px 0px 0px'});
    o.observe(node);
    return () => {
      o.disconnect();
      setSights(l => l.filter(s => s.node !== node));
    };
  }, []);
  let screen = useCallback((id: number, node: HTMLElement) => {
    slots.current.page = {id, node};
    setPictureHidden(false);
    place();
    let unwatch = watchSight(id, node);
    // (taken out now, before the page takes its screen away: it never leaves the document, so it plays on)
    return () => {
      if (slots.current.page?.node === node) {
        slots.current.page = null;
      }
      place();
      unwatch();
    };
  }, [place, watchSight]);
  let corner = useCallback((node: HTMLElement | null) => {
    if (!node) {
      return undefined;
    }
    slots.current.corner = node;
    place();
    return () => {
      if (slots.current.corner === node) {
        slots.current.corner = null;
      }
      place();
    };
  }, [place]);

  // the poster and the captions (the transcript, WebVTT) of the video playing with its picture
  useEffect(() => {
    let v = ref.current;
    if (!v) {
      return;
    }
    v.querySelectorAll('track').forEach(t => t.remove());
    if (pictureId == null) {
      v.removeAttribute('poster');
      return;
    }
    v.poster = `/api/files/${pictureId}/poster.jpg`;
    let t = document.createElement('track');
    t.kind = 'captions';
    t.label = 'Transcript';
    t.default = true;
    t.src = `/api/files/${pictureId}/captions.vtt${captionQuery}`;
    v.appendChild(t);
    t.track.mode = captions ? 'showing' : 'hidden';
  }, [pictureId, captionQuery]);  // (CC on or off: below, without loading them again)
  useEffect(() => {
    let tracks = ref.current?.textTracks;
    for (let i = 0; tracks && i < tracks.length; i++) {
      tracks[i].mode = captions ? 'showing' : 'hidden';
    }
  }, [captions]);
  // fullscreen: the browser's own controls there (and none on the page, which has its own)
  useEffect(() => {
    let change = () => {
      let v = ref.current;
      if (v) {
        v.controls = document.fullscreenElement === v;
      }
      place();
    };
    document.addEventListener('fullscreenchange', change);
    return () => document.removeEventListener('fullscreenchange', change);
  }, [place]);
  let fullscreen = useCallback(() => {
    let v = ref.current as (HTMLVideoElement & {webkitEnterFullscreen?: () => void}) | null;
    if (!v) {
      return;
    }
    if (v.requestFullscreen) {
      v.requestFullscreen().catch(() => {});
    } else {
      v.webkitEnterFullscreen?.();  // (Safari on iPhone)
    }
  }, []);
  // a window of its own over every app (the browser's picture in picture)
  let canPop = !!document.pictureInPictureEnabled && !!ref.current?.requestPictureInPicture;
  let pop = useCallback(() => {
    let v = ref.current;
    if (!v) {
      return;
    }
    if (document.pictureInPictureElement === v) {
      document.exitPictureInPicture().catch(() => {});
      return;
    }
    slots.current.popped = true;
    place();
    v.requestPictureInPicture().catch(() => {
      slots.current.popped = false;
      place();
      setError('This picture can’t have a window of its own yet: try again once it plays');
    });
  }, [place]);
  let peek = useCallback((id: number) => {
    get<Picture>(`/api/files/${id}/video?peek=1${playsPieces ? '&stream=1' : ''}${hevc ? '&hevc=1' : ''}`)
      .then(r => peeked.current.set(id, r), () => {});
  }, [hevc]);

  let playIn = useCallback((t: Track, at: number | undefined, from: Track[]) => {
    let a = ref.current;
    if (!a) {
      return;
    }
    setError('');
    at ??= t.clip?.t0;
    let queued = from.some(x => keyOf(x) === keyOf(t)) ? from : [];
    if (!track || track.id !== t.id) {
      setTrack(t);
      setQueue(queued);
      setTime(at || 0);
      setDuration(t.duration || 0);
      setCopyFor(null);
      setPictureBroken(false);
      setPictureHidden(false);
      pendingSeek.current = at ?? null;
      // a video whose page said its picture plays now: that from the start (else the sound, as before, until it does)
      let known = t.video ? peeked.current.get(t.id) : undefined;
      load(a, t.src ? (t.video && streamOf(t.src, false)) || t.src : (known?.video && streamFor(known))
        || (known?.video && known.ready ? `/media/${t.id}?video=1${hevc ? '&hevc=1' : ''}` : `/media/${t.id}`), at ?? 0);
      a.playbackRate = rate;
      if (boost !== 'off') {
        shape(boost);  // (a click started this: the browser lets the boost's sound start now)
      }
    } else {
      if (keyOf(t) !== keyOf(track)) {
        setTrack({...t, video: t.video || track.video});  // (another moment of what's playing, or all of it)
        setQueue(queued);
      } else if (t.video && !track.video) {
        setTrack({...track, video: true});  // (its page played it: its picture too)
      }
      if (at != null) {
        a.currentTime = at;
        setTime(at);
      }
    }
    a.play().catch(e => {
      if (e?.name !== 'AbortError') {
        setError("This recording can't be played here");
      }
    });
    if (!t.src && logged.current !== t.id) {
      logged.current = t.id;
      logActivity('play', t.id);
    }
  }, [track, rate, boost, shape, hevc]);
  let play = useCallback((t: Track, at?: number) => playIn(t, at, listed.current), [playIn]);
  let playAll = useCallback((tracks: Track[], from = 0) => tracks[from] && playIn(tracks[from], undefined, tracks), [playIn]);
  let list = useCallback((tracks: Track[]) => {
    listed.current = tracks;
    return () => {
      if (listed.current === tracks) {
        listed.current = [];
      }
    };
  }, []);

  let seek = (t: number) => {
    let a = ref.current;
    if (a) {
      a.currentTime = Math.max(0, t);
      setTime(a.currentTime);
    }
  };
  let skip = (by: number) => {
    let a = ref.current;
    if (a) {
      a.currentTime = Math.max(0, Math.min((a.duration || Infinity), a.currentTime + by));
      setTime(a.currentTime);
    }
  };
  let stop = () => {
    let a = ref.current;
    if (a) {
      a.pause();
      load(a, '');
    }
    dropKeys(PLAYER);
    setTrack(null);
    setQueue([]);
    setPlaying(false);
    setTime(0);
    setCopyFor(null);
    setPictureBroken(false);
    logged.current = null;
  };
  let where = track ? queue.findIndex(t => keyOf(t) === keyOf(track!)) : -1;
  let after = where >= 0 ? queue[where + 1] : undefined;
  let before = where > 0 ? queue[where - 1] : undefined;
  let next = after ? () => playIn(after!, undefined, queue) : null;
  // (as music players do: a few seconds in, Previous starts this one again)
  let previous = where >= 0 && queue.length > 1 ? () => (before && (ref.current?.currentTime ?? 0) - (track?.clip?.t0 ?? 0) < 4 ? playIn(before, undefined, queue) : seek(track?.clip?.t0 ?? 0)) : null;
  // what the media keys do: always as the player is now
  let keysNow = useRef<{next: typeof next; previous: typeof previous; stop: () => void; clip: Track['clip']}>({next, previous, stop, clip: track?.clip});
  keysNow.current = {next, previous, stop, clip: track?.clip};
  let again = () => {  // (a clip that got to its end plays from its start)
    let a = ref.current;
    let c = keysNow.current.clip;
    if (a && c && a.currentTime >= c.t1 - 0.05) {
      a.currentTime = c.t0;
    }
    return a?.play();
  };
  let keys = useMemo<Keys>(() => ({
    play: () => void again()?.catch(() => setError("This recording can't be played here")),
    pause: () => ref.current?.pause(), stop: () => keysNow.current.stop(), seek, skip,
    next: next ? () => keysNow.current.next?.() : undefined, previous: previous ? () => keysNow.current.previous?.() : undefined
  }), [!!next, !!previous]);
  let tellAt = () => {
    let a = ref.current;
    if (a) {
      keysAt(PLAYER, a.currentTime, a.duration, a.playbackRate);
    }
  };
  useEffect(() => {
    if (track && playing) {
      holdKeys(PLAYER, nowPlaying(track), keys);
      tellAt();
    } else if (track) {
      changeKeys(PLAYER, nowPlaying(track), keys);
    }
  }, [track, playing, keys]);
  useEffect(() => watchPageMedia(mediaElement()), []);

  // the element's events (it isn't React's: it's made once and moved around)
  let on = useRef<Record<string, () => void>>({});
  on.current = {
    play: () => {
      setPlaying(true);
    },
    pause: () => {
      setPlaying(false);
      keysPlaying(PLAYER, false);
      tellAt();
    },
    ended: () => {
      setPlaying(false);
      keysPlaying(PLAYER, false);
      if (track?.clip) {
        next?.();
      }
    },
    seeked: () => tellAt(),
    ratechange: () => tellAt(),
    enterpictureinpicture: () => setPopped(true),
    leavepictureinpicture: () => {
      setPopped(false);
      slots.current.popped = false;
      place();
    },
    timeupdate: () => {
      let a = ref.current;
      let at = a?.currentTime ?? 0;
      let c = track?.clip;
      setTime(at);
      if (!a || !c || pendingSeek.current != null || a.seeking) {
        return;
      }
      if (at > c.t1 + 1.5 || at < c.t0 - 1.5) {
        setTrack({...track!, clip: undefined});  // (moved to somewhere else in the recording: it plays on)
        setQueue([]);
      } else if (at >= c.t1 && !a.paused) {
        if (next) {
          next();
        } else {
          a.pause();
        }
      }
    },
    loadedmetadata: () => {
      let a = ref.current;
      if (!a) {
        return;
      }
      if (isFinite(a.duration)) {
        setDuration(a.duration);
      }
      if (pendingSeek.current != null) {
        a.currentTime = pendingSeek.current;
        pendingSeek.current = null;
      }
      tellAt();
      let src = srcOf(a);
      if (src.includes('video=1') && a.videoWidth === 0) {
        pictureFailed(src);  // (a picture this browser doesn't decode, its sound playing alone)
      }
    },
    error: () => {
      let src = ref.current ? srcOf(ref.current) : '';
      let pieces = track?.video && track.src === src ? streamOf(src, true) : null;
      if (pieces) {  // a video in a format this browser doesn't play: in pieces it does
        swap(pieces);
        ref.current?.play().catch(() => {});
        return;
      }
      if (src.includes('clean=1') && trackId != null) {  // the clean copy didn't play: the recording as it is
        setCleanState('error');
        setCleanError('the clean copy did not play');
        swap(`/media/${trackId}`);
        return;
      }
      if (pictureId != null && (src.includes('video=1') || src.includes('/stream/'))) {  // the picture didn't play: its copy, else the sound
        pictureFailed(src);
        return;
      }
      if (src) {
        setError("This recording can't be played here (missing, or a format the browser doesn't play)");
        setPlaying(false);
      }
    }
  };
  useLayoutEffect(() => {
    let a = ref.current;
    if (!a) {
      return;
    }
    let listeners = Object.keys(on.current).map(name => [name, () => on.current[name]?.()] as const);
    listeners.forEach(([name, f]) => a.addEventListener(name, f));
    place();  // (out of sight to begin with)
    return () => listeners.forEach(([name, f]) => a.removeEventListener(name, f));
  }, [place]);

  let value = useMemo<PlayerValue>(() => ({
    track, playing, time, duration, rate, error, audio: ref.current, play, playAll,
    toggle: () => {
      let a = ref.current;
      if (!a || !track) {
        return;
      }
      if (a.paused) {
        again()?.catch(() => setError("This recording can't be played here"));
      } else {
        a.pause();
      }
    },
    pause: () => ref.current?.pause(),
    seek,
    skip,
    setRate: (r: number) => {
      setRateState(r);
      if (ref.current) {
        ref.current.playbackRate = r;
      }
    },
    stop,
    boost,
    setBoost: (b: Boost) => {
      setBoostState(b);
      keep('fu-voice-boost', b);
      shape(b);
    },
    clean,
    cleanError,
    setClean: (on: boolean) => {
      cleanAgain.current = on;
      setCleanWanted(on);
      keep('fu-clean-noise', on ? '1' : '0');
    },
    picture: shown,
    pictureBroken,
    peek,
    watch: () => setTrack(t => (t && !t.video ? {...t, video: true} : t)),
    screen,
    corner,
    pictureHidden,
    hidePicture: () => setPictureHidden(true),
    retryPicture: () => {
      pictureAgain.current = true;
      setPictureBroken(false);
      setPictureTick(n => n + 1);
    },
    captions,
    setCaptions: (on: boolean) => {
      setCaptionsState(on);
      keep('fu-captions', on ? '1' : '0');
    },
    setCaptionQuery,
    fullscreen, canPop, popped, pop, list, next, previous,
    controls: watchSight,
    inSight: !!track && sights.some(s => s.id === track!.id && s.seen)
  }), [track, playing, time, duration, rate, error, play, playAll, boost, clean, cleanError, shape, trackId, shown, pictureBroken,
    peek, screen, corner, pictureHidden, captions, fullscreen,
    canPop, popped, pop, list, queue, sights, watchSight]);

  return (
    <PlayerContext.Provider value={value}>
      {children}
      <div ref={home} hidden />
    </PlayerContext.Provider>
  );
}


/** Voice boost (a menu: off, boost, strong, whisper) and Clean noise (on or off), for the player bar and the
 * recording page; kept for this browser. */
export function VoiceControls() {
  let p = usePlayer();
  let label = BOOSTS.find(b => b[0] === p.boost)?.[1] || 'Off';
  let file = !!p.track?.src;
  let watching = !!p.track?.video || file;  // (Clean noise is a copy of the sound alone: not while a video's picture plays)
  let cleanTip = file ? 'For transcribed recordings only' : watching ? 'Not while the video plays: the clean copy is the sound alone'
    : p.clean === 'making' ? 'Cleaning the noise out: Fusion is making a clean copy (a minute or so); it plays from where you are once ready'
    : p.clean === 'on' ? 'Playing a copy with the noise taken down'
      : p.clean === 'error' ? `The clean copy couldn't be made: ${p.cleanError}` : 'Take the noise down (Fusion makes a clean copy)';
  return (
    <span className={style({display: 'inline-flex', gap: 4, alignItems: 'center'})}>
      <MenuTrigger>
        <ActionButton size="S" isQuiet aria-label={`Voice boost: ${label}`}>
          <Text>{p.boost === 'off' ? 'Voice boost' : `Voice: ${label}`}</Text>
        </ActionButton>
        <Menu aria-label="Voice boost" selectionMode="single" disallowEmptySelection selectedKeys={new Set([p.boost])}
          onSelectionChange={keys => {
            let k = keys === 'all' ? 'off' : [...keys][0];
            if (k) {
              p.setBoost(String(k) as Boost);
            }
          }}>
          {BOOSTS.map(([k, name, hint]) => (
            <MenuItem key={k} id={k} textValue={name}>
              <Text slot="label">{name}</Text>
              <Text slot="description">{hint}</Text>
            </MenuItem>
          ))}
        </Menu>
      </MenuTrigger>
      <TooltipTrigger delay={400}>
        <ToggleButton size="S" isQuiet isSelected={p.clean !== 'off' && p.clean !== 'error'} onChange={p.setClean}
          isDisabled={watching} aria-label={`Clean noise: ${cleanTip}`}>
          <Text>{p.clean === 'making' ? 'Cleaning…' : p.clean === 'error' ? 'Clean noise (failed)' : 'Clean noise'}</Text>
        </ToggleButton>
        <Tooltip>{cleanTip}</Tooltip>
      </TooltipTrigger>
    </span>
  );
}
