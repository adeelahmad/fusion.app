// What the editor asks of the page around it (NotesPage.tsx hears them), said with events: it has no React in it.
import type {BlockSnapshot} from '@blocksuite/store';

/** Asked by "/" and by the bar over picked words: make one of these, and `put` it in the page (false: it can't go there). */
export const MAKE = 'fusion-make';
export type Making = {what: 'note' | 'collection'; put: (path: string, title: string) => boolean}
  /** A page of these blocks, which `put` then takes out of this one. */
  | {what: 'own'; title: string; blocks: BlockSnapshot[]; put: (path: string, title: string) => boolean};

/** AI asked about these words. `over`: its answer in their place (none: they aren't only words); `under`: after them.
 * False: the page changed meanwhile, and there's nowhere to put it. */
export const ASK = 'fusion-ask';
export interface Asking {
  text: string;
  /** What to do with them, when that was picked already. */
  start?: string;
  over: ((markdown: string) => Promise<boolean>) | null;
  under: (markdown: string) => Promise<boolean>;
}

/** A heading of the page, for its contents. */
export interface Heading {id: string; text: string; level: number}
