// A feature's own page says when it's turned off under Storage, and turns it on again (ADR-213).
import {useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {put, useApi} from '../api';
import {go} from '../shell/Shell';
import './storage.css';

/** The pages that are one feature's. */
const PAGES: Record<string, string> = {'/inbox': 'email', '/check': 'writing', '/scenes': 'picture-search'};

export function OffHere({pathname}: {pathname: string}) {
  let id = PAGES[pathname];
  return id ? <Says key={id} id={id} /> : null;
}

function Says({id}: {id: string}) {
  let {data, reload} = useApi<{off: {id: string; name: string; off_says: string}[]}>('/api/storage/features?off=1');
  let [busy, setBusy] = useState(false);
  let f = data?.off?.find(x => x.id === id);
  if (!f) {
    return null;
  }
  let on = async () => {
    setBusy(true);
    try {
      await put(`/api/storage/features/${id}`, {on: true});
      ToastQueue.positive(`${f.name} is on`, {timeout: 4000});
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="fu-stoff" role="status">
      <span><b>{f.name} is off.</b> {f.off_says} <a href={`/storage/${id}`} onClick={e => go(e, `/storage/${id}`)}>Storage</a></span>
      <button type="button" className="fu-btn fu-sm" disabled={busy} onClick={on}>Turn on</button>
    </div>
  );
}
