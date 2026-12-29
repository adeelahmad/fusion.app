// Find anything you have (a file, a person, a topic, a dataset, a workflow, another collection) and put it in a
// collection, as many as you like before you close it.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {get, post, qs} from '../api';
import {date} from '../format';
import type {Ref} from '../fields/fields';
import {Found, TYPE} from '../search/model';
import {Line} from '../shell/icons';
import {attempt, Kind} from './model';

interface Hit {ref: string; type: Kind; title: string; note: string}
const FROM: Record<string, [string, Kind]> = {collection: ['c', 'collection'], thing: ['e', 'topic'], dataset: ['d', 'dataset'], flow: ['f:', 'workflow']};

async function find(q: string): Promise<Hit[]> {
  let [files, names, people] = await Promise.all([
    get<Found>(`/api/search/all${qs({q: q || undefined, every: q ? undefined : 1, sort: q ? undefined : 'added', per: 20, by: 'words', quiet: 1})}`).then(r => r.results, () => []),
    q ? get<{items: {key: string; title: string; detail: string}[]}>(`/api/spotlight${qs({q})}`).then(r => r.items, () => []) : [],
    q ? get<{refs: Ref[]}>(`/api/refs${qs({q, kinds: 'person', limit: 5})}`).then(r => r.refs, () => []) : []
  ]);
  let out: Hit[] = people.map(p => ({ref: p.ref, type: 'person' as Kind, title: p.name, note: ''}));
  for (let n of names) {
    let [kind, id] = [n.key.slice(0, n.key.indexOf(':')), n.key.slice(n.key.indexOf(':') + 1)];
    if (FROM[kind]) {
      out.push({ref: FROM[kind][0] + id, type: FROM[kind][1], title: n.title, note: ''});
    }
  }
  return [...out, ...files.map(c => ({ref: c.ref, type: c.type, title: c.title, note: c.dated ? date(c.dated) : ''}))];
}

export function AddThings({id, name, onChanged}: {id: number; name: string; onChanged: () => void}) {
  let [q, setQ] = useState('');
  let [hits, setHits] = useState<Hit[] | null>(null);
  let [added, setAdded] = useState<string[]>([]);
  useEffect(() => {
    let live = true;
    let t = setTimeout(() => void find(q.trim()).then(h => live && setHits(h)), q ? 200 : 0);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [q]);
  let change = async (h: Hit) => {
    let off = added.includes(h.ref);
    if (await attempt(() => post(`/api/collections/${id}/things`, {action: off ? 'remove' : 'add', refs: [h.ref]}))) {
      setAdded(a => (off ? a.filter(x => x !== h.ref) : [...a, h.ref]));
      onChanged();
    }
  };
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Add to {name}</Heading>
          <Content>
            <SearchField label="Find anything you have" autoFocus value={q} onChange={setQ} description="Files, people, topics, datasets, workflows and other collections." />
            <ul className="fu-addlist" aria-label={q ? 'Found' : 'Just added to Fusion'} aria-busy={!hits}>
              {(hits || []).map(h => (
                <li key={h.ref}>
                  <button type="button" aria-pressed={added.includes(h.ref)} onClick={() => void change(h)}>
                    <Line name={TYPE[h.type].icon} size={20} />
                    <span><b>{h.title}</b><i>{[TYPE[h.type].label, h.note].filter(Boolean).join(', ')}</i></span>
                    <em>{added.includes(h.ref) ? <><Line name="check" size={18} />Added</> : 'Add'}</em>
                  </button>
                </li>
              ))}
              {hits && !hits.length && <li className="fu-addnone">{q ? 'Nothing by that name.' : 'Nothing in Fusion yet.'}</li>}
            </ul>
          </Content>
          <ButtonGroup>
            <Button variant="accent" onPress={close}>Done</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
