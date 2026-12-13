// A run's timeline (ADR-079 part 2): every try of every step for one file, or the whole run's latest, as bars on one
// time axis from trigger to completion: waiting before it started (hatched), the try itself (coloured by how it
// ended), and its log lines underneath. Agents read the same at GET /api/flows/runs/{run}/trace.

import {useMemo, useState} from 'react';
import {useApi} from '../api';
import {dateTime, duration} from '../format';
import {ErrorNote, Loading} from '../components/Page';

export interface Span {
  item: number;
  resource: number;
  node: string;
  step: string;
  attempt: number;
  queued: number | null;
  started: number | null;
  ended: number;
  state: string;
  kind: string | null;
  error: string | null;
}

export interface LogLine {
  at: number;
  item: number | null;
  resource: number | null;
  node: string | null;
  level: string;
  msg: string;
  fields: unknown;
}

const TONE: Record<string, string> = {
  done: 'var(--fu-good)', cached: 'var(--fu-good)', failed: 'var(--fu-bad)', cancelled: 'var(--fu-ink-3, gray)',
  retry: 'var(--fu-warn)', waiting: 'var(--fu-warn)', blocked: 'var(--fu-warn)', skipped: 'var(--fu-ink-3, gray)',
  paused: 'var(--fu-ink-3, gray)',
};

const WORDS: Record<string, string> = {
  done: 'done', cached: 'already done (memo)', failed: 'failed', cancelled: 'cancelled', retry: 'to try again',
  waiting: 'waiting', blocked: 'blocked', skipped: 'skipped', paused: 'stopped for a pause, to start again',
};

export function Timeline({run, resource, tick}: {run: string; resource?: number | null; tick?: number}) {
  let q = resource != null ? `?resource=${resource}` : '';
  let t = useApi<{spans: Span[]; logs: LogLine[]}>(`/api/flows/runs/${encodeURIComponent(run)}/trace${q}${q ? '&' : '?'}tick=${tick ?? 0}`);
  let [hover, setHover] = useState<number | null>(null);
  let spans = t.data?.spans || [];
  let {t0, t1, rows} = useMemo(() => {
    let starts = spans.map(s => s.queued ?? s.started ?? s.ended);
    let t0 = Math.min(...starts, Infinity);
    let t1 = Math.max(...spans.map(s => s.ended), -Infinity);
    let rows = [...new Set(spans.map(s => `${s.resource}/${s.node}`))];
    return {t0, t1, rows};
  }, [spans]);
  if (t.error) {
    return <ErrorNote error={t.error} onRetry={t.reload} />;
  }
  if (!t.data) {
    return <Loading />;
  }
  if (!spans.length) {
    return <p className="fu-sub">No tries recorded yet (runs from before this version have none).</p>;
  }
  let W = 720, label = 170, rowH = 20, span = Math.max(0.001, t1 - t0);
  let x = (v: number) => label + ((W - label - 8) * (v - t0)) / span;
  let H = rows.length * rowH + 22;
  let h = hover != null ? spans[hover] : null;
  return (
    <div className="fu-timeline">
      <p className="fu-sub">
        {`${dateTime(t0)} → ${duration(span)} later. ${rows.length} step${rows.length > 1 ? 's' : ''}, ${spans.length} tr${spans.length > 1 ? 'ies' : 'y'}. Hatched: waiting before it started.`}
      </p>
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label="Each try of each step on a time line" onMouseLeave={() => setHover(null)}>
        <defs>
          <pattern id="fu-wait" width="6" height="6" patternUnits="userSpaceOnUse" patternTransform="rotate(45)">
            <line x1="0" y1="0" x2="0" y2="6" stroke="var(--fu-line)" strokeWidth="2" />
          </pattern>
        </defs>
        {rows.map((r, i) => (
          <text key={r} x={0} y={i * rowH + 14} fontSize={11} fill="currentColor">{resource != null ? r.split('/')[1] : `x${r.replace('/', ' › ')}`}</text>
        ))}
        {spans.map((s, i) => {
          let row = rows.indexOf(`${s.resource}/${s.node}`);
          let y = row * rowH + 3;
          let a = s.started ?? s.ended;
          return (
            <g key={`${s.item}-${s.attempt}-${i}`} onMouseEnter={() => setHover(i)}>
              {s.queued != null && a > s.queued && <rect x={x(s.queued)} y={y + 4} width={Math.max(1, x(a) - x(s.queued))} height={rowH - 14} fill="url(#fu-wait)" />}
              <rect x={x(a)} y={y} width={Math.max(2, x(s.ended) - x(a))} height={rowH - 6} rx={3}
                fill={TONE[s.state] || 'var(--fu-accent)'} opacity={hover == null || hover === i ? 1 : 0.6} />
            </g>
          );
        })}
        <line x1={label} x2={W - 8} y1={H - 16} y2={H - 16} stroke="var(--fu-line)" />
        <text x={label} y={H - 3} fontSize={10} fill="currentColor">0 s</text>
        <text x={W - 8} y={H - 3} fontSize={10} textAnchor="end" fill="currentColor">{duration(span)}</text>
      </svg>
      <div className="fu-sub" aria-live="polite">
        {h ? `x${h.resource} › ${h.node} (${h.step}), try ${h.attempt}: ${WORDS[h.state] || h.state}` +
          `${h.started != null ? `, took ${duration(h.ended - h.started)}` : ''}` +
          `${h.queued != null && h.started != null ? `, waited ${duration(h.started - h.queued)} first` : ''}` +
          `${h.error ? ` · ${h.error}` : ''}` : 'Point at a bar for its try.'}
      </div>
      {t.data.logs.length > 0 && (
        <details>
          <summary>{`Log (${t.data.logs.length} lines)`}</summary>
          <table className="fu-table">
            <thead><tr><th>When</th><th>Step</th><th>Level</th><th>Message</th><th>Fields</th></tr></thead>
            <tbody>
              {t.data.logs.map((l, i) => (
                <tr key={i}>
                  <td>{dateTime(l.at)}</td><td>{l.node ? `x${l.resource} › ${l.node}` : ''}</td>
                  <td data-tone={l.level === 'error' ? 'bad' : l.level === 'warn' ? 'warn' : undefined}>{l.level}</td>
                  <td>{l.msg}</td><td className="fu-mono fu-clip">{l.fields == null ? '' : JSON.stringify(l.fields)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </details>
      )}
    </div>
  );
}
