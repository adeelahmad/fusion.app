// Two panels of a recording's page: the faces found in it (who, and when: GET /api/files/{id}/people), and the
// datasets that use it, through its own lines or anything that belongs to it, its derivatives (transcript, keyframes,
// subtitles, OCR), its parts and the files flows made from it (GET /api/resources/{id}/datasets).
import {Link} from '@react-spectrum/s2/Link';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useApi} from '../../api';
import {clock, plural} from '../../format';
import type {OnTimeline} from './Wave';

const muted = style({font: 'body-sm', color: 'neutral-subdued', margin: 0});
const card = style({display: 'flex', flexDirection: 'column', gap: 8, padding: 12, borderRadius: 'lg', backgroundColor: 'layer-1'});
const timeButton = style({font: 'detail-sm', color: 'accent', backgroundColor: 'transparent', borderStyle: 'none', padding: 0, cursor: 'pointer', textAlign: 'start'});

type Face = OnTimeline['faces'][number];

/** The faces seen in this recording, by person (named first), each face's picture and the time it was seen. */
export function FacesPanel({fileId, tick, onSeek}: {fileId: number; tick: number; onSeek: (t: number) => void}) {
  let people = useApi<OnTimeline>(`/api/files/${fileId}/people?v=${tick}`);
  let settings = useApi<{settings: {recognize: boolean}}>('/api/faces/settings');
  if (people.loading && !people.data) {
    return <p className={muted}>Looking for faces…</p>;
  }
  if (people.error) {
    return <p className={muted}>The faces couldn't be read: {people.error.message}</p>;
  }
  let faces = people.data?.faces || [];
  if (!faces.length) {
    let off = settings.data && !settings.data.settings.recognize;
    return (
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <p className={muted}>No faces found in this recording{off ? ': face recognition is off' : ' yet'}.</p>
        <p className={muted}>
          {off ? 'Turn it on in ' : 'Faces are looked for in videos’ keyframes while recognition is on. See '}
          <Link href="/faces">Faces</Link>.
        </p>
      </div>
    );
  }
  // by person, then each unnamed group of lookalikes, then faces not in any group
  let groups = new Map<string, {label: string; href: string | null; faces: Face[]; named: boolean}>();
  for (let f of faces) {
    let key = f.person ? `p:${f.person}` : f.group != null ? `g:${f.group}` : `f:${f.id}`;
    let g = groups.get(key);
    if (!g) {
      g = f.person
        ? {label: f.person, href: `/people/${encodeURIComponent(f.person)}`, faces: [], named: true}
        : {label: f.group != null ? `Not named yet (lookalikes ${f.group})` : 'Not named yet', href: '/faces', faces: [], named: false};
      groups.set(key, g);
    }
    g.faces.push(f);
  }
  let list = [...groups.values()].sort((a, b) => Number(b.named) - Number(a.named) || b.faces.length - a.faces.length);
  let named = list.filter(g => g.named).length;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <p className={muted}>{`${plural(faces.length, 'face')}: ${plural(named, 'person', 'people')} named, ${plural(list.length - named, 'lookalike group')} not named yet.`}</p>
      {list.map(g => (
        <section key={g.label} className={card} aria-label={g.label}>
          <div className={style({display: 'flex', gap: 8, alignItems: 'baseline', justifyContent: 'space-between', flexWrap: 'wrap'})}>
            {g.href ? <Link href={g.href}>{g.named ? `${g.label}’s page` : g.label}</Link> : <span>{g.label}</span>}
            <span className={muted}>{`${plural(g.faces.length, 'time')} · first at ${clock(g.faces[0].t)}`}</span>
          </div>
          <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
            {g.faces.slice(0, 24).map(f => (
              <button key={f.id} type="button" className={style({display: 'flex', flexDirection: 'column', gap: 4, alignItems: 'center', backgroundColor: 'transparent', borderStyle: 'none', padding: 0, cursor: 'pointer'})}
                aria-label={`Play from ${clock(f.t)}`} title={`Play from ${clock(f.t)}`} onClick={() => onSeek(f.t)}>
                {f.image
                  ? <img src={f.image} alt="" loading="lazy" width={56} height={56} className={style({borderRadius: 'default', objectFit: 'cover'})} />
                  : <span className={style({width: 56, height: 56, borderRadius: 'default', backgroundColor: 'gray-200'})} />}
                <span className={timeButton}>{clock(f.t)}</span>
              </button>
            ))}
            {g.faces.length > 24 && <span className={muted}>{`and ${g.faces.length - 24} more`}</span>}
          </div>
        </section>
      ))}
    </div>
  );
}

export interface UsedRow {
  row: number;
  kind: string;
  input: string;
  output: string;
  version: number;
  seq: number | null;
  split: string;
  state: string;
  via: {how: 'this' | 'part' | 'made' | 'run'; resource: string | null; recording: number | null; lines: [number, number] | null; t0: number | null; t1: number | null; flow: string | null};
}
export interface UsedDataset {
  id: number;
  slug: string;
  title: string;
  task: string | null;
  href: string;
  rows_total: number;
  versions: {version: number; state: string; rows: number; href: string}[];
  rows: UsedRow[];
}
export interface UsedBy {
  target: string;
  resource: string | null;
  recording: number | null;
  related: {resource: string; how: string; kind: string; name: string}[];
  datasets: UsedDataset[];
}

const STATES: Record<string, string> = {review: 'waiting for you', kept: 'kept', dropped: 'dropped'};

function where(r: UsedRow, related: UsedBy['related']) {
  let v = r.via;
  let name = related.find(x => x.resource === v.resource)?.name || v.resource || '';
  switch (v.how) {
    case 'part':
      return `a part of it (${name})`;
    case 'made':
      return `a file made from it (${name})`;
    case 'run':
      return 'a run over it';
  }
  if (v.lines) {
    return v.lines[0] === v.lines[1] ? `line ${v.lines[0] + 1}` : `lines ${v.lines[0] + 1}–${v.lines[1] + 1}`;
  }
  return 'this recording';
}

/** The datasets that use this recording, each with its versions and the rows made from it, where each came from. */
export function DatasetsPanel({target, tick, onSeek}: {target: string; tick: number; onSeek: (t: number) => void}) {
  let used = useApi<UsedBy>(`/api/resources/${target}/datasets?limit=50&v=${tick}`);
  if (used.loading && !used.data) {
    return <p className={muted}>Looking for datasets…</p>;
  }
  if (used.error) {
    return <p className={muted}>The datasets couldn't be read: {used.error.message}</p>;
  }
  let d = used.data;
  let list = d?.datasets || [];
  let parts = d?.related.filter(r => r.how === 'part').length || 0;
  let made = d?.related.filter(r => r.how === 'made').length || 0;
  let looked = ['its transcript, keyframes and other derivatives', parts ? plural(parts, 'part') : null, made ? plural(made, 'file made from it', 'files made from it') : null]
    .filter(Boolean).join(', ');
  if (!list.length) {
    return (
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <p className={muted}>{`No dataset uses this recording yet (looked at ${looked}).`}</p>
        <p className={muted}>Make one in <Link href="/make-data">Make data</Link>, or see every dataset in <Link href="/datasets">Datasets</Link>.</p>
      </div>
    );
  }
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <p className={muted}>{`${plural(list.length, 'dataset')} use this recording (looked at ${looked}).`}</p>
      {list.map(ds => (
        <section key={ds.id} className={card} aria-label={ds.title}>
          <div className={style({display: 'flex', gap: 8, alignItems: 'baseline', justifyContent: 'space-between', flexWrap: 'wrap'})}>
            <Link href={ds.href}>{ds.title || ds.slug}</Link>
            <span className={muted}>{[ds.task ? ds.task.toUpperCase() : null, plural(ds.rows_total, 'row')].filter(Boolean).join(' · ')}</span>
          </div>
          <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap'})}>
            {ds.versions.map(v => (
              <Link key={v.version} href={v.href} isQuiet>{`Version ${v.version} (${v.state === 'frozen' ? 'frozen' : 'draft'}): ${plural(v.rows, 'row')}`}</Link>
            ))}
          </div>
          <ul className={style({margin: 0, paddingStart: 0, listStyleType: 'none', display: 'flex', flexDirection: 'column', gap: 8})}>
            {ds.rows.map(r => (
              <li key={`${r.version}-${r.row}`} className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
                <span className={style({font: 'body-sm', overflowWrap: 'anywhere'})}>{r.input || r.output || `(${r.kind})`}</span>
                <span className={style({display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'baseline', font: 'detail-sm', color: 'neutral-subdued'})}>
                  <span>{`Row ${r.seq ?? r.row} of version ${r.version} · ${r.split} · ${STATES[r.state] || r.state} · from ${where(r, d!.related)}`}</span>
                  {r.via.t0 != null && r.via.how === 'this' && (
                    <button type="button" className={timeButton} onClick={() => onSeek(r.via.t0!)}>{`Play ${clock(r.via.t0)}`}</button>
                  )}
                  {r.via.resource && r.via.how !== 'this' && <Link href={`/resource/${r.via.resource}`} isQuiet>Open it</Link>}
                </span>
              </li>
            ))}
            {ds.rows_total > ds.rows.length && (
              <li><Link href={ds.versions[0]?.href || ds.href}>{`See all ${ds.rows_total} rows`}</Link></li>
            )}
          </ul>
        </section>
      ))}
    </div>
  );
}
