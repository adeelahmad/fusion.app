// Naming the person's own AI, and what it looks like. Kept in one place, so it's the same one everywhere.
import {useState} from 'react';
import type {Colour, Look, Shape, YourAi} from './model';
import {saveLook} from './model';
import {COLOURS, Pal} from './Pal';
import {fullness, Stage} from './Round';
import {well} from './sound';

const SHAPES: [Shape, string][] = [['drop', 'Drop'], ['block', 'Block'], ['cloud', 'Cloud']];
const NAMES: [Colour, string][] = [['coral', 'Coral'], ['sun', 'Yellow'], ['mint', 'Green'], ['sky', 'Blue'], ['pink', 'Pink']];

export function Maker({ai, onClose}: {ai: YourAi; onClose: () => void}) {
  let [look, setLook] = useState<Look>({shape: ai.shape, colour: ai.colour});
  let [name, setName] = useState(ai.name || '');
  let [says, setSays] = useState(ai.name ? 'Something new?' : 'Call me anything you like.');
  let save = () => saveLook({...look, name: name.trim()}).then(() => {
    well(2);
    onClose();
  }, e => setSays(e.message));
  return (
    <Stage label="Name your AI" colour="#1A1F4B" ink="#fff" ai={{...ai, ...look}} says={says} onClose={onClose}>
      <form className="gm-make" onSubmit={e => {
        e.preventDefault();
        save();
      }}>
        <h2>{ai.name ? `Change ${ai.name}` : 'Name your AI'}</h2>
        <span className="gm-pal gm-model"><Pal look={look} full={fullness(ai)} /></span>
        <input value={name} onChange={e => setName(e.target.value)} maxLength={24} placeholder="Its name" aria-label="Its name" autoComplete="off" autoFocus />
        <div className="gm-row" role="group" aria-label="Shape">
          {SHAPES.map(([s, label]) => <button type="button" key={s} aria-pressed={s === look.shape} aria-label={label} onClick={() => setLook({...look, shape: s})}><Pal look={{...look, shape: s}} ink="#14141A" /></button>)}
        </div>
        <div className="gm-row" role="group" aria-label="Colour">
          {NAMES.map(([c, label]) => <button type="button" key={c} aria-pressed={c === look.colour} aria-label={label} style={{background: COLOURS[c]}} onClick={() => setLook({...look, colour: c})} />)}
        </div>
        <div className="gm-acts"><button type="submit">Save</button></div>
      </form>
    </Stage>
  );
}
