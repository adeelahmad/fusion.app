// The files waiting for the next run of watched files: drag to reorder (or select and move to the top), skip
// some. A run takes the first `batch` of them; the rest keep their order here.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {ListView, ListViewItem} from '@react-spectrum/s2/ListView';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {useDragAndDrop} from '@react-spectrum/s2/useDragAndDrop';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import type {Selection} from '@react-spectrum/s2/ListView';
import {post} from '../api';
import {plural, size} from '../format';

export interface QueueItem {file: string; size?: number | null; known_only?: boolean}

export function QueueList({queue, inRun, batch, onChanged}: {queue: QueueItem[]; inRun?: string[]; batch?: number; onChanged?: () => void}) {
  let [items, setItems] = useState<QueueItem[]>(queue);
  let [selected, setSelected] = useState<Selection>(new Set());
  let [dragging, setDragging] = useState(false);
  useEffect(() => {
    if (!dragging) {
      setItems(queue);
    }
  }, [JSON.stringify(queue.map(q => q.file)), dragging]);
  let send = async (body: any, what: string) => {
    try {
      let got = await post<any>('/api/watch/queue', body);
      setItems(got.queue);
      if (what) {
        ToastQueue.positive(what, {timeout: 2000});
      }
      onChanged?.();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let {dragAndDropHooks} = useDragAndDrop({
    getItems: keys => [...keys].map(k => ({'text/plain': String(k)})),
    onDragStart: () => setDragging(true),
    onDragEnd: () => setDragging(false),
    onReorder(e) {
      let moving = items.filter(i => e.keys.has(i.file));
      let rest = items.filter(i => !e.keys.has(i.file));
      let at = rest.findIndex(i => i.file === e.target.key);
      if (at < 0) {
        return;
      }
      let next = [...rest.slice(0, e.target.dropPosition === 'after' ? at + 1 : at), ...moving, ...rest.slice(e.target.dropPosition === 'after' ? at + 1 : at)];
      setItems(next);
      send({order: next.map(i => i.file)}, '');
    }
  });
  let picked = selected === 'all' ? items.map(i => i.file) : [...selected].map(String);
  let folder = (p: string) => p.split('/').slice(0, -1).join('/');
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      {!!inRun?.length && (
        <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
          {`The run going now has ${plural(inRun.length, 'file')}`}: {inRun.slice(0, 6).map(p => p.split('/').pop()).join(', ')}{inRun.length > 6 ? ', …' : ''}
        </span>
      )}
      <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
        <span className={style({font: 'body-sm'})}>
          {items.length ? `${plural(items.length, 'file')} waiting${batch ? `; the next run takes the first ${Math.min(batch, items.length)}` : ''}. Drag to change the order.` : 'Nothing waiting for the next run.'}
        </span>
        <ActionButton size="S" isDisabled={!picked.length} onPress={() => send({order: picked}, 'Moved to the top')}>Move to the top</ActionButton>
        <ActionButton size="S" isDisabled={!picked.length} onPress={() => {
          send({skip: picked}, `Skipped ${plural(picked.length, 'file')}`);
          setSelected(new Set());
        }}>Skip</ActionButton>
      </div>
      {items.length > 0 && (
        <ListView aria-label="Files waiting for the next run" items={items} selectionMode="multiple" selectedKeys={selected} onSelectionChange={setSelected}
          dragAndDropHooks={dragAndDropHooks} styles={style({width: 'full'})} UNSAFE_style={{height: Math.min(360, 16 + items.length * 56)}}>
          {item => (
            <ListViewItem id={item.file} textValue={item.file}>
              <Text>{`${items.indexOf(item) + 1}. ${item.file.split('/').pop()}`}</Text>
              <Text slot="description">{`${folder(item.file)}${item.size ? ` · ${size(item.size)}` : ''}${item.known_only ? ' · known voices only' : ''}${batch && items.indexOf(item) < batch ? ' · next run' : ''}`}</Text>
            </ListViewItem>
          )}
        </ListView>
      )}
    </div>
  );
}
