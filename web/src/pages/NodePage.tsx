// One person or thing of the graph on a page of its own: every place it's said, stepped through one at a time in its
// place in the conversation (the words that name it marked, ← and → to move, a click to hear it); a profile written by
// AI from those lines, every statement citing the line it comes from; the claims about it; and beside them all of
// the node panel (its names, connections, DBpedia, your notes, rename, merge, connect, remove).
import {useEffect, useMemo, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Link} from '@react-spectrum/s2/Link';
import {ProgressCircle} from '@react-spectrum/s2/ProgressCircle';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import ChevronLeft from '@react-spectrum/s2/icons/ChevronLeft';
import ChevronRight from '@react-spectrum/s2/icons/ChevronRight';
import {useApi} from '../api';
import {clock, date as fmtDate, plural} from '../format';
import {navigate} from '../router';
import {Btn, PageHead} from '../ui/fusion';
import {ShapeIcon} from '../components/GraphView';
import {TYPE_ONE} from '../graph/look';
import {NodePanel} from './graph/NodePanel';
import {NotesPage} from '../notes/NotesPage';
import {FieldsPanel} from '../fields/fields';
import {ClaimsAbout, ProfileSection, readProfile} from '../thing/Profile';
import {ThingPage} from '../thing/ThingPage';

interface Item {id: number; idx: number; a: number | null; b: number | null; t: number | null; quote: string; said_by: string | null; origin: string; how: string; line: string | null}
interface Detail {
  entity: Record<string, any>;
  files: {media_id: number; name: string; dated: number | null; items: Item[]}[];
  mentions: number;
  recordings: number;
}
interface Context {media_id: number; title: string; dated: number | null; idx: number; lines: {idx: number; t0: number | null; who: string | null; text: string}[]}

function detailOf(info: any): Detail | null {
  if (!info) {
    return null;
  }
  if (info.kind === 'entity') {
    return info;
  }
  if (info.kind === 'voice' && info.person) {
    return info.person;
  }
  return null;
}

export default function NodePage({nid}: {nid: string}) {
  // a person or thing of the graph gets the three-pane page (ADR-095); a recording or a speaker keeps this one
  if (/^[ev][1-9][0-9]*$/.test(nid)) {
    return (
      <ThingPage nid={nid} crumbs={<><a href="/graph" onClick={e => {
        e.preventDefault();
        navigate('/graph');
      }}>The graph</a><span aria-hidden="true">›</span></>}
        actions={d => <Btn onPress={() => navigate(`/chats?q=${encodeURIComponent(`Tell me about ${d?.name || 'it'}: who or what it is, what is said about it, and how it connects to others.`)}`)}>Ask about it</Btn>} />
    );
  }
  return <OtherNode nid={nid} />;
}

function OtherNode({nid}: {nid: string}) {
  let res = useApi<any>(`/api/graph/node/${encodeURIComponent(nid)}`);
  let info = res.data;
  let d = detailOf(info);
  let name = info?.kind === 'entity' ? info.entity.name : info?.kind === 'voice' ? info.voice.name : info?.kind === 'recording'
    ? info.recording.title || info.recording.name : info?.label || nid;
  let eid: number | null = d?.entity?.id ?? null;
  let type = info?.kind === 'entity' ? info.entity.type : info?.kind === 'voice' ? 'Person' : info?.kind === 'recording' ? 'Recording' : null;
  return (
    <div className="fu-page" data-width="full">
      <nav aria-label="Where you are" className="fu-crumbs">
        <a href="/graph" onClick={e => {
          e.preventDefault();
          navigate('/graph');
        }}>The graph</a>
        <span aria-hidden="true">›</span>
        <span aria-current="page">{name}</span>
      </nav>
      <PageHead title={<span className={style({display: 'inline-flex', alignItems: 'center', gap: 12, flexWrap: 'wrap'})}>
        {name}{type && <span className="fu-chip"><ShapeIcon type={type} size={16} />{`Type: ${TYPE_ONE[type] || type}`}</span>}
      </span>}
        sub={d ? `${plural(d.mentions, 'mention')} in ${plural(d.recordings, 'recording')}` : undefined}
        actions={info ? (
          <>
            {info.kind === 'voice' && <Btn onPress={() => navigate(`/people/${encodeURIComponent(info.voice.name)}`)}>{`${info.voice.name}’s page`}</Btn>}
            <Btn onPress={() => navigate(`/chats?q=${encodeURIComponent(`Tell me about ${name}: who or what it is, what is said about it, and how it connects to others.`)}`)}>Ask about it</Btn>
          </>
        ) : undefined} />
      {res.error && <p className={style({font: 'body', color: 'negative'})}>{res.error.message}</p>}
      {!info && !res.error && <ProgressCircle aria-label="Loading" isIndeterminate />}
      {info && (
        <div className={style({display: 'grid', gridTemplateColumns: {default: ['minmax(0, 1fr)'], lg: ['minmax(0, 1fr)', '420px']}, gap: 20, alignItems: 'start'})}>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 20, minWidth: 0})}>
            {d && d.files.length > 0 && <div className="fu-card fu-pad"><Sources d={d} /></div>}
            {eid && <div className="fu-card fu-pad"><ProfileSection eid={eid} profile={readProfile(d?.entity)} onDone={res.reload} /></div>}
            {eid && <div className="fu-card fu-pad"><ClaimsAbout eid={eid} /></div>}
            {!d && <div className="fu-card fu-pad"><p className="fu-muted" style={{margin: 0}}>Nothing is said about it in the recordings yet.</p></div>}
            {/^[evm][1-9][0-9]*$/.test(nid) && (
              <div className="fu-card fu-pad">
                <h2 className="fu-h2">Page</h2>
                <NotesPage target={nid} title={name} height={520} />
              </div>
            )}
          </div>
          <aside className={style({display: 'flex', flexDirection: 'column', gap: 20, minWidth: 0})}>
            {(eid || /^v[1-9][0-9]*$/.test(nid)) && (
              <div className="fu-card fu-pad">
                <h2 className="fu-h2">Fields</h2>
                <FieldsPanel target={/^v/.test(nid) ? nid : `e${eid}`} />
              </div>
            )}
            <div className="fu-card fu-pad">
              <NodePanel key={nid} id={nid} onSelect={id => navigate(`/graph/node/${encodeURIComponent(id)}`)} onChanged={res.reload} />
            </div>
          </aside>
        </div>
      )}
    </div>
  );
}

/** Every mention, one at a time, in its place: the lines around it with the words that name it marked. */
function Sources({d}: {d: Detail}) {
  let all = useMemo(() => d.files.flatMap(f => f.items.filter(it => it.idx >= 0).map(it => ({...it, media_id: f.media_id, title: f.name, dated: f.dated}))), [d]);
  let [k, setK] = useState(0);
  let cur = all[Math.min(k, all.length - 1)];
  let ctx = useApi<Context>(cur ? `/api/graph/context?media_id=${cur.media_id}&idx=${cur.idx}&around=3` : null);
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      let t = e.target as HTMLElement;
      if (t.closest('input, textarea, [contenteditable="true"], [role="dialog"]')) {
        return;
      }
      if (e.key === 'ArrowRight') {
        setK(x => Math.min(all.length - 1, x + 1));
      } else if (e.key === 'ArrowLeft') {
        setK(x => Math.max(0, x - 1));
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [all.length]);
  if (!cur) {
    return null;
  }
  let fileStart = all.findIndex(x => x.media_id === cur.media_id);
  let fileCount = all.filter(x => x.media_id === cur.media_id).length;
  return (
    <section className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
        <h2 className={style({font: 'title', margin: 0, flexGrow: 1})}>Where it’s said</h2>
        <ActionButton size="S" isDisabled={k <= 0} onPress={() => setK(k - 1)} aria-label="The one before"><ChevronLeft /></ActionButton>
        <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>{`${k + 1} of ${all.length}`}</span>
        <ActionButton size="S" isDisabled={k >= all.length - 1} onPress={() => setK(k + 1)} aria-label="The next one"><ChevronRight /></ActionButton>
      </div>
      <div className={style({padding: 16, borderRadius: 'lg', backgroundColor: 'layer-2', display: 'flex', flexDirection: 'column', gap: 8})}>
        <div className={style({display: 'flex', gap: 8, alignItems: 'baseline', flexWrap: 'wrap', font: 'ui-sm'})}>
          <Link href={`/file/${cur.media_id}?t=${Math.floor(cur.t || 0)}`}>{cur.title}</Link>
          <span className={style({color: 'neutral-subdued'})}>
            {cur.dated ? fmtDate(cur.dated) : ''}{cur.t != null ? ` · ${clock(cur.t)}` : ''}
            {fileCount > 1 ? ` · ${k - fileStart + 1} of ${fileCount} here` : ''}
          </span>
        </div>
        {!ctx.data && <ProgressCircle size="S" aria-label="Loading the lines" isIndeterminate />}
        {ctx.data?.lines.map(l => {
          let here = l.idx === cur.idx;
          let a = here && cur.a != null ? cur.a : -1;
          let b = here && cur.b != null ? cur.b : -1;
          return (
            <div key={l.idx} className={style({display: 'flex', gap: 8, font: 'body-sm', color: {default: 'neutral-subdued', isHere: 'neutral'}})({isHere: here})}>
              <span className={style({font: 'ui-xs', color: 'neutral-subdued', width: 48, flexShrink: 0, paddingTop: 2})}>{clock(l.t0 || 0)}</span>
              <span>
                {l.who && <b>{l.who}: </b>}
                {a >= 0 && b > a ? <>{l.text.slice(0, a)}<mark className={mark}>{l.text.slice(a, b)}</mark>{l.text.slice(b)}</> : l.text}
              </span>
            </div>
          );
        })}
      </div>
      <div className={style({display: 'flex', gap: 4, flexWrap: 'wrap'})}>
        {d.files.map(f => {
          let at = all.findIndex(x => x.media_id === f.media_id);
          return at < 0 ? null : (
            <button key={f.media_id} type="button" className={fileChip({isOn: f.media_id === cur.media_id})} onClick={() => setK(at)}>
              {f.name} <span className={style({color: 'neutral-subdued'})}>{f.items.length}</span>
            </button>
          );
        })}
      </div>
      <p className={style({font: 'ui-xs', color: 'neutral-subdued', margin: 0})}>← and → step through them.</p>
    </section>
  );
}

const mark = style({backgroundColor: 'yellow-200', color: 'black', borderRadius: 'sm', paddingX: 2});
const fileChip = style({
  font: 'ui-xs', paddingX: 8, paddingY: 2, borderRadius: 'full', borderWidth: 1, borderStyle: 'solid', cursor: 'pointer',
  borderColor: {default: 'gray-300', isOn: 'blue-800'}, backgroundColor: {default: 'transparent', isOn: 'blue-100'}, color: 'neutral'
});
