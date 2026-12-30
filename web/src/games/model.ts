// The games (ADR-224): the questions about what Fusion found, played. Every game takes the same questions and gives the
// same answers, so another game is one file and a line in all.ts.
import type {ComponentType, ReactNode} from 'react';
import {get, post} from '../api';
import type {Clip, Question, Questions, Says, Topic} from '../found/model';
import {kept, keep} from '../kept';

export type Shape = 'drop' | 'block' | 'cloud';
export type Colour = 'coral' | 'sun' | 'mint' | 'sky' | 'pink';
export interface Look {shape: Shape; colour: Colour}
/** The person's own AI: named and dressed by them, and as big as what they taught it. */
export interface YourAi extends Look {
  name: string | null; size: number; sizes: number; next: number | null; knows: number; answers: number;
  today: {settled: number; answers: number};
  /** The times it was put in use again for doing better on answers it hadn't seen. */
  better: {kind: string; was: number; now: number; at: number | null}[];
  right: {topic: Topic; right: number; answered: number}[];
}
export interface Person {
  id: number; name: string; known: number; waiting: number;
  /** The question about them that has the most waiting. */
  question: string | null;
  face: string | null;
  /** Which thing in the graph they are. */
  thing: number | null;
}
export interface Town {people: Person[]; links: {a: number; b: number; what: string; link: number; known: boolean}[]}

export const yourAi = () => get<YourAi>('/api/your-ai');
export const town = () => get<Town>('/api/questions/people');
export const questions = (ask: string) => get<Questions>(`/api/questions?${ask}`);

export const share = (p: Person) => (p.known + p.waiting ? Math.floor((p.known / (p.known + p.waiting)) * 100) : 0);
export const n = (k: number) => k.toLocaleString();

/** What was answered, and what the person's AI says to it once it's kept. */
export interface Move {
  says: Says;
  /** In the list of answers: "Yes", "Maya", "Left out 2". */
  words: string;
  /** `k`: the finds it settled. */
  then: (k: number, files: number) => string;
  mood: Mood;
}
export type Mood = 'yes' | 'no' | 'hm';

export interface Play {
  q: Question;
  town: Town;
  /** Answers it. Nothing happens while an answer is being kept. */
  move: (m: Move) => void;
  /** What the person's AI says now. */
  tell: (words: string) => void;
  /** Two people on one screen, for a game that has that. */
  two: boolean;
}
export interface Game {
  id: string;
  name: string;
  /** What the person's AI says as it starts. */
  how: string;
  colour: string;
  ink: string;
  /** Which questions, as /api/questions takes them. */
  ask: string;
  /** Whether it can play this one. */
  fits: (q: Question, town: Town) => boolean;
  Board: ComponentType<Play>;
  /** Its tile's picture, of the question that comes next. */
  Sketch: ComponentType<{q: Question; town: Town}>;
  /** It can be played by two. */
  pair?: boolean;
  /** One question may come a second time in a round, to see that the answer is meant. */
  twice?: boolean;
}

export const PER_ROUND = 5;
export const unsure: Move = {says: {answer: 'unsure'}, words: 'Not sure', then: () => 'No problem. It goes to the back of the line.', mood: 'hm'};

/** "31 finds in 12 files". */
export const where = (k: number, files: number) => `${n(k)} ${k === 1 ? 'find' : 'finds'} in ${n(files)} ${files === 1 ? 'file' : 'files'}`;
export const settledIt = (k: number, files: number) => (k > 1 ? `That settled ${where(k, files)}.` : 'That’s one settled.');

export const from = (c: Clip) => c.name || {picture: 'A picture', video: 'A video', sound: 'A recording', text: 'A document'}[c.kind];

/** Where a clip's file plays from. */
export const media = (c: Clip) => (c.ref.startsWith('m') ? `/media/${c.ref.slice(1)}${c.kind === 'video' ? '?video=1' : ''}` : `/api/resources/${c.ref}/file`);

export const TOPICS: Record<Topic, ReactNode> = {
  things: 'Things', actions: 'What’s happening', sounds: 'Sounds', places: 'Places', dates: 'Dates', gender: 'Gender', feelings: 'Feelings',
  facts: 'Facts', questions: 'Questions and answers', descriptions: 'Descriptions', people: 'Who it is', names: 'Names', links: 'How people are linked',
  words: 'Misheard words'
};

export const saveLook = (look: Partial<Look> & {name?: string}) => post<YourAi>('/api/your-ai', look);
export const muted = () => kept('games.sound') === 'off';
export const mute = (off: boolean) => keep('games.sound', off ? 'off' : 'on');
