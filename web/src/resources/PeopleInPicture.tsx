// Tagging people by their faces (ADR-066), as voices are: each face found in a picture, with the person it belongs
// to. Type a name and press Enter to tag it (the person record is the voice side's, one per name); "Not them" takes a
// name off and keeps that face from being matched to them again. Faces are found only once recognition is turned on
// (Faces page), and stay on this computer.
import {useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, useApi} from '../api';
import {navigate} from '../router';
import {ErrorNote, Loading} from '../components/Page';

/** A picture a person was tagged in by its own metadata (ADR-069). */
interface TaggedPicture {
  resource: string;
  title?: string | null;
  source: string;
}

export interface FacePrint {
  id: number;
  resource: string;
  image: string | null;
  person: string | null;
  how: string | null;
  score: number | null;
  group: number | null;
}

const tile: React.CSSProperties = {display: 'flex', flexDirection: 'column', gap: 6, alignItems: 'center', width: 132};
const img: React.CSSProperties = {width: 112, height: 112, borderRadius: 8, objectFit: 'cover', background: 'var(--fu-fill)'};

function FaceTile({p, onChanged, linkTo}: {p: FacePrint; onChanged: () => void; linkTo: 'person' | 'picture'}) {
  let [name, setName] = useState('');
  let act = async (path: string, body: unknown, said: string) => {
    try {
      await post(path, body);
      ToastQueue.positive(said, {timeout: 4000});
      setName('');
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let open = linkTo === 'picture' ? `/resource/${p.resource}` : p.person ? `/people/${encodeURIComponent(p.person)}` : null;
  return (
    <div style={tile}>
      {p.image ? <img src={p.image} alt={p.person || 'a face'} style={{...img, cursor: open ? 'pointer' : undefined}}
        onClick={() => open && navigate(open)} loading="lazy" /> : <div style={img} />}
      {p.person ? (
        <>
          <span className="fu-tag" title={p.how === 'named' ? 'Named by you' : p.score != null ? `Recognised, ${Math.round(p.score * 100)}% alike` : undefined}>
            {p.person}{p.how !== 'named' ? ' ?' : ''}
          </span>
          <button type="button" className="fu-muted" style={{border: 0, background: 'none', cursor: 'pointer', font: 'inherit', fontSize: 12}}
            onClick={() => act('/api/faces/unname', {prints: [p.id]}, `Not ${p.person}: never matched to them again`)}>
            Not {p.person}
          </button>
        </>
      ) : (
        <form onSubmit={e => {
          e.preventDefault();
          if (name.trim()) {
            act('/api/faces/name', {prints: [p.id], name: name.trim()}, `Tagged ${name.trim()}`);
          }
        }}>
          <input aria-label="Who is this?" placeholder="Who is this?" value={name} onChange={e => setName(e.target.value)}
            style={{font: 'inherit', fontSize: 13, padding: '2px 6px', width: 120}} />
        </form>
      )}
    </div>
  );
}

/** The faces in one picture (resource=x..), or one person's faces (person=...). */
export function FacesOf({resource, person}: {resource?: string; person?: string}) {
  let q = resource ? `resource=${encodeURIComponent(resource)}` : `person=${encodeURIComponent(person || '')}`;
  let res = useApi<{prints: FacePrint[]; tagged?: TaggedPicture[]}>(`/api/faces/prints?${q}&limit=200`);
  if (res.error) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  if (!res.data) {
    return <Loading />;
  }
  let prints = res.data.prints;
  let tagged = (res.data.tagged || []).filter(t => !prints.some(p => p.resource === t.resource));
  let taggedList = tagged.length ? (
    <div style={{marginTop: 16}}>
      <p className="fu-muted">Tagged in {tagged.length === 1 ? 'this picture' : `these ${tagged.length} pictures`} by their own metadata (an XMP sidecar or Google Takeout):</p>
      <ul>
        {tagged.map(t => (
          <li key={`${t.resource}-${t.source}`}>
            <a href={`/resource/${t.resource}`} onClick={e => {
              e.preventDefault();
              navigate(`/resource/${t.resource}`);
            }}>{t.title || t.resource}</a>
          </li>
        ))}
      </ul>
    </div>
  ) : null;
  if (!prints.length && taggedList) {
    return taggedList;
  }
  if (!prints.length) {
    return (
      <p className="fu-muted">
        {resource ? 'No faces found in it yet. ' : `No faces tagged ${person} yet. `}
        Faces are found once recognition is on: turn it on on the <a href="/faces" onClick={e => {
          e.preventDefault();
          navigate('/faces');
        }}>Faces</a> page, then run the pictures’ flow.
      </p>
    );
  }
  return (
    <div style={{display: 'flex', flexWrap: 'wrap', gap: 16}}>
      {prints.map(p => <FaceTile key={p.id} p={p} onChanged={res.reload} linkTo={resource ? 'person' : 'picture'} />)}
      {taggedList && <div style={{flexBasis: '100%'}}>{taggedList}</div>}
    </div>
  );
}
