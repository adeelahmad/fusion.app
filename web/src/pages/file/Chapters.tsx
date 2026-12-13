// Chapters: yours, the AI's (the chapters workflow), or worked out from the transcript (longest pauses near
// even times, titled by the words that set each part apart). Pick one to jump there; edit them in a dialog.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {MenuTrigger, Menu, MenuItem} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import Delete from '@react-spectrum/s2/icons/Delete';
import More from '@react-spectrum/s2/icons/More';
import {del, put} from '../../api';
import {clock, parseStamp} from '../../format';

export interface Chapter {
  t: number;
  title: string;
  text?: string;
}
export interface Chapters {
  source: 'yours' | 'ai' | 'auto';
  items: Chapter[];
  doc?: {id: number; model: string; created: number};
}

export function currentChapter(items: Chapter[], t: number) {
  let at = -1;
  for (let i = 0; i < items.length; i++) {
    if (items[i].t <= t + 0.25) {
      at = i;
    }
  }
  return at;
}

const SOURCE = {yours: 'Yours', ai: 'From the AI', auto: 'Worked out from the transcript'};

export function ChapterList({fileId, chapters, time, onSeek, onChanged, onMakeWithAI, aiReady, compact}: {
  fileId: number; chapters: Chapters | null; time: number; onSeek: (t: number) => void; onChanged: () => void;
  onMakeWithAI: () => void; aiReady: boolean; compact?: boolean;
}) {
  let [editing, setEditing] = useState(false);
  let items = chapters?.items || [];
  let at = currentChapter(items, time);
  return (
    <nav aria-label="Chapters" className={style({display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0})}>
      <div className={style({display: 'flex', alignItems: 'center', gap: 8})}>
        <span className={style({font: 'detail-sm', color: 'neutral-subdued', flexGrow: 1})}>Chapters <span className={style({fontWeight: 'normal'})}>{items.length || ''}</span></span>
        <MenuTrigger>
          <ActionButton isQuiet size="S" aria-label="Chapter options"><More /></ActionButton>
          <Menu onAction={async k => {
            if (k === 'edit') {
              setEditing(true);
            } else if (k === 'ai') {
              onMakeWithAI();
            } else if (k === 'reset') {
              try {
                await del(`/api/files/${fileId}/chapters`);
                onChanged();
              } catch (e: any) {
                ToastQueue.negative(e.message);
              }
            }
          }}>
            <MenuItem id="edit"><Text>Edit chapters…</Text></MenuItem>
            <MenuItem id="ai" isDisabled={!aiReady}><Text>Make them with AI</Text></MenuItem>
            {chapters?.source === 'yours' ? <MenuItem id="reset"><Text>Use the AI's or worked-out ones</Text></MenuItem> : null}
          </Menu>
        </MenuTrigger>
      </div>
      {chapters && <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{SOURCE[chapters.source]}</span>}
      <ol className={compact ? compactList : fullList}>
        {items.map((c, i) => (
          <li key={i} className={style({listStyleType: 'none'})}>
            <button type="button" onClick={() => onSeek(c.t)} aria-current={i === at ? 'true' : undefined}
              className={chapterButton({isCurrent: i === at})} title={c.text || c.title}>
              <span className={style({font: 'ui-sm', color: 'neutral-subdued', minWidth: 16})}>{i + 1}</span>
              <span className={style({display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0})}>
                <span className={style({font: 'ui', fontWeight: 'bold', overflowWrap: 'anywhere'})}>{c.title}</span>
                <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{clock(c.t)}</span>
              </span>
            </button>
          </li>
        ))}
      </ol>
      <DialogContainer onDismiss={() => setEditing(false)}>
        {editing && <EditChapters fileId={fileId} items={items} time={time} onSaved={onChanged} />}
      </DialogContainer>
    </nav>
  );
}

const fullList = style({margin: 0, padding: 0, display: 'flex', flexDirection: 'column', gap: 4});
const compactList = style({margin: 0, padding: 0, display: 'flex', flexDirection: 'row', gap: 8, overflowX: 'auto'});

const chapterButton = style({
  display: 'flex',
  gap: 12,
  alignItems: 'start',
  width: 'full',
  textAlign: 'start',
  padding: 8,
  borderRadius: 'lg',
  borderWidth: 0,
  cursor: 'pointer',
  color: 'neutral',
  backgroundColor: {default: 'transparent', isCurrent: 'gray-100', isHovered: 'gray-100'}
});

function EditChapters({fileId, items, time, onSaved}: {fileId: number; items: Chapter[]; time: number; onSaved: () => void}) {
  let [rows, setRows] = useState(items.map(c => ({at: clock(c.t), title: c.title, text: c.text || ''})));
  let bad = rows.some(r => r.title.trim() && parseStamp(r.at) == null);
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">Chapters</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              {rows.map((r, i) => (
                <div key={i} className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
                  <TextField label={i === 0 ? 'Starts at' : undefined} aria-label="Starts at" value={r.at} styles={style({width: 96})}
                    isInvalid={!!r.title.trim() && parseStamp(r.at) == null}
                    onChange={v => setRows(rows.map((x, j) => (j === i ? {...x, at: v} : x)))} />
                  <TextField label={i === 0 ? 'Title' : undefined} aria-label="Title" value={r.title} styles={style({flexGrow: 1})}
                    onChange={v => setRows(rows.map((x, j) => (j === i ? {...x, title: v} : x)))} />
                  <TextField label={i === 0 ? 'What it covers' : undefined} aria-label="What it covers" value={r.text} styles={style({flexGrow: 2})}
                    onChange={v => setRows(rows.map((x, j) => (j === i ? {...x, text: v} : x)))} />
                  <ActionButton isQuiet aria-label="Remove this chapter" onPress={() => setRows(rows.filter((_, j) => j !== i))}><Delete /></ActionButton>
                </div>
              ))}
              <div>
                <ActionButton onPress={() => setRows([...rows, {at: clock(time), title: '', text: ''}])}><Add /><Text>Add one at {clock(time)}</Text></ActionButton>
              </div>
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={bad} onPress={async () => {
              try {
                await put(`/api/files/${fileId}/chapters`, {items: rows.filter(r => r.title.trim()).map(r => ({t: parseStamp(r.at) || 0, title: r.title.trim(), text: r.text.trim()}))});
                ToastQueue.positive('Chapters saved', {timeout: 3000});
                close();
                onSaved();
              } catch (e: any) {
                ToastQueue.negative(e.message);
              }
            }}>Save</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
