// The part of a picture a question is about: the face, the dog, with a little around it.
import {useState} from 'react';
import type {Box} from './model';

export function Crop({src, box, size, alt, onGone}: {src: string; box: Box | null; size: number; alt: string; onGone?: () => void}) {
  let [real, setReal] = useState<[number, number] | null>(null);
  let place = {};
  if (real && box) {
    let [w, h] = real;
    // a square around the box, no larger than the picture
    let side = Math.min(Math.max(box[2] * w, box[3] * h) * 1.5, Math.min(w, h));
    let left = Math.min(Math.max(0, (box[0] + box[2] / 2) * w - side / 2), w - side);
    let top = Math.min(Math.max(0, (box[1] + box[3] / 2) * h - side / 2), h - side);
    let k = size / side;
    place = {width: w * k, height: h * k, maxWidth: 'none', transform: `translate(${-left * k}px, ${-top * k}px)`};
  } else {
    place = {width: size, height: size, objectFit: 'cover', visibility: box ? 'hidden' : undefined};
  }
  return (
    <span className="fu-crop" style={{width: size, height: size}}>
      <img src={src} alt={alt} style={place} onError={onGone}
        onLoad={e => setReal([e.currentTarget.naturalWidth || 1, e.currentTarget.naturalHeight || 1])} />
    </span>
  );
}
