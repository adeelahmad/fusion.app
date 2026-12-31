// One photo or video, as large as the screen: arrows or a swipe for the next, zoom by wheel, pinch or a double press,
// what Fusion knows about it at the side, and simple edits.
import {KeyboardEvent, PointerEvent as Pointing, ReactNode, useCallback, useEffect, useRef, useState} from 'react';
import {Dialog, Modal, ModalOverlay} from 'react-aria-components';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {patch, useApi} from '../api';
import {AddTo} from '../collections/AddTo';
import {download} from '../download';
import {clock} from '../format';
import {LinkDialog} from '../files/links';
import {MentionArea} from '../mention/MentionArea';
import {Said} from '../mention/Said';
import {Screen} from '../pages/file/Screen';
import {usePlayer} from '../player';
import {navigate} from '../router';
import {DetailsPanel} from '../search/DetailsPanel';
import {Line, LineIcon} from '../shell/icons';
import {Btn} from '../ui/fusion';
import {bin, canShare, putAway, save, share, star} from './actions';
import {Change, Editor} from './Editor';
import {cardOf, hrefOf, isVideo, Photo, Photos, small, spoken, when} from './model';

interface Item extends Photo {at?: [number, number] | null; place?: string | null; edit?: Change | null; moves?: boolean}

function Tool({icon, label, on, onPress, disabled}: {icon: LineIcon; label: string; on?: boolean; onPress: () => void; disabled?: boolean}) {
  return <button type="button" className="fu-vwtool" aria-label={label} title={label} aria-pressed={on} disabled={disabled} onClick={onPress}><Line name={icon} size={22} /></button>;
}

export function Viewer({photos, at, setAt, onClose}: {
  photos: Photos; at: number; setAt: (i: number) => void; onClose: () => void;
}) {
  let p = photos.get(at);
  let [info, setInfo] = useState(() => window.innerWidth > 1100 && localStorage.getItem('photos.info') === '1');
  let [edit, setEdit] = useState(false);
  let [album, setAlbum] = useState(false);
  let [link, setLink] = useState(false);
  let [show, setShow] = useState(false);
  let [bars, setBars] = useState(true);
  let box = useRef<HTMLDivElement>(null);
  let last = photos.total - 1;
  let step = useCallback((by: number) => {
    let to = at + by;
    if (to >= 0 && to <= last) {
      setAt(to);
    }
  }, [at, last, setAt]);

  useEffect(() => {
    photos.need(at - 3, at + 3);
  }, [photos, at]);
  // the ones beside it are fetched before they're asked for
  useEffect(() => {
    for (let by of [1, -1, 2]) {
      let q = photos.get(at + by);
      if (q) {
        new Image().src = small(q, sideFor());
      }
    }
  }, [photos, at, p?.r]);
  useEffect(() => {
    if (show) {
      let t = setInterval(() => (at < last ? setAt(at + 1) : setShow(false)), 4000);
      return () => clearInterval(t);
    }
  }, [show, at, last, setAt]);
  // a slide show has nothing but the photo; the pointer brings the buttons back for a moment
  useEffect(() => {
    if (!show) {
      setBars(true);
      return;
    }
    let t = setTimeout(() => setBars(false), 1500);
    let back = () => {
      setBars(true);
      clearTimeout(t);
      t = setTimeout(() => setBars(false), 2500);
    };
    window.addEventListener('pointermove', back);
    return () => {
      clearTimeout(t);
      window.removeEventListener('pointermove', back);
    };
  }, [show]);

  let keepInfo = (on: boolean) => {
    setInfo(on);
    try {
      localStorage.setItem('photos.info', on ? '1' : '');
    } catch { /* (private windows keep nothing) */ }
  };
  let trash = async () => {
    if (p && await bin([p], photos.reload) && last === 0) {
      onClose();
    }
  };
  let full = () => (document.fullscreenElement ? document.exitFullscreen() : box.current?.requestFullscreen?.())?.catch(() => {});
  let keys = (e: globalThis.KeyboardEvent) => {
    let el = e.target as HTMLElement;
    if (edit || album || link || e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || el.closest('input, textarea, select, [contenteditable], [role=dialog] [role=dialog], [role=menu]')) {
      return;
    }
    let does: Record<string, (() => void) | false | undefined> = {
      ArrowRight: () => step(1), ArrowLeft: () => step(-1), Escape: () => (show ? setShow(false) : onClose()),
      i: () => keepInfo(!info), f: () => p && star([p], !p.s, photos.change), e: () => p && !isVideo(p) && setEdit(true),
      F: full, Delete: trash, Backspace: trash
    };
    let run = does[e.key];
    if (run) {
      e.preventDefault();
      e.stopPropagation();
      run();
    }
  };
  // on the window: what has the focus as it opens is the dialog around all this
  let heard = useRef(keys);
  heard.current = keys;
  useEffect(() => {
    let on = (e: globalThis.KeyboardEvent) => heard.current(e);
    window.addEventListener('keydown', on);
    return () => window.removeEventListener('keydown', on);
  }, []);

  return (
    <ModalOverlay isOpen isKeyboardDismissDisabled className="fu-viewer" onOpenChange={o => o || onClose()}>
      <Modal className="fu-vwmodal">
        <Dialog className="fu-vwbox" aria-label={p ? spoken(p) : 'Photo'}>
          <div className="fu-vwbox" ref={box} data-info={(info && !edit) || undefined} data-bare={!bars || undefined}>
            {edit && p ? <Editor key={p.r} p={p} onClose={(now) => {
              setEdit(false);
              now && photos.change(p!.r, now);
            }} /> : (
              <>
                <div className="fu-vwmain">
                  <div className="fu-vwbar">
                    <Tool icon="close" label="Close" onPress={onClose} />
                    <div className="fu-vwwhen">{p && <When p={p} />}</div>
                    {p && (
                      <>
                        <Tool icon="heart" label={p.s ? 'Not a favourite' : 'Favourite'} on={!!p.s} onPress={() => star([p!], !p!.s, photos.change)} />
                        {!isVideo(p) && <Tool icon="tune" label="Edit" onPress={() => setEdit(true)} />}
                        {canShare && <Tool icon="share" label="Share" onPress={() => share([p!])} />}
                        <Tool icon="folder" label="Add to an album" onPress={() => setAlbum(true)} />
                        <Tool icon="info" label="Details" on={info} onPress={() => keepInfo(!info)} />
                        <Tool icon="bin" label="Delete" onPress={trash} />
                        <More items={[
                          ['Download', () => save([p!])],
                          !isVideo(p) && ['Download the original', () => download(`/api/gallery/full/${p!.r}?original=1`, p!.n)],
                          ['Share with a link…', () => setLink(true)],
                          ['Slide show', () => setShow(true)],
                          ['Full screen', full],
                          [p.a ? 'Show on the Photos page' : 'Put away', () => putAway([p!], !p!.a, photos.reload)],
                          ['Open its page', () => navigate(hrefOf(p!))]
                        ]} />
                      </>
                    )}
                  </div>
                  {p ? <Stage key={isVideo(p) ? p.r : 'picture'} p={p} step={step} onClose={onClose} first={at === 0} last={at === last} /> : <div className="fu-vwstage" aria-busy />}
                  {at > 0 && <button type="button" className="fu-vwside" data-left aria-label="The one before" onClick={() => step(-1)}><Line name="left" size={30} /></button>}
                  {at < last && <button type="button" className="fu-vwside" aria-label="The next one" onClick={() => step(1)}><Line name="right" size={30} /></button>}
                </div>
                {info && p && (
                  <aside className="fu-vwinfo" aria-label="Details">
                    <div className="fu-vwinfohead"><b>Details</b><Tool icon="close" label="Close details" onPress={() => keepInfo(false)} /></div>
                    <About key={p.r} p={p} changed={photos.reload} />
                    <DetailsPanel c={cardOf(p)} />
                  </aside>
                )}
              </>
            )}
          </div>
          <DialogContainer onDismiss={() => setAlbum(false)}>
            {album && p && <AddTo refs={async () => [p!.r]} title={p.n} />}
          </DialogContainer>
          <DialogContainer onDismiss={() => setLink(false)}>
            {link && p && <LinkDialog i={{path: null, ref: p.r, name: p.n, folder: false}} />}
          </DialogContainer>
        </Dialog>
      </Modal>
    </ModalOverlay>
  );
}

const sideFor = () => (Math.max(window.innerWidth, window.innerHeight) * Math.min(window.devicePixelRatio || 1, 2) > 1700 ? 2560 : 1600);

function When({p}: {p: Photo}) {
  let d = when(p.t);
  return <><b>{d.toLocaleDateString(undefined, {day: 'numeric', month: window.innerWidth < 600 ? 'short' : 'long', year: 'numeric'})}</b><span>{d.toLocaleTimeString(undefined, {weekday: 'short', hour: '2-digit', minute: '2-digit'})}</span></>;
}

function More({items}: {items: ([string, () => void] | false)[]}) {
  let [open, setOpen] = useState(false);
  let box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (open) {
      box.current?.querySelector<HTMLElement>('[role=menuitem]')?.focus();
      let away = (e: PointerEvent) => box.current?.contains(e.target as Node) || setOpen(false);
      window.addEventListener('pointerdown', away);
      return () => window.removeEventListener('pointerdown', away);
    }
  }, [open]);
  let move = (e: KeyboardEvent) => {
    let list = [...box.current!.querySelectorAll<HTMLElement>('[role=menuitem]')];
    let i = list.indexOf(document.activeElement as HTMLElement);
    let to = {ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: -1}[e.key];
    if (to != null) {
      e.preventDefault();
      list.at(to % list.length)?.focus();
    } else if (e.key === 'Escape' || e.key === 'Tab') {
      e.key === 'Escape' && e.preventDefault();
      setOpen(false);
      box.current!.querySelector('button')?.focus();
    }
  };
  return (
    <div className="fu-vwmore" ref={box}>
      <button type="button" className="fu-vwtool" aria-label="More" title="More" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen(!open)}><Line name="more" size={22} /></button>
      {open && (
        <div role="menu" aria-label="More" onKeyDown={move}>
          {items.map(it => it && <button key={it[0]} type="button" role="menuitem" tabIndex={-1} onClick={() => {
            setOpen(false);
            it[1]();
          }}>{it[0]}</button>)}
        </div>
      )}
    </div>
  );
}

/** The photo itself. */
function Stage({p, step, onClose, first, last}: {p: Photo; step: (by: number) => void; onClose: () => void; first: boolean; last: boolean}) {
  return isVideo(p) ? <Video p={p} /> : <Picture p={p} step={step} onClose={onClose} first={first} last={last} />;
}

function Video({p}: {p: Photo}) {
  let player = usePlayer();
  let id = Number(p.r.slice(1));
  // it stops with the viewer, or as the next photo comes
  let stop = useRef(player.stop);
  stop.current = player.stop;
  let mine = useRef(false);
  mine.current = player.track?.id === id;
  useEffect(() => () => {
    mine.current && stop.current();
  }, []);
  return (
    <div className="fu-vwstage fu-vwvideo">
      <Screen fileId={id} captionQuery="" onPlay={() => player.play({id, name: p.n, duration: p.v, video: true})} />
    </div>
  );
}

const MOST = 8;

function Picture({p, step, onClose, first, last}: {p: Photo; step: (by: number) => void; onClose: () => void; first: boolean; last: boolean}) {
  let box = useRef<HTMLDivElement>(null);
  let [z, setZ] = useState({k: 1, x: 0, y: 0});
  let [drag, setDrag] = useState<{x: number; y: number} | null>(null);
  let [sharp, setSharp] = useState('');
  let [bad, setBad] = useState(false);
  let [live, setLive] = useState(false);
  let item = useApi<Item>(`/api/gallery/item/${p.r}?v=${p.z}`);
  let moves = !!p.l || !!item.data?.moves;
  useEffect(() => {
    setZ({k: 1, x: 0, y: 0});
    setSharp('');
    setBad(false);
    setLive(false);
  }, [p.r, p.z]);

  // zoomed about a point of the screen, so what's under the finger stays there
  let zoom = useCallback((to: (k: number) => number, cx?: number, cy?: number) => setZ(old => {
    let r = box.current!.getBoundingClientRect();
    let k = Math.max(1, Math.min(MOST, to(old.k)));
    let px = (cx ?? r.left + r.width / 2) - r.left - r.width / 2;
    let py = (cy ?? r.top + r.height / 2) - r.top - r.height / 2;
    let by = k / old.k;
    return hold({k, x: px - (px - old.x) * by, y: py - (py - old.y) * by}, r);
  }), []);
  // (never dragged off the screen)
  function hold(v: {k: number; x: number; y: number}, r: DOMRect) {
    let mx = (v.k - 1) * r.width / 2;
    let my = (v.k - 1) * r.height / 2;
    return {k: v.k, x: Math.max(-mx, Math.min(mx, v.x)), y: Math.max(-my, Math.min(my, v.y))};
  }
  useEffect(() => {
    let el = box.current!;
    let wheel = (e: WheelEvent) => {
      e.preventDefault();
      zoom(k => k * Math.exp(-Math.max(-60, Math.min(60, e.deltaY)) * (e.ctrlKey ? .02 : .006)), e.clientX, e.clientY);
    };
    el.addEventListener('wheel', wheel, {passive: false});
    let key = (e: globalThis.KeyboardEvent) => {
      if ((e.target as HTMLElement).closest?.('input, textarea') || e.metaKey || e.ctrlKey) {
        return;
      }
      if (e.key === '+' || e.key === '=') {
        zoom(k => k * 1.5);
      } else if (e.key === '-') {
        zoom(k => k / 1.5);
      } else if (e.key === '0') {
        zoom(() => 1);
      }
    };
    window.addEventListener('keydown', key);
    return () => {
      el.removeEventListener('wheel', wheel);
      window.removeEventListener('keydown', key);
    };
  }, [zoom]);

  let points = useRef(new Map<number, {x: number; y: number}>());
  let from = useRef({x: 0, y: 0, zx: 0, zy: 0, k: 1, gap: 0, moved: false, t: 0});
  let tapped = useRef(0);
  let begin = () => {
    let ps = [...points.current.values()];
    let x = ps.reduce((a, q) => a + q.x, 0) / ps.length;
    let y = ps.reduce((a, q) => a + q.y, 0) / ps.length;
    from.current = {x, y, zx: z.x, zy: z.y, k: z.k, gap: ps.length > 1 ? Math.hypot(ps[0].x - ps[1].x, ps[0].y - ps[1].y) : 0, moved: from.current.moved, t: Date.now()};
  };
  let down = (e: Pointing) => {
    if (e.button) {
      return;
    }
    box.current!.setPointerCapture(e.pointerId);
    points.current.set(e.pointerId, {x: e.clientX, y: e.clientY});
    from.current.moved = points.current.size > 1;
    begin();
  };
  let move = (e: Pointing) => {
    if (!points.current.has(e.pointerId)) {
      return;
    }
    points.current.set(e.pointerId, {x: e.clientX, y: e.clientY});
    let ps = [...points.current.values()];
    let f = from.current;
    let r = box.current!.getBoundingClientRect();
    if (ps.length > 1 && f.gap) {
      let gap = Math.hypot(ps[0].x - ps[1].x, ps[0].y - ps[1].y);
      let cx = (ps[0].x + ps[1].x) / 2;
      let cy = (ps[0].y + ps[1].y) / 2;
      let k = Math.max(1, Math.min(MOST, f.k * gap / f.gap));
      let px = f.x - r.left - r.width / 2;
      let py = f.y - r.top - r.height / 2;
      setZ(hold({k, x: px - (px - f.zx) * k / f.k + cx - f.x, y: py - (py - f.zy) * k / f.k + cy - f.y}, r));
      return;
    }
    let dx = e.clientX - f.x;
    let dy = e.clientY - f.y;
    f.moved ||= Math.hypot(dx, dy) > 8;
    if (f.k > 1) {
      setZ(hold({k: f.k, x: f.zx + dx, y: f.zy + dy}, r));
    } else if (f.moved) {
      // (sideways for the next one, down to close)
      setDrag(Math.abs(dx) > Math.abs(dy) ? {x: (dx > 0 && first) || (dx < 0 && last) ? dx / 4 : dx, y: 0} : {x: 0, y: Math.max(0, dy)});
    }
  };
  let up = (e: Pointing) => {
    if (!points.current.delete(e.pointerId)) {
      return;
    }
    if (points.current.size) {
      begin();
      return;
    }
    let f = from.current;
    if (drag) {
      let fast = Date.now() - f.t < 300;
      let dx = e.clientX - f.x;
      let dy = e.clientY - f.y;
      setDrag(null);
      if (e.type === 'pointercancel') {
        return;
      }
      if (drag.x && Math.abs(dx) > (fast ? 40 : box.current!.clientWidth / 4)) {
        step(dx < 0 ? 1 : -1);
      } else if (drag.y && dy > (fast ? 80 : 160)) {
        onClose();
      }
    } else if (!f.moved) {
      let now = Date.now();
      if (now - tapped.current < 320) {
        tapped.current = 0;
        zoom(k => (k > 1 ? 1 : 2.5), e.clientX, e.clientY);
      } else {
        tapped.current = now;
      }
    }
  };

  // the small one from the page stands in until the big one is made: never a black screen
  let [here, setIn] = useState('');
  // looked at closely: the whole photo, every pixel of it
  let src = small(p, sideFor());
  let every = `/api/gallery/full/${p.r}?v=${p.z}`;
  let many = Math.max(p.w || 0, p.h || 0) > sideFor();
  useEffect(() => {
    if (z.k > 1.6 && many && sharp !== every && !/\.(hei[cf]|tiff?|avif)$/i.test(p.n)) {
      let i = new Image();
      i.onload = () => setSharp(every);
      i.src = every;
      return () => {
        i.onload = null;
      };
    }
  }, [z.k > 1.6, every, many]);

  let at = drag ? `translate(${drag.x}px, ${drag.y}px)` : `translate(${z.x}px, ${z.y}px) scale(${z.k})`;
  return (
    <div className="fu-vwstage" ref={box} data-zoomed={z.k > 1 || undefined} data-drag={!!drag || points.current.size > 0 || undefined}
      onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up}>
      {bad ? <p className="fu-vwbad">This photo couldn’t be shown. It’s still in your library: <button type="button" onClick={() => save([p])}>download it</button>.</p>
        : <img key={p.r} src={sharp || src} alt={spoken(p)} draggable={false} onError={() => (sharp ? setSharp('') : setBad(true))}
          onLoad={() => setIn(p.r)}
          style={{transform: at, opacity: drag?.y ? Math.max(.3, 1 - drag.y / 500) : undefined, background: here === p.r ? undefined : `center / contain no-repeat url("${small(p, 320)}")`}} />}
      {live && <video src={`/api/gallery/live/${p.r}`} autoPlay playsInline onEnded={() => setLive(false)} onError={() => {
        setLive(false);
        ToastQueue.negative('This browser doesn’t play the moving part of this photo.');
      }} />}
      {moves && <button type="button" className="fu-vwlive" aria-pressed={live} onPointerDown={e => e.stopPropagation()} onClick={() => setLive(!live)}><Line name={live ? 'pause' : 'play'} size={16} />Live</button>}
      {z.k > 1 && <span className="fu-vwzoom" role="status">{Math.round(z.k * 100)}%</span>}
    </div>
  );
}

/** When, where and what's said of it, each changed by pressing it. */
function About({p, changed}: {p: Photo; changed: () => void}) {
  let video = isVideo(p);
  let item = useApi<Item>(`/api/gallery/item/${p.r}?v=${p.z}`);
  let about = useApi<{description: string | null}>(video ? `/api/files/${p.r.slice(1)}` : `/api/resources/${p.r}`);
  let [writing, setWriting] = useState<string | null>(null);
  let [dating, setDating] = useState<string | null>(null);
  let i = item.data;
  let words = about.data?.description || '';
  let send = async (what: () => Promise<unknown>, then: () => void) => {
    try {
      await what();
      then();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let d = when(p.t);
  let two = (n: number) => String(n).padStart(2, '0');
  let typed = `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}T${two(d.getHours())}:${two(d.getMinutes())}`;
  let line = (icon: LineIcon, what: ReactNode) => <div className="fu-vwfact"><Line name={icon} size={20} /><div>{what}</div></div>;
  return (
    <div className="fu-vwabout">
      {writing == null ? (
        <div className="fu-vwwords">
          {words && <p><Said text={words} /></p>}
          <button type="button" className="fu-linkbtn" onClick={() => setWriting(words)}>{words ? 'Change the caption' : 'Add a caption'}</button>
        </div>
      ) : (
        <form onSubmit={e => {
          e.preventDefault();
          send(() => (video ? patch(`/api/files/${p.r.slice(1)}/description`, {summary: writing.trim()})
            : patch(`/api/resources/${p.r}/metadata`, writing.trim() ? {set: {description: writing.trim()}} : {remove: ['description']})), () => {
            setWriting(null);
            about.reload();
          });
        }}>
          <MentionArea label="Caption" value={writing} onChange={setWriting} description="Type @ to link a person, a file or a page." />
          <div className="fu-vwacts"><Btn small primary type="submit">Save</Btn><Btn small quiet onPress={() => setWriting(null)}>Cancel</Btn></div>
        </form>
      )}
      {dating == null ? line('calendar', <>
        {d.toLocaleString(undefined, {dateStyle: 'full', timeStyle: 'short'})}
        {!video && <button type="button" className="fu-linkbtn" onClick={() => setDating(typed)}>Change</button>}
      </>) : (
        <form className="fu-vwdate" onSubmit={e => {
          e.preventDefault();
          send(() => patch(`/api/resources/${p.r}/metadata`, {set: {dated: new Date(dating!).getTime() / 1000}}), () => {
            setDating(null);
            changed();
          });
        }}>
          <label>Taken<input className="fu-input" type="datetime-local" value={dating} onChange={e => setDating(e.target.value)} required /></label>
          <div className="fu-vwacts"><Btn small primary type="submit">Save</Btn><Btn small quiet onPress={() => setDating(null)}>Cancel</Btn></div>
        </form>
      )}
      {i?.at && line('pin', <>
        {i.place && <span>{i.place} </span>}
        <a target="_blank" rel="noopener noreferrer" href={`https://www.openstreetmap.org/?mlat=${i.at[0]}&mlon=${i.at[1]}#map=15/${i.at[0]}/${i.at[1]}`}>Open a map on the web</a>
      </>)}
      {line(video ? 'video' : 'picture', <>{p.n}{p.w && p.h ? <small>{p.w} × {p.h}{video && p.v ? `, ${clock(p.v)}` : `, ${(p.w * p.h / 1e6).toFixed(1)} megapixels`}</small> : null}</>)}
    </div>
  );
}
