// "Like this" on a picture's or a video's page (ADR-078): pictures and video moments that look like it (CLIP,
// GET /api/pictures/similar), its near-copies (perceptual hash, by=copies), and what was taken near it in time or place
// (GET /api/pictures/nearby; for a keyframe also the frames around it). Sorted closest first, or by date or name.
import {useState} from 'react';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useApi, qs} from '../api';
import {clock, date} from '../format';
import {navigate} from '../router';
import {Pills} from '../ui/fusion';

export interface LikeHit {
  resource: string;
  key?: string;
  title?: string | null;
  name?: string | null;
  kind?: string | null;
  t?: number | null;
  image?: string | null;
  similarity?: number;
  bits?: number;
  dated?: number | null;
  seconds_apart?: number | null;
  km_apart?: number | null;
}

type By = 'looks' | 'copies' | 'nearby';

/** How a hit is described under its picture. */
function note(h: LikeHit, by: By): string {
  if (by === 'nearby') {
    let parts = [];
    if (h.seconds_apart != null) {
      let s = h.seconds_apart;
      parts.push(s < 90 ? `${Math.round(s)} s apart` : s < 5400 ? `${Math.round(s / 60)} min apart` : `${Math.round(s / 3600)} h apart`);
    }
    if (h.km_apart != null) {
      parts.push(h.km_apart < 1 ? `${Math.round(h.km_apart * 1000)} m away` : `${h.km_apart} km away`);
    }
    return parts.join(' · ');
  }
  if (by === 'copies' && h.bits != null) {
    return h.bits === 0 ? 'The same picture' : `${h.bits} of 64 bits apart`;
  }
  return h.similarity != null ? `${Math.round(h.similarity * 100)}% alike` : '';
}

export function Thumbs({hits, by}: {hits: LikeHit[]; by: By}) {
  return (
    <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
      {hits.map(h => {
        let label = h.title || h.name || h.resource;
        let at = h.t != null ? ` at ${clock(h.t)}` : '';
        let href = `/resource/${h.resource}`;
        return (
          <a key={`${h.resource}/${h.key || ''}`} href={href} title={`${label}${at}${h.dated ? ` · ${date(h.dated)}` : ''}`}
            onClick={e => {
              if (!e.metaKey && !e.ctrlKey) {
                e.preventDefault();
                navigate(href);
              }
            }}
            style={{display: 'block', width: 132, textDecoration: 'none', color: 'inherit'}}>
            <img src={h.image || `/api/resources/${h.resource}/file`} alt={`${label}${at}`} loading="lazy"
              style={{width: 132, height: 132, objectFit: 'cover', borderRadius: 6, display: 'block'}} />
            <span className="fu-muted" style={{fontSize: 11, display: 'block', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap'}}>
              {`${h.kind === 'video' ? `Video${at} · ` : ''}${note(h, by)}`}
            </span>
          </a>
        );
      })}
    </div>
  );
}

export function LikeThis({resource, frame}: {resource: string; frame?: string}) {
  let [by, setBy] = useState<By>('looks');
  let [sort, setSort] = useState('closest');
  let key = frame || undefined;
  let url = by === 'nearby'
    ? `/api/pictures/nearby${qs({resource, key})}`
    : `/api/pictures/similar${qs({resource, key, by, limit: 24, sort: sort === 'closest' ? undefined : sort})}`;
  let res = useApi<{pictures: LikeHit[]; frames?: LikeHit[]}>(url);
  let hits = res.data?.pictures || [];
  let frames = (res.data?.frames || []).map(f => ({...f, resource, kind: 'video'}));
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
        <Pills label="Find" value={by} onChange={v => setBy(v as By)}
          options={[['looks', 'Looks like it'], ['copies', 'Near-copies'], ['nearby', 'Taken nearby']]} />
        {by !== 'nearby' && (
          <Picker label="Sort" size="S" value={sort} onChange={k => setSort(String(k))} styles={style({width: 160})}>
            <PickerItem id="closest">Closest first</PickerItem>
            <PickerItem id="date">Oldest first</PickerItem>
            <PickerItem id="name">By name</PickerItem>
          </Picker>
        )}
      </div>
      {res.error && <p className="fu-muted">{res.error.message || String(res.error)}</p>}
      {!res.error && res.data && !hits.length && !frames.length && (
        <p className="fu-muted">{by === 'nearby' ? 'Nothing else was taken near it in time or place.' : by === 'copies' ? 'No near-copies.' : 'Nothing like it yet.'}</p>
      )}
      {hits.length > 0 && <Thumbs hits={hits} by={by} />}
      {by === 'nearby' && frames.length > 0 && (
        <>
          <h3 className="fu-h3">Frames around it</h3>
          <Thumbs hits={frames} by="nearby" />
        </>
      )}
    </div>
  );
}
