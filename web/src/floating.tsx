// The player that floats over the page while something plays and its page's own player is out of sight: go anywhere,
// or scroll away, and it stays. Drag it where it's out of your way, or press its handle to send it to the next corner
// (the arrow keys move it too); make it small. Where you leave it is kept for this browser.
import {CSSProperties, PointerEvent as Press, ReactNode, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState} from 'react';
import {get} from './api';
import {clock} from './format';
import {keep, kept} from './kept';
import {hrefOf, titleOf, usePlayer, VoiceControls} from './player';
import {navigate, useLocation} from './router';
import {PHONE, useMedia} from './shell/Shell';
import {Icon} from './ui/fusion';
import './floating.css';

/** How far it is from the sides it's nearest to. */
interface Spot {h: 'left' | 'right'; v: 'top' | 'bottom'; x: number; y: number}
const EDGE = 16;
const RATES = [1, 1.25, 1.5, 2, 0.75];

function spotKept(): Spot | null {
  try {
    let s = JSON.parse(kept('player.spot') || 'null');
    return s && isFinite(s.x) && isFinite(s.y) ? {h: s.h === 'left' ? 'left' : 'right', v: s.v === 'top' ? 'top' : 'bottom', x: s.x, y: s.y} : null;
  } catch {
    return null;
  }
}

/** The room it may be in: beside the rail, under the row on top (or anywhere there's page, in a narrow window). */
function room() {
  let rail = document.querySelector('.fu-rail')?.getBoundingClientRect().right ?? 0;
  let top = document.querySelector('.fu-top')?.getBoundingClientRect().bottom ?? 0;
  return {left: rail, top: Math.max(0, top), right: document.documentElement.clientWidth, bottom: window.innerHeight};
}

/** A place for its top left corner, kept inside the room, as the distances from the nearest sides. */
function spotAt(left: number, top: number, w: number, h: number): Spot {
  let r = room();
  let x = Math.max(r.left + 4, Math.min(r.right - w - 4, left));
  let y = Math.max(r.top + 4, Math.min(r.bottom - h - 4, top));
  let side = x + w / 2 < (r.left + r.right) / 2 ? 'left' as const : 'right' as const;
  let end = y + h / 2 < (r.top + r.bottom) / 2 ? 'top' as const : 'bottom' as const;
  return {h: side, v: end, x: side === 'left' ? x : r.right - x - w, y: end === 'top' ? y : r.bottom - y - h};
}

/** Where it is, and what moves it. */
function useSpot(off: boolean) {
  let box = useRef<HTMLDivElement>(null);
  let [spot, setSpot] = useState<Spot | null>(spotKept);
  let [dragging, setDragging] = useState(false);
  let from = useRef<{x: number; y: number; left: number; top: number; on: boolean} | null>(null);
  let dragged = useRef(false);
  let last = useRef(spot);
  let to = useCallback((left: number, top: number, save = true) => {
    let r = box.current?.getBoundingClientRect();
    if (r) {
      let s = spotAt(left, top, r.width, r.height);
      last.current = s;
      setSpot(s);
      if (save) {
        keep('player.spot', JSON.stringify(s));
      }
    }
  }, []);
  // a smaller window, or a taller player: back inside (what you chose stays kept)
  useLayoutEffect(() => {
    let el = box.current;
    if (off || !el) {
      return;
    }
    let fit = () => {
      let r = el!.getBoundingClientRect();
      let m = room();
      if (last.current && !from.current && (r.left < m.left || r.top < m.top || r.right > m.right || r.bottom > m.bottom)) {
        to(r.left, r.top, false);
      }
    };
    let o = new ResizeObserver(fit);
    o.observe(el);
    window.addEventListener('resize', fit);
    return () => {
      o.disconnect();
      window.removeEventListener('resize', fit);
    };
  }, [off, to]);
  let nudge = (dx: number, dy: number) => {
    let r = box.current?.getBoundingClientRect();
    if (r) {
      to(r.left + dx, r.top + dy);
    }
  };
  let nextCorner = () => {
    let r = box.current?.getBoundingClientRect();
    if (!r) {
      return;
    }
    let m = room();
    let now = spotAt(r.left, r.top, r.width, r.height);
    let [h, v] = now.v === 'bottom' ? (now.h === 'right' ? ['left', 'bottom'] : ['left', 'top']) : now.h === 'left' ? ['right', 'top'] : ['right', 'bottom'];
    to(h === 'left' ? m.left + EDGE : m.right - r.width - EDGE, v === 'top' ? m.top + EDGE : m.bottom - r.height - EDGE);
  };
  let drag = off ? {} : {
    onPointerDown: (e: Press<HTMLElement>) => {
      dragged.current = false;
      let t = e.target as HTMLElement;
      // (its buttons, menus and slider are for pressing; the handle, the picture and the rest move it)
      if (e.button !== 0 || !e.currentTarget.contains(t) || (t.closest('button, a, input, [role=menu]') && !t.closest('[data-moves]'))) {
        return;
      }
      let r = e.currentTarget.getBoundingClientRect();
      from.current = {x: e.clientX, y: e.clientY, left: r.left, top: r.top, on: false};
    },
    onPointerMove: (e: Press<HTMLElement>) => {
      let f = from.current;
      if (!f) {
        return;
      }
      if (!f.on && Math.hypot(e.clientX - f.x, e.clientY - f.y) < 5) {
        return;
      }
      if (!f.on) {
        f.on = dragged.current = true;
        e.currentTarget.setPointerCapture(e.pointerId);
        setDragging(true);
      }
      to(f.left + e.clientX - f.x, f.top + e.clientY - f.y, false);
    },
    onPointerUp: () => {
      if (from.current?.on && last.current) {
        keep('player.spot', JSON.stringify(last.current));
      }
      from.current = null;
      setDragging(false);
    },
    onPointerCancel: () => {
      from.current = null;
      setDragging(false);
    },
    // (letting go over the picture or the handle isn't a press on it)
    onClickCapture: (e: React.MouseEvent) => {
      if (dragged.current) {
        dragged.current = false;
        e.preventDefault();
        e.stopPropagation();
      }
    }
  };
  let style: CSSProperties | undefined = off || !spot ? undefined : {left: 'auto', right: 'auto', bottom: 'auto', [spot.h]: spot.x, [spot.v]: spot.y};
  return {box, drag, dragging, nudge, nextCorner, style, home: !spot};
}

/** The floating player (not on a phone: there it sits over the tabs). */
export function MiniPlayer() {
  let p = usePlayer();
  let {pathname} = useLocation();
  if (!p.track || p.inSight || pathname.startsWith('/embed/')) {
    return null;
  }
  return <Floating />;
}

function Floating() {
  let p = usePlayer();
  let phone = useMedia(PHONE);
  let s = useSpot(phone);
  let [small, setSmall] = useState(() => kept('player.small') === '1');
  let track = p.track!;
  let title = titleOf(track);
  let href = hrefOf(track, p.time);
  let button = (name: string, icon: string, press: () => void) => (
    <button type="button" className="fu-iconbtn" aria-label={name} title={name} onClick={press}><Icon name={icon} /></button>
  );
  return (
    <>
      <div className="fu-floatroom" aria-hidden data-small={small || undefined} />
      <div className="fu-floating" ref={s.box} style={s.style} data-home={s.home || undefined} data-dragging={s.dragging || undefined} data-small={small || undefined} {...s.drag}>
        {track.video && !p.pictureHidden && !p.popped && <Corner href={href} title={title} />}
        <div className="fu-player" role="region" aria-label="Player">
          <div className="fu-prow">
            {!phone && (
              <button type="button" className="fu-iconbtn fu-pgrip" data-moves aria-label="Move the player: press for the next corner, or use the arrow keys"
                title="Drag to move it. Press for the next corner." onClick={s.nextCorner} onKeyDown={e => {
                  let by = {ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1]}[e.key];
                  if (by) {
                    e.preventDefault();
                    s.nudge(by[0] * (e.shiftKey ? 120 : 24), by[1] * (e.shiftKey ? 120 : 24));
                  }
                }}><Grip /></button>
            )}
            {small && <PlayButton />}
            <span className="fu-pname">
              <a className="fu-ptitle" href={href} title={title} draggable={false} onClick={e => {
                e.preventDefault();
                navigate(href);
              }}>{title}</a>
              <span className="fu-pstate">{`${track.clip ? `${clock(Math.max(0, p.time - track.clip.t0))} of ${clock(track.clip.t1 - track.clip.t0)}` : `${clock(p.time)} of ${clock(p.duration)}`}${p.playing ? '' : ' · paused'}`}</span>
            </span>
            {track.video && p.canPop && (!small || p.popped) && button(p.popped ? 'Bring the picture back' : 'Keep the picture over other apps', 'pop', p.pop)}
            {button(small ? 'Show all of the player' : 'Make the player small', small ? 'plus' : 'minus', () => {
              setSmall(!small);
              keep('player.small', small ? '0' : '1');
            })}
            {button('Stop and close the player', 'close', p.stop)}
          </div>
          {p.error && <span className="fu-perror" role="alert">{p.error}</span>}
          {!small && (
            <>
              <MiniWave id={track.src ? null : track.id} share={p.duration ? Math.min(1, p.time / p.duration) : 0}>
                <input type="range" aria-label="Position" min={0} max={Math.max(1, p.duration)} step={1} aria-valuetext={`${clock(p.time)} of ${clock(p.duration)}`}
                  value={Math.min(p.time, p.duration || p.time)} onChange={e => p.seek(Number(e.target.value))} />
              </MiniWave>
              <div className="fu-prow">
                {p.previous && button('Previous in the list', 'previous', p.previous)}
                {button('Back 5 seconds', 'back', () => p.skip(-5))}
                <PlayButton />
                {button('Forward 5 seconds', 'forward', () => p.skip(5))}
                {p.previous && <button type="button" className="fu-iconbtn" aria-label="Next in the list" title="Next in the list" disabled={!p.next} onClick={() => p.next?.()}><Icon name="next" /></button>}
                <button type="button" className="fu-iconbtn fu-prate" aria-label={`Speed ${p.rate}×`} title="Speed"
                  onClick={() => p.setRate(RATES[(RATES.indexOf(p.rate) + 1) % RATES.length])}>{`${p.rate}×`}</button>
                <VoiceControls />
              </div>
            </>
          )}
        </div>
      </div>
    </>
  );
}

function PlayButton() {
  let p = usePlayer();
  return (
    <button type="button" className="fu-play fu-play-sm" aria-label={p.playing ? 'Pause' : 'Play'} onClick={p.toggle}>
      <Icon name={p.playing ? 'pause' : 'play'} size={18} />
    </button>
  );
}

const Grip = () => (
  <svg width="20" height="20" viewBox="0 0 20 20" fill="currentColor" aria-hidden focusable="false">
    {[5, 10, 15].map(y => [7, 13].map(x => <circle key={`${x} ${y}`} cx={x} cy={y} r="1.5" />))}
  </svg>
);

/** The bars the small waveform has. */
const BARS = 160;

/** The sound's shape behind the slider: where it's loud, where nobody speaks, and what has been played. Without it
 * (still being worked out, a file with no sound, or not a recording: no id) the slider is an ordinary one. */
function MiniWave({id, share, children}: {id: number | null; share: number; children: ReactNode}) {
  let [got, setGot] = useState<{id: number; peaks: number[]} | null>(null);
  useEffect(() => {
    if (id == null) {
      return;
    }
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
  let shown = id != null && got?.id === id;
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

/** The picture of the video playing: press it to go back to its page, close it and the sound goes on. */
function Corner({href, title}: {href: string; title: string}) {
  let p = usePlayer();
  return (
    <div className="fu-corner" role="region" aria-label="Video">
      <div className="fu-corner-slot" ref={p.corner} />
      <button type="button" className="fu-corner-open" data-moves aria-label={`Back to ${title}`} title="Back to its page"
        onClick={() => {
          navigate(href);
          window.scrollTo({top: 0});  // (scrolled away on its own page: back up to its screen)
        }} />
      <button type="button" className="fu-corner-close" aria-label="Close the picture (the sound goes on)"
        title="Close the picture (the sound goes on)" onClick={p.hidePicture}><Icon name="close" size={16} /></button>
    </div>
  );
}
