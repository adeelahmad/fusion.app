// The web's results under the archive's own (off until the owner gives a SearXNG address): only the words typed leave
// this computer, and only when web results are on. Otherwise, links that open the same search elsewhere.
import {useState} from 'react';
import {qs, useApi} from '../api';
import {go} from '../shell/Shell';

interface WebFound {
  state: string; message: string; server: string;
  results: {title: string; url: string; site: string; snippet: string; dated: string | null; engines: string[]}[];
  links: {name: string; url: string}[];
}

export function WebResults({q, when}: {q: string; when?: string}) {
  let res = useApi<WebFound>(q ? `/api/search/web${qs({q, when})}` : null);
  let [open, setOpen] = useState(false);
  let w = res.data;
  if (!w || w.state === 'nothing_to_ask') {
    return null;
  }
  let links = (
    <span className="fu-weblinks">
      {w.links.map(l => <a key={l.name} href={l.url} target="_blank" rel="noreferrer">{`Search ${l.name}`}</a>)}
      <a href="/settings#search-answers" onClick={e => go(e, '/settings#search-answers')}>Web results settings</a>
    </span>
  );
  if (w.state === 'off' || w.state === 'no_address') {
    return (
      <p className="fu-webline">
        Not in your files? {open ? links : <button type="button" className="fu-link" onClick={() => setOpen(true)}>Search the web</button>}
      </p>
    );
  }
  return (
    <section className="fu-web" aria-label="From the web">
      <h2>From the web</h2>
      {w.message && <p className="fu-answernote">{w.message}</p>}
      <ul>
        {w.results.map(r => (
          <li key={r.url}>
            <span className="fu-website">{r.site}</span>
            <a href={r.url} target="_blank" rel="noreferrer">{r.title}</a>
            <p>{r.snippet}</p>
          </li>
        ))}
      </ul>
      {links}
    </section>
  );
}
