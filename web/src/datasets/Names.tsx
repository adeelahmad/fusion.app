// People written several ways in a draft: names your people are also known by, and names a letter or two away. One
// press writes each as the person's own name. Shown only when there's something to change.
import {useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, useApi} from '../api';
import {plural} from '../format';
import {Btn} from '../ui/fusion';

interface Name {written: string; person: {id: number; name: string}; how: 'other name' | 'looks like'; rows: number; example: string}

export default function Names({slug, onChanged}: {slug: string; onChanged: () => void}) {
  let path = `/api/datasets/${encodeURIComponent(slug)}/names`;
  let res = useApi<{names: Name[]}>(path);
  let [busy, setBusy] = useState('');
  let [left, setLeft] = useState<string[]>([]);
  let key = (n: Name) => `${n.written}|${n.person.id}`;
  let names = (res.data?.names || []).filter(n => !left.includes(key(n)));
  if (!names.length) {
    return null;
  }
  let change = async (n: Name) => {
    setBusy(key(n));
    try {
      let r = await post<{changed: number; same: number}>(path, {written: n.written, name: n.person.name});
      ToastQueue.positive(`“${n.written}” is “${n.person.name}” now in ${plural(r.changed, 'example')}.${r.same ? ` ${plural(r.same, 'example')} stayed, because one just like it is there already.` : ''}`, {timeout: 6000});
      if (r.same) {
        setLeft([...left, key(n)]);
      }
      res.reload();
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy('');
    }
  };
  return (
    <section className="fu-section" aria-label="People written several ways">
      <b>People written several ways</b>
      <span className="fu-muted">A model learns better when each person has one name. These could be people you know.</span>
      <ul className="fu-dsnames">
        {names.map(n => (
          <li key={key(n)}>
            <span>
              <b>{n.written}</b>{n.how === 'other name' ? ' is another name of ' : ' looks like '}<b>{n.person.name}</b>
              <span className="fu-muted">{` · ${plural(n.rows, 'example')} · ${n.example}`}</span>
            </span>
            <Btn disabled={!!busy} onPress={() => change(n)} label={`Write ${n.written} as ${n.person.name}`}>{busy === key(n) ? 'Changing…' : 'Use this name'}</Btn>
            <Btn quiet onPress={() => setLeft([...left, key(n)])} label={`Leave ${n.written} as it is`}>Leave it</Btn>
          </li>
        ))}
      </ul>
    </section>
  );
}
