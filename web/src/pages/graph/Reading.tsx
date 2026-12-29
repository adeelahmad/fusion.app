// "Reading in progress" (Fusion's G10, on Fusion's own reading): the recordings the graph is reading now, the ones
// waiting (new, or changed since they were read), the ones that failed with why, and the last ones read with what
// each added. Read now, Try again, Cancel reading, Details.
import {useEffect, useState} from 'react';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, useApi} from '../../api';
import {ago, plural} from '../../format';
import {useEvents} from '../../events';
import {navigate} from '../../router';
import {Btn, Chip, Icon} from '../../ui/fusion';

interface Reading {
  running: {id: string; title: string; status: string; created: number}[];
  waiting: {media_id: number; name: string; dated: number | null; changed: number}[];
  failed: {media_id: number; name: string; error: string; built: number | null}[];
  done: {media_id: number; name: string; built: number; entities: number; relations: number; refined: number | null}[];
  waiting_n: number;
  failed_n: number;
}

export function useReading() {
  let res = useApi<Reading>('/api/graph/reading');
  useEvents(ev => {
    if (ev?.type === 'graph' || (ev?.type === 'job' && ev.job?.kind === 'graph')) {
      res.reload();
    }
  });
  return res;
}

/** The pill in the filter row: what's being read, what's waiting, what failed (opens the panel). */
export function ReadingPill({r, open, onOpen}: {r: Reading | undefined; open: boolean; onOpen: () => void}) {
  if (!r || (!r.running.length && !r.waiting_n && !r.failed_n)) {
    return null;
  }
  let bits = [r.running.length ? `${r.running.length} being read` : '', r.waiting_n ? `${r.waiting_n} waiting` : '',
    r.failed_n ? `${r.failed_n} failed` : ''].filter(Boolean).join(', ');
  return <button type="button" className="fu-drop fu-sm" aria-expanded={open} data-on={open || undefined} onClick={onOpen}>{`Reading: ${bits}`}</button>;
}

export function ReadingPanel({r, onClose, onChanged, onAll}: {r: Reading; onClose: () => void; onChanged: () => void; onAll?: () => void}) {
  let [why, setWhy] = useState<number | null>(null);
  let [busy, setBusy] = useState<string | null>(null);
  useEffect(() => setWhy(null), [r.failed.length]);
  let read = async (key: string, ids: number[]) => {
    setBusy(key);
    try {
      await post('/api/graph/build', {ids});
      ToastQueue.info(ids.length === 1 ? 'Reading it' : `Reading ${plural(ids.length, 'recording')}`, {timeout: 2500});
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(null);
    }
  };
  let cancel = async (id: string) => {
    try {
      await post(`/api/jobs/${id}/cancel`);
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let open = (id: number) => navigate(`/file/${id}?tab=graph`);
  let summary = [r.running.length ? `${r.running.length} being read` : '', r.waiting_n ? `${r.waiting_n} waiting` : '',
    r.failed_n ? `${r.failed_n} failed` : '', r.done.length ? `${r.done.length} ready` : ''].filter(Boolean).join(', ');
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})} onClick={e => e.stopPropagation()} onPointerDown={e => e.stopPropagation()}>
      <div className={style({display: 'flex', alignItems: 'start', gap: 8})}>
        <div className={style({flexGrow: 1})}>
          <h2>Reading in progress</h2>
          <span className="fu-muted">{summary || 'Nothing to read'}</span>
        </div>
        <button type="button" className="fu-iconbtn" aria-label="Close" title="Close" onClick={onClose}><Icon name="close" /></button>
      </div>
      {r.running.map(j => (
        <div key={j.id} className="fu-item fu-step" style={{cursor: 'default'}}>
          <span className={style({display: 'flex', gap: 8, alignItems: 'start', justifyContent: 'space-between'})}>
            <span className="fu-title">{j.title}</span><Chip tone="info">◌ In progress</Chip>
          </span>
          <span className="fu-muted">{`Started ${ago(j.created)}.`}</span>
          <div><Btn small onPress={() => cancel(j.id)}>Cancel reading</Btn></div>
        </div>
      ))}
      {onAll && r.waiting_n > 1 && <div><Btn small onPress={onAll}>{`Read all ${r.waiting_n} now`}</Btn></div>}
      {r.waiting.map(w => (
        <div key={w.media_id} className="fu-item fu-step" style={{cursor: 'default'}}>
          <span className={style({display: 'flex', gap: 8, alignItems: 'start', justifyContent: 'space-between'})}>
            <button type="button" className="fu-link" style={{textAlign: 'start', color: 'var(--fu-ink)'}} onClick={() => open(w.media_id)}>{w.name}</button>
            <Chip>◌ Waiting</Chip>
          </span>
          <span className="fu-muted">{w.changed ? 'Changed since it was read: it’s read again soon.' : 'New: it’s read soon.'}</span>
          <div><Btn small disabled={!!busy} onPress={() => read(`w${w.media_id}`, [w.media_id])}>Read now</Btn></div>
        </div>
      ))}
      {r.waiting_n > r.waiting.length && (
        <Btn small disabled={!!busy} onPress={() => read('all', r.waiting.map(w => w.media_id))}>{`Read these ${r.waiting.length} now`}</Btn>
      )}
      {r.failed.map(f => (
        <div key={f.media_id} className="fu-item fu-step" style={{cursor: 'default'}}>
          <span className={style({display: 'flex', gap: 8, alignItems: 'start', justifyContent: 'space-between'})}>
            <button type="button" className="fu-link" style={{textAlign: 'start', color: 'var(--fu-ink)'}} onClick={() => open(f.media_id)}>{f.name}</button>
            <Chip tone="negative">✕ Failed</Chip>
          </span>
          <span className="fu-muted">{why === f.media_id ? f.error : `Couldn’t read it${f.built ? ` (${ago(f.built)})` : ''}.`}</span>
          <div className={style({display: 'flex', gap: 8, alignItems: 'center'})}>
            <Btn small primary disabled={!!busy} onPress={() => read(`f${f.media_id}`, [f.media_id])}>Try again</Btn>
            <button type="button" className="fu-link" onClick={() => setWhy(why === f.media_id ? null : f.media_id)}>{why === f.media_id ? 'Less' : 'Details'}</button>
          </div>
        </div>
      ))}
      {r.done.length > 0 && <b>Read last</b>}
      {r.done.map(d => (
        <div key={d.media_id} className="fu-item fu-step" style={{cursor: 'default'}}>
          <span className={style({display: 'flex', gap: 8, alignItems: 'start', justifyContent: 'space-between'})}>
            <button type="button" className="fu-link" style={{textAlign: 'start', color: 'var(--fu-ink)'}} onClick={() => open(d.media_id)}>{d.name}</button>
            <Chip tone="positive">✓ Ready</Chip>
          </span>
          <span className="fu-muted">{`Saved ${ago(d.built)}: ${plural(d.entities || 0, 'item')} and ${plural(d.relations || 0, 'link')}${d.refined ? ', refined with AI' : ''}.`}</span>
        </div>
      ))}
    </div>
  );
}
