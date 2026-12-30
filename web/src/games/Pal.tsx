// The person's own AI, drawn: its shape and colour are theirs. One drawing, wherever it shows (the games now, the chats
// when they want it).
import {useId} from 'react';
import type {Colour, Look, Shape} from './model';

export const COLOURS: Record<Colour, string> = {coral: '#FF6B4A', sun: '#FFCB3D', mint: '#4FC3A1', sky: '#7C9BFF', pink: '#FF8FB8'};
const BODY: Record<Shape, string> = {
  drop: 'M60 26C88 26 106 54 106 84C106 112 86 124 60 124S14 112 14 84C14 54 32 26 60 26Z',
  block: 'M38 30H82Q104 30 104 52V104Q104 124 84 124H36Q16 124 16 104V52Q16 30 38 30Z',
  cloud: 'M36 40C40 24 80 24 84 40C104 40 112 62 102 76C114 92 104 118 84 118C76 128 44 128 36 118C16 118 6 92 18 76C8 62 16 40 36 40Z'
};

/** `full`: how much it learned today, 0 to 1. `ink`: one colour, for choosing a shape. */
export function Pal({look, full = 0, ink}: {look: Look; full?: number; ink?: string}) {
  let id = useId();
  let c = ink || COLOURS[look.colour] || COLOURS.coral;
  let body = BODY[look.shape] || BODY.drop;
  return (
    <svg viewBox="0 0 120 130" aria-hidden="true">
      <defs><clipPath id={id}><path d={body} /></clipPath></defs>
      <path d="M48 34L36 12M72 34L86 14" stroke={c} strokeWidth="6" strokeLinecap="round" />
      <circle cx="36" cy="10" r="8" fill={c} />
      <circle cx="87" cy="12" r="8" fill={c} />
      <path d={body} fill={c} />
      <g clipPath={`url(#${id})`}>
        <rect x="0" y={126 - Math.min(1, full) * 70} width="120" height="90" fill="#fff" opacity=".42" className="gm-belly" />
        <path d="M84 20C116 50 112 110 70 130H120V20Z" fill="#000" opacity=".12" />
      </g>
      <g className="gm-eye">
        <ellipse cx="44" cy="70" rx="12" ry="13" fill="#fff" />
        <ellipse cx="78" cy="70" rx="12" ry="13" fill="#fff" />
        <circle cx="46" cy="72" r="6" fill="#14141A" />
        <circle cx="76" cy="72" r="6" fill="#14141A" />
        <circle cx="48" cy="69" r="2" fill="#fff" />
        <circle cx="78" cy="69" r="2" fill="#fff" />
      </g>
      <path d="M50 92q11 10 22 0" fill="none" stroke={ink ? '#fff' : '#14141A'} strokeWidth="4.5" strokeLinecap="round" />
      <path d="M34 124v5M86 124v5" stroke="#14141A" strokeWidth="7" strokeLinecap="round" />
    </svg>
  );
}
