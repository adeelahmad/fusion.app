// What a link in Fusion points at, and how a mention is written. A thing is said by its ref (`m12` a recording, `x12` any
// other file, `v5` a person, `e7` a name in the graph, `c3` a collection, `h2` a home, `d1` a dataset, `tag:rent`,
// `flow:captions`, `day:2027-01-01`), which the address of its page gives. In plain text (a comment) a mention is a link
// to that page: `[@Anna Lee](/graph/node/v5)`.

const NUMBERED: [RegExp, string][] = [
  [/^\/file\/([1-9]\d*)(?:\/|$)/, 'm'], [/^\/resource\/x([1-9]\d*)(?:\/|$)/, 'x'], [/^\/resource\/m([1-9]\d*)(?:\/|$)/, 'm'],
  [/^\/collections\/([1-9]\d*)(?:\/|$)/, 'c'], [/^\/homes\/([1-9]\d*)(?:\/|$)/, 'h'], [/^\/datasets\/([1-9]\d*)(?:\/|$)/, 'd'],
  [/^\/graph\/node\/v([1-9]\d*)(?:\/|$)/, 'v'], [/^\/graph\/node\/e?([1-9]\d*)(?:\/|$)/, 'e']
];
const NAMED: [RegExp, string][] = [[/^\/tags\/([^/]+)$/, 'tag:'], [/^\/workflows\/([^/]+)$/, 'flow:'], [/^\/day\/(\d{4}-\d\d-\d\d)$/, 'day:']];

/** The thing the page at this path is about; null when it's no thing's page. */
function pathRef(path: string): string | null {
  for (let [re, p] of NUMBERED) {
    let m = re.exec(path);
    if (m) {
      return p + m[1];
    }
  }
  for (let [re, p] of NAMED) {
    let m = re.exec(path);
    if (m) {
      return p + decodeURIComponent(m[1]);
    }
  }
  return /^\/notes\/([mcvex][1-9]\d*)$/.exec(path)?.[1] ?? null;
}

/** The thing a link points at: `#ref=` when it's said (a person's page goes by name), else its address. One written
 * through another address of the same Fusion (localhost, the tunnel, a phone) still counts when it says its ref. */
export function refOf(href: string): string | null {
  try {
    let u = new URL(href, window.location.origin);
    let said = /^#ref=([mcvexhd][1-9]\d*)$/.exec(u.hash)?.[1];
    let at = pathRef(u.pathname);
    if (said && (at || u.pathname.startsWith('/people/'))) {
      return said;
    }
    return u.origin === window.location.origin ? at : null;
  } catch {
    return null;
  }
}

/** A link's place in this Fusion, whichever address it was written through; null: it isn't one of ours. */
export function pathOf(href: string): string | null {
  try {
    let u = new URL(href, window.location.origin);
    return u.origin === window.location.origin || refOf(href) ? u.pathname + u.search : null;
  } catch {
    return null;
  }
}

/** Whether a page of notes can show it: a file, or a set of them. */
export const embeds = (ref: string | null) => !!ref && /^[mxcvehd][1-9]\d*$|^tag:/.test(ref);

/** A mention in plain text: the whole of it, its label (`@Anna Lee`) and the page it opens. */
export const MENTION = /\[(@[^\]\n]+)\]\((\/[^)\s]+)\)/g;

/** `[@Anna Lee](/graph/node/v5)`, from the name and the page. */
export const written = (label: string, path: string) => `[${label.replace(/[[\]\n]/g, ' ')}](${path.replace(/\(/g, '%28').replace(/\)/g, '%29')})`;

/** What's typed, from what's kept: labels alone, with the page each stands for. */
export function read(text: string): {shown: string; pages: Map<string, string>} {
  let pages = new Map<string, string>();
  let shown = text.replace(MENTION, (_, label: string, path: string) => {
    pages.set(label, path);
    return label;
  });
  return {shown, pages};
}

/** What's kept, from what's typed: each label picked becomes its link (the longest first: "@Anna Lee" before "@Anna"). */
export function write(shown: string, pages: Map<string, string>): string {
  let labels = [...pages.keys()].filter(l => shown.includes(l)).sort((a, b) => b.length - a.length);
  if (!labels.length) {
    return shown;
  }
  let any = new RegExp(`(?:${labels.map(l => l.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('|')})(?![\\p{L}\\p{N}])`, 'gu');
  return shown.replace(any, l => written(l, pages.get(l)!));
}
