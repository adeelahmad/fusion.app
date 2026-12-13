// A file's analysis view (plan P16): a timeline lane per node that found something in it, a confidence slider that
// dims what falls under it, the boxes nodes drew over each frame (one colour per kind), and each node's facts. A
// node's results show up here from what the core kept, with no code for that node.
import {useMemo, useState} from 'react';
import {useApi} from '../api';
import {clock, plural} from '../format';
import {ErrorNote, Loading} from '../components/Page';
import {Analysis, Frame, Lane, ResultHit, ROLE_COLOUR, kindColour, pct} from './model';
import './resources.css';

export function AnalysisView({target, onSeek}: {target: string; onSeek?: (t: number) => void}) {
  let res = useApi<Analysis>(`/api/resources/${target}/analysis`);
  let [min, setMin] = useState<number | null>(null);
  let [frame, setFrame] = useState<number | null>(null);
  let a = res.data;
  let threshold = min ?? a?.threshold ?? 0.5;
  let span = useMemo(() => {
    if (!a) {
      return 0;
    }
    let most = a.duration || 0;
    for (let l of a.lanes) {
      for (let i of l.items) {
        most = Math.max(most, i.t1 ?? i.t0 ?? 0);
      }
    }
    return most;
  }, [a]);
  if (res.error) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  if (!a) {
    return <Loading />;
  }
  if (!a.lanes.length && !a.facts.length) {
    return <p className="fu-muted">No node has found anything in this yet. Run a flow over it (Flows, or <code>fusion flow run</code>), and what its nodes find shows up here.</p>;
  }
  let shown = (i: ResultHit) => i.confidence == null || i.confidence >= threshold;
  let boxed = a.lanes.flatMap(l => l.items).filter(i => i.box && i.parent_id != null);
  let current: Frame | undefined = a.frames.find(f => f.id === frame) || a.frames[0];
  return (
    <div className="fu-analysis">
      <label className="fu-an-slider">
        <span>{`Confidence at least ${pct(threshold)}`}</span>
        <input type="range" min={0} max={1} step={0.05} value={threshold} onChange={e => setMin(Number(e.target.value))}
          aria-label="Lowest confidence shown" />
        <span className="fu-muted">Results under it are dimmed, not hidden.</span>
      </label>
      {span > 0 && (
        <div className="fu-lanes" role="list" aria-label="What each node found, over time">
          {a.lanes.filter(l => l.items.some(i => i.t0 != null)).map(l => (
            <LaneRow key={l.producer} lane={l} span={span} shown={shown} onSeek={onSeek} />
          ))}
          <div className="fu-lane-axis"><span>0:00</span><span>{clock(span)}</span></div>
        </div>
      )}
      {a.frames.length > 0 && current && (
        <div className="fu-frames">
          {a.frames.length > 1 && (
            <div className="fu-frame-strip" role="tablist" aria-label="Frames">
              {a.frames.map(f => (
                <button key={f.id} type="button" role="tab" aria-selected={f.id === current!.id} onClick={() => setFrame(f.id)}>
                  {f.t0 != null ? clock(f.t0) : f.page != null ? `p. ${f.page}` : `#${f.id}`}
                </button>
              ))}
            </div>
          )}
          <div className="fu-frame">
            {current.url && <img src={current.url} alt={`Frame ${current.t0 != null ? `at ${clock(current.t0)}` : current.id}`} />}
            {boxed.filter(i => i.parent_id === current!.id).map((i, n) => (
              <div key={n} className="fu-box" data-below={!shown(i) || undefined}
                style={{left: `${i.box![0] * 100}%`, top: `${i.box![1] * 100}%`, width: `${i.box![2] * 100}%`, height: `${i.box![3] * 100}%`,
                  borderColor: kindColour(i.kind || '')}}
                title={`${i.label || i.kind} ${pct(i.confidence)} (${i.node})`}>
                <span style={{background: kindColour(i.kind || '')}}>{`${i.label || i.kind}${i.confidence != null ? ` ${pct(i.confidence)}` : ''}`}</span>
              </div>
            ))}
          </div>
        </div>
      )}
      <div className="fu-an-nodes">
        {a.lanes.map(l => (
          <details key={l.producer} className="fu-an-node">
            <summary>
              <i style={{background: ROLE_COLOUR[l.role || ''] || 'var(--fu-fam-any)'}} aria-hidden />
              <b>{l.node}</b>
              <span className="fu-muted">{`${l.role || 'node'} · ${l.kinds.join(', ')} · ${plural(l.count, 'result')}`}</span>
            </summary>
            <ul>
              {l.items.slice(0, 200).map((i, n) => (
                <li key={n} data-below={!shown(i) || undefined}>
                  {i.t0 != null && (onSeek ? <button type="button" onClick={() => onSeek(i.t0!)}>{clock(i.t0)}</button> : <span>{clock(i.t0)}</span>)}
                  {i.page != null && <span>{`p. ${i.page}`}</span>}
                  <span>{i.label || i.kind}</span>
                  {i.confidence != null && <span className="fu-muted">{pct(i.confidence)}</span>}
                </li>
              ))}
              {l.items.length > 200 && <li className="fu-muted">{`and ${l.items.length - 200} more`}</li>}
            </ul>
          </details>
        ))}
        {a.facts.map(f => (
          <details key={f.producer} className="fu-an-node">
            <summary>
              <i style={{background: ROLE_COLOUR[f.role || ''] || 'var(--fu-fam-facts)'}} aria-hidden />
              <b>{f.node}</b>
              <span className="fu-muted">{`facts${f.facts[0]?.confidence != null ? ` · ${pct(f.facts[0].confidence)}` : ''}`}</span>
            </summary>
            <pre>{JSON.stringify(f.facts.map(x => x.data), null, 2)}</pre>
          </details>
        ))}
      </div>
      {a.more && <p className="fu-muted">Only the first 5,000 results are drawn.</p>}
    </div>
  );
}

function LaneRow({lane, span, shown, onSeek}: {lane: Lane; span: number; shown: (i: ResultHit) => boolean; onSeek?: (t: number) => void}) {
  return (
    <div className="fu-lane" role="listitem">
      <span className="fu-lane-name" title={lane.producer}>
        <i style={{background: ROLE_COLOUR[lane.role || ''] || 'var(--fu-fam-any)'}} aria-hidden />{lane.node}
      </span>
      <div className="fu-lane-track">
        {lane.items.filter(i => i.t0 != null).map((i, n) => {
          let left = (i.t0! / span) * 100;
          let width = Math.max(0.4, (((i.t1 ?? i.t0!) - i.t0!) / span) * 100);
          return (
            <button key={n} type="button" className="fu-lane-mark" data-below={!shown(i) || undefined}
              style={{left: `${left}%`, width: `${width}%`, background: kindColour(i.kind || '')}}
              title={`${clock(i.t0!)} ${i.label || i.kind}${i.confidence != null ? ` ${pct(i.confidence)}` : ''}`}
              aria-label={`${i.label || i.kind} at ${clock(i.t0!)}`}
              onClick={() => onSeek?.(i.t0!)} />
          );
        })}
      </div>
    </div>
  );
}
