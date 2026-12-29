// The map's height when the graph has the window to itself: from where the map starts down to the bottom, with the
// legend's first line still showing under it.
import {RefObject, useLayoutEffect, useState} from 'react';

const LEGEND = 60;
const LEAST = 420;

export function useRoom(root: RefObject<HTMLElement | null>, on: boolean, otherwise: number) {
  let [height, setHeight] = useState(on ? Math.max(LEAST, window.innerHeight - 300) : otherwise);
  useLayoutEffect(() => {
    if (!on || !root.current) {
      setHeight(otherwise);
      return;
    }
    let el = root.current;
    let measure = () => {
      let top = el.querySelector('.fu-mapbody')?.getBoundingClientRect().top;
      if (top !== undefined) {
        let tabs = parseFloat(getComputedStyle(el).getPropertyValue('--fu-tabbar')) || 0;
        setHeight(Math.max(LEAST, Math.round(window.innerHeight - top - window.scrollY - LEGEND - tabs)));
      }
    };
    measure();
    let seen = new ResizeObserver(measure);
    seen.observe(el);
    window.addEventListener('resize', measure);
    return () => {
      seen.disconnect();
      window.removeEventListener('resize', measure);
    };
  }, [root, on, otherwise]);
  return height;
}
