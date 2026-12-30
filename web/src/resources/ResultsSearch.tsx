// Search over every node's results (plan P16): words and field filters (node:, label:, confidence:>0.8, kind:,
// role:, is:), below the display threshold too, each result one click from its resource's page.
import {useEffect, useState} from 'react';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get, qs} from '../api';
import {clock} from '../format';
import {navigate} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {Results, pct, resourceHref} from './model';
import './resources.css';

export const RESULTS_HELP = 'Words, and filters: node:image.ocr, label:car, confidence:>0.8, kind:faces, role:extract, is:image, confirmed:yes. Quote values with spaces.';

function go(href: string) {
  return (e: React.MouseEvent) => {
    if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      navigate(href);
    }
  };
}

export function ResultsSearch({q, onQ, of}: {q: string; onQ: (q: string) => void; of?: string}) {
  let [typed, setTyped] = useState(q);
  let [data, setData] = useState<Results | null>(null);
  let [error, setError] = useState<string | null>(null);
  let [below, setBelow] = useState(true);
  useEffect(() => setTyped(q), [q]);
  useEffect(() => {
    let ctl = new AbortController();
    setError(null);
    get<Results>(`/api/resources/results${qs({q, of: of || null, limit: 200})}`, ctl.signal)
      .then(setData, e => !ctl.signal.aborted && setError(e.message || String(e)));
    return () => ctl.abort();
  }, [q, of]);
  let hits = (data?.hits || []).filter(h => below || !h.below);
  let hidden = (data?.hits.length || 0) - hits.length;
  return (
    <div style={{display: 'flex', flexDirection: 'column', gap: 12}}>
      <SearchField label="Search what the nodes found" value={typed} onChange={setTyped} onSubmit={v => onQ(v)} onClear={() => onQ('')}
        description={RESULTS_HELP} autoFocus={!of} styles={style({maxWidth: 640})} />
      <label className="fu-muted" style={{display: 'flex', gap: 6, alignItems: 'center'}}>
        <input type="checkbox" checked={below} onChange={e => setBelow(e.target.checked)} />
        {`Show results under the display threshold (${pct(data?.threshold ?? 0.5)}), dimmed`}
      </label>
      {error && <ErrorNote error={error} />}
      {!data && !error && <Loading />}
      {data && !hits.length && <p className="fu-muted">{q ? 'Nothing found. Try fewer filters, or a node’s name only (node:image).' : 'No node has found anything yet: run a flow over some files.'}</p>}
      {hits.length > 0 && (
        <ul className="fu-hits" aria-label="Results">
          {hits.map((h, i) => {
            let href = h.ref ? resourceHref(h.ref) + (h.t0 != null && h.media_id ? `?t=${Math.floor(h.t0)}` : '') : '';
            return (
              <li key={i} className="fu-hit" data-below={h.below || undefined}>
                <a href={href} onClick={go(href)} title={h.ref}>{h.title || h.name || h.ref}</a>
                <span>
                  <b>{h.label || (h.source === 'facts' ? 'facts' : h.kind)}</b>
                  {h.snippet && h.snippet !== h.label && <span className="fu-muted">{` ${h.snippet.slice(0, 120)}`}</span>}
                </span>
                <span className="fu-muted">
                  {[h.node, h.kind, h.t0 != null ? clock(h.t0) : null, h.page != null ? `p. ${h.page}` : null].filter(Boolean).join(' · ')}
                </span>
                <span className="fu-n">{pct(h.confidence)}</span>
              </li>
            );
          })}
        </ul>
      )}
      {(data?.more || hidden > 0) && (
        <p className="fu-muted">{[data?.more ? 'Only the first 200 are shown: narrow it with a filter.' : '', hidden > 0 ? `${hidden} under the threshold hidden.` : ''].filter(Boolean).join(' ')}</p>
      )}
    </div>
  );
}
