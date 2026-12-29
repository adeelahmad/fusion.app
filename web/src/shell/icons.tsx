// The shell's line icons, 24px with 1.8px strokes: the places in the rail and the tabs, and what the search box and the
// lists draw. Decorative: the control they're in carries the words.
import {isValidElement, ReactNode} from 'react';

const PATHS = {
  home: <path d="M4 11l8-7 8 7v9h-5v-6H9v6H4z" />,
  library: <path d="M4 4h4v16H4zM10 4h4v16h-4zM16.5 5l3.5-1 1 15-3.6 1z" />,
  graph: <><circle cx="6" cy="6.5" r="2.6" /><circle cx="18" cy="8" r="2.6" /><circle cx="10.5" cy="18" r="2.6" /><path d="M8.6 6.8l6.8.9M7 8.900l2.500 6.700M16.500 10.100l-4.400 5.800" /></>,
  people: <><circle cx="9" cy="8" r="3.5" /><path d="M2.5 20c0-4 3-6 6.5-6s6.5 2 6.5 6M16 5a3.3 3.3 0 010 6M18 14.5c2.2.8 3.5 2.7 3.5 5.5" /></>,
  capture: <><circle cx="12" cy="12" r="8.5" /><circle cx="12" cy="12" r="3.2" fill="currentColor" /></>,
  teach: <path d="M2.5 9L12 4.5 21.5 9 12 13.5zM6.5 11v5c3 2.6 8 2.6 11 0v-5M21.5 9v5.5" />,
  automate: <><rect x="3" y="4" width="7" height="6" rx="1.5" /><rect x="14" y="14" width="7" height="6" rx="1.5" /><path d="M10 7h4.5a3 3 0 013 3v4" /></>,
  settings: <><circle cx="12" cy="12" r="3" /><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M18.4 5.6l-2.1 2.1M7.7 16.3l-2.1 2.1" /></>,
  more: <path d="M4 7h16M4 12h16M4 17h16" />,
  assistant: <path d="M4 5h16v11h-9l-4 4v-4H4z" />,
  bell: <path d="M6 16V11a6 6 0 0112 0v5l1.5 2h-15zM10 21h4" />,
  search: <><circle cx="11" cy="11" r="6.5" /><path d="M16 16l4.5 4.5" /></>,
  mic: <><rect x="9" y="3" width="6" height="11" rx="3" /><path d="M5.5 11.5a6.5 6.5 0 0013 0M12 18v3" /></>,
  go: <path d="M5 12h14M13 6l6 6-6 6" />,
  add: <path d="M12 5v14M5 12h14" />,
  close: <path d="M6 6l12 12M18 6L6 18" />,
  down: <path d="M7 10l5 5 5-5" />,
  tune: <><path d="M4 7h10M18 7h2M4 17h2M10 17h10" /><circle cx="16" cy="7" r="2.2" /><circle cx="8" cy="17" r="2.2" /></>,
  play: <path d="M8 5l11 7-11 7z" fill="currentColor" />,
  pause: <path d="M8.5 5.5v13M15.5 5.5v13" />,
  doc: <path d="M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6" />,
  mail: <><rect x="3" y="5" width="18" height="14" rx="2" /><path d="M3.5 7l8.5 6 8.5-6" /></>,
  video: <><rect x="3" y="6" width="12" height="12" rx="2" /><path d="M15 10.5l6-3.5v10l-6-3.5" /></>,
  picture: <><rect x="3" y="5" width="18" height="14" rx="2" /><circle cx="8.5" cy="10" r="1.6" /><path d="M4 17l5-4 3 2.5 4-4 4 4" /></>,
  web: <><circle cx="12" cy="12" r="8.5" /><path d="M3.5 12h17M12 3.5c5 5 5 12 0 17M12 3.500c-5 5-5 12 0 17" /></>,
  calendar: <><rect x="4" y="5" width="16" height="15" rx="2" /><path d="M4 10h16M8.5 3v4M15.5 3v4" /></>,
  clock: <><circle cx="12" cy="12" r="8.5" /><path d="M12 7.5V12l3 2" /></>,
  tag: <><path d="M4 4h8l8 8-8 8-8-8z" /><circle cx="8.5" cy="8.5" r="1.2" /></>,
  folder: <path d="M3 6h6l2 2h10v11H3z" />,
  check: <path d="M5 12.500l4.5 4.500L19 7.5" />,
  chip: <><rect x="6" y="6" width="12" height="12" rx="2" /><path d="M9.5 3v3M14.5 3v3M9.5 18v3M14.5 18v3M3 9.500h3M3 14.500h3M18 9.500h3M18 14.500h3" /></>,
  screen: <path d="M3 5h18v11H3zM9 20h6M12 16v4" />,
  lock: <><rect x="5" y="11" width="14" height="9" rx="2" /><path d="M8 11V8a4 4 0 018 0v3" /></>,
  bolt: <path d="M13 3L5 14h6l-1 7 8-11h-6z" />,
  data: <><ellipse cx="12" cy="6" rx="7.5" ry="2.8" /><path d="M4.5 6v12c0 1.5 3.4 2.8 7.5 2.800s7.5-1.3 7.5-2.800V6M4.5 12c0 1.5 3.4 2.8 7.5 2.800s7.5-1.3 7.5-2.8" /></>,
  share: <path d="M12 15V4M8 8l4-4 4 4M5 12v8h14v-8" />,
  coin: <><circle cx="12" cy="12" r="8.5" /><path d="M14.5 9.200c-.6-.8-1.5-1.2-2.5-1.2-1.4 0-2.5.8-2.5 2s1.1 1.7 2.5 2 2.5.9 2.5 2-1.1 2-2.5 2c-1 0-1.9-.4-2.5-1.200M12 6.500V8M12 16v1.5" /></>,
  phone: <><rect x="7" y="2.5" width="10" height="19" rx="2.5" /><path d="M11 18.5h2" /></>,
  clipboard: <><rect x="5" y="5" width="14" height="16" rx="2" /><path d="M9 5V3h6v2M9 11h6M9 15h6" /></>,
  music: <><path d="M9 18V6l10-2v12" /><circle cx="6.5" cy="18" r="2.5" /><circle cx="16.5" cy="16" r="2.5" /></>,
  puzzle: <path d="M4 8h4a2.5 2.5 0 114 0h4v4a2.5 2.5 0 110 4v4H4z" />,
  shield: <path d="M12 3l7.5 3v5.500c0 4.5-3 8-7.5 9.5-4.5-1.5-7.5-5-7.5-9.500V6z" />
} satisfies Record<string, ReactNode>;

export type LineIcon = keyof typeof PATHS;

/** The same icon as markup, for the parts of a page React doesn't draw (the notes editor's menus). */
export function lineSvg(name: LineIcon, size = 20): string {
  let draw = (n: ReactNode): string => {
    if (Array.isArray(n)) {
      return n.map(draw).join('');
    }
    if (!isValidElement<Record<string, unknown>>(n)) {
      return '';
    }
    let {children, ...at} = n.props;
    return typeof n.type === 'string' ? `<${n.type} ${Object.entries(at).map(([k, v]) => `${k}="${v}"`).join(' ')}/>` : draw(children as ReactNode);
  };
  return `<svg aria-hidden="true" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">${draw(PATHS[name])}</svg>`;
}

export function Line({name, size = 24, width = 1.8}: {name: LineIcon; size?: number; width?: number}) {
  return (
    <svg className="fu-line" aria-hidden="true" focusable="false" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor"
      strokeWidth={width} strokeLinecap="round" strokeLinejoin="round">{PATHS[name]}</svg>
  );
}
