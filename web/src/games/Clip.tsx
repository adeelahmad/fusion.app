// A find as a card shows it: the picture (close to what's asked about), the moment of a video, a sound to play, or the
// words it was read in.
import {useState} from 'react';
import type {Clip} from '../found/model';
import {clock} from '../format';
import {from, media} from './model';
import {useClip} from './sound';

export const PlayIcon = ({on}: {on?: boolean}) => (
  <svg viewBox="0 0 24 24" aria-hidden="true"><path d={on ? 'M6 4h4v16H6zM14 4h4v16h-4z' : 'M7 3l14 9-14 9z'} fill="currentColor" /></svg>
);

export function Wave({bars = 22, seed = 3}: {bars?: number; seed?: number}) {
  return (
    <span className="gm-wave" aria-hidden="true">
      {Array.from({length: bars}, (_, i) => (
        <i key={i} style={{height: `${24 + Math.abs(Math.sin(i * 1.7 + seed) * Math.cos(i * 0.6)) * 76}%`, animationDelay: `-${((i * 37) % 50) / 100}s`}} />
      ))}
    </span>
  );
}

/** The words around what was found, the find itself marked when it's in them. */
export function Words({clip, mark}: {clip: Clip; mark?: string | null}) {
  let t = clip.text || from(clip);
  let at = clip.word ? clip.word[0] : mark ? t.toLowerCase().indexOf(mark.toLowerCase()) : -1;
  let letters = clip.word ? Array.from(t) : null;
  let end = clip.word ? clip.word[1] : at + (mark?.length || 0);
  let cut = (a: number, b?: number) => (letters ? letters.slice(a, b).join('') : t.slice(a, b));
  return <>{at < 0 ? t : <>{cut(0, at)}<mark>{cut(at, end)}</mark>{cut(end)}</>}</>;
}

/** Fills what it's in. `quiet`: without its own play button (a tile, a cell that plays when it's pressed). */
export function ClipView({clip, mark, quiet, alt = ''}: {clip: Clip; mark?: string | null; quiet?: boolean; alt?: string}) {
  let sound = useClip(clip);
  let [moving, setMoving] = useState(false);
  let [gone, setGone] = useState(false);
  if (clip.kind === 'sound') {
    return (
      <span className={`gm-voice${sound.on ? ' gm-on' : ''}`}>
        {!quiet && (
          <button type="button" className="gm-playb" data-k=" " aria-label={sound.on ? 'Stop' : `Play it, from ${from(clip)}`} onClick={sound.toggle}>
            <PlayIcon on={sound.on} />
          </button>
        )}
        <Wave bars={quiet ? 9 : 22} seed={clip.find} />
        {sound.failed && <small role="alert">It can’t be played here.</small>}
        {!quiet && clip.text && <small><Words clip={clip} mark={mark} /></small>}
      </span>
    );
  }
  if (clip.kind === 'text') {
    return <span className="gm-paper"><q><Words clip={clip} mark={mark} /></q></span>;
  }
  if (moving) {
    return <video className="gm-pic" src={`${media(clip)}#t=${Math.max(0, (clip.t0 ?? 0) - 1)}`} autoPlay loop playsInline controls onError={() => setMoving(false)} />;
  }
  return (
    <>
      {clip.image && !gone
        ? <Close src={clip.image} box={clip.box} alt={alt} onGone={() => setGone(true)} />
        : <span className="gm-paper"><b>{from(clip)}</b></span>}
      {clip.kind === 'video' && !quiet && (
        <button type="button" className="gm-watch" data-k=" " aria-label={`Watch the moment, at ${clock(clip.t0)}`} onClick={() => setMoving(true)}><PlayIcon /></button>
      )}
    </>
  );
}

/** A picture filling its card. What's asked about is in the middle and most of what's seen, so that in a crowd it's clear
 *  whose face it is. */
function Close({src, box, alt, onGone}: {src: string; box: Clip['box']; alt: string; onGone: () => void}) {
  let [part, setPart] = useState<React.CSSProperties | null>(null);
  let look = (img: HTMLImageElement) => {
    let {naturalWidth: w, naturalHeight: h} = img;
    let {clientWidth: cw, clientHeight: ch} = img.parentElement!;
    if (!box || !w || !h || !cw || !ch) {
      setPart({});
      return;
    }
    let shape = cw / ch;
    // (the part that's shown: no larger than the picture, and never so small that it's a blur)
    let tall = Math.max(box[3] * h, box[2] * w / shape, 60) * 1.5;
    tall = Math.min(tall, h, w / shape);
    let wide = tall * shape;
    let left = Math.min(Math.max(0, (box[0] + box[2] / 2) * w - wide / 2), w - wide);
    let top = Math.min(Math.max(0, (box[1] + box[3] / 2) * h - tall / 2), h - tall);
    setPart({
      position: 'absolute', maxWidth: 'none', objectFit: 'fill', width: `${w / wide * 100}%`, height: `${h / tall * 100}%`,
      left: `${-left / wide * 100}%`, top: `${-top / tall * 100}%`
    });
  };
  return (
    <span className="gm-part">
      <img className="gm-pic" src={src} alt={alt} style={part || {visibility: box ? 'hidden' : undefined}} draggable={false} onError={onGone} onLoad={e => look(e.currentTarget)} />
    </span>
  );
}
