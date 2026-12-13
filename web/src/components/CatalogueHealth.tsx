// System › Catalogue: is the catalogue sound? The file read through, each search index checked against what it
// indexes, whether its folder is a safe place for it; the search indexes rebuilt here (nothing is lost, Fusion keeps
// running); for a damaged file, how to salvage it (fusion stopped). Fusion also mends a damaged index by itself the
// first time a request meets "database disk image is malformed".
import {useState} from 'react';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get, post} from '../api';
import {ago, size} from '../format';
import {useJob} from '../jobs';
import {JobProgress} from './bits';
import {Btn, Chip} from '../ui/fusion';

interface Health {
  db: string; bytes: number; ok: boolean; file: 'ok' | string[]; indexes: Record<string, string>; place: string | null; only_indexes?: boolean;
  checked: number; side?: {what: string; path: string; ok: boolean; problem: string | null}[]; last_heal?: {at: number; rebuilt?: Record<string, string>; after?: {ok: boolean}; error?: string} | null;
}
const NAMES: Record<string, string> = {segments_fts: 'The transcripts’ search index', extra_fts: 'The search index of details and notes'};

export function CatalogueHealth() {
  let [h, setH] = useState<Health | null>(null);
  let [busy, setBusy] = useState<string | null>(null);
  let job = useJob(() => look(false));
  let look = async (thorough: boolean) => {
    setBusy(thorough ? 'thorough' : 'quick');
    try {
      setH(await get<Health>(`/api/catalogue/check${thorough ? '?thorough=1' : ''}`));
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(null);
    }
  };
  let damagedFile = h && h.file !== 'ok' && !h.only_indexes;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'center'})}>
        <Btn onPress={() => look(false)} disabled={!!busy}>{busy === 'quick' ? 'Checking…' : 'Check it'}</Btn>
        <Btn quiet onPress={() => look(true)} disabled={!!busy} title="Every page and every index read through: slower">
          {busy === 'thorough' ? 'Checking every page…' : 'Check thoroughly'}
        </Btn>
        <Btn onPress={() => job.start(() => post('/api/catalogue/repair'))} disabled={job.running}
          title="Built again from the transcripts, details and notes: nothing is lost, and Fusion keeps running">Rebuild the search indexes</Btn>
        {h && <span className="fu-muted">{`${h.db} · ${size(h.bytes)} · checked ${ago(h.checked)}`}</span>}
      </div>
      <JobProgress job={job} title="Rebuilding the search indexes" />
      {h && (
        <div className="fu-card fu-pad">
          <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center'})}>
            {h.ok ? <Chip tone="positive">✓ Sound</Chip> : <Chip tone="negative">Damaged</Chip>}
            <span>{h.file === 'ok' ? 'The file reads through.' : h.only_indexes ? 'The file is fine; a search index isn’t.' : 'The file itself is damaged.'}</span>
          </div>
          {Object.entries(h.indexes).map(([k, v]) => (
            <div key={k} className={style({display: 'flex', gap: 8, alignItems: 'baseline', flexWrap: 'wrap'})}>
              <b>{NAMES[k] || k}:</b> <span className={v === 'ok' ? 'fu-ok' : ''} style={v === 'ok' ? undefined : {color: 'var(--fu-negative)'}}>{v === 'ok' ? 'sound' : v}</span>
            </div>
          ))}
          {!h.ok && h.only_indexes && (
            <div className="fu-note">Rebuild the search indexes: they’re made again from the transcripts, details and notes, so nothing is lost.</div>
          )}
          {damagedFile && (
            <div className="fu-note">
              <b>To mend the file:</b> stop Fusion, then in a terminal run <code>fusion db repair --salvage</code>. It copies everything still
              readable into a new catalogue that takes this one’s place, and keeps the damaged one beside it
              ({h.db.split('/').pop()}.damaged-…). {Array.isArray(h.file) && <span className="fu-muted">SQLite said: {h.file.slice(0, 3).join('; ')}</span>}
            </div>
          )}
          {(h.side || []).map(sd => (
            <div key={sd.path} className={style({display: 'flex', gap: 8, alignItems: 'baseline', flexWrap: 'wrap'})}>
              <b>{sd.what}:</b>
              {sd.ok ? <span className="fu-ok">sound</span> : <span style={{color: 'var(--fu-negative)'}}>
                {`damaged (${sd.problem}). Stop Fusion, delete ${sd.path} and start it again: Fusion makes it again.`}</span>}
            </div>
          ))}
          {h.place && <div className="fu-note"><b>Move it:</b> {h.place}</div>}
          {h.last_heal && (
            <span className="fu-muted" style={{fontSize: 14}}>
              {h.last_heal.error ? `The last automatic check failed: ${h.last_heal.error}`
                : h.last_heal.rebuilt && Object.keys(h.last_heal.rebuilt).length
                  ? `Fusion rebuilt ${Object.keys(h.last_heal.rebuilt).map(k => NAMES[k] || k).join(' and ').toLowerCase()} by itself ${ago(h.last_heal.at)}.`
                  : `Fusion last checked it by itself ${ago(h.last_heal.at)}.`}
            </span>
          )}
        </div>
      )}
    </div>
  );
}
