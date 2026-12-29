// Draw one of a few things and see which it takes it for: EmbeddingGemma on a sketch, as in Google's drawing game.
import {useRef, useState} from 'react';
import {TextField} from '@react-spectrum/s2/TextField';
import {Btn} from '../ui/fusion';
import type {Given} from './asks';
import {Bar, Status, useAnswer} from './thing';

const THINGS = ['cat', 'house', 'tree', 'bicycle', 'fish', 'cup', 'sun', 'car'];

export function DrawTab() {
  let canvas = useRef<HTMLCanvasElement>(null);
  let at = useRef<[number, number] | null>(null);
  let [picture, setPicture] = useState<string | null>(null);
  let [list, setList] = useState(THINGS.join(', '));
  let [goal, setGoal] = useState(THINGS[0]);
  let things = [...new Set(list.split(',').map(x => x.trim()).filter(Boolean))].slice(0, 30);
  let {data, error, busy} = useAnswer<{answers: {thing: Given}}>('/api/decide', picture && things.length > 1 ? {image: picture, model: 'embeddinggemma', questions: {thing: {type: 'choice', criteria: Object.fromEntries(things.map(t => [t, `a simple black line drawing of a ${t}`]))}}} : null);
  let got = data?.answers.thing;

  function wipe() {
    let c = canvas.current!;
    let ctx = c.getContext('2d')!;
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, c.width, c.height);
    setPicture(null);
  }
  function place(e: React.PointerEvent<HTMLCanvasElement>): [number, number] {
    let r = e.currentTarget.getBoundingClientRect();
    return [(e.clientX - r.left) / r.width * 512, (e.clientY - r.top) / r.height * 512];
  }
  function line(from: [number, number], to: [number, number]) {
    let ctx = canvas.current!.getContext('2d')!;
    ctx.lineWidth = 9;
    ctx.lineCap = 'round';
    ctx.strokeStyle = '#111';
    ctx.beginPath();
    ctx.moveTo(...from);
    ctx.lineTo(to[0] + 0.01, to[1]);
    ctx.stroke();
  }
  let done = () => {
    if (at.current) {
      at.current = null;
      setPicture(canvas.current!.toDataURL('image/png'));
    }
  };
  return (
    <div className="fu-checkgrid">
      <div className="fu-makeform">
        <p className="fu-drawgoal">Draw a <b>{goal}</b></p>
        <canvas ref={c => {
          if (c && !canvas.current) {
            canvas.current = c;
            let ctx = c.getContext('2d')!;
            ctx.fillStyle = '#fff';
            ctx.fillRect(0, 0, 512, 512);
          }
        }} width={512} height={512} className="fu-drawing" role="img" aria-label="A sheet to draw on, with the mouse, a pen or a finger" onPointerDown={e => {
          e.currentTarget.setPointerCapture(e.pointerId);
          at.current = place(e);
          line(at.current, at.current);
        }} onPointerMove={e => {
          if (at.current) {
            let to = place(e);
            line(at.current, to);
            at.current = to;
          }
        }} onPointerUp={done} onPointerCancel={done} />
        <div className="fu-makerow">
          <Btn onPress={wipe}>Wipe it</Btn>
          <Btn onPress={() => {
            wipe();
            let others = things.filter(t => t !== goal);
            setGoal(others[Math.floor(Math.random() * others.length)] || goal);
          }}>Another thing</Btn>
        </div>
        <TextField label="It chooses from" description="Separate them with commas" value={list} onChange={setList} />
      </div>
      <section className="fu-checkout" aria-label="What it sees" aria-busy={busy}>
        {got && (
          <>
            <h2>{got.choice === goal ? `Yes, a ${goal}` : `It looks like a ${got.choice}`}</h2>
            <ul className="fu-livebars" aria-label="What it could be">{Object.entries(got.probabilities).sort((a, b) => b[1] - a[1]).slice(0, 8).map(([k, p]) => <Bar key={k} name={k} value={p} on={k === got!.choice} />)}</ul>
          </>
        )}
        <Status busy={busy} error={error} first={!data}>{got ? `Read by ${got.model}, on this computer.` : 'Draw with the mouse, a pen or a finger.'}</Status>
      </section>
    </div>
  );
}
