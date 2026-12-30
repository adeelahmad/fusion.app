// Highlights in the transcript: select any words (across lines too) to mark them in a colour or to comment on them;
// click a mark to read its comments, add one, change its colour or take it away. They go out with the recording's
// IIIF manifest as highlighting annotations, comments as their bodies.
import {useEffect, useState} from 'react';
import type {ReactNode, RefObject} from 'react';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Delete from '@react-spectrum/s2/icons/Delete';
import Edit from '@react-spectrum/s2/icons/Edit';
import {MentionArea} from '../../mention/MentionArea';
import {Said} from '../../mention/Said';
import {del, patch, post} from '../../api';
import {clock, ago} from '../../format';

export const HL_COLORS = ['yellow', 'green', 'blue', 'pink', 'purple'] as const;
export type HLColor = typeof HL_COLORS[number];
// the mark behind the words: translucent so it reads on light and dark; the swatch is the solid colour
export const HL_FILL: Record<HLColor, string> = {
  yellow: 'rgba(255, 212, 0, 0.42)',
  green: 'rgba(55, 178, 77, 0.34)',
  blue: 'rgba(34, 139, 230, 0.32)',
  pink: 'rgba(240, 101, 149, 0.34)',
  purple: 'rgba(132, 94, 247, 0.34)'
};
export const HL_SOLID: Record<HLColor, string> = {
  yellow: '#fcc419', green: '#40c057', blue: '#339af0', pink: '#f06595', purple: '#845ef7'
};

export interface HighlightNote {
  id: number;
  text: string;
  created: number;
  updated: number | null;
}
export interface Highlight {
  id: number;
  idx0: number;
  off0: number;
  idx1: number;
  off1: number;
  quote: string;
  color: HLColor;
  t0: number | null;
  t1: number | null;
  stale: boolean;
  created: number;
  notes: HighlightNote[];
}
// where a highlight falls on one line: characters a..b
export interface LineMark {
  id: number;
  a: number;
  b: number;
  color: HLColor;
  last: boolean;      // the line it ends on (its comment chip goes there)
  comments: HighlightNote[];
}
export interface Selected {
  idx0: number;
  off0: number;
  idx1: number;
  off1: number;
  text: string;
  rect: DOMRect;
}

export function marksByLine(hs: Highlight[] | undefined, lengths: Map<number, number>) {
  let m = new Map<number, LineMark[]>();
  for (let h of hs || []) {
    if (h.stale) {
      continue;
    }
    for (let idx = h.idx0; idx <= h.idx1; idx++) {
      let len = lengths.get(idx);
      if (len == null) {
        continue;
      }
      let a = idx === h.idx0 ? h.off0 : 0;
      let b = idx === h.idx1 ? h.off1 : len;
      if (b > a) {
        m.set(idx, [...(m.get(idx) || []), {id: h.id, a, b, color: h.color, last: idx === h.idx1, comments: h.notes}]);
      }
    }
  }
  return m;
}

// the selection inside the transcript as (line, character) at each end; null while nothing is selected there or the
// mouse is still down
export function useTranscriptSelection(box: RefObject<HTMLElement | null>) {
  let [sel, setSel] = useState<Selected | null>(null);
  useEffect(() => {
    let down = false;
    let read = () => {
      let s = window.getSelection();
      let root = box.current;
      if (!s || s.isCollapsed || !s.rangeCount || !root) {
        setSel(null);
        return;
      }
      let r = s.getRangeAt(0);
      if (!root.contains(r.commonAncestorContainer)) {
        setSel(null);
        return;
      }
      let lines = [...root.querySelectorAll<HTMLElement>('[data-idx]')].filter(e => r.intersectsNode(e));
      if (!lines.length) {
        setSel(null);
        return;
      }
      let first = lines[0];
      let last = lines[lines.length - 1];
      let offset = (line: HTMLElement, node: Node, at: number) => {
        let x = document.createRange();
        x.setStart(line, 0);
        x.setEnd(node, at);
        return x.toString().length;
      };
      let off0 = first.contains(r.startContainer) ? offset(first, r.startContainer, r.startOffset) : 0;
      let off1 = last.contains(r.endContainer) ? offset(last, r.endContainer, r.endOffset) : (last.textContent || '').length;
      // whole words: a selection that starts or ends inside a word takes all of it
      let word = /[\p{L}\p{N}'’]/u;
      let t0 = first.textContent || '';
      let t1 = last.textContent || '';
      while (off0 > 0 && word.test(t0[off0 - 1]) && word.test(t0[off0] || '')) {
        off0--;
      }
      while (off1 < t1.length && word.test(t1[off1]) && word.test(t1[off1 - 1] || '')) {
        off1++;
      }
      let idx0 = Number(first.dataset.idx);
      let idx1 = Number(last.dataset.idx);
      if (idx0 === idx1 && off1 <= off0) {
        setSel(null);
        return;
      }
      setSel({idx0, off0, idx1, off1, text: s.toString(), rect: r.getBoundingClientRect()});
    };
    let onChange = () => {
      if (!down) {
        read();
      }
    };
    let onDown = (e: MouseEvent) => {
      if ((e.target as Element | null)?.closest?.('[data-hl-toolbar]')) {
        return;
      }
      down = true;
      setSel(null);
    };
    let onUp = () => {
      if (down) {
        down = false;
        setTimeout(read, 0);
      }
    };
    let onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setSel(null);
      }
    };
    document.addEventListener('selectionchange', onChange);
    document.addEventListener('mousedown', onDown);
    document.addEventListener('mouseup', onUp);
    document.addEventListener('keydown', onKey);
    window.addEventListener('scroll', onChange, true);
    return () => {
      document.removeEventListener('selectionchange', onChange);
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('mouseup', onUp);
      document.removeEventListener('keydown', onKey);
      window.removeEventListener('scroll', onChange, true);
    };
  }, [box]);
  return {sel, clear: () => {
    window.getSelection()?.removeAllRanges();
    setSel(null);
  }};
}

/** What the toolbar and the dialog need of a highlight, whatever it's on: a transcript's words, a PDF's page. */
export interface AnyHighlight {
  id: number;
  quote: string | null;
  color: HLColor;
  t0?: number | null;
  stale?: boolean;
  notes: HighlightNote[];
}
/** The changes the dialog makes. A recording's are the ones it has unless it's given others. */
export interface HighlightCalls {
  recolor: (color: HLColor) => Promise<unknown>;
  remove: () => Promise<unknown>;
  add: (text: string) => Promise<unknown>;
  edit: (comment: number, text: string) => Promise<unknown>;
  drop: (comment: number) => Promise<unknown>;
}

export function HighlightToolbar({sel, onColor, onComment, onClip, label = 'Highlight the selected words'}: {
  /** Keep what's selected as a clip (a recording's words). */ onClip?: () => void;
  sel: {rect: {top: number; bottom: number; left: number; width: number}}; label?: string; onColor: (c: HLColor) => void; onComment: () => void}) {
  let width = onClip ? 344 : 296;
  let top = sel.rect.top > 56 ? sel.rect.top - 48 : sel.rect.bottom + 8;
  let left = Math.min(Math.max(8, sel.rect.left + sel.rect.width / 2 - width / 2), window.innerWidth - width - 8);
  let keep = (e: React.MouseEvent) => e.preventDefault();  // keep the selection while pressing
  return (
    <div data-hl-toolbar="" role="toolbar" aria-label={label} className={toolbar} style={{top, left, width}}>
      {HL_COLORS.map(c => (
        <button key={c} type="button" className={swatch} style={{backgroundColor: HL_SOLID[c]}} onMouseDown={keep}
          onClick={() => onColor(c)} aria-label={`Highlight in ${c}`} title={`Highlight in ${c}`} />
      ))}
      <span className={divider} />
      <button type="button" className={toolText} onMouseDown={keep} onClick={onComment}>Comment</button>
      {onClip && <button type="button" className={toolText} onMouseDown={keep} onClick={onClip}>Clip</button>}
    </div>
  );
}

export function HighlightDialog({fileId, h, startComment, onChanged, onSeek, calls, picture, more}: {
  fileId?: number; h: AnyHighlight; startComment: boolean; onChanged: () => void; onSeek?: (t: number) => void;
  calls?: HighlightCalls; picture?: ReactNode; more?: ReactNode;
}) {
  let to: HighlightCalls = calls || {
    recolor: color => patch(`/api/highlights/${h.id}`, {color}),
    remove: () => del(`/api/highlights/${h.id}`),
    add: text => post(`/api/files/${fileId}/notes`, {text, highlight_id: h.id}),
    edit: (n, text) => patch(`/api/notes/${n}`, {text}),
    drop: n => del(`/api/notes/${n}`)
  };
  let [text, setText] = useState('');
  let [editing, setEditing] = useState<number | null>(null);
  let [edit, setEdit] = useState('');
  let act = async (fn: () => Promise<unknown>) => {
    try {
      await fn();
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">{h.notes.length ? `Highlight · ${h.notes.length} comment${h.notes.length === 1 ? '' : 's'}` : 'Highlight'}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
              {picture}
              {h.quote && (
                <blockquote className={quote} style={{borderInlineStartColor: HL_SOLID[h.color], backgroundColor: HL_FILL[h.color]}}>
                  {h.quote}
                </blockquote>
              )}
              {h.stale && <p className={muted}>The words changed since this was highlighted; it keeps the text it had.</p>}
              <div role="radiogroup" aria-label="Colour" className={style({display: 'flex', gap: 8, alignItems: 'center'})}>
                {HL_COLORS.map(c => (
                  <button key={c} type="button" role="radio" aria-checked={c === h.color} aria-label={c}
                    className={swatchPick({isOn: c === h.color})} style={{backgroundColor: HL_SOLID[c]}}
                    onClick={() => c !== h.color && act(() => to.recolor(c))} />
                ))}
                {h.t0 != null && onSeek && <ActionButton size="S" isQuiet onPress={() => onSeek(h.t0!)}><Text>{`Play from ${clock(h.t0)}`}</Text></ActionButton>}
                {more}
              </div>
              {h.notes.map(n => (
                <div key={n.id} className={comment}>
                  {editing === n.id ? (
                    <div className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
                      <MentionArea aria-label="Comment" value={edit} onChange={setEdit} autoFocus />
                      <Button size="S" variant="secondary" isDisabled={!edit.trim()} onPress={() => act(async () => {
                        await to.edit(n.id, edit);
                        setEditing(null);
                      })}>Save</Button>
                    </div>
                  ) : (
                    <div className={style({display: 'flex', gap: 8, alignItems: 'start'})}>
                      <span className={style({font: 'body-sm', flexGrow: 1, whiteSpace: 'pre-wrap'})}><Said text={n.text} /></span>
                      <span className={muted}>{ago(n.updated || n.created)}</span>
                      <ActionButton size="XS" isQuiet aria-label="Edit comment" onPress={() => {
                        setEditing(n.id);
                        setEdit(n.text);
                      }}><Edit /></ActionButton>
                      <ActionButton size="XS" isQuiet aria-label="Delete comment" onPress={() => act(() => to.drop(n.id))}><Delete /></ActionButton>
                    </div>
                  )}
                </div>
              ))}
              <MentionArea label={h.notes.length ? 'Add a comment' : 'Comment'} value={text} onChange={setText} autoFocus={startComment} />
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="negative" fillStyle="outline" onPress={() => act(async () => {
              await to.remove();
              close();
            })}>Remove highlight</Button>
            <Button variant="secondary" onPress={close}>Done</Button>
            <Button variant="accent" isDisabled={!text.trim()} onPress={() => act(async () => {
              await to.add(text);
              setText('');
            })}>Add comment</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

// the highlights listed beside the transcript (the Notes tab)
export function HighlightList({hs, onOpen, onSeek}: {hs: Highlight[]; onOpen: (id: number) => void; onSeek: (t: number) => void}) {
  if (!hs.length) {
    return <p className={muted}>Select words in the transcript to highlight them or comment on them.</p>;
  }
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      {hs.map(h => (
        <div key={h.id} className={listItem} style={{borderInlineStartColor: HL_SOLID[h.color]}}>
          <div className={style({display: 'flex', gap: 8, alignItems: 'start'})}>
            {h.t0 != null && (
              <button type="button" className={timeChip} onClick={() => onSeek(h.t0!)} aria-label={`Play from ${clock(h.t0)}`}>{clock(h.t0)}</button>
            )}
            <button type="button" className={quoteButton} onClick={() => onOpen(h.id)}>
              {h.quote.length > 160 ? h.quote.slice(0, 158) + '…' : h.quote}
            </button>
          </div>
          {h.notes.map(n => <p key={n.id} className={style({font: 'body-sm', margin: 0, whiteSpace: 'pre-wrap'})}>💬 <Said text={n.text} /></p>)}
          {h.stale && <p className={muted}>Its words changed since.</p>}
        </div>
      ))}
    </div>
  );
}

const toolbar = style({
  position: 'fixed',
  zIndex: 50,
  display: 'flex',
  alignItems: 'center',
  gap: 8,
  paddingX: 12,
  paddingY: 8,
  borderRadius: 'lg',
  backgroundColor: 'layer-2',
  boxShadow: 'elevated',
  boxSizing: 'border-box'
});
const swatch = style({
  size: 24,
  flexShrink: 0,
  borderRadius: 'full',
  borderWidth: 2,
  borderStyle: 'solid',
  borderColor: 'gray-25',
  cursor: 'pointer',
  padding: 0,
  outlineStyle: {default: 'none', ':focus-visible': 'solid'},
  outlineColor: 'focus-ring',
  outlineWidth: 2
});
const swatchPick = style({
  size: 28,
  borderRadius: 'full',
  borderStyle: 'solid',
  borderWidth: 2,
  borderColor: {default: 'transparent', isOn: 'gray-800'},
  cursor: 'pointer',
  padding: 0
});
const divider = style({width: 1, alignSelf: 'stretch', backgroundColor: 'gray-300'});
const toolText = style({
  font: 'ui',
  fontWeight: 'bold',
  color: 'neutral',
  backgroundColor: 'transparent',
  borderWidth: 0,
  cursor: 'pointer',
  paddingX: 4
});
const quote = style({
  font: 'body',
  margin: 0,
  paddingX: 12,
  paddingY: 8,
  borderWidth: 0,
  borderStartWidth: 4,
  borderStyle: 'solid',
  borderRadius: 'default',
  whiteSpace: 'pre-wrap'
});
const comment = style({padding: 8, borderRadius: 'default', backgroundColor: 'layer-1'});
const muted = style({font: 'body-sm', color: 'neutral-subdued', margin: 0});
const listItem = style({
  display: 'flex',
  flexDirection: 'column',
  gap: 4,
  padding: 12,
  borderRadius: 'lg',
  backgroundColor: 'layer-1',
  borderWidth: 0,
  borderStartWidth: 4,
  borderStyle: 'solid'
});
const quoteButton = style({
  font: 'body-sm',
  color: 'neutral',
  textAlign: 'start',
  backgroundColor: 'transparent',
  borderWidth: 0,
  padding: 0,
  cursor: 'pointer',
  flexGrow: 1
});
const timeChip = style({
  font: 'ui-xs',
  color: 'neutral',
  backgroundColor: 'gray-100',
  borderWidth: 0,
  borderRadius: 'full',
  paddingX: 8,
  paddingY: 2,
  cursor: 'pointer',
  flexShrink: 0
});
