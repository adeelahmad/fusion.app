// @ in a box with formatted words (an email being written). What's picked goes in as a link to its page here; an email
// that's sent has only the name. The list opens where the @ is.
import {CSSProperties, RefObject, useState} from 'react';
import {useAt} from './at';

/** The words before the cursor, in the piece of text it's in; null: some are selected, or it's in a link already. */
function here(box: HTMLElement | null): {node: Text; end: number} | null {
  let s = window.getSelection();
  let n = s?.anchorNode;
  return s?.isCollapsed && n && n.nodeType === Node.TEXT_NODE && box?.contains(n) && !n.parentElement?.closest('a') ? {node: n as Text, end: s.anchorOffset} : null;
}

function range(at: {node: Text; end: number}, from: number): Range {
  let r = document.createRange();
  r.setStart(at.node, from);
  r.setEnd(at.node, at.end);
  return r;
}

/** `changed`: something was put in, which the box itself says nothing about. */
export function useAtRich(box: RefObject<HTMLElement | null>, changed: () => void) {
  let [place, setPlace] = useState<CSSProperties>({});
  let at = useAt({
    makes: false,
    before: () => {
      let h = here(box.current);
      return h && h.node.data.slice(0, h.end);
    },
    put: (f, typed) => {
      let h = here(box.current);
      if (!h || h.end < typed) {
        return;
      }
      let r = range(h, h.end - typed);
      r.deleteContents();
      let a = document.createElement('a');
      a.setAttribute('href', f.path);
      a.textContent = `@${f.name}`;
      let space = document.createTextNode('\u00a0');
      r.insertNode(space);
      r.insertNode(a);
      window.getSelection()?.collapse(space, 1);
      changed();
    }
  });
  let look = () => {
    let h = here(box.current);
    let from = h ? h.node.data.lastIndexOf('@', h.end - 1) : -1;
    let around = box.current?.parentElement;
    if (h && from >= 0 && around) {
      let where = range(h, from).getBoundingClientRect();
      let of = around.getBoundingClientRect();
      setPlace({left: Math.max(0, Math.min(where.left - of.left, of.width - 320)), top: where.bottom - of.top + around.scrollTop});
    }
    at.look();
  };
  return {look, onKey: at.onKey, aria: at.aria, close: at.close, list: <div className="fu-atplace" style={place}>{at.list}</div>};
}
