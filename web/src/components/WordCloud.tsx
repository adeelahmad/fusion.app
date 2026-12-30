// A word cloud: size (and a darker step of one blue) says how often a word comes up. Frequent words, or
// the distinctive ones (more common here than across the archive); transcript or translation. Picking a word
// calls onWord; the trend over time sits underneath once one is picked.
import {useEffect, useMemo, useState} from 'react';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import ViewList from '@react-spectrum/s2/icons/ViewList';
import {put, useApi, qs} from '../api';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {plural} from '../format';
import {useTheme} from '../theme';
import {Loading} from './Page';
import {Columns} from './Charts';

export interface Word {
  word: string;
  count: number;
  files: number;
  weight: number;
}

export interface Placed extends Word {
  x: number;
  y: number;
  size: number;
  w: number;
  h: number;
}

const LIGHT = ['#6aabf1', '#338ced', '#257de0', '#2370cd', '#1757ac', '#0e3d7e'].slice(2); // dark enough to read
const DARK = ['#cce3fd', '#9dc8f7', '#84b9f3', '#6aabf1', '#519ced', '#338ced'];

let measurer: CanvasRenderingContext2D | null = null;
function measure(text: string, size: number) {
  measurer ||= document.createElement('canvas').getContext('2d');
  measurer!.font = `600 ${size}px adobe-clean-spectrum-vf, adobe-clean-variable, adobe-clean, system-ui, sans-serif`;
  return measurer!.measureText(text).width;
}

export function layout(words: Word[], width: number, height: number): Placed[] {
  let placed: Placed[] = [];
  let cx = width / 2;
  let cy = height / 2;
  for (let w of words) {
    let size = Math.round(13 + Math.sqrt(w.weight) * 30);
    let tw = measure(w.word, size) + 6;
    let th = size * 1.05;
    for (let i = 0; i < 2400; i++) {
      let a = i * 0.21;
      let r = 2.2 * Math.sqrt(i) * 3;
      let x = cx + r * Math.cos(a) * 1.6 - tw / 2;
      let y = cy + r * Math.sin(a) - th / 2;
      if (x < 0 || y < 0 || x + tw > width || y + th > height) {
        continue;
      }
      if (placed.every(p => x + tw < p.x || p.x + p.w < x || y + th < p.y || p.y + p.h < y)) {
        placed.push({...w, x, y, size, w: tw, h: th});
        break;
      }
    }
  }
  return placed;
}

export function WordCloud({source, onWord, caption, height = 300, field: initialField}: {
  source: string;
  onWord?: (w: string) => void;
  caption?: string;
  height?: number;
  field?: 'text' | 'translation';
}) {
  let [mode, setMode] = useState<'frequent' | 'distinctive'>('frequent');
  let [field, setField] = useState<'text' | 'translation'>(initialField || 'text');
  let [asList, setAsList] = useState(false);
  let [picked, setPicked] = useState<string | null>(null);
  let sep = source.includes('?') ? '&' : '?';
  let res = useApi<{words: Word[]; lines: number; total: number}>(`${source}${sep}mode=${mode}&field=${field}`);
  let [width, setWidth] = useState(720);
  let [box, setBox] = useState<HTMLDivElement | null>(null);
  let {dark} = useTheme();
  useEffect(() => {
    if (!box) {
      return;
    }
    let ro = new ResizeObserver(e => setWidth(Math.max(280, Math.floor(e[0].contentRect.width))));
    ro.observe(box);
    return () => ro.disconnect();
  }, [box]);
  let words = res.data?.words || [];
  let placed = useMemo(() => (asList ? [] : layout(words, width, height)), [words, width, height, asList]);
  let ramp = dark ? DARK : LIGHT;
  let scope = source.replace(/^\/api\/words\??/, '');
  let trend = useApi<{month: string; lines: number; per_1000: number}[]>(picked ? `/api/words/trend${qs({word: picked, field})}${scope ? '&' + scope : ''}` : null);

  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', justifyContent: 'space-between'})}>
        <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
          <SegmentedControl aria-label="Which words" selectedKey={mode} onSelectionChange={k => setMode(k as any)}>
            <SegmentedControlItem id="frequent">Most used</SegmentedControlItem>
            <SegmentedControlItem id="distinctive">Stand out here</SegmentedControlItem>
          </SegmentedControl>
          <SegmentedControl aria-label="From" selectedKey={field} onSelectionChange={k => setField(k as any)}>
            <SegmentedControlItem id="text">Transcript</SegmentedControlItem>
            <SegmentedControlItem id="translation">Translation</SegmentedControlItem>
          </SegmentedControl>
        </div>
        <ActionButton isQuiet onPress={() => setAsList(!asList)}><ViewList /><Text>{asList ? 'Show as a cloud' : 'Show as a table'}</Text></ActionButton>
      </div>
      {caption && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{caption}</span>}
      <div ref={setBox} className={style({width: 'full', position: 'relative'})}>
        {res.loading && !res.data ? <Loading /> : !words.length ? (
          <p className={style({font: 'body', color: 'neutral-subdued'})}>No words to show{field === 'translation' ? ' (no translations here)' : ''}.</p>
        ) : asList ? (
          <table className={style({width: 'full', borderCollapse: 'collapse', font: 'body-sm'})}>
            <thead><tr><th className={style({textAlign: 'start', paddingY: 4})}>Word</th><th className={style({textAlign: 'end'})}>Times</th><th className={style({textAlign: 'end'})}>Recordings</th></tr></thead>
            <tbody>
              {words.map(w => (
                <tr key={w.word}>
                  <td className={style({paddingY: 4})}><button type="button" className={wordButton} onClick={() => {
                    setPicked(w.word);
                    onWord?.(w.word);
                  }}>{w.word}</button></td>
                  <td className={style({textAlign: 'end', fontVariantNumeric: 'tabular-nums'})}>{w.count.toLocaleString()}</td>
                  <td className={style({textAlign: 'end', fontVariantNumeric: 'tabular-nums'})}>{w.files.toLocaleString()}</td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <svg width={width} height={height} role="list" aria-label="Word cloud">
            {placed.map(p => (
              <g key={p.word} role="listitem">
                <title>{`${p.word}: ${plural(p.count, 'time')} in ${plural(p.files, 'recording')}`}</title>
                <text
                  x={p.x + p.w / 2}
                  y={p.y + p.h * 0.8}
                  textAnchor="middle"
                  fontSize={p.size}
                  fontWeight={600}
                  fill={ramp[Math.min(ramp.length - 1, Math.floor(p.weight * ramp.length))]}
                  opacity={picked && picked !== p.word ? 0.45 : 1}
                  tabIndex={0}
                  role="button"
                  aria-label={`${p.word}, ${plural(p.count, 'time')}`}
                  style={{cursor: 'pointer', fontFamily: 'adobe-clean-spectrum-vf, adobe-clean-variable, adobe-clean, system-ui, sans-serif'}}
                  onClick={() => {
                    setPicked(p.word);
                    onWord?.(p.word);
                  }}
                  onKeyDown={e => {
                    if (e.key === 'Enter' || e.key === ' ') {
                      e.preventDefault();
                      setPicked(p.word);
                      onWord?.(p.word);
                    }
                  }}>
                  {p.word}
                </text>
              </g>
            ))}
          </svg>
        )}
      </div>
      {picked && (
        <div className={style({display: 'flex', gap: 8, alignItems: 'center', font: 'body-sm'})}>
          <span>Picked “{picked}”.</span>
          <ActionButton size="S" isQuiet onPress={async () => {
            try {
              await put('/api/stopwords', {leave_out: picked});
              ToastQueue.positive(`“${picked}” is left out of clouds now (Settings › Search and chats › Stop words)`, {timeout: 4000});
              setPicked(null);
              res.reload();
            } catch (e: any) {
              ToastQueue.negative(e.message);
            }
          }}><Text>Leave it out of clouds</Text></ActionButton>
        </div>
      )}
      {picked && trend.data && trend.data.length > 1 && (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
          <span className={style({font: 'title-sm'})}>“{picked}” over time</span>
          <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>Lines that say it, per 1,000 lines, by month</span>
          <Columns data={trend.data.map(t => ({label: t.month, value: t.per_1000, detail: `${plural(t.lines, 'line')}`}))} height={140} valueLabel="per 1,000 lines" />
        </div>
      )}
    </div>
  );
}

const wordButton = style({font: 'body-sm', fontWeight: 'bold', color: 'accent', backgroundColor: 'transparent', borderWidth: 0, padding: 0, cursor: 'pointer'});
