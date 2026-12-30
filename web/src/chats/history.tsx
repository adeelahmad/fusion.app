// The Chats page's list (ADR-220): every chat, Fusion's own and those brought in, searched by any word in it, narrowed to
// an app or the starred ones, and each named, starred, exported or deleted from its own menu.
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, Dialog, Heading} from '@react-spectrum/s2/Dialog';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import More from '@react-spectrum/s2/icons/More';
import {useCallback, useEffect, useMemo, useState} from 'react';
import {ChatSummary, post, put, qs, useApi} from '../api';
import {plural} from '../format';
import {CHATS_CHANGED, chatsChanged} from './bring';
import './chats.css';

export interface ChatHead extends ChatSummary {starred: boolean; source: string; url: string; snippet?: string}
interface Page {chats: ChatHead[]; total: number; sources: Record<string, number>}

const APPS: Record<string, string> = {fusion: 'Fusion', chatgpt: 'ChatGPT', claude: 'Claude', gemini: 'Gemini', other: 'Another app'};
export const appName = (source: string) => APPS[source] || source;

const STEP = 60;

export function useHistory(on: boolean, first = '') {
  let [q, setQ] = useState(first);
  let [asked, setAsked] = useState(first);
  let [show, setShow] = useState('all');
  let [limit, setLimit] = useState(STEP);
  useEffect(() => {
    let t = setTimeout(() => setAsked(q.trim()), q.trim() ? 250 : 0);
    return () => clearTimeout(t);
  }, [q]);
  useEffect(() => setLimit(STEP), [asked, show]);
  let r = useApi<Page>(on ? `/api/ask/history${qs({own: 1, q: asked || undefined, source: show === 'all' || show === 'starred' ? undefined : show, starred: show === 'starred' ? 1 : undefined, limit})}` : null);
  let reload = r.reload;
  useEffect(() => {
    if (on) {
      window.addEventListener(CHATS_CHANGED, reload);
      return () => window.removeEventListener(CHATS_CHANGED, reload);
    }
  }, [on, reload]);
  let sources = r.data?.sources || {};
  let kinds = useMemo(() => Object.keys(APPS).filter(k => sources[k]), [r.data]);
  let more = useCallback(() => setLimit(n => Math.min(n + STEP * 3, 500)), []);
  return {
    chats: r.data?.chats || [], total: r.data?.total || 0, sources, kinds, loading: r.loading && !r.data, error: r.error,
    q, setQ, asked, show, setShow, more, canMore: (r.data?.chats.length || 0) < Math.min(r.data?.total || 0, 500), reload,
    /** What Export all takes: what's shown. */
    all: (asked ? (r.data?.chats || []).map(c => c.id) : show === 'all' ? 'all' : show === 'starred' ? 'starred' : `from:${show}`) as number[] | string
  };
}
export type Histories = ReturnType<typeof useHistory>;

export function HistoryFilter({h}: {h: Histories}) {
  let count = h.kinds.reduce((n, k) => n + h.sources[k], 0);
  return (
    <>
      <input type="search" className="fu-chatfind" aria-label="Search your chats" placeholder="Search your chats" value={h.q} onChange={e => h.setQ(e.target.value)}
        onKeyDown={e => {
          if (e.key === 'Escape' && h.q) {
            e.stopPropagation();
            h.setQ('');
          }
        }} />
      {count > 0 && (
        <select className="fu-chatfrom" aria-label="Which chats" value={h.show} onChange={e => h.setShow(e.target.value)}>
          <option value="all">{`All chats (${count.toLocaleString()})`}</option>
          <option value="starred">Starred</option>
          {(h.kinds.length > 1 || h.kinds[0] !== 'fusion') && h.kinds.map(k => <option key={k} value={k}>{`${k === 'fusion' ? 'Begun in Fusion' : `From ${k === 'other' ? 'another app' : appName(k)}`} (${h.sources[k].toLocaleString()})`}</option>)}
        </select>
      )}
      {h.asked && <span role="status" className="fu-chatcount">{h.total ? plural(h.total, 'chat') : `No chat has “${h.asked}” in it.`}</span>}
      {!h.asked && h.show === 'starred' && !h.total && <span className="fu-chatcount">Star a chat from its menu to keep it here.</span>}
    </>
  );
}

export async function starChat(id: number, starred: boolean) {
  try {
    await put(`/api/ask/chats/${id}`, {starred});
    chatsChanged();
  } catch (e: any) {
    ToastQueue.negative(e.message, {timeout: 6000});
  }
}

export type ChatAct = {kind: 'rename' | 'delete'; chats: {id: number; title: string}[]};

/** A chat's own menu. */
export function ChatMenu({c, onAct, onExport, quiet}: {c: ChatHead; onAct: (a: ChatAct) => void; onExport: () => void; quiet?: boolean}) {
  let title = c.title || `chat ${c.id}`;
  return (
    <MenuTrigger>
      <ActionButton size={quiet ? 'S' : undefined} isQuiet aria-label={`More for ${title}`}><More /></ActionButton>
      <Menu onAction={k => {
        if (k === 'star') {
          void starChat(c.id, !c.starred);
        } else if (k === 'export') {
          onExport();
        } else if (k === 'open') {
          window.open(c.url, '_blank', 'noreferrer');
        } else {
          onAct({kind: k as ChatAct['kind'], chats: [{id: c.id, title}]});
        }
      }}>
        <MenuItem id="rename"><Text slot="label">Rename</Text></MenuItem>
        <MenuItem id="star"><Text slot="label">{c.starred ? 'Remove the star' : 'Star'}</Text></MenuItem>
        <MenuItem id="export"><Text slot="label">Export</Text></MenuItem>
        {/^https:\/\//.test(c.url || '') && <MenuItem id="open"><Text slot="label">{`Open in ${appName(c.source)}`}</Text></MenuItem>}
        <MenuItem id="delete"><Text slot="label">Delete</Text></MenuItem>
      </Menu>
    </MenuTrigger>
  );
}

/** Rename and Delete (inside a DialogContainer). */
export function ChatActDialog({act, onGone}: {act: ChatAct; onGone: (ids: number[]) => void}) {
  let [name, setName] = useState(act.chats[0]?.title || '');
  let [error, setError] = useState('');
  let n = act.chats.length;
  if (act.kind === 'delete') {
    return (
      <AlertDialog title={n === 1 ? 'Delete this chat?' : `Delete ${n} chats?`} variant="destructive" primaryActionLabel="Delete" cancelLabel="Cancel"
        onPrimaryAction={async () => {
          let ids = act.chats.map(c => c.id);
          try {
            await post('/api/ask/chats/remove', {chats: ids});
            onGone(ids);
            ToastQueue.positive(`${plural(n, 'chat')} deleted`, {timeout: 5000});
          } catch (e: any) {
            ToastQueue.negative(`Not deleted: ${e.message}`, {timeout: 8000});
          }
          chatsChanged();
        }}>
        {`${n === 1 ? `“${act.chats[0].title}”, with` : 'With'} the files in ${n === 1 ? 'it' : 'them'}. This can’t be undone. Collections and reports made from ${n === 1 ? 'it' : 'them'} stay.`}
      </AlertDialog>
    );
  }
  return (
    <Dialog size="S">
      {({close}) => {
        let save = async () => {
          try {
            await put(`/api/ask/chats/${act.chats[0].id}`, {title: name.trim()});
            chatsChanged();
            close();
          } catch (e: any) {
            setError(e.message);
          }
        };
        return (
          <>
            <Heading slot="title">Rename this chat</Heading>
            <Content>
              <form onSubmit={e => {
                e.preventDefault();
                void save();
              }}>
                <TextField label="Name" autoFocus value={name} onChange={setName} maxLength={200} isInvalid={!!error} errorMessage={error} UNSAFE_style={{width: '100%'}} />
              </form>
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isDisabled={!name.trim()} onPress={() => void save()}>Rename</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}

const PICTURE = /\.(png|jpe?g|gif|webp|avif)$/i;

/** The files with a message. `chat` is null until the chat is kept. */
export function ChatFiles({chat, files}: {chat: number | null; files?: {name: string; missing?: boolean}[]}) {
  if (!files?.length) {
    return null;
  }
  let at = (name: string) => `/api/ask/chats/${chat}/files/${encodeURIComponent(name)}`;
  let pictures = chat == null ? [] : files.filter(f => !f.missing && PICTURE.test(f.name));
  let rest = files.filter(f => !pictures.includes(f));
  return (
    <div className="fu-chatfiles">
      {pictures.map((f, i) => <a key={i} href={at(f.name)} target="_blank" rel="noreferrer"><img src={at(f.name)} alt={f.name} loading="lazy" /></a>)}
      {rest.length > 0 && (
        <span>
          {'Attached: '}
          {rest.map((f, i) => (
            <span key={i}>
              {i > 0 && ', '}
              {f.missing ? `${f.name} (not in the export)` : chat == null ? f.name : <a href={at(f.name)} target="_blank" rel="noreferrer">{f.name}</a>}
            </span>
          ))}
        </span>
      )}
    </div>
  );
}
