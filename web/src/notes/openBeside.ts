import {pathOf, refOf} from '../mention/refs';
import {navigate, setParams} from '../router';

/** Opened beside the page, when there's room for two; else on its own. */
export function openBeside(path: string) {
  let ref = refOf(path);
  let shows = !!ref && /^[mxc][1-9]\d*$/.test(ref);
  if (shows && window.innerWidth >= 1000 && ref !== /^\/notes\/(x\d+)$/.exec(window.location.pathname)?.[1]) {
    setParams({beside: ref});
  } else {
    navigate(pathOf(path) || path);
  }
}
