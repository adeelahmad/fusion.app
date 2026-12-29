// Things put on what the camera sees (LivePage): glasses, hats and a drawn face on the face mesh, light from the hands,
// and what a gesture does. All drawn in the browser from the points the models found; nobody is recognised.
type Point = [number, number, number?];

export type PutOn = 'none' | 'glasses' | 'party' | 'moustache' | 'dog' | 'avatar';
export const PUT_ON: [PutOn, string][] = [['none', 'Nothing: show the points'], ['glasses', 'Sunglasses'], ['party', 'A party hat'], ['moustache', 'A moustache'], ['dog', 'Dog ears and nose'], ['avatar', 'A drawn face instead of yours']];
export type Glow = 'none' | 'trail' | 'sparks';
export const GLOW: [Glow, string][] = [['none', 'Show the points'], ['trail', 'A trail of light'], ['sparks', 'Sparks']];

/** The points of the face mesh used here (MediaPipe's numbers; left and right are the picture's). */
const AT = {top: 10, chin: 152, left: 234, right: 454, noseTip: 4, underNose: 2, lipTop: 13, lipLow: 14, mouthL: 61, mouthR: 291, browL: 105, browR: 334, eyeL: [33, 133], eyeR: [362, 263]};

/** A face's own axes in the canvas: its middle, how wide it is, and how it leans. */
export function axes(at: (n: number) => [number, number]) {
  let [lx, ly] = at(AT.left);
  let [rx, ry] = at(AT.right);
  // (in a mirror left and right have changed places)
  let flipped = lx > rx;
  let [ax, ay, bx, by] = flipped ? [rx, ry, lx, ly] : [lx, ly, rx, ry];
  return {wide: Math.hypot(bx - ax, by - ay), lean: Math.atan2(by - ay, bx - ax), flipped};
}

const middle = (a: [number, number], b: [number, number]): [number, number] => [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];

/** Draws `what` on one face, given its mesh and which parts are moved (0 to 1). */
export function putOn(ctx: CanvasRenderingContext2D, mesh: Point[], what: PutOn, X: (x: number) => number, h: number, moves: Record<string, number> = {}) {
  let at = (n: number): [number, number] => [X(mesh[n][0]), mesh[n][1] * h];
  if (mesh.length < 468 || what === 'none') {
    return;
  }
  let {wide, lean, flipped} = axes(at);
  let eyes = [middle(at(AT.eyeL[0]), at(AT.eyeL[1])), middle(at(AT.eyeR[0]), at(AT.eyeR[1]))].sort((a, b) => a[0] - b[0]);
  // draws with the origin at a point of the face, x along it, and 1 its width
  let on = (p: [number, number], f: () => void) => {
    ctx.save();
    ctx.translate(...p);
    ctx.rotate(lean);
    ctx.scale(wide, wide);
    f();
    ctx.restore();
  };
  let round = (x: number, y: number, rx: number, ry: number, fill: string, turn = 0) => {
    ctx.fillStyle = fill;
    ctx.beginPath();
    ctx.ellipse(x, y, rx, ry, turn, 0, 7);
    ctx.fill();
  };
  let shape = (fill: string, points: [number, number][]) => {
    ctx.fillStyle = fill;
    ctx.beginPath();
    points.forEach((p, i) => (i ? ctx.lineTo(...p) : ctx.moveTo(...p)));
    ctx.closePath();
    ctx.fill();
  };
  if (what === 'glasses') {
    let apart = Math.hypot(eyes[1][0] - eyes[0][0], eyes[1][1] - eyes[0][1]) / wide;
    on(middle(eyes[0], eyes[1]), () => {
      ctx.strokeStyle = '#111';
      ctx.lineWidth = 0.03;
      ctx.beginPath();
      ctx.moveTo(-0.5, -0.03);
      ctx.lineTo(-apart / 2 - 0.15, -0.03);
      ctx.moveTo(apart / 2 + 0.15, -0.03);
      ctx.lineTo(0.5, -0.03);
      ctx.moveTo(-apart / 2 + 0.12, -0.03);
      ctx.quadraticCurveTo(0, -0.08, apart / 2 - 0.12, -0.03);
      ctx.stroke();
      for (let side of [-1, 1]) {
        round(side * apart / 2, 0.02, 0.17, 0.13, '#111');
        round(side * apart / 2, 0.02, 0.15, 0.11, '#26344d');
        round(side * apart / 2 - 0.05, -0.03, 0.04, 0.02, 'rgb(255 255 255 / .55)', -0.5);
      }
    });
  } else if (what === 'party') {
    on(at(AT.top), () => {
      shape('#DB2777', [[-0.27, -0.05], [0, -0.85], [0.27, -0.05]]);
      shape('#FACC15', [[-0.2, -0.26], [-0.14, -0.44], [0.2, -0.26], [0.27, -0.05]]);
      round(0, -0.05, 0.27, 0.05, '#9D174D');
      [[-0.08, -0.15], [0.09, -0.5], [-0.03, -0.62]].forEach(([x, y]) => round(x, y, 0.03, 0.03, '#fff'));
      round(0, -0.86, 0.08, 0.08, '#3B82F6');
    });
  } else if (what === 'moustache') {
    on(middle(at(AT.underNose), at(AT.lipTop)), () => {
      ctx.fillStyle = '#2b1a10';
      for (let side of [-1, 1]) {
        ctx.beginPath();
        ctx.moveTo(0, -0.03);
        ctx.bezierCurveTo(side * 0.1, -0.09, side * 0.2, 0.02, side * 0.32, -0.08);
        ctx.bezierCurveTo(side * 0.27, 0.08, side * 0.1, 0.1, 0, 0.04);
        ctx.fill();
      }
    });
  } else if (what === 'dog') {
    on(at(AT.top), () => {
      for (let side of [-1, 1]) {
        round(side * 0.42, -0.08, 0.13, 0.27, '#7c4a21', side * -0.5);
        round(side * 0.42, -0.04, 0.07, 0.18, '#e8b88f', side * -0.5);
      }
    });
    on(at(AT.noseTip), () => {
      round(0, 0, 0.11, 0.08, '#1c1310');
      round(-0.03, -0.03, 0.03, 0.015, 'rgb(255 255 255 / .7)');
    });
    let gape = Math.hypot(at(AT.lipLow)[0] - at(AT.lipTop)[0], at(AT.lipLow)[1] - at(AT.lipTop)[1]) / wide;
    if (gape > 0.06) {
      on(at(AT.lipLow), () => {
        round(0, 0.1, 0.09, 0.16, '#e0566f');
        round(0, 0.09, 0.008, 0.11, '#b63a54');
      });
    }
  } else {
    avatar(ctx, on, at, {wide, eyes, flipped, moves, round, shape});
  }
}

/** A drawn face that opens its eyes and mouth, looks and raises its brows as the person does. */
function avatar(ctx: CanvasRenderingContext2D, on: (p: [number, number], f: () => void) => void, at: (n: number) => [number, number], f: {
  wide: number; eyes: [number, number][]; flipped: boolean; moves: Record<string, number>;
  round: (x: number, y: number, rx: number, ry: number, fill: string, turn?: number) => void; shape: (fill: string, points: [number, number][]) => void;
}) {
  let {wide, eyes, flipped, moves, round} = f;
  let top = at(AT.top);
  let chin = at(AT.chin);
  let tall = Math.hypot(chin[0] - top[0], chin[1] - top[1]) / wide;
  on(middle(top, chin), () => {
    round(0, -0.12, 0.72, tall / 2 + 0.34, '#4338CA');
    round(-0.6, 0.02, 0.1, 0.15, '#F2B48C');
    round(0.6, 0.02, 0.1, 0.15, '#F2B48C');
    round(0, 0, 0.6, tall / 2 + 0.1, '#F9C9A3');
    ctx.fillStyle = '#4338CA';
    ctx.beginPath();
    ctx.ellipse(0, -tall / 2 + 0.06, 0.58, 0.24, 0, Math.PI, 0);
    ctx.fill();
  });
  let m = (...names: string[]) => Math.max(0, ...names.map(n => moves[n] || 0));
  // the movements are named by the person's own sides: their left eye is on the picture's right, but for a mirror
  let own = (side: number) => ((side < 0) !== flipped ? 'Right' : 'Left');
  eyes.forEach((e, i) => {
    let s = own(i ? 1 : -1);
    let shut = Math.min(1, m(`eyeBlink${s}`) * 1.4);
    let out = m(`eyeLookOut${s}`) - m(`eyeLookIn${s}`);
    let across = out * (i ? 1 : -1) * 0.05;
    let down = (m(`eyeLookDown${s}`) - m(`eyeLookUp${s}`)) * 0.05;
    on(e, () => {
      round(0, 0, 0.13, Math.max(0.012, 0.12 * (1 - shut)), shut > 0.85 ? '#7c4a21' : '#fff');
      if (shut <= 0.85) {
        ctx.save();
        ctx.beginPath();
        ctx.ellipse(0, 0, 0.13, 0.12 * (1 - shut), 0, 0, 7);
        ctx.clip();
        round(across, down, 0.065, 0.065, '#0F766E');
        round(across, down, 0.033, 0.033, '#111');
        round(across - 0.02, down - 0.025, 0.014, 0.014, '#fff');
        ctx.restore();
      }
      let up = 0.2 + m('browInnerUp', `browOuterUp${s}`) * 0.12 - m(`browDown${s}`) * 0.07;
      ctx.strokeStyle = '#312E81';
      ctx.lineWidth = 0.045;
      ctx.lineCap = 'round';
      ctx.beginPath();
      ctx.moveTo(-0.13, -up + 0.02);
      ctx.quadraticCurveTo(0, -up - 0.06, 0.13, -up + 0.02);
      ctx.stroke();
    });
  });
  on(at(AT.noseTip), () => round(0, 0.02, 0.05, 0.035, '#E59F74'));
  let corners = [at(AT.mouthL), at(AT.mouthR)].sort((a, b) => a[0] - b[0]);
  let broad = Math.hypot(corners[1][0] - corners[0][0], corners[1][1] - corners[0][1]) / wide / 2;
  let lift = m('mouthSmileLeft', 'mouthSmileRight') * 0.1 - m('mouthFrownLeft', 'mouthFrownRight') * 0.1;
  let open = Math.min(0.32, m('jawOpen') * 0.45);
  on(middle(corners[0], corners[1]), () => {
    ctx.fillStyle = '#7F1D1D';
    ctx.strokeStyle = '#9F3A38';
    ctx.lineWidth = 0.03;
    ctx.lineJoin = ctx.lineCap = 'round';
    ctx.beginPath();
    ctx.moveTo(-broad, -lift);
    ctx.quadraticCurveTo(0, lift, broad, -lift);
    ctx.quadraticCurveTo(0, lift + open * 2, -broad, -lift);
    ctx.fill();
    ctx.stroke();
  });
}

interface Spark {x: number; y: number; dx: number; dy: number; at: number; colour: string; size: number}
/** What is still glowing from the frames before. */
export interface Light {tips: {id: string; x: number; y: number; at: number}[]; sparks: Spark[]}
export const dark = (): Light => ({tips: [], sparks: []});
const TIPS = ['thumb tip', 'index tip', 'middle tip', 'ring tip', 'little tip'];
const COLOURS = ['#F472B6', '#FACC15', '#4ADE80', '#38BDF8', '#A78BFA'];
const LASTS = 1200;

/** Light from the fingertips of each hand, in the canvas; `light` remembers it from frame to frame. */
export function glow(ctx: CanvasRenderingContext2D, hands: {side?: string; points?: Record<string, Point>}[], what: Glow, X: (x: number) => number, h: number, light: Light, now: number) {
  let w = ctx.canvas.width;
  for (let [n, hand] of hands.entries()) {
    TIPS.forEach((name, i) => {
      let p = hand.points?.[name];
      if (!p) {
        return;
      }
      let [x, y] = [X(p[0]), p[1] * h];
      if (what === 'trail') {
        light.tips.push({id: `${hand.side || n} ${i}`, x, y, at: now});
      } else {
        for (let k = 0; k < 4; k++) {
          let turn = Math.random() * 7;
          let fast = (0.05 + Math.random() * 0.1) * w / 1000;
          light.sparks.push({x, y, dx: Math.cos(turn) * fast, dy: Math.sin(turn) * fast, at: now, colour: COLOURS[i], size: (0.002 + Math.random() * 0.004) * w});
        }
      }
    });
  }
  light.tips = light.tips.filter(t => now - t.at < LASTS);
  light.sparks = light.sparks.filter(s => now - s.at < LASTS);
  ctx.save();
  ctx.globalCompositeOperation = 'lighter';
  ctx.lineCap = 'round';
  let last = new Map<string, {x: number; y: number; at: number}>();
  for (let t of light.tips) {
    let before = last.get(t.id);
    last.set(t.id, t);
    if (!before || t.at - before.at > 600) {
      continue;
    }
    let left = 1 - (now - t.at) / LASTS;
    ctx.strokeStyle = COLOURS[Number(t.id.slice(-1))];
    for (let [thick, much] of [[0.022, 0.25], [0.008, 0.9]]) {
      ctx.globalAlpha = left * much;
      ctx.lineWidth = thick * w * left;
      ctx.beginPath();
      ctx.moveTo(before.x, before.y);
      ctx.lineTo(t.x, t.y);
      ctx.stroke();
    }
  }
  for (let s of light.sparks) {
    let old = now - s.at;
    ctx.globalAlpha = 1 - old / LASTS;
    ctx.fillStyle = s.colour;
    ctx.beginPath();
    ctx.arc(s.x + s.dx * old, s.y + s.dy * old + (old / 1000) ** 2 * 0.04 * h, s.size, 0, 7);
    ctx.fill();
  }
  ctx.restore();
}

export type Does = 'none' | 'save' | 'soon' | 'words' | 'off';
export const DOES: [Does, string][] = [['none', 'Nothing'], ['save', 'Save this picture'], ['soon', 'Save it 3 seconds later'], ['words', 'Start or stop writing down what is said'], ['off', 'Turn the camera off']];
/** As the gesture model names them (rust/images/src/mediapipe/hands.rs). */
export const GESTURES: [string, string][] = [['thumb up', 'Thumb up'], ['victory', 'Victory sign'], ['open palm', 'Open palm'], ['closed fist', 'Closed fist'], ['pointing up', 'Pointing up'], ['thumb down', 'Thumb down'], ['i love you', 'I love you']];
export const HOLD = 800;

/** Says when a gesture has been held long enough; it must be let go before it counts again. */
export class Held {
  private now = '';
  private since = 0;
  private done = false;
  /** The gesture just held for long enough, or null. */
  see(gestures: string[], at: number, wanted: (g: string) => boolean): string | null {
    let g = gestures.find(wanted) || '';
    if (g !== this.now) {
      this.now = g;
      this.since = at;
      this.done = false;
      return null;
    }
    if (g && !this.done && at - this.since >= HOLD) {
      this.done = true;
      return g;
    }
    return null;
  }
}
