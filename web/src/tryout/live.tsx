// What happens right on the page of "Try everything": files let in and read on this computer, and what follows.
import {useEffect, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, useApi} from '../api';
import {useNoticed} from '../noticed/model';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';
import {useTry} from './model';

type What = 'post' | 'note';

export function Bring({what, label}: {what: What; label: string}) {
  let t = useTry();
  let [busy, setBusy] = useState(false);
  let there = !!t.data?.brought[what];
  let bring = () => {
    setBusy(true);
    post('/api/try/live', {what}).then(t.reload, e => ToastQueue.negative(String(e?.message || e), {timeout: 7000})).finally(() => setBusy(false));
  };
  return there ? null : <div><button type="button" className="fu-btn fu-on fu-trybig" disabled={busy || !t.data?.open} onClick={bring}>{busy ? 'Letting it in…' : label}</button></div>;
}

interface Item {name: string; ref: string; read: boolean; failed?: boolean}

/** Asked again every few seconds until everything is read. */
export function useEvery(on: boolean, ask: () => void, ms = 3000) {
  useEffect(() => {
    if (!on) {
      return;
    }
    let k = setInterval(ask, ms);
    return () => clearInterval(k);
  }, [on, ask, ms]);
}

export function Files({what}: {what: What}) {
  let t = useTry();
  let names = t.data?.brought[what]?.files;
  let res = useApi<{files: Item[]}>(names ? `/api/try/files?what=${what}` : null);
  let files = res.data?.files || [];
  let left = files.filter(f => !f.read && !f.failed).length;
  useEvery(!!names && (!res.data || left > 0), res.reload);
  if (!names) {
    return null;
  }
  return (
    <ul className="fu-tryfiles" aria-label="Files">
      {files.map(f => (
        <li key={f.name} data-read={f.read || undefined}>
          <span aria-hidden>{f.read ? <Line name="check" size={18} /> : f.failed ? <Line name="close" size={18} /> : <i />}</span>
          {f.ref ? <a href={f.ref} onClick={e => go(e, f.ref)}>{f.name}</a> : <span>{f.name}</span>}
          <em>{f.read ? 'Read' : f.failed ? 'Not read' : f.ref ? 'Reading' : 'Waiting its turn'}</em>
        </li>
      ))}
    </ul>
  );
}

/** What's worth knowing so far, as it's found. */
export function NoticesNow() {
  let t = useTry();
  let on = !!t.data?.brought.post;
  let n = useNoticed({most: 0});
  let waiting = n.data?.waiting || 0;
  useEvery(on, () => {
    if (waiting && n.reading == null) {
      void n.read().catch(() => {});
    } else {
      n.reload();
    }
  }, 5000);
  let items = n.data?.items || [];
  if (!on || !items.length) {
    return null;
  }
  return (
    <section className="fu-trynow" aria-live="polite">
      <h3>Worth knowing so far</h3>
      <ul>{items.map(x => <li key={x.key}><a href="/noticed" onClick={e => go(e, '/noticed')}>{x.title}</a></li>)}</ul>
    </section>
  );
}
