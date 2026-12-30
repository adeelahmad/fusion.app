// What a link in Fusion points at, and how a mention is written. A thing is said by its ref (`m12` a recording, `x12` any
// other file, `v5` a person, `e7` a name in the graph, `tag:rent`, `todo:4`...), which the address of its page gives. In
// plain text (a comment, a to-do) a mention is a link to that page: `[@Anna Lee](/graph/node/v5)`.

const N = '[1-9]\\d{0,17}';
/** Every kind of thing that can be linked to: how its ref begins, the page it opens (its id goes at the end), other
 * addresses of the same thing, and what an id is when it isn't a number. rust/reads/src/links.rs has the same table. */
const PAGES: {is: string; page: string; also?: string[]; id?: string}[] = [
  {is: 'm', page: '/file/', also: ['/resource/m', '/notes/m']},
  {is: 'x', page: '/resource/x', also: ['/notes/x']},
  {is: 'v', page: '/graph/node/v', also: ['/notes/v']},
  {is: 'e', page: '/graph/node/e', also: ['/graph/node/', '/notes/e']},
  {is: 'c', page: '/collections/', also: ['/notes/c']},
  {is: 'h', page: '/homes/'},
  {is: 'd', page: '/datasets/'},
  {is: 'tag:', page: '/tags/', id: '[^/]+'},
  {is: 'flow:', page: '/workflows/', id: '[^/]+'},
  {is: 'day:', page: '/day/', id: '\\d{4}-\\d\\d-\\d\\d'},
  {is: 'todo:', page: '/todos/'},
  {is: 'date:', page: '/birthdays/'},
  {is: 'event:', page: '/calendar?event=', id: '[0-9a-f]{16}'},
  {is: 'contact:', page: '/contacts/k'},
  {is: 'mail:', page: '/inbox?id='},
  {is: 'folder:', page: '/files?folder='},
  {is: 'chat:', page: '/chats/'}
];
const plainly = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const ADDRESS = PAGES.flatMap(({is, page, also = [], id = N}) => [page, ...also].map(p => ({
  is, query: p.includes('?'), re: new RegExp(`^${plainly(p)}(${id})${p.includes('?') ? '(?:&|$)' : '(?:/|$)'}`)
})));
const REF = new RegExp(`^(?:${PAGES.map(p => `${p.is}${p.id ?? N}`).join('|')})$`);

/** The thing the page at this address is about; null when it's no thing's page. */
function pageRef(path: string, search: string): string | null {
  for (let {is, query, re} of ADDRESS) {
    let m = re.exec(query ? path + search : path);
    if (m) {
      return is + decodeURIComponent(m[1]);
    }
  }
  return null;
}

/** The page of the thing with this ref. */
export function pageOf(ref: string): string | null {
  let p = REF.test(ref) ? PAGES.find(p => ref.startsWith(p.is) && new RegExp(`^${p.id ?? N}$`).test(ref.slice(p.is.length))) : null;
  return p ? p.page + encodeURIComponent(ref.slice(p.is.length)) : null;
}

/** The thing a link points at: `#ref=` when it's said (a person's page goes by name), else its address. One written
 * through another address of the same Fusion (localhost, the tunnel, a phone) still counts when it says its ref. */
export function refOf(href: string): string | null {
  try {
    let u = new URL(href, window.location.origin);
    let said = /^#ref=([mcvexhd][1-9]\d*)$/.exec(u.hash)?.[1];
    let at = pageRef(u.pathname, u.search);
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
  let any = new RegExp(`(?:${labels.map(plainly).join('|')})(?![\\p{L}\\p{N}])`, 'gu');
  return shown.replace(any, l => written(l, pages.get(l)!));
}
