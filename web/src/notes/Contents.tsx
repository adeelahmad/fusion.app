// The headings of a note, beside it: press one to go there; the one you're reading is marked.
import {useEffect, useRef, useState} from 'react';
import type {Heading} from './asks';
import type {Mounted} from './editor';

const blockOf = (host: HTMLElement, id: string) => host.querySelector<HTMLElement>(`[data-block-id="${CSS.escape(id)}"]`);

export function useHeadings(m: Mounted | null): Heading[] {
  let [list, setList] = useState<Heading[]>([]);
  useEffect(() => {
    if (!m) {
      setList([]);
      return;
    }
    let read = () => setList(was => {
      let now = m.headings();
      return JSON.stringify(now) === JSON.stringify(was) ? was : now;
    });
    read();
    return m.heard(read);
  }, [m]);
  return list;
}

export function Contents({headings, host, onGo}: {headings: Heading[]; host: HTMLElement; onGo?: () => void}) {
  let [at, setAt] = useState('');
  let gone = useRef(0);
  useEffect(() => {
    let frame = 0;
    let look = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        if (Date.now() < gone.current) {
          return;  // (on its way to the one that was pressed)
        }
        let top = Math.max(host.getBoundingClientRect().top, 60) + 90;
        let last = '';
        for (let h of headings) {
          let b = blockOf(host, h.id);
          if (b && b.getBoundingClientRect().top <= top) {
            last = h.id;
          }
        }
        setAt(last || headings[0]?.id || '');
      });
    };
    look();
    // (what scrolls is a box inside the editor, or the page around it)
    document.addEventListener('scroll', look, true);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener('scroll', look, true);
    };
  }, [headings, host]);
  let least = Math.min(...headings.map(h => h.level));
  return (
    <nav className="fu-notecontents" aria-label="Contents">
      <h2>Contents</h2>
      <ul>{headings.map(h => (
        <li key={h.id}><button type="button" aria-current={h.id === at ? 'location' : undefined} style={{paddingInlineStart: 10 + (h.level - least) * 14}} onClick={() => {
          gone.current = Date.now() + 1200;
          setAt(h.id);
          let quiet = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
          blockOf(host, h.id)?.scrollIntoView({block: 'start', behavior: quiet ? 'auto' : 'smooth'});
          onGo?.();
        }}>{h.text}</button></li>
      ))}</ul>
    </nav>
  );
}
