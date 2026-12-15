// The people graph's rank and clusters (GET /api/graph/people): who is most central among the people you
// record, and who is together (recordings, pictures, emails, documents) more than with the rest. Shown on the People page and each person's page.
import {useState} from 'react';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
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

interface PeoplePath {
  from: string;
  to: string;
  steps: number;
  path: {name: string; together: number}[];
}

/** "How do I know them?": pick another person to see the chain of people between them, with how often each pair
 * is together. */
export function HowKnown({name}: {name: string}) {
  let graph = usePeopleGraph();
  let [to, setTo] = useState<string | null>(null);
  let res = useApi<PeoplePath>(to ? `/api/graph/people?name=${encodeURIComponent(name)}&to=${encodeURIComponent(to)}` : null);
  let others = (graph.data?.people || []).filter(p => p.name !== name && p.links > 0).map(p => p.name).sort();
  if (!others.length || !graph.byName.get(name)?.links) {
    return null;
  }
  let open = (who: string) => (e: React.MouseEvent) => {
    e.preventDefault();
    navigate(`/people/${encodeURIComponent(who)}`);
  };
  let times = (n: number) => `${n} ${n === 1 ? 'time' : 'times'} together`;
  let p = res.data;
  return (
    <div className={style({font: 'ui-sm', display: 'flex', flexDirection: 'column', gap: 4})}>
      <ComboBox label="How do they know…" size="S" styles={style({width: 260})} selectedKey={to}
        onSelectionChange={k => setTo(k == null ? null : String(k))}>
        {others.map(o => <ComboBoxItem key={o} id={o}>{o}</ComboBoxItem>)}
      </ComboBox>
      {to && p && p.to === to && (p.path.length ? (
        <span>
          {p.path.map((step, k) => (
            <span key={step.name}>
              {k > 0 && ` — ${times(p.path[k - 1].together)} — `}
              <a href={`/people/${encodeURIComponent(step.name)}`} onClick={open(step.name)}>{step.name}</a>
            </span>
          ))}
          {p.steps > 1 && ` (${p.steps} steps)`}
        </span>
      ) : <span>Nothing links {name} and {to} yet: no chain of shared recordings, pictures, emails or documents.</span>)}
    </div>
  );
}
