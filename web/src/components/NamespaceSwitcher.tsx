// The namespace switcher in the header (ADR-076): the open namespace (Work, Home...) and the list, dragged to
// reorder; one picked switches (the server restarts on it and the page reloads); Alt+1..9 (Option on a Mac) switch
// from anywhere. New namespace: type a name, Enter makes it and switches. Rename by double-click, delete with undo.
import {useCallback, useEffect, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Popover} from '@react-spectrum/s2/Popover';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import ChevronDown from '@react-spectrum/s2/icons/ChevronDown';
import {del, get, patch, post, put} from '../api';
import {RailButton} from '../shell/RailButton';

export interface Space {
  id: string;
  name: string;
  color: string;
  index: number;
  open: boolean;
  active: boolean;
  recordings?: number;
}
export interface SpaceList {
  open: string;
  active: string;
  spaces: Space[];
  trash: {id: string; name: string}[];
}

const MAC = /Mac|iPhone|iPad/.test(navigator.platform);
const KEY = MAC ? '⌥' : 'Alt+';

/** Ask the server to open namespace `id`, then wait for it to come back on it and reload the page. */
export async function switchTo(id: string, name: string) {
  let r = await post<{restarting: boolean}>(`/api/namespaces/${encodeURIComponent(id)}/use`);
  if (!r.restarting) {
    return;
  }
  document.body.setAttribute('data-switching', name);
  let until = Date.now() + 90_000;
  // the old server answers until it stops: wait until the new one says it's open
  while (Date.now() < until) {
    await new Promise(res => setTimeout(res, 700));
    try {
      let l = await get<SpaceList>('/api/namespaces');
      if (l.open === id) {
        window.location.reload();
        return;
      }
    } catch {
      // restarting: not answering for a moment
    }
  }
  document.body.removeAttribute('data-switching');
  ToastQueue.negative(`${name} didn't open within a minute and a half. Check that Fusion is running, then try again.`);
}

function Dot({color}: {color: string}) {
  return <span className="fu-nsdot" style={color ? {background: color} : undefined} aria-hidden />;
}

/** `rail`: the item in a computer's rail (the space's first letter in its colour, over its name). */
export function NamespaceSwitcher({rail}: {rail?: boolean}) {
  let [list, setList] = useState<SpaceList | null>(null);
  let [open, setOpen] = useState(false);
  let [name, setName] = useState('');
  let [editing, setEditing] = useState<string | null>(null);
  let [dragging, setDragging] = useState<string | null>(null);
  let [busy, setBusy] = useState(false);
  let input = useRef<HTMLInputElement>(null);

  let load = useCallback(() => get<SpaceList>('/api/namespaces').then(l => {
    setList(l);
    return l;
  }).catch(() => null), []);
  // an address with ?ns=<id> (a search result from another namespace) opens in that namespace: switch to it, and
  // once it's open take the ?ns= off
  useEffect(() => {
    load().then(l => {
      let want = new URLSearchParams(window.location.search).get('ns');
      if (!l || !want) {
        return;
      }
      let s = l.spaces.find(x => x.id === want);
      if (s && !s.open) {
        setBusy(true);
        switchTo(s.id, s.name).catch(e => ToastQueue.negative(String(e))).finally(() => setBusy(false));
      } else {
        let u = new URL(window.location.href);
        u.searchParams.delete('ns');
        window.history.replaceState(window.history.state, '', u.pathname + u.search + u.hash);
      }
    });
  }, [load]);
  useEffect(() => {
    if (open) {
      load();
    }
  }, [open, load]);

  let go = useCallback(async (s: Space) => {
    if (s.open || busy) {
      return;
    }
    setBusy(true);
    setOpen(false);
    try {
      await switchTo(s.id, s.name);
    } catch (e) {
      ToastQueue.negative(`Couldn't switch to ${s.name}: ${e instanceof Error ? e.message : e}`);
    } finally {
      setBusy(false);
    }
  }, [busy]);

  // Alt+1..9 (Option on a Mac): the namespace in that place
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      if (!e.altKey || e.ctrlKey || e.metaKey || !/^Digit[1-9]$/.test(e.code)) {
        return;
      }
      let t = e.target as HTMLElement | null;
      if (t && (t.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(t.tagName))) {
        return;
      }
      let s = list?.spaces[Number(e.code.slice(5)) - 1];
      if (s) {
        e.preventDefault();
        go(s);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [list, go]);

  let current = list?.spaces.find(s => s.open);

  let create = async () => {
    let n = name.trim();
    if (!n) {
      return;
    }
    try {
      let r = await post<{space: Space}>('/api/namespaces', {name: n});
      setName('');
      await go({...r.space, index: 0, open: false, active: false});
    } catch (e) {
      ToastQueue.negative(e instanceof Error ? e.message : String(e));
    }
  };

  let rename = async (s: Space, next: string) => {
    setEditing(null);
    if (!next.trim() || next.trim() === s.name) {
      return;
    }
    try {
      await patch(`/api/namespaces/${encodeURIComponent(s.id)}`, {name: next.trim()});
      load();
    } catch (e) {
      ToastQueue.negative(e instanceof Error ? e.message : String(e));
    }
  };

  let remove = async (s: Space) => {
    try {
      await del(`/api/namespaces/${encodeURIComponent(s.id)}`);
      load();
      ToastQueue.neutral(`${s.name} moved to the trash`, {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => post(`/api/namespaces/${encodeURIComponent(s.id)}/restore`).then(load)
      });
    } catch (e) {
      ToastQueue.negative(e instanceof Error ? e.message : String(e));
    }
  };

  let drop = async (onto: string) => {
    if (!list || !dragging || dragging === onto) {
      setDragging(null);
      return;
    }
    let ids = list.spaces.map(s => s.id).filter(id => id !== dragging);
    ids.splice(ids.indexOf(onto), 0, dragging);
    setDragging(null);
    // shown at once, then as the server keeps it
    setList({...list, spaces: ids.map((id, i) => ({...list.spaces.find(s => s.id === id)!, index: i + 1}))});
    try {
      setList(await put<SpaceList>('/api/namespaces/order', {order: ids}));
    } catch (e) {
      ToastQueue.negative(e instanceof Error ? e.message : String(e));
      load();
    }
  };

  return (
    <DialogTrigger isOpen={open} onOpenChange={o => {
      setOpen(o);
      if (o) {
        setTimeout(() => input.current?.focus(), 50);
      }
    }}>
      {rail ? (
        <RailButton label={`Namespace: ${current?.name || 'Main'}. Switch namespace`}
          icon={<span className="fu-raildisc" data-letter={(current?.name || 'Main').slice(0, 1).toUpperCase()} style={current?.color ? {boxShadow: `inset 0 0 0 3px ${current.color}`} : undefined} />}>
          {busy ? 'Switching…' : current?.name || 'Main'}
        </RailButton>
      ) : <ActionButton isQuiet UNSAFE_className="fu-nsbtn" aria-label={`Namespace: ${current?.name || 'Main'}. Switch namespace`}>
        <Text><span className="fu-nslabel"><Dot color={current?.color || ''} />{busy ? 'Switching…' : current?.name || 'Main'}</span></Text>
        <ChevronDown />
      </ActionButton>}
      <Popover placement={rail ? 'right bottom' : 'bottom start'}>
        <div className="fu-ns" role="region" aria-label="Namespaces">
          <div className={style({font: 'title-sm', paddingBottom: 4})}>Namespaces</div>
          <div className={style({font: 'body-2xs', color: 'neutral-subdued', paddingBottom: 8})}>
            Each keeps its own recordings, files, people, workflows and settings. Drag to reorder.
          </div>
          <ul className="fu-nslist">
            {list?.spaces.map(s => (
              <li key={s.id} draggable={editing !== s.id}
                data-open={s.open || undefined} data-dragging={dragging === s.id || undefined}
                onDragStart={e => {
                  setDragging(s.id);
                  e.dataTransfer.effectAllowed = 'move';
                  e.dataTransfer.setData('text/plain', s.id);
                }}
                onDragOver={e => {
                  if (dragging) {
                    e.preventDefault();
                  }
                }}
                onDrop={e => {
                  e.preventDefault();
                  drop(s.id);
                }}
                onDragEnd={() => setDragging(null)}>
                <span className="fu-nsgrip" aria-hidden>⋮⋮</span>
                <Dot color={s.color} />
                {editing === s.id ? (
                  <input className="fu-nsedit" defaultValue={s.name} autoFocus aria-label={`Rename ${s.name}`}
                    onBlur={e => rename(s, e.currentTarget.value)}
                    onKeyDown={e => {
                      if (e.key === 'Enter') {
                        rename(s, e.currentTarget.value);
                      } else if (e.key === 'Escape') {
                        setEditing(null);
                      }
                    }} />
                ) : (
                  <button type="button" className="fu-nsname" onClick={() => go(s)} onDoubleClick={() => setEditing(s.id)}
                    title={s.open ? 'Open now. Double-click to rename' : `Switch to ${s.name}. Double-click to rename`}>
                    <span>{s.name}</span>
                    {s.recordings !== undefined && <span className="fu-nscount">{s.recordings.toLocaleString()}</span>}
                  </button>
                )}
                {s.index <= 9 && <kbd className="fu-nskey">{KEY}{s.index}</kbd>}
                {!s.open && s.id !== 'default' && (
                  <button type="button" className="fu-nsx" aria-label={`Delete ${s.name}`} title="Delete (you can undo)"
                    onClick={() => remove(s)}>×</button>
                )}
              </li>
            ))}
          </ul>
          <form className="fu-nsnew" onSubmit={e => {
            e.preventDefault();
            create();
          }}>
            <input ref={input} value={name} onChange={e => setName(e.target.value)} placeholder="New namespace, such as Work"
              aria-label="New namespace's name" maxLength={60} />
            <button type="submit" disabled={!name.trim()}>Make and open</button>
          </form>
        </div>
      </Popover>
    </DialogTrigger>
  );
}
