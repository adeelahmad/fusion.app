// One audio element for the whole app: search results, people's feeds and the recording page all play
// through it, so a clip keeps playing while you move around. The bar at the bottom shows what's playing.
// Two helps for hard-to-hear recordings, kept per viewer: Voice boost (in the browser, on the way out: the speech
// band lifted and evened out so quiet and far voices come up, a limiter so nothing clips) and Clean noise (a
// copy Fusion makes with the noise taken down; played from where you are once it's ready).
// The element is a video element (it plays sound as an audio element does): a video recording played on its page
// shows its picture there, the same element moved into the page's screen so it plays on; elsewhere the picture
// floats in a corner until it's closed (the sound goes on). Lists and search results play a video's sound, as before.
import {Icon} from './ui/fusion';
import {createContext, ReactNode, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState} from 'react';
import {get, logActivity} from './api';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {ToggleButton} from '@react-spectrum/s2/ToggleButton';
import {Tooltip, TooltipTrigger} from '@react-spectrum/s2/Tooltip';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {clock, stem} from './format';
import {navigate, useLocation} from './router';

export interface Track {
  id: number;
  name: string;
  duration?: number | null;
  /** A video recording played on its page: its picture plays too (lists and search results play its sound). */
  video?: boolean;
}

/** What plays a video recording's picture (GET /api/files/{id}/video): the original as it is, or a copy the browser
 * plays, made once in the background (`making`, how far in `progress`); `ready` when it plays now, `error` why not. */
export interface Picture {
  video: boolean;
  plays: 'original' | 'copy' | null;
  ready: boolean;
  making: boolean;
  progress: number | null;
  error: string | null;
}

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
  /** The corner's place for the picture elsewhere (a ref callback). */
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
}

const PlayerContext = createContext<PlayerValue | null>(null);

export function usePlayer() {
  let v = useContext(PlayerContext);
  if (!v) {
    throw new Error('usePlayer outside PlayerProvider');
  }
  return v;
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
    if (!a || a.getAttribute('src') === src) {
      return;
    }
    let was = !a.paused;
    pendingSeek.current = pendingSeek.current ?? a.currentTime;  // (a place asked for and not reached yet stays)
    a.src = src;
    a.load();
    if (was) {
      a.play().catch(() => {});
    }
  }, []);

  // Clean noise: once Fusion has the copy (made on the first ask, a minute or so), play it from here on
  let trackId = track?.id;
  let pictureId = track?.video ? track.id : null;
  useEffect(() => {
    if (trackId == null) {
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
  }, [trackId, cleanWanted, swap, pictureId]);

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
        if (r.video && !r.ready && r.making) {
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
  let pictureSrc = pictureId != null && shown?.video && shown.ready && !pictureBroken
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

  // Where the element is: the playing video's page screen, else the corner (elsewhere, unless it was closed), else
  // out of sight. It's moved with appendChild, which keeps it playing; never made again.
  let slots = useRef<{shown: number | null; page: {id: number; node: HTMLElement} | null; corner: HTMLElement | null}>(
    {shown: null, page: null, corner: null});
  let place = useCallback(() => {
    let v = ref.current;
    let s = slots.current;
    let to = s.shown != null && s.page?.id === s.shown ? s.page.node : s.shown != null && s.corner ? s.corner : home.current;
    if (v && to && v.parentElement !== to) {
      to.appendChild(v);
    }
  }, []);
  useLayoutEffect(() => {
    slots.current.shown = pictureId;
    place();
  }, [pictureId, place]);
  let screen = useCallback((id: number, node: HTMLElement) => {
    slots.current.page = {id, node};
    setPictureHidden(false);
    place();
    // (taken out now, before the page takes its screen away: it never leaves the document, so it plays on)
    return () => {
      if (slots.current.page?.node === node) {
        slots.current.page = null;
      }
      place();
    };
  }, [place]);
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
    };
    document.addEventListener('fullscreenchange', change);
    return () => document.removeEventListener('fullscreenchange', change);
  }, []);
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
  let peek = useCallback((id: number) => {
    get<Picture>(`/api/files/${id}/video?peek=1${hevc ? '&hevc=1' : ''}`)
      .then(r => peeked.current.set(id, r), () => {});
  }, [hevc]);

  let play = useCallback((t: Track, at?: number) => {
    let a = ref.current;
    if (!a) {
      return;
    }
    setError('');
    if (!track || track.id !== t.id) {
      setTrack(t);
      setTime(at || 0);
      setDuration(t.duration || 0);
      setCopyFor(null);
      setPictureBroken(false);
      setPictureHidden(false);
      pendingSeek.current = at ?? null;
      // a video whose page said its picture plays now: that from the start (else the sound, as before, until it does)
      let known = t.video ? peeked.current.get(t.id) : undefined;
      a.src = known?.video && known.ready ? `/media/${t.id}?video=1${hevc ? '&hevc=1' : ''}` : `/media/${t.id}`;
      a.playbackRate = rate;
      a.load();
      if (boost !== 'off') {
        shape(boost);  // (a click started this: the browser lets the boost's sound start now)
      }
    } else {
      if (t.video && !track.video) {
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
    if (logged.current !== t.id) {
      logged.current = t.id;
      logActivity('play', t.id);
    }
  }, [track, rate, boost, shape, hevc]);

  // the element's events (it isn't React's: it's made once and moved around)
  let on = useRef<Record<string, () => void>>({});
  on.current = {
    play: () => setPlaying(true),
    pause: () => setPlaying(false),
    ended: () => setPlaying(false),
    timeupdate: () => setTime(ref.current?.currentTime ?? 0),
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
      let src = a.getAttribute('src') || '';
      if (src.includes('video=1') && a.videoWidth === 0) {
        pictureFailed(src);  // (a picture this browser doesn't decode, its sound playing alone)
      }
    },
    error: () => {
      let src = ref.current?.getAttribute('src') || '';
      if (src.includes('clean=1') && trackId != null) {  // the clean copy didn't play: the recording as it is
        setCleanState('error');
        setCleanError('the clean copy did not play');
        swap(`/media/${trackId}`);
        return;
      }
      if (src.includes('video=1')) {  // the picture didn't play: its copy, else the sound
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
    track, playing, time, duration, rate, error, audio: ref.current, play,
    toggle: () => {
      let a = ref.current;
      if (!a || !track) {
        return;
      }
      if (a.paused) {
        a.play().catch(() => setError("This recording can't be played here"));
      } else {
        a.pause();
      }
    },
    pause: () => ref.current?.pause(),
    seek: (t: number) => {
      let a = ref.current;
      if (a) {
        a.currentTime = Math.max(0, t);
        setTime(a.currentTime);
      }
    },
    skip: (by: number) => {
      let a = ref.current;
      if (a) {
        a.currentTime = Math.max(0, Math.min((a.duration || Infinity), a.currentTime + by));
        setTime(a.currentTime);
      }
    },
    setRate: (r: number) => {
      setRateState(r);
      if (ref.current) {
        ref.current.playbackRate = r;
      }
    },
    stop: () => {
      let a = ref.current;
      if (a) {
        a.pause();
        a.removeAttribute('src');
        a.load();
      }
      setTrack(null);
      setPlaying(false);
      setTime(0);
      setCopyFor(null);
      setPictureBroken(false);
      logged.current = null;
    },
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
    fullscreen
  }), [track, playing, time, duration, rate, error, play, boost, clean, cleanError, shape, trackId, shown, pictureBroken,
    peek, screen, corner, pictureHidden, captions, fullscreen]);

  return (
    <PlayerContext.Provider value={value}>
      {children}
      <div ref={home} hidden />
    </PlayerContext.Provider>
  );
}


/** The bar at the bottom while something plays (hidden on that recording's own page: it has its own player). */
export function MiniPlayer() {
  let p = usePlayer();
  let {pathname} = useLocation();
  if (!p.track || pathname === `/file/${p.track.id}` || pathname.startsWith('/embed/')) {
    return null;
  }
  let href = `/file/${p.track.id}?t=${Math.floor(p.time)}`;
  return (
    <>
      {p.track.video && !p.pictureHidden && <Corner href={href} name={p.track.name} />}
      <div className="fu-player" role="region" aria-label="Player">
        <button type="button" className="fu-play" aria-label={p.playing ? 'Pause' : 'Play'} onClick={p.toggle}>
          <Icon name={p.playing ? 'pause' : 'play'} size={18} />
        </button>
        <a className="fu-ptitle" href={href} onClick={e => {
          e.preventDefault();
          navigate(href);
        }}>{stem(p.track.name)}</a>
        <span className="fu-pstate">{`${clock(p.time)} of ${clock(p.duration)}${p.playing ? '' : ' · paused'}`}</span>
        {p.error && <span className="fu-perror">{p.error}</span>}
        <MiniWave id={p.track.id} share={p.duration ? Math.min(1, p.time / p.duration) : 0}>
          <input type="range" aria-label="Position" min={0} max={Math.max(1, p.duration)} step={1} aria-valuetext={`${clock(p.time)} of ${clock(p.duration)}`}
            value={Math.min(p.time, p.duration || p.time)} onChange={e => p.seek(Number(e.target.value))} />
        </MiniWave>
        <button type="button" className="fu-iconbtn" aria-label="Back 5 seconds" title="Back 5 seconds" onClick={() => p.skip(-5)}><Icon name="back" /></button>
        <button type="button" className="fu-iconbtn" aria-label="Forward 5 seconds" title="Forward 5 seconds" onClick={() => p.skip(5)}><Icon name="forward" /></button>
        <VoiceControls />
        <button type="button" className="fu-iconbtn" aria-label="Stop and close the player" title="Stop and close" onClick={p.stop}><Icon name="close" /></button>
      </div>
    </>
  );
}

/** The bars the bar's waveform has. */
const BARS = 160;

/** The sound's shape behind the bar's slider: where it's loud, where nobody speaks, and what has been played. Without
 * it (still being worked out, or a file with no sound) the slider is an ordinary one. */
function MiniWave({id, share, children}: {id: number; share: number; children: ReactNode}) {
  let [got, setGot] = useState<{id: number; peaks: number[]} | null>(null);
  useEffect(() => {
    let ctl = new AbortController();
    get<{peaks: number[]} | null>(`/api/files/${id}/peaks?n=${BARS}`, ctl.signal)
      .then(d => !ctl.signal.aborted && setGot(d?.peaks?.length ? {id, peaks: d.peaks} : null), () => {});
    return () => ctl.abort();
  }, [id]);
  let path = useMemo(() => {
    let peaks = got?.peaks || [];
    let top = Math.max(1, ...peaks);
    return peaks.map((v, i) => {
      let h = Math.max(1.5, v / top * 30);
      return `M${i * 3 + 1.5} ${(32 - h) / 2}v${h.toFixed(1)}`;
    }).join('');
  }, [got]);
  let shown = got?.id === id;
  let wide = (got?.peaks.length || 1) * 3;
  return (
    <span className="fu-pwave" data-shown={shown || undefined}>
      {shown && (
        <>
          <svg viewBox={`0 0 ${wide} 32`} preserveAspectRatio="none" aria-hidden className="fu-pwave-rest"><path d={path} /></svg>
          <svg viewBox={`0 0 ${wide} 32`} preserveAspectRatio="none" aria-hidden className="fu-pwave-played"
            style={{clipPath: `inset(0 ${(1 - share) * 100}% 0 0)`}}><path d={path} /></svg>
        </>
      )}
      {children}
    </span>
  );
}

/** The picture of the video playing, small in a corner while you're elsewhere: open it to go back to the recording,
 * close it and the sound goes on (the bar below still has it). */
function Corner({href, name}: {href: string; name: string}) {
  let p = usePlayer();
  return (
    <div className="fu-corner" role="region" aria-label="Video">
      <div className="fu-corner-slot" ref={p.corner} />
      <button type="button" className="fu-corner-open" aria-label={`Back to ${stem(name)}`} title="Back to the recording"
        onClick={() => navigate(href)} />
      <button type="button" className="fu-corner-close" aria-label="Close the picture (the sound goes on)"
        title="Close the picture (the sound goes on)" onClick={p.hidePicture}><Icon name="close" size={16} /></button>
    </div>
  );
}

/** Voice boost (a menu: off, boost, strong, whisper) and Clean noise (on or off), for the player bar and the
 * recording page; kept for this browser. */
export function VoiceControls() {
  let p = usePlayer();
  let label = BOOSTS.find(b => b[0] === p.boost)?.[1] || 'Off';
  let watching = !!p.track?.video;  // (Clean noise is a copy of the sound alone: not while a video's picture plays)
  let cleanTip = watching ? 'Not while the video plays: the clean copy is the sound alone'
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
