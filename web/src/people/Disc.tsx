// A person's face in a circle, or the first letters of their name.
import {useState} from 'react';

export function Disc({name, image}: {name: string; image?: string | null}) {
  let [gone, setGone] = useState(false);
  return image && !gone ? <img className="fu-rowdisc" src={image} alt="" loading="lazy" onError={() => setGone(true)} />
    : <span className="fu-rowdisc" aria-hidden>{name.startsWith('Unknown') ? '?' : name.slice(0, 1).toUpperCase()}</span>;
}
