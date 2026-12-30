// What Storage's pages share: the way back, a feature's icon and colour, and what the API says about features.
import {go} from '../shell/Shell';
import {Line, LineIcon} from '../shell/icons';
import './storage.css';

export interface Feature {
  id: string; name: string; about: string; page: string | null;
  /** Null: it can't be turned off. */
  on: boolean | null; off_says: string; made_says: string;
  /** Whether it has models that are downloaded, and whether there's something it can make again. */
  fetches: boolean; makes: boolean;
  last_used: number | null; bytes: number; downloads: number; made: number; kept: number;
}
export interface Tip {id: string; feature: string; do: 'downloads' | 'off' | 'made' | 'page'; bytes: number; title: string; text: string}
/** What an AI app asked to remove, waiting for a yes or a no. */
export interface Asked {id: number; feature: string; name: string; who: string; what: 'downloads' | 'made'}
export interface Storage {
  asks: Asked[];
  disk: {total: number; free: number} | null; used: number; total_gb: number; limit: number | null; tips: Tip[]; features: Feature[];
  gone?: {files: number; bytes: number; left: number};
}

/** Each feature's icon and the colour it has in the bar. */
const LOOK: Record<string, [LineIcon, string]> = {
  recordings: ['mic', '#D8342B'], email: ['mail', '#1B72E8'], photos: ['picture', '#C2410C'], files: ['folder', '#0A7CA8'],
  faces: ['people', '#15803D'], pictures: ['tag', '#A16207'], 'picture-search': ['search', '#6D4BD8'], ocr: ['doc', '#0F766E'],
  layout: ['data', '#4B63C9'], enlarge: ['grow', '#A3389B'], bodies: ['crop', '#B4531A'], sounds: ['bell', '#BE185D'],
  meaning: ['bolt', '#7C3AED'], ai: ['chip', '#4338CA'], facts: ['info', '#0369A1'], writing: ['pen', '#5F6B0D'],
  speak: ['assistant', '#B91C5C'], music: ['music', '#DB2777'], made: ['star', '#B45309'], teach: ['teach', '#047857'],
  feeds: ['web', '#C2570C'], clipboard: ['clipboard', '#64748B'], functions: ['puzzle', '#2F7D4F'], stores: ['download', '#2563EB'],
  copies: ['clock', '#57606A'], library: ['library', '#8A4B14'], working: ['refresh', '#6B7280'], system: ['settings', '#73767C'],
  sandboxes: ['box', '#475569']
};

export function look(id: string): {icon: LineIcon; color: string} {
  let [icon, color] = LOOK[id] ?? ['settings', '#73767C'];
  return {icon, color};
}

export function Tile({id, big}: {id: string; big?: boolean}) {
  let {icon, color} = look(id);
  return <span className="fu-sttile" data-big={big || undefined} style={{background: color}} aria-hidden><Line name={icon} size={big ? 34 : 24} /></span>;
}

export function BackToStorage() {
  return <a className="fu-stback" href="/storage" onClick={e => go(e, '/storage')}><Line name="left" size={20} />Storage</a>;
}
