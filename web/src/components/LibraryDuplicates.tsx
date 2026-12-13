// Find duplicates across the whole library (ADR-078, GET /api/library/duplicates): the same file twice (one sha256),
// pictures that look alike (perceptual hash), the same video (the same keyframes in the same order at the same times,
// and the same length) and, apart from those, similar videos (not the same video: a score and what differs). Each
// group is for you to look at: open the files, or say "Not duplicates" (remembered; Undo forgets it). Nothing is
// hidden, moved or deleted here.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get, post, qs} from '../api';
import {ago, date, plural, size} from '../format';
import {followJob} from '../jobs';
import {navigate} from '../router';

export interface DupItem {resource: string; title: string | null; name: string | null; kind: string | null; size: number | null; dated: number | null; path: string | null}
export interface DupGroup {how: string; items: DupItem[]; detail: Record<string, unknown>; frame?: string | null; spare_bytes?: number | null}
export interface DupResult {groups: DupGroup[]; counts: Record<string, number>; bits: number; at?: number; seconds?: number; never?: boolean}

const HOW: Record<string, string> = {
  'same file': 'The same file',
  'looks alike': 'Pictures that look alike',
  'same video': 'The same video',
  'similar video': 'Similar videos, not the same',
};

const COUNTED: Record<string, string> = {
  'same file': 'of the same file',
  'looks alike': 'of pictures that look alike',
  'same video': 'of the same video',
  'similar video': 'of similar videos',
};

/** What a group's detail says: bits apart, frames alike, or a similar pair's score and what differs. */
export function dupDetail(g: DupGroup): string {
  let d = g.detail || {};
  if (g.how === 'looks alike' && d.bits != null) return ` · up to ${d.bits} of 64 bits apart`;
  if (g.how === 'same video') return ' · same frames, same order, same length';
  if (g.how === 'similar video' && d.score != null) {
    let why = Array.isArray(d.why) ? (d.why as string[]).join('; ') : '';
    return ` · ${Math.round(Number(d.score) * 100)}% alike${why ? ` · ${why}` : ''}`;
  }
  return '';
}

/** One line on what was found: "3 groups of the same file, 2 of pictures that look alike". */
export function dupSummary(r: DupResult): string {
  let parts = Object.entries(r.counts).map(([how, n]) => `${n} ${COUNTED[how] || how}`);
  return r.groups.length ? `${plural(r.groups.length, 'group')}: ${parts.join(', ')}.` : 'No duplicates found.';
}

/** Looks for duplicates as a job (a big library takes a while: the page isn't left on one long request), saying
 * what it is doing through `onNote`; the result is kept as the last look. */
export async function findDuplicates(kind = '', onNote?: (text: string) => void): Promise<DupResult> {
  let {job} = await post<{job?: string} & Partial<DupResult>>('/api/library/duplicates/look', {kind: kind || undefined});
  if (!job) {
    return {groups: [], counts: {}, bits: 8};
  }
  let done = await followJob(job, ev => {
    if (ev.type === 'note' && ev.text) {
      onNote?.(ev.text);
    }
  });
  if (done.status === 'failed' || done.status === 'cancelled' || done.error) {
    throw new Error(done.error || 'the look stopped');
  }
  return done.result as DupResult;
}

/** The last look, at once (null when there was none). */
export async function lastDuplicates(kind = ''): Promise<DupResult | null> {
  let r = await get<DupResult>(`/api/library/duplicates${qs({kind: kind || undefined, cached: 1})}`);
  return r.never ? null : r;
}

function open(ref: string) {
  return (e: React.MouseEvent) => {
    if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      navigate(`/resource/${ref}`);
    }
  };
}

function Thumb({item, frame}: {item: DupItem; frame?: string | null}) {
  let label = item.title || item.name || item.resource;
  let src = item.kind === 'image' ? `/api/resources/${item.resource}/file` : item.kind === 'video' && frame ? frame : null;
  return (
    <a href={`/resource/${item.resource}`} onClick={open(item.resource)} title={item.path || label}
      style={{display: 'block', width: 150, textDecoration: 'none', color: 'inherit'}}>
      {src
        ? <img src={src} alt={label} loading="lazy" style={{width: 150, height: 110, objectFit: 'cover', borderRadius: 6, display: 'block'}} />
        : <div style={{width: 150, height: 110, borderRadius: 6, background: 'var(--fu-wash, #eee)', display: 'grid', placeItems: 'center', fontSize: 12}}>{item.kind || 'file'}</div>}
      <span style={{fontSize: 12, display: 'block', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap'}}>{label}</span>
      <span className="fu-muted" style={{fontSize: 11, display: 'block'}}>
        {[item.size != null ? size(item.size) : '', item.dated ? date(item.dated) : ''].filter(Boolean).join(' · ')}
      </span>
    </a>
  );
}

export function LibraryDuplicates() {
  let [kind, setKind] = useState('all');
  let [busy, setBusy] = useState(false);
  let [doing, setDoing] = useState('');
  let [result, setResult] = useState<DupResult | null>(null);
  let [gone, setGone] = useState<Set<number>>(new Set());
  // the last look shows at once; a new one is a button press away
  useEffect(() => {
    let live = true;
    lastDuplicates(kind === 'all' ? '' : kind).then(r => {
      if (live && !busy) {
        setResult(r);
        setGone(new Set());
      }
    }).catch(() => {});
    return () => {
      live = false;
    };
  }, [kind]);  // eslint-disable-line react-hooks/exhaustive-deps
  let look = async () => {
    setBusy(true);
    setDoing('Starting');
    try {
      setResult(await findDuplicates(kind === 'all' ? '' : kind, setDoing));
      setGone(new Set());
    } catch (e) {
      ToastQueue.negative(`Couldn’t look: ${(e as Error)?.message || String(e)}`);
    } finally {
      setBusy(false);
      setDoing('');
    }
  };
  let distinct = async (i: number, g: DupGroup, undo = false) => {
    let items = g.items.map(x => x.resource);
    try {
      await post('/api/library/duplicates/distinct', {items, undo});
      setGone(s => {
        let n = new Set(s);
        undo ? n.delete(i) : n.add(i);
        return n;
      });
      if (!undo) {
        ToastQueue.info('Marked as not duplicates.', {timeout: 5000, actionLabel: 'Undo', onAction: () => void distinct(i, g, true)});
      }
    } catch (e) {
      ToastQueue.negative(`Couldn’t save that: ${(e as Error)?.message || String(e)}`);
    }
  };
  let shown = (result?.groups || []).map((g, i) => [g, i] as const).filter(([, i]) => !gone.has(i));
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
        <Picker label="Kind" size="S" value={kind} onChange={k => setKind(String(k))} styles={style({width: 160})}>
          <PickerItem id="all">Everything</PickerItem>
          <PickerItem id="image">Pictures</PickerItem>
          <PickerItem id="video">Videos</PickerItem>
          <PickerItem id="audio">Recordings</PickerItem>
          <PickerItem id="document">Documents</PickerItem>
        </Picker>
        <Button variant="accent" onPress={look} isPending={busy}><Text>Find duplicates</Text></Button>
      </div>
      {busy && doing && <p className="fu-muted">{doing}…</p>}
      {result && <p className="fu-muted">{dupSummary(result)}{result.at ? ` Looked ${ago(result.at)}${result.seconds != null ? ` (took ${Math.round(result.seconds)} s)` : ''}; Find duplicates looks again.` : ''} Pictures and videos are compared once Look at my pictures and Look at my videos have run over them.</p>}
      {shown.map(([g, i]) => (
        <div key={i} className="fu-card" style={{padding: 12, borderRadius: 8, border: '1px solid var(--fu-line, #ddd)'}}>
          <div className={style({display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap'})}>
            <strong>{HOW[g.how] || g.how}
              <span className="fu-muted" style={{fontWeight: 400}}>
                {dupDetail(g)}
                {g.spare_bytes ? ` · ${size(g.spare_bytes)} in the extra copies` : ''}
              </span>
            </strong>
            <ActionButton size="S" onPress={() => distinct(i, g)}><Text>{g.how === 'similar video' ? 'Not alike' : 'Not duplicates'}</Text></ActionButton>
          </div>
          <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', marginTop: 8})}>
            {g.items.map((it, n) => <Thumb key={it.resource} item={it} frame={n === 0 ? g.frame : null} />)}
          </div>
        </div>
      ))}
    </div>
  );
}
