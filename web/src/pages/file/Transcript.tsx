// The transcript: every line with its time range and speaker (the diarization), the line being heard
// highlighted as it plays, editing in place, and selections to fix with AI, re-assign or delete.
import {memo, useEffect, useMemo, useRef, useState} from 'react';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Switch} from '@react-spectrum/s2/Switch';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {Badge} from '@react-spectrum/s2/Badge';
import {MenuTrigger, Menu, MenuItem} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {TooltipTrigger, Tooltip} from '@react-spectrum/s2/Tooltip';
import {Said} from '../../mention/Said';
import {AIButton} from '../../components/SetUpAI';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Delete from '@react-spectrum/s2/icons/Delete';
import Edit from '@react-spectrum/s2/icons/Edit';
import UserIcon from '@react-spectrum/s2/icons/User';
import Undo from '@react-spectrum/s2/icons/Undo';
import Close from '@react-spectrum/s2/icons/Close';
import NoteIcon from '@react-spectrum/s2/icons/CommentText';
import {del, patch, post, FileDoc, Segment} from '../../api';
import {doubtTitle, useDoubts, type Piece} from './doubts';
import {clock, plural} from '../../format';
import {usePalette} from '../../theme';
import {SpeakerKey} from '../../components/bits';

interface Props {
  doc: FileDoc;
  slots: Map<string, number>;
  names: Map<string, string>;
  time: number;
  playing: boolean;
  onPlay: (t: number) => void;
  onChanged: () => void;
  onFix: (lines: number[] | null) => void;
  initialFilter?: string;
  marks?: Map<number, LineMarks>;
  onNote: (idx: number) => void;
}

export interface LineMarks {
  emoji: {char: string; label: string}[];
  notes: {id: number; text: string}[];
}

function activeIndex(segments: Segment[], t: number) {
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

export function Transcript({doc, slots, names, time, playing, onPlay, onChanged, onFix, initialFilter, marks, onNote}: Props) {
  let [filter, setFilter] = useState(initialFilter || '');
  let [follow, setFollow] = useState(true);
  let [translation, setTranslation] = useState(true);
  let [selected, setSelected] = useState<Set<number>>(new Set());
  let [editing, setEditing] = useState<number | null>(null);
  let list = useRef<HTMLDivElement>(null);
  let segments = doc.segments;
  let edited = useMemo(() => new Set(doc.edited_lines || []), [doc.edited_lines]);
  let hasTranslation = segments.some(s => s.translation);
  let active = activeIndex(segments, time);
  let [doubtful, setDoubtful] = useState(false);
  let unsure = useDoubts(doc.media.id, segments);
  let only = doubtful && unsure.size > 0;
  let shown = useMemo(() => {
    let f = filter.trim().toLowerCase();
    if (only) {
      return segments.filter(s => unsure.has(s.idx) && s.text.toLowerCase().includes(f));
    }
    if (!f) {
      return segments;
    }
    return segments.filter(s => s.text.toLowerCase().includes(f) || (s.translation || '').toLowerCase().includes(f) ||
      (names.get(s.speaker || '') || '').toLowerCase().includes(f));
  }, [segments, filter, names, only, unsure]);

  // following the playing line, but never against you: a wheel, touch or key scroll of your own holds it for 4 s
  let userScrolled = useRef(0);
  useEffect(() => {
    let mark = () => {
      userScrolled.current = Date.now();
    };
    let key = (e: KeyboardEvent) => {
      if (['ArrowDown', 'ArrowUp', 'PageDown', 'PageUp', 'Home', 'End', ' '].includes(e.key)) {
        mark();
      }
    };
    window.addEventListener('wheel', mark, {passive: true});
    window.addEventListener('touchmove', mark, {passive: true});
    window.addEventListener('keydown', key);
    return () => {
      window.removeEventListener('wheel', mark);
      window.removeEventListener('touchmove', mark);
      window.removeEventListener('keydown', key);
    };
  }, []);
  useEffect(() => {
    if (!follow || !playing || active < 0 || editing !== null || Date.now() - userScrolled.current < 4000) {
      return;
    }
    let el = list.current?.querySelector(`[data-idx="${active}"]`);
    if (!el) {
      return;
    }
    let r = el.getBoundingClientRect();
    if (r.top >= 80 && r.bottom <= window.innerHeight - 80) {
      return;  // in view already: nothing moves
    }
    el.scrollIntoView({block: 'center', behavior: 'smooth'});
  }, [active, follow, playing, editing]);

  let labels = [...slots.keys()];

  let save = async (idx: number, text: string) => {
    try {
      let r = await patch(`/api/files/${doc.media.id}/segments/${idx}`, {text});
      setEditing(null);
      if (r.changed?.length) {
        onChanged();
        ToastQueue.positive('Line saved', {timeout: 4000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => undo()});
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };

  let undo = async () => {
    try {
      await post(`/api/files/${doc.media.id}/undo`);
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };

  let setSpeaker = async (idxs: number[], label: string) => {
    try {
      let r = await post(`/api/files/${doc.media.id}/apply`, {changes: idxs.map(idx => ({idx, speaker: label})), source: 'hand', label: 'speaker change'});
      onChanged();
      setSelected(new Set());
      ToastQueue.positive(`${plural(r.changed, 'line')} now ${names.get(label) || label}`, {timeout: 4000});
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };

  let remove = async (idxs: number[]) => {
    try {
      for (let idx of idxs) {
        await del(`/api/files/${doc.media.id}/segments/${idx}`);
      }
      onChanged();
      setSelected(new Set());
      ToastQueue.positive(`Deleted ${plural(idxs.length, 'line')}`, {timeout: 5000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => undo()});
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };

  let sel = [...selected].sort((a, b) => a - b);

  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
        <SearchField aria-label="Find in this transcript" placeholder="Find in this transcript" value={filter} onChange={setFilter} styles={style({width: 280})} />
        <Switch isSelected={follow} onChange={setFollow}>Follow the audio</Switch>
        {hasTranslation && <Switch isSelected={translation} onChange={setTranslation}>Translation</Switch>}
        {unsure.size > 0 && <Switch isSelected={doubtful} onChange={setDoubtful}>{`Only doubtful words (${plural(unsure.size, 'line')})`}</Switch>}
        <span className={style({flexGrow: 1})} />
        <TooltipTrigger>
          <ActionButton onPress={undo}><Undo /><Text>Undo last edit</Text></ActionButton>
          <Tooltip>Undo the last change (kept in History)</Tooltip>
        </TooltipTrigger>
        <AIButton onPress={() => onFix(sel.length ? sel : null)}>{sel.length ? `Fix ${plural(sel.length, 'line')} with AI` : 'Fix the transcript with AI'}</AIButton>
      </div>
      {sel.length > 0 && (
        <div role="toolbar" aria-label="Selected lines" className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap', backgroundColor: 'informative-subtle', borderRadius: 'lg', paddingX: 12, paddingY: 8})}>
          <span className={style({font: 'ui', fontWeight: 'bold'})}>{plural(sel.length, 'line')} selected</span>
          <MenuTrigger>
            <ActionButton><UserIcon /><Text>Speaker</Text></ActionButton>
            <Menu onAction={k => setSpeaker(sel, String(k))}>
              {labels.map(l => <MenuItem key={l} id={l} textValue={names.get(l) || l}><Text>{names.get(l) || l} ({l})</Text></MenuItem>)}
            </Menu>
          </MenuTrigger>
          <ActionButton onPress={() => remove(sel)}><Delete /><Text>Delete</Text></ActionButton>
          <ActionButton isQuiet onPress={() => setSelected(new Set())}><Close /><Text>Clear</Text></ActionButton>
          <ActionButton isQuiet onPress={() => setSelected(new Set(shown.map(s => s.idx)))}><Text>Select all {shown.length}</Text></ActionButton>
        </div>
      )}
      <div ref={list} role="list" aria-label="Transcript lines" className={style({display: 'flex', flexDirection: 'column'})}>
        {shown.map(s => (
          <Line
            key={s.idx}
            s={s}
            name={names.get(s.speaker || '') || s.speaker || ''}
            slot={slots.get(s.speaker || '')}
            active={s.idx === active}
            selected={selected.has(s.idx)}
            edited={edited.has(s.idx)}
            translation={translation}
            editing={editing === s.idx}
            labels={labels}
            names={names}
            onSelect={on => setSelected(prev => {
              let next = new Set(prev);
              if (on) {
                next.add(s.idx);
              } else {
                next.delete(s.idx);
              }
              return next;
            })}
            onPlay={() => onPlay(s.t0)}
            onEdit={() => setEditing(s.idx)}
            onCancel={() => setEditing(null)}
            onSave={text => save(s.idx, text)}
            onSpeaker={label => setSpeaker([s.idx], label)}
            marks={marks?.get(s.idx)}
            unsure={unsure.get(s.idx)}
            onNote={() => onNote(s.idx)} />
        ))}
        {!shown.length && <p className={style({font: 'body', color: 'neutral-subdued'})}>{filter ? 'No line has that.' : 'This recording has no transcript yet.'}</p>}
      </div>
    </div>
  );
}

interface LineProps {
  s: Segment;
  name: string;
  slot: number | undefined;
  active: boolean;
  selected: boolean;
  edited: boolean;
  translation: boolean;
  editing: boolean;
  labels: string[];
  names: Map<string, string>;
  onSelect: (on: boolean) => void;
  onPlay: () => void;
  onEdit: () => void;
  onCancel: () => void;
  onSave: (text: string) => void;
  onSpeaker: (label: string) => void;
  marks?: LineMarks;
  unsure?: Piece[];
  onNote: () => void;
}

const lineStyle = style({
  display: 'grid',
  gridTemplateColumns: ['auto', 'auto', 'minmax(96px, 160px)', '1fr', 'auto'],
  columnGap: 12,
  alignItems: 'start',
  paddingX: 8,
  paddingY: 8,
  borderRadius: 'lg',
  borderStartWidth: 4,
  borderStyle: 'solid',
  borderColor: 'transparent',
  backgroundColor: {default: 'transparent', isActive: 'gray-100', isSelected: 'informative-subtle'}
});

const Line = memo(function Line({s, name, slot, active, selected, edited, translation, editing, labels, names, onSelect, onPlay, onEdit, onCancel, onSave, onSpeaker, marks, unsure, onNote}: LineProps) {
  let [text, setText] = useState(s.text);
  let pal = usePalette();
  useEffect(() => setText(s.text), [s.text, editing]);
  return (
    <div role="listitem" data-idx={s.idx} className={lineStyle({isActive: active, isSelected: selected})}
      style={{borderInlineStartColor: active ? pal.slot(slot ?? 99) : 'transparent', contentVisibility: 'auto', containIntrinsicSize: 'auto 52px'} as any}>
      <Checkbox aria-label={`Select the line at ${clock(s.t0)}`} isSelected={selected} onChange={onSelect} size="S" />
      <button type="button" onClick={onPlay} className={timeButton} aria-label={`${clock(s.t0)}–${clock(s.t1)}, play from here`} title="Play from here">
        {clock(s.t0)}–{clock(s.t1)}
      </button>
      <MenuTrigger>
        <ActionButton isQuiet size="S" aria-label={`Speaker: ${name}. Change`}>
          <SpeakerKey name={name || 'Nobody'} slot={slot} size="S" />
        </ActionButton>
        <Menu onAction={k => onSpeaker(String(k))}>
          {labels.map(l => <MenuItem key={l} id={l} textValue={names.get(l) || l}>{`${names.get(l) || l} (${l})`}</MenuItem>)}
        </Menu>
      </MenuTrigger>
      <div className={style({minWidth: 0, display: 'flex', flexDirection: 'column', gap: 4})}>
        {editing ? (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
            <TextArea aria-label="Line text" value={text} onChange={setText} autoFocus styles={style({width: 'full'})}
              onKeyDown={e => {
                if (e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault();
                  onSave(text);
                } else if (e.key === 'Escape') {
                  onCancel();
                }
              }} />
            <div className={style({display: 'flex', gap: 8})}>
              <Button size="S" variant="accent" onPress={() => onSave(text)}>Save</Button>
              <Button size="S" variant="secondary" onPress={onCancel}>Cancel</Button>
              <span className={style({font: 'body-xs', color: 'neutral-subdued', alignSelf: 'center'})}>Enter saves, Shift+Enter for a new line, Esc cancels</span>
            </div>
          </div>
        ) : (
          <span className={style({font: 'body', overflowWrap: 'anywhere', cursor: 'text'})} onDoubleClick={onEdit}>
            {unsure ? unsure.map((p, i) => p.p === undefined ? p.text : (
              <span key={i} data-unsure className="fu-unsure" title={doubtTitle(p.p)}>{p.text}</span>
            )) : s.text}
          </span>
        )}
        {translation && s.translation && !editing && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{s.translation}</span>}
        {!!marks?.notes.length && (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
            {marks.notes.map(n => (
              <span key={n.id} className={style({font: 'body-sm', backgroundColor: 'notice-subtle', borderRadius: 'default', paddingX: 8, paddingY: 4})}>
                <NoteIcon aria-label="Note" /> <Said text={n.text} />
              </span>
            ))}
          </div>
        )}
      </div>
      <div className={style({display: 'flex', gap: 4, alignItems: 'center'})}>
        {!!marks?.emoji.length && (
          <span className={style({font: 'ui', whiteSpace: 'nowrap'})} role="img" aria-label={marks.emoji.map(e => e.label).join(', ')}
            title={marks.emoji.map(e => `${e.char} ${e.label}`).join('\n')}>
            {marks.emoji.map(e => e.char).join('')}
          </span>
        )}
        {edited && <Badge variant="informative" size="S">edited</Badge>}
        {!editing && <ActionButton isQuiet size="S" aria-label="Add a note to this line" onPress={onNote}><NoteIcon /></ActionButton>}
        {!editing && <ActionButton isQuiet size="S" aria-label="Edit this line" onPress={onEdit}><Edit /></ActionButton>}
      </div>
    </div>
  );
});

const timeButton = style({
  font: 'code-xs',
  color: 'neutral-subdued',
  backgroundColor: 'transparent',
  borderWidth: 0,
  padding: 4,
  cursor: 'pointer',
  whiteSpace: 'nowrap',
  borderRadius: 'sm'
});
