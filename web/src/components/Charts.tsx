// Small SVG charts in one style: thin marks with rounded data ends, hairline grid, one axis, a legend for
// two or more series, a tooltip on hover and keyboard focus, and a table view for every chart.
import {ReactNode, useEffect, useMemo, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import ViewList from '@react-spectrum/s2/icons/ViewList';
import ChartBarVert from '@react-spectrum/s2/icons/ChartBarVert';
import {usePalette} from '../theme';

const FONT = 'adobe-clean-spectrum-vf, adobe-clean-variable, adobe-clean, system-ui, sans-serif';

function useWidth() {
  let ref = useRef<HTMLDivElement>(null);
  let [width, setWidth] = useState(600);
  useEffect(() => {
    let el = ref.current;
    if (!el) {
      return;
    }
    let ro = new ResizeObserver(e => setWidth(Math.max(240, Math.floor(e[0].contentRect.width))));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, width] as const;
}

function niceMax(v: number) {
  if (v <= 0) {
    return 1;
  }
  let p = Math.pow(10, Math.floor(Math.log10(v)));
  for (let m of [1, 2, 2.5, 5, 10]) {
    if (m * p >= v) {
      return m * p;
    }
  }
  return 10 * p;
}

function tickLabel(v: number) {
  if (Math.abs(v) >= 10000) {
    return Intl.NumberFormat(undefined, {notation: 'compact'}).format(v);
  }
  return Number.isInteger(v) ? v.toLocaleString() : v.toFixed(Math.abs(v) < 1 ? 2 : 1);
}

/** Top-left rounded rect for a column growing up (or down when negative): round at the data end only. */
function columnPath(x: number, y0: number, y1: number, w: number, r = 4) {
  let up = y1 < y0;
  let h = Math.abs(y1 - y0);
  r = Math.min(r, w / 2, h);
  if (up) {
    return `M${x},${y0} V${y1 + r} Q${x},${y1} ${x + r},${y1} H${x + w - r} Q${x + w},${y1} ${x + w},${y1 + r} V${y0} Z`;
  }
  return `M${x},${y0} V${y1 - r} Q${x},${y1} ${x + r},${y1} H${x + w - r} Q${x + w},${y1} ${x + w},${y1 - r} V${y0} Z`;
}

function Frame({children, table, title}: {children: ReactNode; table: ReactNode; title?: string}) {
  let [asTable, setAsTable] = useState(false);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0})}>
      <div className={style({display: 'flex', justifyContent: 'end'})}>
        <ActionButton isQuiet size="S" onPress={() => setAsTable(!asTable)} aria-label={asTable ? `Show ${title || 'the chart'}` : `Show ${title || 'the chart'} as a table`}>
          {asTable ? <ChartBarVert /> : <ViewList />}
          <Text>{asTable ? 'Chart' : 'Table'}</Text>
        </ActionButton>
      </div>
      {asTable ? <div className={style({overflowX: 'auto', maxHeight: 320, overflowY: 'auto'})}>{table}</div> : children}
    </div>
  );
}

const th = style({textAlign: 'start', paddingY: 4, paddingEnd: 16, font: 'ui-sm', color: 'neutral-subdued', position: 'sticky', top: 0, backgroundColor: 'base'});
const td = style({paddingY: 4, paddingEnd: 16, font: 'ui-sm', fontVariantNumeric: 'tabular-nums'});

function Tip({x, y, width, children}: {x: number; y: number; width: number; children: ReactNode}) {
  return (
    <div
      role="status"
      className={style({position: 'absolute', pointerEvents: 'none', backgroundColor: 'elevated', boxShadow: 'elevated', borderRadius: 'default', paddingX: 12, paddingY: 8, font: 'ui-sm', zIndex: 3, whiteSpace: 'nowrap'})}
      style={{left: Math.min(Math.max(0, x + 12), width - 180), top: Math.max(0, y - 10)}}>
      {children}
    </div>
  );
}

export interface ColumnDatum {
  label: string;
  value: number;
  detail?: string;
}

/** One series of columns (by month, by bucket). */
export function Columns({data, height = 200, valueLabel, slot = 0, format = tickLabel}: {
  data: ColumnDatum[];
  height?: number;
  valueLabel: string;
  slot?: number;
  format?: (v: number) => string;
}) {
  let [ref, width] = useWidth();
  let pal = usePalette();
  let [hover, setHover] = useState<number | null>(null);
  let left = 44;
  let bottom = 24;
  let plotW = width - left - 8;
  let plotH = height - bottom - 8;
  let max = niceMax(Math.max(0, ...data.map(d => d.value)));
  let band = data.length ? plotW / data.length : plotW;
  let bw = Math.max(2, Math.min(24, band - 2));
  let every = Math.max(1, Math.ceil((data.length * 64) / plotW));
  let y = (v: number) => 8 + plotH - (v / max) * plotH;
  let ticks = [0, max / 2, max];
  return (
    <Frame title={valueLabel} table={
      <table className={style({borderCollapse: 'collapse'})}>
        <thead><tr><th className={th}></th><th className={th}>{valueLabel}</th></tr></thead>
        <tbody>{data.map(d => <tr key={d.label}><td className={td}>{d.label}</td><td className={td}>{format(d.value)}{d.detail ? ` (${d.detail})` : ''}</td></tr>)}</tbody>
      </table>}>
      <div ref={ref} className={style({position: 'relative', width: 'full'})}>
        <svg width={width} height={height} role="img" aria-label={`${valueLabel}: ${data.length} values`} style={{fontFamily: FONT, overflow: 'visible'}}>
          {ticks.map(t => (
            <g key={t}>
              <line x1={left} x2={width - 8} y1={y(t)} y2={y(t)} stroke={t === 0 ? pal.ink.axis : pal.ink.grid} strokeWidth={1} />
              <text x={left - 8} y={y(t) + 4} textAnchor="end" fontSize={11} fill={pal.ink.secondary}>{format(t)}</text>
            </g>
          ))}
          {data.map((d, i) => {
            let x = left + i * band + (band - bw) / 2;
            return (
              <g key={d.label}
                onPointerEnter={() => setHover(i)}
                onPointerLeave={() => setHover(null)}
                onFocus={() => setHover(i)}
                onBlur={() => setHover(null)}
                tabIndex={0}
                role="img"
                aria-label={`${d.label}: ${format(d.value)} ${valueLabel}`}>
                <rect x={left + i * band} y={8} width={band} height={plotH} fill="transparent" />
                {d.value > 0 && <path d={columnPath(x, y(0), y(d.value), bw)} fill={pal.slot(slot)} opacity={hover === null || hover === i ? 1 : 0.55} />}
                {i % every === 0 && <text x={x + bw / 2} y={height - 6} textAnchor="middle" fontSize={11} fill={pal.ink.secondary}>{d.label}</text>}
              </g>
            );
          })}
        </svg>
        {hover !== null && data[hover] && (
          <Tip x={left + hover * band + band / 2} y={y(data[hover].value)} width={width}>
            <div className={style({font: 'ui', fontWeight: 'bold'})}>{format(data[hover].value)} <span className={style({fontWeight: 'normal', color: 'neutral-subdued'})}>{valueLabel}</span></div>
            <div className={style({color: 'neutral-subdued'})}>{data[hover].label}{data[hover].detail ? ` · ${data[hover].detail}` : ''}</div>
          </Tip>
        )}
      </div>
    </Frame>
  );
}

export interface Series {
  name: string;
  values: number[];
}

/** Several series over the same x (days): 2px lines, a crosshair that snaps to the nearest x, one tooltip for all. */
export function Lines({x, series, height = 220, valueLabel, max: top}: {x: string[]; series: Series[]; height?: number; valueLabel: string; max?: number}) {
  let [ref, width] = useWidth();
  let pal = usePalette();
  let [hover, setHover] = useState<number | null>(null);
  let left = 44;
  let bottom = 24;
  let plotW = width - left - 12;
  let plotH = height - bottom - 8;
  let max = top ?? niceMax(Math.max(0, ...series.flatMap(s => s.values)));
  let px = (i: number) => left + (x.length > 1 ? (i / (x.length - 1)) * plotW : plotW / 2);
  let py = (v: number) => 8 + plotH - (v / max) * plotH;
  let every = Math.max(1, Math.ceil((x.length * 72) / plotW));
  let ticks = [0, max / 2, max];
  return (
    <Frame title={valueLabel} table={
      <table className={style({borderCollapse: 'collapse'})}>
        <thead><tr><th className={th}></th>{series.map(s => <th key={s.name} className={th}>{s.name}</th>)}</tr></thead>
        <tbody>{x.map((d, i) => <tr key={d}><td className={td}>{d}</td>{series.map(s => <td key={s.name} className={td}>{tickLabel(s.values[i] || 0)}</td>)}</tr>)}</tbody>
      </table>}>
      {series.length > 1 && (
        <div className={style({display: 'flex', flexWrap: 'wrap', gap: 16, font: 'ui-sm'})} aria-hidden>
          {series.map((s, i) => (
            <span key={s.name} className={style({display: 'inline-flex', alignItems: 'center', gap: 8})}>
              <svg width="16" height="4"><line x1="0" x2="16" y1="2" y2="2" stroke={pal.slot(i)} strokeWidth="2" strokeLinecap="round" /></svg>
              {s.name}
            </span>
          ))}
        </div>
      )}
      <div ref={ref} className={style({position: 'relative', width: 'full'})}>
        <svg
          width={width}
          height={height}
          role="img"
          aria-label={`${valueLabel}: ${series.map(s => s.name).join(', ')}`}
          style={{fontFamily: FONT, overflow: 'visible', touchAction: 'none'}}
          onPointerMove={e => {
            let r = (e.currentTarget as SVGSVGElement).getBoundingClientRect();
            let i = Math.round(((e.clientX - r.left - left) / plotW) * (x.length - 1));
            setHover(Math.max(0, Math.min(x.length - 1, i)));
          }}
          onPointerLeave={() => setHover(null)}>
          {ticks.map(t => (
            <g key={t}>
              <line x1={left} x2={width - 12} y1={py(t)} y2={py(t)} stroke={t === 0 ? pal.ink.axis : pal.ink.grid} strokeWidth={1} />
              <text x={left - 8} y={py(t) + 4} textAnchor="end" fontSize={11} fill={pal.ink.secondary}>{tickLabel(t)}</text>
            </g>
          ))}
          {x.map((d, i) => i % every === 0 && <text key={d} x={px(i)} y={height - 6} textAnchor="middle" fontSize={11} fill={pal.ink.secondary}>{d.slice(5)}</text>)}
          {series.map((s, si) => (
            <polyline key={s.name} fill="none" stroke={pal.slot(si)} strokeWidth={2} strokeLinejoin="round" strokeLinecap="round"
              points={s.values.map((v, i) => `${px(i)},${py(v)}`).join(' ')} />
          ))}
          {hover !== null && (
            <g>
              <line x1={px(hover)} x2={px(hover)} y1={8} y2={8 + plotH} stroke={pal.ink.axis} strokeWidth={1} />
              {series.map((s, si) => <circle key={s.name} cx={px(hover!)} cy={py(s.values[hover!] || 0)} r={4} fill={pal.slot(si)} stroke={pal.ink.surface} strokeWidth={2} />)}
            </g>
          )}
        </svg>
        {hover !== null && (
          <Tip x={px(hover)} y={8} width={width}>
            <div className={style({color: 'neutral-subdued', marginBottom: 4})}>{x[hover]}</div>
            {series.map((s, si) => (
              <div key={s.name} className={style({display: 'flex', alignItems: 'center', gap: 8})}>
                <svg width="12" height="4" aria-hidden><line x1="0" x2="12" y1="2" y2="2" stroke={pal.slot(si)} strokeWidth="2" strokeLinecap="round" /></svg>
                <strong>{tickLabel(s.values[hover!] || 0)}</strong>
                <span className={style({color: 'neutral-subdued'})}>{s.name}</span>
              </div>
            ))}
          </Tip>
        )}
      </div>
    </Frame>
  );
}

const POS = {light: '#2370cd', dark: '#519ced'};
const NEG = {light: '#dc3c3d', dark: '#eb6263'};

/** Values either side of zero (sentiment): blue above, red below, a grey midline. */
export function Diverging({data, height = 200, valueLabel, min = -1, max = 1}: {
  data: ColumnDatum[];
  height?: number;
  valueLabel: string;
  min?: number;
  max?: number;
}) {
  let [ref, width] = useWidth();
  let pal = usePalette();
  let [hover, setHover] = useState<number | null>(null);
  let span = Math.max(Math.abs(min), Math.abs(max), ...data.map(d => Math.abs(d.value)));
  let top = niceMax(span);
  let left = 44;
  let bottom = 24;
  let plotW = width - left - 8;
  let plotH = height - bottom - 8;
  let band = data.length ? plotW / data.length : plotW;
  let bw = Math.max(2, Math.min(24, band - 2));
  let y = (v: number) => 8 + plotH / 2 - (v / top) * (plotH / 2);
  let every = Math.max(1, Math.ceil((data.length * 64) / plotW));
  let fmt = (v: number) => (v > 0 ? '+' : '') + v.toFixed(2);
  let colors = useMemo(() => ({pos: pal.dark ? POS.dark : POS.light, neg: pal.dark ? NEG.dark : NEG.light}), [pal.dark]);
  return (
    <Frame title={valueLabel} table={
      <table className={style({borderCollapse: 'collapse'})}>
        <thead><tr><th className={th}></th><th className={th}>{valueLabel}</th><th className={th}></th></tr></thead>
        <tbody>{data.map(d => <tr key={d.label}><td className={td}>{d.label}</td><td className={td}>{fmt(d.value)}</td><td className={td}>{d.detail}</td></tr>)}</tbody>
      </table>}>
      <div ref={ref} className={style({position: 'relative', width: 'full'})}>
        <svg width={width} height={height} role="img" aria-label={valueLabel} style={{fontFamily: FONT, overflow: 'visible'}}>
          {[top, 0, -top].map(t => (
            <g key={t}>
              <line x1={left} x2={width - 8} y1={y(t)} y2={y(t)} stroke={t === 0 ? pal.ink.axis : pal.ink.grid} strokeWidth={1} />
              <text x={left - 8} y={y(t) + 4} textAnchor="end" fontSize={11} fill={pal.ink.secondary}>{t === 0 ? '0' : fmt(t)}</text>
            </g>
          ))}
          {data.map((d, i) => {
            let x = left + i * band + (band - bw) / 2;
            return (
              <g key={d.label} tabIndex={0} role="img" aria-label={`${d.label}: ${fmt(d.value)}`}
                onPointerEnter={() => setHover(i)} onPointerLeave={() => setHover(null)} onFocus={() => setHover(i)} onBlur={() => setHover(null)}>
                <rect x={left + i * band} y={8} width={band} height={plotH} fill="transparent" />
                {Math.abs(d.value) > 0.0005 && <path d={columnPath(x, y(0), y(d.value), bw)} fill={d.value > 0 ? colors.pos : colors.neg} opacity={hover === null || hover === i ? 1 : 0.55} />}
                {i % every === 0 && <text x={x + bw / 2} y={height - 6} textAnchor="middle" fontSize={11} fill={pal.ink.secondary}>{d.label}</text>}
              </g>
            );
          })}
        </svg>
        {hover !== null && data[hover] && (
          <Tip x={left + hover * band + band / 2} y={Math.min(y(data[hover].value), y(0))} width={width}>
            <div className={style({font: 'ui', fontWeight: 'bold'})}>{fmt(data[hover].value)} <span className={style({fontWeight: 'normal', color: 'neutral-subdued'})}>{valueLabel}</span></div>
            <div className={style({color: 'neutral-subdued'})}>{data[hover].label}{data[hover].detail ? ` · ${data[hover].detail}` : ''}</div>
          </Tip>
        )}
      </div>
    </Frame>
  );
}

/** A ranked list with a thin bar per row (top speakers, top searches): label, bar, value. */
export function RankBars({items, valueLabel, format = tickLabel, onPick}: {
  items: {label: string; value: number; href?: string}[];
  valueLabel: string;
  format?: (v: number) => string;
  onPick?: (label: string) => void;
}) {
  let pal = usePalette();
  let max = Math.max(1, ...items.map(i => i.value));
  return (
    <div role="list" aria-label={valueLabel} className={style({display: 'grid', gridTemplateColumns: ['minmax(80px, max-content)', '1fr', 'auto'], columnGap: 12, rowGap: 8, alignItems: 'center'})}>
      {items.map(it => (
        <div role="listitem" key={it.label} className={style({display: 'contents'})}>
          {onPick ? (
            <button type="button" onClick={() => onPick(it.label)} className={style({font: 'ui-sm', textAlign: 'start', backgroundColor: 'transparent', borderWidth: 0, padding: 0, color: 'accent', cursor: 'pointer', truncate: true})}>{it.label}</button>
          ) : <span className={style({font: 'ui-sm', truncate: true})}>{it.label}</span>}
          <div className={style({height: 8, borderRadius: 'full', backgroundColor: 'gray-100', overflow: 'hidden'})}>
            <div style={{width: `${(it.value / max) * 100}%`, background: pal.slot(0), height: '100%', borderRadius: 4}} />
          </div>
          <span className={style({font: 'ui-sm', fontVariantNumeric: 'tabular-nums', color: 'neutral-subdued'})}>{format(it.value)}</span>
        </div>
      ))}
    </div>
  );
}

/** One measure day by day, small (the dashboard's small multiples): thin columns on one baseline, each day's
 * value on hover or focus. The headline number and title are the caller's. */
export function MiniColumns({days, values, label, format = tickLabel, height = 64}: {
  days: string[];
  values: number[];
  label: string;
  format?: (v: number) => string;
  height?: number;
}) {
  let [ref, width] = useWidth();
  let pal = usePalette();
  let [hover, setHover] = useState<number | null>(null);
  let n = Math.max(1, values.length);
  let band = width / n;
  let gap = band >= 4 ? Math.min(2, band * 0.25) : 0;
  let bw = Math.max(1, band - gap);
  let max = Math.max(0, ...values);
  let plotH = height - 2;
  let y = (v: number) => plotH - (max > 0 ? (v / max) * (plotH - 2) : 0);
  let busiest = max > 0 ? values.indexOf(max) : -1;
  let total = values.reduce((a, b) => a + b, 0);
  let summary = max > 0 ? `${label}: ${format(total)} in ${n} days, most on ${days[busiest]} (${format(max)})` : `${label}: none in ${n} days`;
  return (
    <div ref={ref} className={style({position: 'relative', width: 'full'})} onPointerLeave={() => setHover(null)}>
      <svg width={width} height={height} role="img" aria-label={summary} style={{display: 'block', overflow: 'visible'}}>
        <line x1={0} x2={width} y1={plotH + 0.5} y2={plotH + 0.5} stroke={pal.ink.axis} strokeWidth={1} />
        {values.map((v, i) => (
          <g key={i} onPointerEnter={() => setHover(i)}>
            <rect x={i * band} y={0} width={band} height={height} fill="transparent" />
            {v > 0 && <path d={columnPath(i * band + gap / 2, plotH, y(v), bw, Math.min(2, bw / 2))} fill={pal.slot(0)}
              opacity={hover === null || hover === i ? 1 : 0.5} />}
          </g>
        ))}
        {hover !== null && <line x1={hover * band + band / 2} x2={hover * band + band / 2} y1={0} y2={plotH} stroke={pal.ink.secondary} strokeWidth={1} strokeDasharray="2 2" />}
      </svg>
      {hover !== null && (
        <Tip x={hover * band} y={-6} width={width}>
          <strong>{days[hover]}</strong>: {format(values[hover])} {label.toLowerCase()}
        </Tip>
      )}
    </div>
  );
}

export type Tone = 'good' | 'warn' | 'bad' | 'grey' | 'info';
const TONE: Record<Tone, string> = {good: 'var(--fu-good)', warn: 'var(--fu-warn)', bad: 'var(--fu-bad)', grey: 'var(--fu-ink-3)', info: 'var(--fu-link)'};

/** Parts of a whole as one bar (transcribed, failed, waiting...): status colours, each part named in the key
 * with its count and share, so colour never carries it alone. */
export function Meter({parts, label, format = (v: number) => v.toLocaleString()}: {
  parts: {label: string; value: number; tone: Tone; onPick?: () => void}[];
  label: string;
  format?: (v: number) => string;
}) {
  let shown = parts.filter(p => p.value > 0);
  let total = shown.reduce((a, p) => a + p.value, 0) || 1;
  return (
    <div className="fu-meter">
      <div className="fu-meterbar" role="img" aria-label={`${label}: ${shown.map(p => `${p.label} ${format(p.value)}`).join(', ')}`}>
        {shown.map(p => <span key={p.label} style={{flexGrow: p.value, background: TONE[p.tone]}} title={`${p.label}: ${format(p.value)}`} />)}
      </div>
      <div className="fu-meterkey">
        {parts.map(p => (
          <span key={p.label} data-zero={p.value === 0 || undefined}>
            <i style={{background: TONE[p.tone]}} aria-hidden />
            {p.onPick && p.value > 0 ? <button type="button" className="fu-link" onClick={p.onPick}>{p.label}</button> : <span>{p.label}</span>}
            <b>{format(p.value)}</b>
            <span className="fu-muted">{Math.round((p.value / total) * 100)}%</span>
          </span>
        ))}
      </div>
    </div>
  );
}
