// The people graph's rank and clusters (GET /api/graph/people): who is most central among the people you
// record, and who is together (recordings, pictures, emails, documents) more than with the rest. Shown on the People page and each person's page.
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useApi} from '../api';
import {navigate} from '../router';

export interface GraphPerson {
  name: string;
  rank: number;
  place: number;
  of: number;
  links: number;
  together: number;
  cluster: {id: number; name: string; size: number} | null;
}
export interface PeopleGraph {
  people: GraphPerson[];
  clusters: {id: number; name: string; size: number; members: string[]}[];
  islands: number;
  links: number;
}

/** Everyone's rank and cluster, by name. */
export function usePeopleGraph() {
  let res = useApi<PeopleGraph>('/api/graph/people');
  let byName = new Map((res.data?.people || []).map(p => [p.name, p]));
  return {...res, byName};
}

/** "3 of 40", or "Not linked" for someone linked with nobody. */
export function rankText(p: GraphPerson | undefined) {
  if (!p) {
    return '';
  }
  return p.links ? `${p.place} of ${p.of}` : 'Not linked';
}

/** One person's rank and cluster, for the person page. Shows nothing until it loads, or if it can't. */
export function PersonRank({name}: {name: string}) {
  let res = useApi<GraphPerson & {cluster_members: string[]}>(`/api/graph/people?name=${encodeURIComponent(name)}`);
  let p = res.data;
  if (!p) {
    return null;
  }
  if (!p.links) {
    return (
      <p className={style({font: 'ui-sm', margin: 0})}>
        Not linked to anyone yet: they don't share a recording, picture, email or document with another named person.
      </p>
    );
  }
  let open = (who: string) => (e: React.MouseEvent) => {
    e.preventDefault();
    navigate(`/people/${encodeURIComponent(who)}`);
  };
  let others = p.cluster ? p.cluster.size - 1 - p.cluster_members.length : 0;
  return (
    <div className={style({font: 'ui-sm', display: 'flex', flexDirection: 'column', gap: 4})}>
      <span>
        <strong>Rank {p.place} of {p.of}</strong> among your people
        {` · linked with ${p.links} ${p.links === 1 ? 'person' : 'people'}`}
      </span>
      {p.cluster && (
        <span>
          {'Cluster: '}<strong>{p.cluster.name}</strong>
          {p.cluster_members.length > 0 && <>{' · with '}{p.cluster_members.map((m, k) => (
            <span key={m}>{k > 0 && ', '}<a href={`/people/${encodeURIComponent(m)}`} onClick={open(m)}>{m}</a></span>
          ))}{others > 0 && ` and ${others} more`}</>}
        </span>
      )}
    </div>
  );
}
