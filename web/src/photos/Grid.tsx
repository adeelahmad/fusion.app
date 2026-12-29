// Every photo, by day, however many there are: only the ones in sight are on the page. A slider at the side goes to any
// month of any year.
import {memo, PointerEvent as Pointing, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState} from 'react';
import {clock, plural} from '../format';
import {Line} from '../shell/icons';
import {bandAt, GAP, layout, Layout, placeOf, Section} from './layout';
import {dayName, isVideo, monthName, Photo, Photos, small, spoken} from './model';

export type Picked = Map<string, Photo>;

const Tile = memo(function Tile({p, i, x, y, side, on, choosing, onOpen, onPick}: {
  p: Photo | undefined; i: number; x: number; y: number; side: number; on: boolean; choosing: boolean;
  onOpen: (i: number) => void; onPick: (i: number, range: boolean) => void;
}) {
  let [bad, setBad] = useState('');
  let at = {transform: `translate(${x}px, ${y}px)`, width: side, height: side};
  if (!p) {
    return <div className="fu-phtile" style={at} data-empty />;
  }
  let sharp = side * Math.min(window.devicePixelRatio || 1, 2) > 340 ? 640 : 320;
  return (
    <div className="fu-phtile" style={at} data-on={on || undefined} data-choosing={choosing || undefined}>
      <button type="button" className="fu-phopen" data-i={i} aria-label={spoken(p)} aria-pressed={choosing ? on : undefined}
        onClick={e => (choosing || e.metaKey || e.ctrlKey || e.shiftKey ? onPick(i, e.shiftKey) : onOpen(i))}>
        {bad === p.z ? <span className="fu-phbad">{isVideo(p) ? <Line name="video" size={28} /> : <Line name="picture" size={28} />}<i>{p.n}</i></span>
          : <img src={small(p, sharp)} alt="" decoding="async" draggable={false} onError={() => setBad(p.z)} />}
        {p.v != null && <span className="fu-phlong">{clock(p.v)}</span>}
        {p.s && <span className="fu-phstar" aria-hidden><Line name="heart" size={18} /></span>}
      </button>
      <button type="button" className="fu-phcheck" aria-label={on ? 'Leave out' : 'Pick'} aria-pressed={on} onClick={e => onPick(i, e.shiftKey)}>
        <Line name="check" size={16} width={3} />
      </button>
    </div>
  );
});

export function Grid({photos, picked, setPicked, onOpen, size, months, goTo}: {
  photos: Photos; picked: Picked; setPicked: (how: (p: Picked) => Picked) => void; onOpen: (i: number) => void;
  /** About how wide a photo is. */ size: number; months: boolean;
  /** A photo to have in sight (the viewer was at it). */ goTo: {i: number} | null;
}) {
  let box = useRef<HTMLDivElement>(null);
  let [width, setWidth] = useState(0);
  let l = useMemo(() => (width ? layout(photos.days, width, size, months) : null), [photos.days, width, size, months]);
  let [seen, setSeen] = useState<[number, number]>([0, 1200]);
  let last = useRef(-1);
  let offset = useRef(0);

  useLayoutEffect(() => {
    let el = box.current!;
    let measure = () => setWidth(el.clientWidth);
    measure();
    let o = new ResizeObserver(measure);
    o.observe(el);
    return () => o.disconnect();
  }, []);

  // the part of the page in sight, and a screen above and below it
  useLayoutEffect(() => {
    let frame = 0;
    let look = () => {
      frame = 0;
      let el = box.current;
      if (el) {
        let y = -el.getBoundingClientRect().top;
        offset.current = window.scrollY - y;
        let h = window.innerHeight;
        setSeen(old => (Math.abs(old[0] - (y - h)) < 120 && old[1] - old[0] === 3 * h ? old : [y - h, y + 2 * h]));
      }
    };
    let soon = () => {
      frame ||= requestAnimationFrame(look);
    };
    look();
    window.addEventListener('scroll', soon, {passive: true});
    window.addEventListener('resize', soon);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener('scroll', soon);
      window.removeEventListener('resize', soon);
    };
  }, [l]);

  // the same photo stays in sight when the photos change size
  let anchor = useRef<number | null>(null);
  let was = useRef<Layout | null>(null);
  useLayoutEffect(() => {
    if (l && was.current && was.current !== l && anchor.current != null && window.scrollY > offset.current) {
      let p = placeOf(l, anchor.current);
      if (p && (was.current.tile !== l.tile || was.current.bands.length !== l.bands.length)) {
        window.scrollTo({top: offset.current + p.top - l.head});
      }
    }
    was.current = l;
  }, [l]);

  let shown = useMemo(() => {
    let sections: {s: Section; top: number; left: number}[] = [];
    let tiles: {i: number; x: number; y: number}[] = [];
    if (l && l.bands.length) {
      let step = l.tile + GAP;
      for (let b = bandAt(l, seen[0]); b < l.bands.length && l.bands[b].top < seen[1]; b++) {
        let band = l.bands[b];
        for (let s of band.sections) {
          let top = band.top + (s.day ? l.head : 0);
          s.day && sections.push({s, top: band.top, left: s.col * step});
          let from = Math.max(0, Math.floor((seen[0] - top) / step) * l.cols - s.col);
          let to = Math.min(s.count, Math.ceil((seen[1] - top) / step) * l.cols - s.col);
          for (let n = from; n < to; n++) {
            let at = n + s.col;
            tiles.push({i: s.start + n, x: (at % l.cols) * step, y: top + Math.floor(at / l.cols) * step});
          }
        }
      }
    }
    return {sections, tiles};
  }, [l, seen]);

  let first = shown.tiles[0]?.i ?? 0;
  let end = shown.tiles[shown.tiles.length - 1]?.i ?? 0;
  useEffect(() => {
    if (l) {
      let inSight = shown.tiles.find(t => t.y + l.tile > seen[0] + window.innerHeight);
      anchor.current = inSight?.i ?? null;
    }
    // (a moment later, so that sliding past years of photos doesn't ask for all of them)
    let t = setTimeout(() => photos.need(first, end), 60);
    return () => clearTimeout(t);
  }, [photos, first, end]);

  useEffect(() => {
    if (goTo && l) {
      let p = placeOf(l, goTo.i);
      if (p) {
        let y = offset.current + p.top;
        if (y < window.scrollY + 130 || y + l.tile > window.scrollY + window.innerHeight - 20) {
          window.scrollTo({top: y - (window.innerHeight - l.tile) / 2});
        }
        requestAnimationFrame(() => box.current?.querySelector<HTMLElement>(`[data-i="${goTo.i}"]`)?.focus({preventScroll: true}));
      }
    }
  }, [goTo]);

  let pick = useCallback((i: number, range: boolean) => {
    let from = range && last.current >= 0 ? last.current : i;
    last.current = i;
    photos.range(Math.min(from, i), Math.max(from, i)).then(list => setPicked(old => {
      let next = new Map(old);
      let on = range || !old.has(list[0]?.r);
      for (let p of list) {
        on ? next.set(p.r, p) : next.delete(p.r);
      }
      return next;
    }));
  }, [photos, setPicked]);
  let pickDay = (s: Section, on: boolean) => photos.range(s.start, s.start + s.count - 1).then(list => setPicked(old => {
    let next = new Map(old);
    for (let p of list) {
      on ? next.set(p.r, p) : next.delete(p.r);
    }
    return next;
  }));
  let choosing = picked.size > 0;
  let dayOn = (s: Section) => {
    if (!choosing) {
      return false;
    }
    for (let i = s.start; i < s.start + s.count; i++) {
      let p = photos.get(i);
      if (!p || !picked.has(p.r)) {
        return false;
      }
    }
    return true;
  };

  // the arrows go from photo to photo; the row above or below may not be on the page yet
  let keys = (e: React.KeyboardEvent) => {
    let el = (e.target as HTMLElement).closest<HTMLElement>('.fu-phopen');
    let by = {ArrowLeft: -1, ArrowRight: 1, ArrowUp: -(l?.cols ?? 1), ArrowDown: l?.cols ?? 1}[e.key];
    if (el && by && l) {
      let to = Math.max(0, Math.min(photos.total - 1, Number(el.dataset.i) + by));
      let p = placeOf(l, to);
      if (p) {
        e.preventDefault();
        let y = offset.current + p.top;
        if (y < window.scrollY + 130) {
          window.scrollTo({top: y - 130});
        } else if (y + l.tile > window.scrollY + window.innerHeight) {
          window.scrollTo({top: y + l.tile - window.innerHeight + 20});
        }
        requestAnimationFrame(() => requestAnimationFrame(() => box.current?.querySelector<HTMLElement>(`[data-i="${to}"]`)?.focus({preventScroll: true})));
      }
    }
  };

  return (
    <>
      <div className="fu-phgrid" ref={box} style={{height: l?.height || 400}} onKeyDown={keys} role="group" aria-label={plural(photos.total, 'photo')}>
        {l && shown.sections.map(({s, top, left}) => {
          let on = dayOn(s);
          return (
            <div key={`d${s.day}`} className="fu-phday" style={{transform: `translate(${left}px, ${top}px)`, maxWidth: s.col || s.count < l!.cols ? Math.max(s.count * (l!.tile + GAP), 120) : undefined}}>
              <h2>{months ? monthName(s.day) : dayName(s.day, s.count * l!.tile < 210)}</h2>
              <button type="button" className="fu-phcheck" aria-label={`${on ? 'Leave out' : 'Pick'} all of ${dayName(s.day)}`} aria-pressed={on} onClick={() => pickDay(s, !on)}><Line name="check" size={16} width={3} /></button>
            </div>
          );
        })}
        {l && shown.tiles.map(t => {
          let p = photos.get(t.i);
          return <Tile key={t.i} p={p} i={t.i} x={t.x} y={t.y} side={l!.tile} on={!!p && picked.has(p.r)} choosing={choosing} onOpen={onOpen} onPick={pick} />;
        })}
      </div>
      {l && l.height > 2.5 * window.innerHeight && photos.days.length > 1 && <Slider l={l} top={() => offset.current} />}
    </>
  );
}

/** A slider down the side: the years where they are on the page, and the month under the thumb. */
function Slider({l, top}: {l: Layout; top: () => number}) {
  let bar = useRef<HTMLDivElement>(null);
  let [at, setAt] = useState(0);
  let [held, setHeld] = useState(false);
  let room = () => Math.max(1, l.height - window.innerHeight * .8);
  useEffect(() => {
    let look = () => setAt(Math.max(0, Math.min(1, (window.scrollY - top()) / room())));
    look();
    window.addEventListener('scroll', look, {passive: true});
    return () => window.removeEventListener('scroll', look);
  }, [l]);
  let years = useMemo(() => {
    let out: {year: number; at: number}[] = [];
    for (let b of l.bands) {
      let year = Math.floor(b.sections[0].day / 10000);
      let y = Math.min(1, b.top / room());
      if (out[out.length - 1]?.year !== year) {
        out.push({year, at: y});
      }
    }
    // (years with few photos are close together: those that would lie over the one before are left out)
    let kept = -1;
    return out.filter(y => {
      let fits = kept < 0 || y.at - kept > .035;
      kept = fits ? y.at : kept;
      return fits;
    });
  }, [l]);
  let go = (part: number) => window.scrollTo({top: top() + Math.max(0, Math.min(1, part)) * room()});
  let point = (e: Pointing) => {
    let r = bar.current!.getBoundingClientRect();
    go((e.clientY - r.top) / r.height);
  };
  let month = monthName(l.bands[bandAt(l, at * room())]?.sections[0].day || 20000101);
  let step = (e: React.KeyboardEvent) => {
    let b = bandAt(l, at * room() + 1);
    let now = Math.floor((l.bands[b]?.sections[0].day || 0) / 100);
    let find = (by: number, year: boolean) => {
      let i = b;
      let same = (d: number) => (year ? Math.floor(d / 10000) === Math.floor(now / 100) : Math.floor(d / 100) === now);
      while (l.bands[i + by] && same(l.bands[i].sections[0].day)) {
        i += by;
      }
      window.scrollTo({top: top() + l.bands[i].top});
    };
    let to = {ArrowDown: () => find(1, false), ArrowUp: () => find(-1, false), PageDown: () => find(1, true), PageUp: () => find(-1, true), Home: () => go(0), End: () => go(1)}[e.key];
    if (to) {
      e.preventDefault();
      to();
    }
  };
  return (
    <div className="fu-phslider" ref={bar} role="slider" tabIndex={0} aria-label="Date" aria-orientation="vertical" aria-valuemin={0} aria-valuemax={100}
      aria-valuenow={Math.round(at * 100)} aria-valuetext={month} data-held={held || undefined} data-start={(at === 0 && !held) || undefined} onKeyDown={step}
      onPointerDown={e => {
        e.preventDefault();
        bar.current!.focus({preventScroll: true});
        bar.current!.setPointerCapture(e.pointerId);
        setHeld(true);
        point(e);
      }}
      onPointerMove={e => held && point(e)} onPointerUp={() => setHeld(false)} onPointerCancel={() => setHeld(false)}>
      {years.map(y => <span key={y.year} className="fu-phyear" style={{top: `${y.at * 100}%`}}>{y.year}</span>)}
      <span className="fu-phthumb" style={{top: `${at * 100}%`}}><b>{month}</b></span>
    </div>
  );
}
