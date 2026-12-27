// What the search finds on the owner's other devices (ADR-143): their files' words, synced here. The files themselves
// are over there, so a result opens its words and says where the file is.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {qs, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {clock, date} from '../format';
import {Card, TYPE} from './model';

interface Said {t0?: number; page?: number; who?: string; text: string}
interface Hit {
  id: number; on: string; type: Card['type']; title: string; name?: string; path?: string; url?: string; dated?: number;
  duration?: number; people?: string[]; passages: Said[]; meaning: boolean;
}

const SHOWN = 5;

const place = (s: Said) => (s.t0 != null ? clock(s.t0) : s.page ? `Page ${s.page}` : '');
const about = (h: Hit) => [TYPE[h.type]?.label || h.type, `on ${h.on || 'another device'}`, h.dated ? date(h.dated) : '', h.duration ? clock(h.duration) : '', h.people?.length ? h.people.slice(0, 3).join(', ') : '',
  h.meaning ? 'found by meaning' : ''].filter(Boolean).join(' · ');

function Line({s}: {s: Said}) {
  return <p>{(s.who || place(s)) && <b>{[s.who, place(s)].filter(Boolean).join(' ')} </b>}{s.text}</p>;
}

function Words({hit}: {hit: Hit}) {
  let res = useApi<Hit>(`/api/sync/files/${hit.id}`);
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{hit.title}</Heading>
          <Content>
            <p className="fu-muted" style={{marginTop: 0}}>{about(hit)}</p>
            {(hit.url || hit.path) && <p className="fu-muted" style={{overflowWrap: 'anywhere'}}>{hit.url ? <a href={hit.url} target="_blank" rel="noreferrer">{hit.url}</a> : `The file is on ${hit.on || 'that device'}, at ${hit.path}`}</p>}
            <ErrorNote error={res.error} onRetry={res.reload} />
            {!res.data && !res.error && <Loading />}
            <div className="fu-otherwords" dir="auto">
              {res.data?.passages.map((s, i) => <Line key={i} s={s} />)}
              {res.data && !res.data.passages.length && <p>It has no words of its own.</p>}
            </div>
          </Content>
          <ButtonGroup><Button variant="secondary" onPress={close}>Close</Button></ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

export function OtherDevices({q}: {q: string}) {
  let res = useApi<{items: Hit[]}>(q ? `/api/sync/search${qs({q, limit: 20})}` : null);
  let [all, setAll] = useState(false);
  let [open, setOpen] = useState<Hit | null>(null);
  let items = res.data?.items || [];
  if (!items.length) {
    return null;
  }
  return (
    <section className="fu-web" aria-label="On your other devices">
      <h2>On your other devices</h2>
      <ul>
        {(all ? items : items.slice(0, SHOWN)).map(h => (
          <li key={h.id}>
            <span className="fu-website">{about(h)}</span>
            <button type="button" className="fu-othertitle" onClick={() => setOpen(h)}>{h.title}</button>
            {h.passages.slice(0, 2).map((s, i) => <Line key={i} s={s} />)}
          </li>
        ))}
      </ul>
      {!all && items.length > SHOWN && <p><button type="button" className="fu-link" onClick={() => setAll(true)}>{`Show ${items.length - SHOWN} more`}</button></p>}
      <DialogContainer onDismiss={() => setOpen(null)}>{open && <Words hit={open} />}</DialogContainer>
    </section>
  );
}
