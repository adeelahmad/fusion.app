// How a recording was made on an iPhone, iPad, Apple Watch or here, from its own metadata (`recorded`, ADR-157): on what,
// who agreed to it, and what isn't in it. Nothing for a file that says none of it. The iPhone app says the same
// (rust/phone/src/tape.rs, `told`).
import {useApi} from '../api';
import {clock} from '../format';

interface Made {
  on?: string;
  how?: string;
  agreed?: string[];
  gaps?: {at: number; lasted: number; why: string; track?: string}[];
}

export function told(r: Made): string[] {
  let all: string[] = [];
  if (r.on) {
    let device = /^this /i.test(r.on) ? r.on.replace(/^T/, 't') : /^[aeiou]/i.test(r.on) ? `an ${r.on}` : `a ${r.on}`;
    all.push(r.how === 'screen' ? `The screen of ${device}` : `${r.how === 'camera' ? 'Filmed' : 'Recorded'} on ${device}`);
  }
  if (r.agreed?.length) {
    all.push(`Agreed to be recorded: ${r.agreed.join(', ')}`);
  }
  for (let g of r.gaps || []) {
    let at = clock(g.at);
    let lasted = clock(g.lasted);
    if (g.why === 'interrupted' && g.track) {
      // (one of several cameras, microphones or screens: the others went on)
      all.push(`${g.track} stopped at ${at}, for ${lasted}`);
    } else if (g.why === 'paused') {
      all.push(`Paused at ${at}, for ${lasted}`);
    } else if (g.why === 'interrupted') {
      all.push(`Stopped at ${at} by a call or another app, for ${lasted}`);
    } else if (g.why === 'protected') {
      all.push(`Protected video at ${at}, for ${lasted}: its picture and sound are left out`);
    } else if (g.why === 'cut') {
      all.push('It ended without being stopped: the last moment may be missing');
    }
  }
  return all;
}

export function Recorded({target}: {target: string}) {
  let meta = useApi<{own?: {recorded?: Made}}>(`/api/resources/${target}/metadata`);
  let all = told(meta.data?.own?.recorded || {});
  return all.length ? <ul className="fu-muted" style={{margin: '8px 0', paddingInlineStart: 18}}>{all.map(t => <li key={t}>{t}</li>)}</ul> : null;
}
