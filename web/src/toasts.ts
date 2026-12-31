// Notices that offer something to do ("Undo") stay until they're answered, as React Spectrum keeps them: one that went
// by itself could go before it was read (WCAG 2.2.1). But left like that they pile up over the page. So a new one takes
// the place of the last, and one that has had its time goes at the next press outside it, or on another page.
import {ToastQueue} from '@react-spectrum/s2/Toast';

/** The least a notice stays, however short its own time is. */
const LEAST = 10000;
let last: {close: () => void; until: number} | null = null;

function drop() {
  let was = last;
  last = null;
  was?.close();
}

export function tidyToasts() {
  // React Spectrum moves notices by a view transition where the browser has them. Its layer covers the whole page
  // meanwhile, so what was pressed as one came or went did nothing: always, for the press that sends one away. Without it
  // they come and go at once.
  delete (Document.prototype as {startViewTransition?: unknown}).startViewTransition;
  for (let kind of ['neutral', 'positive', 'negative', 'info'] as const) {
    let show = ToastQueue[kind];
    ToastQueue[kind] = (words, options = {}) => {
      if (!options.actionLabel || !options.timeout) {
        return show(words, options);
      }
      drop();
      let me: {close: () => void; until: number} = {close: () => {}, until: Date.now() + Math.max(options.timeout, LEAST)};
      me.close = show(words, {...options, onClose: () => {
        if (last === me) {
          last = null;
        }
        options.onClose?.();
      }});
      last = me;
      return me.close;
    };
  }
  let done = (e?: Event) => {
    if (last && Date.now() > last.until && !(e?.target instanceof Element && e.target.closest('[role="alertdialog"], [role="region"]'))) {
      drop();
    }
  };
  window.addEventListener('pointerdown', done);
  window.addEventListener('popstate', () => done());
}
