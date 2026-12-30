// The transcript to read: what each person said as paragraphs (a new one when the speaker changes, at a pause,
// at a chapter), each line playable, the one being heard highlighted; the speaker's name with how sure Fusion is
// of it; sounds and moods as chips; names, places, amounts and dates underlined; notes on lines; find.
import {Fragment, memo, useEffect, useMemo, useRef} from 'react';
import type {ReactNode} from 'react';
import {MenuTrigger, Menu, MenuItem} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {unlinked} from '../../mention/Said';
import {FileDoc, Segment} from '../../api';
import {clock, title as cap} from '../../format';
import {usePalette} from '../../theme';
import type {LineInfo} from './Insights';
import type {Chapter} from './Chapters';
import {HighlightToolbar, HL_FILL, marksByLine, useTranscriptSelection} from './Highlights';
import {doubtTitle, useDoubts, type Piece} from './doubts';
import type {Highlight, HLColor, LineMark, Selected} from './Highlights';

export interface SpeakerMatch {
  score: number | null;
  alternatives: {name: string; score: number; auto: boolean}[];
}
export interface Matches {
  threshold: number;
  speakers: Record<string, SpeakerMatch>;
}
export type SpeakerAction = {kind: 'profile' | 'rename' | 'unname'} | {kind: 'is'; name: string};

interface Props {
  doc: FileDoc & {line_tags?: Record<number, {emotion: string | null; events: string[]}>; notes?: {id: number; idx: number | null; text: string; highlight_id?: number | null}[]};
  slots: Map<string, number>;
  names: Map<string, string>;
  lines: Map<number, LineInfo>;
  matches: Matches | null;
  chapters: Chapter[];
  time: number;
  playing: boolean;
  follow: boolean;
  find: string;
  findAt: number;
  tags: boolean;
  translation: boolean;
  onSeek: (t: number) => void;
  onSpeaker: (label: string, action: SpeakerAction) => void;
  onNote: (idx: number) => void;
  garbled?: Map<number, string>;
  highlights?: Highlight[];
  onMark?: (sel: Selected, color: HLColor, comment: boolean) => void;
  onClip?: (sel: Selected) => void;
  onOpenHighlight?: (id: number) => void;
}

interface Block {
  key: string;
  speaker: string;
  t0: number;
  segs: Segment[];
}

export function activeIndex(segments: Segment[], t: number) {
  let lo = 0;
  let hi = segments.length - 1;
  let best = -1;
  while (lo <= hi) {
    let mid = (lo + hi) >> 1;
    if (segments[mid].t0 <= t) {
      best = mid;
      lo = mid + 1;
    } else {
      hi = mid - 1;
    }
  }
  return best >= 0 && t <= segments[best].t1 + 0.6 ? segments[best].idx : -1;
}

export function blocksOf(segments: Segment[], chapters: Chapter[]): Block[] {
  let cuts = chapters.map(c => c.t).sort((a, b) => a - b);
  let out: Block[] = [];
  let cur: Block | null = null;
  let ci = 0;
  for (let s of segments) {
    let crossed = false;
    while (ci < cuts.length && cuts[ci] <= s.t0 + 0.01) {
      crossed = true;
      ci++;
    }
    let last = cur?.segs[cur.segs.length - 1];
    let fresh = !cur || crossed || (s.speaker || '') !== cur.speaker || (last && s.t0 - last.t1 > 2.5) || s.t0 - cur.t0 > 90;
    if (fresh) {
      cur = {key: `b${s.idx}`, speaker: s.speaker || '', t0: s.t0, segs: []};
      out.push(cur);
    }
    cur!.segs.push(s);
  }
  return out;
}

/** Find: lines with the words (in the text or its translation), in order. */
export function findLines(segments: Segment[], find: string) {
  let f = find.trim().toLowerCase();
  if (f.length < 2) {
    return [];
  }
  return segments.filter(s => s.text.toLowerCase().includes(f) || (s.translation || '').toLowerCase().includes(f)).map(s => s.idx);
}

export function Reading(p: Props) {
  let {doc, time, playing, follow, find, findAt} = p;
  let box = useRef<HTMLDivElement>(null);
  let blocks = useMemo(() => blocksOf(doc.segments, p.chapters), [doc.segments, p.chapters]);
  let active = activeIndex(doc.segments, time);
  let notes = useMemo(() => {
    let m = new Map<number, {id: number; text: string}[]>();
    for (let n of doc.notes || []) {
      if (n.idx != null && n.highlight_id == null) {
        m.set(n.idx, [...(m.get(n.idx) || []), {id: n.id, text: unlinked(n.text)}]);
      }
    }
    return m;
  }, [doc.notes]);
  let lengths = useMemo(() => new Map(doc.segments.map(s => [s.idx, s.text.length])), [doc.segments]);
  let marks = useMemo(() => marksByLine(p.highlights, lengths), [p.highlights, lengths]);
  let doubts = useDoubts(doc.media.id, doc.segments);
  let {sel, clear} = useTranscriptSelection(box);
  let found = useMemo(() => findLines(doc.segments, find), [doc.segments, find]);
  let findIdx = found.length ? found[((findAt % found.length) + found.length) % found.length] : -1;

  useEffect(() => {
    if (!follow || !playing || active < 0) {
      return;
    }
    box.current?.querySelector(`[data-idx="${active}"]`)?.scrollIntoView({block: 'nearest', behavior: 'smooth'});
  }, [active, follow, playing]);
  useEffect(() => {
    if (findIdx >= 0) {
      box.current?.querySelector(`[data-idx="${findIdx}"]`)?.scrollIntoView({block: 'center', behavior: 'smooth'});
    }
  }, [findIdx]);

  if (!doc.segments.length) {
    return <p className={style({font: 'body', color: 'neutral-subdued'})}>This recording has no transcript yet.</p>;
  }
  return (
    <div ref={box} role="list" aria-label="Transcript" className={style({display: 'flex', flexDirection: 'column', gap: 24})}>
      {blocks.map(b => {
        let inBlock = active >= b.segs[0].idx && active <= b.segs[b.segs.length - 1].idx ? active : -1;
        let findHere = findIdx >= b.segs[0].idx && findIdx <= b.segs[b.segs.length - 1].idx ? findIdx : -1;
        return (
          <BlockView key={b.key} b={b} active={inBlock} findIdx={findHere} find={find.trim().length >= 2 ? find.trim() : ''}
            name={p.names.get(b.speaker) || b.speaker || 'Nobody'} slot={p.slots.get(b.speaker)} voice={doc.speakers.find(s => s.label === b.speaker)?.voice || null}
            match={p.matches?.speakers[b.speaker] || null} threshold={p.matches?.threshold ?? 0.6}
            lines={p.lines} notes={notes} tags={p.tags} translation={p.translation} garbled={p.garbled}
            onSeek={p.onSeek} onSpeaker={p.onSpeaker} onNote={p.onNote} marks={marks} doubts={doubts} onOpenHighlight={p.onOpenHighlight} />
        );
      })}
      {sel && p.onMark && (
        <HighlightToolbar sel={sel} onColor={c => {
          p.onMark!(sel, c, false);
          clear();
        }} onComment={() => {
          p.onMark!(sel, 'yellow', true);
          clear();
        }} onClip={p.onClip && (() => {
          p.onClip!(sel);
          clear();
        })} />
      )}
    </div>
  );
}

interface BlockProps {
  b: Block;
  active: number;
  findIdx: number;
  find: string;
  name: string;
  slot: number | undefined;
  voice: string | null;
  match: SpeakerMatch | null;
  threshold: number;
  lines: Map<number, LineInfo>;
  notes: Map<number, {id: number; text: string}[]>;
  tags: boolean;
  translation: boolean;
  onSeek: (t: number) => void;
  onSpeaker: (label: string, action: SpeakerAction) => void;
  onNote: (idx: number) => void;
  garbled?: Map<number, string>;
  marks: Map<number, LineMark[]>;
  doubts: Map<number, Piece[]>;
  onOpenHighlight?: (id: number) => void;
}

export function certainty(voice: string | null, m: SpeakerMatch | null, threshold: number) {
  let alt = m?.alternatives.find(a => a.score >= 0.3);
  if (voice && m?.score != null && m.score < threshold) {
    return {tone: 'unsure' as const, text: `Unsure · ${m.score.toFixed(2)}${alt ? ` · may be ${alt.name}` : ''}`, alt};
  }
  if (!voice && alt && alt.score >= threshold * 0.8) {
    return {tone: 'maybe' as const, text: `May be ${alt.name} · ${alt.score.toFixed(2)}`, alt};
  }
  return null;
}

const BlockView = memo(function BlockView({b, active, findIdx, find, name, slot, voice, match, threshold, lines, notes, tags, translation, onSeek, onSpeaker, onNote, garbled, marks, doubts, onOpenHighlight}: BlockProps) {
  let pal = usePalette();
  let sure = certainty(voice, match, threshold);
  let color = pal.slot(slot ?? 99);
  return (
    <div role="listitem" className={style({display: 'grid', gridTemplateColumns: ['48px', 'minmax(0, 1fr)'], columnGap: 16})}>
      <button type="button" className={timeButton} onClick={() => onSeek(b.t0)} aria-label={`Play from ${clock(b.t0)}`}>{clock(b.t0)}</button>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8, paddingStart: 16, borderWidth: 0, borderStartWidth: 2, borderStyle: 'solid', minWidth: 0})}
        style={{borderInlineStartColor: color}}>
        <div className={style({display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap'})}>
          <MenuTrigger>
            <button type="button" className={speakerButton} aria-label={`${name}: what to do`}>{name}</button>
            <Menu onAction={k => {
              let key = String(k);
              if (key.startsWith('is:')) {
                onSpeaker(b.speaker, {kind: 'is', name: key.slice(3)});
              } else {
                onSpeaker(b.speaker, {kind: key as 'profile' | 'rename' | 'unname'});
              }
            }}>
              {voice ? <MenuItem id="profile"><Text>{name}'s page</Text></MenuItem> : null}
              {(match?.alternatives || []).filter(a => a.score >= 0.3).slice(0, 2).map(a => (
                <MenuItem key={a.name} id={`is:${a.name}`}><Text>{`It's ${a.name} (${a.score.toFixed(2)})`}</Text></MenuItem>
              ))}
              <MenuItem id="rename"><Text>{voice && !voice.startsWith('Unknown ') ? 'Someone else…' : 'Name them…'}</Text></MenuItem>
              {voice ? <MenuItem id="unname"><Text>{`Not ${name}`}</Text></MenuItem> : null}
            </Menu>
          </MenuTrigger>
          {sure && <span className={sureBadge({tone: sure.tone})}>◆ {sure.text}</span>}
        </div>
        <p className={paragraph} lang={undefined}>
          {b.segs.map(s => (
            <SegmentText key={s.idx} s={s} active={s.idx === active} findHere={s.idx === findIdx} find={find} info={lines.get(s.idx)}
              notes={notes.get(s.idx)} tags={tags} onSeek={onSeek} onNote={onNote} garbled={garbled?.get(s.idx)}
              marks={marks.get(s.idx)} doubts={doubts.get(s.idx)} onOpenHighlight={onOpenHighlight} />
          ))}
        </p>
        {translation && b.segs.some(s => s.translation) && (
          <p className={style({font: 'body', color: 'neutral-subdued', margin: 0})}>
            {b.segs.map(s => s.translation).filter(Boolean).join(' ')}
          </p>
        )}
      </div>
    </div>
  );
});

function SegmentText({s, active, findHere, find, info, notes, tags, onSeek, onNote, garbled, marks, doubts, onOpenHighlight}: {
  s: Segment; active: boolean; findHere: boolean; find: string; info?: LineInfo; notes?: {id: number; text: string}[]; tags: boolean;
  onSeek: (t: number) => void; onNote: (idx: number) => void; garbled?: string; marks?: LineMark[]; doubts?: Piece[]; onOpenHighlight?: (id: number) => void;
}) {
  let text = s.text;
  // what's drawn over the words: what find found (or else the names, places... it picked out) and the highlights;
  // the line is cut where any of them starts or ends and each piece wears all that cover it
  type Deco = {a: number; b: number; kind: 'find' | 'entity' | 'mark' | 'doubt'; title?: string; color?: HLColor; id?: number};
  let decos: Deco[] = [];
  if (find && text.toLowerCase().includes(find.toLowerCase())) {
    let lower = text.toLowerCase();
    let i = lower.indexOf(find.toLowerCase());
    while (i >= 0) {
      decos.push({a: i, b: i + find.length, kind: 'find'});
      i = lower.indexOf(find.toLowerCase(), i + find.length);
    }
  } else if (info?.mentions.length) {
    let at = 0;
    for (let m of [...info.mentions].sort((a, b) => a.start - b.start)) {
      if (m.start < at || m.kind === 'number') {
        continue;
      }
      decos.push({a: m.start, b: m.end, kind: 'entity', title: `${m.emoji} ${cap(m.kind)}`});
      at = m.end;
    }
  }
  for (let m of marks || []) {
    decos.push({a: m.a, b: m.b, kind: 'mark', color: m.color, id: m.id});
  }
  let from = 0;
  for (let d of doubts || []) {
    if (d.p !== undefined) {
      decos.push({a: from, b: from + d.text.length, kind: 'doubt', title: doubtTitle(d.p)});
    }
    from += d.text.length;
  }
  let parts: ReactNode[] = [];
  if (!decos.length) {
    parts.push(text);
  } else {
    let cuts = [...new Set([0, text.length, ...decos.flatMap(d => [Math.min(Math.max(0, d.a), text.length), Math.min(Math.max(0, d.b), text.length)])])].sort((x, y) => x - y);
    for (let k = 0; k + 1 < cuts.length; k++) {
      let a = cuts[k];
      let b = cuts[k + 1];
      let covers = decos.filter(d => d.a <= a && d.b >= b);
      let piece: ReactNode = text.slice(a, b);
      let ent = covers.find(d => d.kind === 'entity');
      if (ent) {
        piece = <span className={entity} title={ent.title}>{piece}</span>;
      }
      let doubt = covers.find(d => d.kind === 'doubt');
      if (doubt) {
        piece = <span data-unsure className="fu-unsure" title={doubt.title}>{piece}</span>;
      }
      if (covers.some(d => d.kind === 'find')) {
        piece = <mark className={findMark({isCurrent: findHere})}>{piece}</mark>;
      }
      let hl = covers.filter(d => d.kind === 'mark').pop();
      if (hl) {
        let id = hl.id!;
        piece = (
          <mark data-hl={id} className={hlMark} style={{backgroundColor: HL_FILL[hl.color!]}} onClick={e => {
            if (window.getSelection()?.isCollapsed !== false && onOpenHighlight) {
              e.stopPropagation();
              onOpenHighlight(id);
            }
          }}>{piece}</mark>
        );
      }
      parts.push(<Fragment key={a}>{piece}</Fragment>);
    }
  }
  let chips: {label: string; emoji?: string}[] = [];
  if (tags && info) {
    for (let e of info.events) {
      chips.push({label: cap(e.event), emoji: e.event.toLowerCase() === 'speech' ? undefined : e.emoji});
    }
    if (info.emotion) {
      chips.push({label: cap(info.emotion), emoji: info.emotion_emoji});
    }
  }
  return (
    <>
      <span data-idx={s.idx} className={segment({isActive: active})} onClick={() => {
        if (window.getSelection()?.isCollapsed === false) {
          return;  // they're selecting words, not asking to play
        }
        onSeek(s.t0);
      }} onKeyDown={e => {
        // the keyboard's way to play from this line (docs/ACCESSIBILITY.md)
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          onSeek(s.t0);
        }
      }} tabIndex={0} title={`${clock(s.t0)}–${clock(s.t1)}`}>{parts}</span>
      {garbled && <span className={garbledChip} title={garbled}>⚠ unclear</span>}
      {chips.map((c, i) => <span key={i} className={chip}>{c.emoji ? `${c.emoji} ` : ''}{c.label}</span>)}
      {(notes || []).map(n => (
        <button key={n.id} type="button" className={noteChip} onClick={() => onNote(s.idx)} title={n.text}>✎ {n.text.length > 48 ? n.text.slice(0, 46) + '…' : n.text}</button>
      ))}
      {(marks || []).filter(m => m.last && m.comments.length).map(m => (
        <button key={`hl${m.id}`} type="button" className={noteChip} onClick={() => onOpenHighlight?.(m.id)} title={m.comments.map(c => c.text).join('\n')}>
          💬 {m.comments.length > 1 ? `${m.comments.length} · ` : ''}{m.comments[0].text.length > 40 ? m.comments[0].text.slice(0, 38) + '…' : m.comments[0].text}
        </button>
      ))}
      {' '}
    </>
  );
}

const timeButton = style({
  font: 'ui-sm',
  color: 'neutral-subdued',
  backgroundColor: 'transparent',
  borderWidth: 0,
  padding: 0,
  paddingTop: 2,
  cursor: 'pointer',
  textAlign: 'end',
  alignSelf: 'start'
});

const speakerButton = style({
  font: 'ui',
  fontWeight: 'bold',
  backgroundColor: 'transparent',
  borderWidth: 0,
  padding: 0,
  cursor: 'pointer'
});

const sureBadge = style({
  font: 'ui-xs',
  fontWeight: 'bold',
  paddingX: 8,
  paddingY: 2,
  borderRadius: 'full',
  color: {tone: {unsure: 'notice-1000', maybe: 'informative-1000'}},
  backgroundColor: {tone: {unsure: 'notice-subtle', maybe: 'informative-subtle'}}
});

const paragraph = style({
  font: 'body-lg',
  fontFamily: 'serif',
  lineHeight: 'body',
  margin: 0,
  overflowWrap: 'anywhere'
});

const segment = style({
  cursor: 'pointer',
  borderRadius: 'sm',
  backgroundColor: {default: 'transparent', isActive: 'informative-subtle'}
});

const entity = style({
  textDecorationLine: 'underline',
  textDecorationStyle: 'dotted',
  textUnderlineOffset: 4
});

const hlMark = style({
  color: 'inherit',
  borderRadius: 'sm',
  cursor: 'pointer'
});
const findMark = style({
  borderRadius: 'sm',
  color: 'neutral',
  backgroundColor: {default: 'notice-subtle', isCurrent: 'notice'}
});

const chip = style({
  display: 'inline-block',
  font: 'ui-xs',
  fontFamily: 'sans',
  color: 'neutral-subdued',
  paddingX: 8,
  borderRadius: 'full',
  borderWidth: 1,
  borderStyle: 'solid',
  borderColor: 'gray-200',
  marginX: 4,
  verticalAlign: 'middle',
  lineHeight: 'ui'
});

const noteChip = style({
  display: 'inline-block',
  font: 'ui-xs',
  fontFamily: 'sans',
  color: 'neutral',
  paddingX: 8,
  borderRadius: 'full',
  borderWidth: 0,
  marginX: 4,
  verticalAlign: 'middle',
  backgroundColor: 'notice-subtle',
  cursor: 'pointer'
});

const garbledChip = style({
  display: 'inline-block',
  font: 'ui-xs',
  fontFamily: 'sans',
  color: 'notice-1000',
  paddingX: 8,
  borderRadius: 'full',
  marginX: 4,
  verticalAlign: 'middle',
  backgroundColor: 'notice-subtle'
});
