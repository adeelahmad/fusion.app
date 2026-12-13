// A thing's profile written by AI from the lines that mention it (every statement citing its line), and the claims
// the recordings make about it. Used by the topic, person and graph node pages (ThingPage).
import {useMemo} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Badge} from '@react-spectrum/s2/Badge';
import {Button} from '@react-spectrum/s2/Button';
import {Link} from '@react-spectrum/s2/Link';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, useApi} from '../api';
import {date as fmtDate, plural, stamp} from '../format';
import {useJob} from '../jobs';
import {navigate} from '../router';
import {JobProgress} from '../components/bits';
import {Markdown} from '../components/Markdown';

export interface Profile {text: string; sources: {n: number; media_id: number; title: string; dated: number | null; idx: number; t: number | null; who: string | null; text: string}[]; model: string; written: number; dropped_citations: number}

export function readProfile(e: Record<string, any> | undefined): Profile | null {
  try {
    return e?.profile ? JSON.parse(e.profile) : null;
  } catch {
    return null;
  }
}

export function ProfileSection({eid, profile, onDone}: {eid: number; profile: Profile | null; onDone: () => void}) {
  let status = useApi<{ai: boolean}>('/api/graph/status');
  let job = useJob(() => onDone());
  // [n] -> a small numbered link to that moment of the recording (the list of sources below says which line)
  let text = useMemo(() => {
    if (!profile) {
      return '';
    }
    let by = new Map(profile.sources.map(s => [s.n, s]));
    let sup = (n: number) => String(n).split('').map(d => '⁰¹²³⁴⁵⁶⁷⁸⁹'[Number(d)]).join('');
    return profile.text.replace(/(\[\d+\])+/g, run => run.match(/\d+/g)!.map(n => {
      let s = by.get(Number(n));
      return s ? `[${sup(Number(n))}](/file/${s.media_id}${s.t != null ? `?t=${Math.floor(s.t)}` : ''})` : '';
    }).join('\u2009'));
  }, [profile]);
  return (
    <section className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
        <h2 className={style({font: 'title', margin: 0, flexGrow: 1})}>Summary</h2>
        {profile && <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{`written ${fmtDate(profile.written)}${profile.model ? ` by ${profile.model}` : ''}`}</span>}
        <Button size="S" variant="secondary" isDisabled={!status.data?.ai} isPending={job.running}
          onPress={() => job.start(() => post(`/api/graph/entities/${eid}/profile`))}>{profile ? 'Write it again' : 'Write a summary with AI'}</Button>
      </div>
      {!status.data?.ai && !profile && <p className={style({font: 'body-sm', color: 'neutral-subdued', margin: 0})}>Writing a summary needs AI: Settings › AI.</p>}
      <JobProgress job={job} title="Writing a summary" />
      {profile && (
        <>
          <Markdown text={text} />
          {profile.sources.length > 0 && (
            <ol className={style({margin: 0, paddingStart: 20, display: 'flex', flexDirection: 'column', gap: 4, font: 'body-xs'})}>
              {profile.sources.map(src => (
                <li key={src.n} value={src.n}>
                  {src.who ? <b>{src.who}: </b> : null}{src.text}{' '}
                  <Link href={`/file/${src.media_id}?t=${Math.floor(src.t || 0)}`} isQuiet>{`${src.title}${src.t != null ? ` · ${stamp(src.t)}` : ''}`}</Link>
                </li>
              ))}
            </ol>
          )}
          {profile.dropped_citations > 0 && (
            <p className={style({font: 'ui-xs', color: 'neutral-subdued', margin: 0})}>{`${plural(profile.dropped_citations, 'citation')} pointing at no line taken out.`}</p>
          )}
        </>
      )}
    </section>
  );
}

interface ClaimRow {id: number; media_id: number; t: number | null; claim: string; status: string; type: string | null; quote: string; said_by: string | null; title: string; dated: number | null}

export function ClaimsAbout({eid}: {eid: number}) {
  let res = useApi<{claims: ClaimRow[]; total: number}>(`/api/graph/claims?entity=${eid}&per=50`);
  if (!res.data?.total) {
    return null;
  }
  return (
    <section className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <h2 className={style({font: 'title', margin: 0})}>{`Claims about it (${res.data.total})`}</h2>
      {res.data.claims.map(c => (
        <div key={c.id} className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'body-sm'})}>
          <span className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
            <Badge size="S" variant={c.status === 'true' ? 'positive' : c.status === 'false' ? 'negative' : 'notice'}>
              {c.status === 'true' ? 'Stated' : c.status === 'false' ? 'Denied' : 'Uncertain'}
            </Badge>
            <b>{c.claim}</b>
          </span>
          <span>
            {c.said_by ? `${c.said_by}: ` : ''}<i>“{c.quote}”</i>{' '}
            <Link href={`/file/${c.media_id}?t=${Math.floor(c.t || 0)}`} isQuiet>{c.title}</Link>
            {c.dated ? <span className={style({color: 'neutral-subdued'})}>{` · ${fmtDate(c.dated)}`}</span> : null}
          </span>
        </div>
      ))}
      <ActionButton size="S" isQuiet onPress={() => navigate('/graph?tab=claims')}><Text>All claims</Text></ActionButton>
    </section>
  );
}

