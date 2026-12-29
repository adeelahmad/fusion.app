// A highlight shown away from its PDF, such as in a note: its words or its picture, its comments, and where it is.
// Selecting it opens the PDF there.
import {useApi} from '../api';
import {useEvents} from '../events';
import {Said} from '../mention/Said';
import {navigate} from '../router';
import {HL_SOLID} from '../pages/file/Highlights';
import {hrefOf, nameOf} from './model';
import type {PdfHighlight} from './model';
import './card.css';

export function HighlightCard({id, onOpen}: {id: number; onOpen?: (h: PdfHighlight) => void}) {
  let r = useApi<PdfHighlight>(`/api/resource-highlights/${id}`);
  useEvents(ev => {
    if (ev.type === 'highlights' && ev.id === id) {
      r.reload();
    }
  });
  if (r.error) {
    return <p className="fu-hlcard" role="note">{r.error.status === 404 ? 'This highlight was removed from its PDF.' : r.error.message}</p>;
  }
  let h = r.data;
  if (!h) {
    return <p className="fu-hlcard" aria-busy="true">Opening the highlight…</p>;
  }
  let href = hrefOf(h);
  return (
    <figure className="fu-hlcard" style={{borderInlineStartColor: HL_SOLID[h.color]}}>
      {h.image && <img src={h.image} alt={`Part of page ${h.page} of ${h.title || h.ref}`} loading="lazy" />}
      {h.quote && <blockquote>{h.quote}</blockquote>}
      {h.comments.map(c => <p key={c.id} className="fu-hlcard-said"><Said text={c.text} /></p>)}
      <figcaption>
        <a href={href} aria-label={`Open ${h.title || h.ref} at: ${nameOf(h).slice(0, 80)}`} onClick={e => {
          if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
            e.preventDefault();
            if (onOpen) {
              onOpen(h);
            } else {
              navigate(href);
            }
          }
        }}>{`${h.title || h.ref}, page ${h.page}`}</a>
      </figcaption>
    </figure>
  );
}
