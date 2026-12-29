// Notifications (pytts/notify.py): the bell's list, the settings, and pop-ups. A pop-up shows as a toast while
// this page is in front, as the system's notification (when allowed) while it isn't, and not at all while the
// desktop app is showing them itself.
import {useCallback, useEffect, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get, post, put} from '../api';
import {useEvents} from '../events';
import {navigate} from '../router';

export type Level = 'off' | 'app' | 'popup' | 'both';
export const LEVELS: Level[] = ['off', 'app', 'popup', 'both'];
export const LEVEL_LABEL: Record<Level, string> = {off: 'Off', app: 'In the app', popup: 'Pop-ups only', both: 'In the app and pop-ups'};

export interface Note {
  id: number;
  kind: string;
  title: string;
  body: string;
  link: string | null;
  created: number;
  updated: number;
  count: number;
  read: boolean;
  listed: boolean;
  popup: boolean;
  seq: number;
}
export interface NoteList {
  items: Note[];
  unread: number;
  desktop: boolean;
  quiet: boolean;
}
export interface KindInfo {
  kind: string;
  label: string;
  help: string;
  default: Level;
}
export interface NotifySettings {
  kinds: Record<string, Level>;
  quiet: {on: boolean; from: string; to: string};
  group_minutes: number;
  collections: Record<string, Level>;
  folders: Record<string, Level>;
  voices: string[];
  low_disk_gb: number;
  kinds_info: KindInfo[];
  levels: Level[];
  folder_kinds: string[];
  collection_kinds: string[];
  quiet_now: boolean;
}

export function saveSettings(change: Partial<Omit<NotifySettings, 'kinds_info' | 'levels' | 'folder_kinds' | 'collection_kinds' | 'quiet_now'>> | Record<string, unknown>) {
  return put<NotifySettings>('/api/notifications/settings', change).then(s => {
    window.dispatchEvent(new CustomEvent('fusion:notify-settings', {detail: s}));
    return s;
  });
}

/** The settings, kept current when any part of the app changes them. */
export function useNotifySettings() {
  let [data, setData] = useState<NotifySettings | null>(null);
  let [error, setError] = useState<string | null>(null);
  let load = useCallback(() => {
    get<NotifySettings>('/api/notifications/settings').then(s => {
      setData(s);
      setError(null);
    }, e => setError(String(e?.message || e)));
  }, []);
  useEffect(() => {
    load();
    let on = (e: Event) => setData((e as CustomEvent<NotifySettings>).detail);
    window.addEventListener('fusion:notify-settings', on);
    return () => window.removeEventListener('fusion:notify-settings', on);
  }, [load]);
  return {data, error, reload: load, setData};
}

/** The bell: how many are unread (from the event stream as they come), and the list when it's open. */
export function useNotes(open: boolean) {
  let [list, setList] = useState<NoteList | null>(null);
  let [unread, setUnread] = useState(0);
  let openRef = useRef(open);
  openRef.current = open;
  let load = useCallback(() => {
    get<NoteList>('/api/notifications?limit=50').then(l => {
      setList(l);
      setUnread(l.unread);
    }, () => {});
  }, []);
  useEffect(() => {
    load();
  }, [load]);
  useEffect(() => {
    if (open) {
      load();
    }
  }, [open, load]);
  useEvents(ev => {
    if (ev?.type !== 'notify') {
      return;
    }
    if (typeof ev.unread === 'number') {
      setUnread(ev.unread);
    }
    if (openRef.current || ev.note) {
      load();
    }
  });
  let read = async (ids: number[] | 'all') => {
    let r = await post<{unread: number}>('/api/notifications/read', ids === 'all' ? {all: true} : {ids});
    setUnread(r.unread);
    setList(l => l && {...l, unread: r.unread, items: l.items.map(n => (ids === 'all' || ids.includes(n.id) ? {...n, read: true} : n))});
  };
  let dismiss = async (ids: number[] | 'read') => {
    let r = await post<{unread: number}>('/api/notifications/dismiss', ids === 'read' ? {read: true} : {ids});
    setUnread(r.unread);
    setList(l => l && {...l, unread: r.unread, items: l.items.filter(n => (ids === 'read' ? !n.read : !ids.includes(n.id)))});
  };
  return {list, unread, reload: load, read, dismiss};
}

/** Whether this browser may show pop-ups: 'granted', 'denied', 'default' (not asked yet) or 'unsupported'. */
export function popupPermission(): NotificationPermission | 'unsupported' {
  return typeof window !== 'undefined' && 'Notification' in window ? Notification.permission : 'unsupported';
}

let worker: ServiceWorkerRegistration | null = null;

/** An approval's pop-up with Approve and Reject on it, where the browser can (a service worker shows it); false: the
 * plain one is shown instead. */
function popWithButtons(n: Note): boolean {
  // (its link opens the request: /approvals?id=12)
  let approval = n.kind === 'approval' ? Number(new URLSearchParams((n.link || '').split('?')[1]).get('id')) : 0;
  if (!approval || !worker?.active) {
    return false;
  }
  worker.showNotification(n.title, {
    body: n.body || undefined, tag: `fusion-${n.id}`, requireInteraction: true, data: {approval, link: n.link, note: n.id},
    // (`actions` is missing from TypeScript's own list of options)
    ...({actions: [{action: 'approve', title: 'Approve'}, {action: 'reject', title: 'Reject'}]} as object)
  }).catch(() => {});
  return true;
}

/** Pop-ups, once for the whole app. */
export function usePopups() {
  useEffect(() => {
    let sw = 'serviceWorker' in navigator ? navigator.serviceWorker : null;
    let maxed = Number((window as any).Notification?.maxActions ?? 0);
    if (!sw) {
      return;
    }
    if (maxed >= 2) {
      sw.register('/notify-sw.js').then(r => { worker = r; }).catch(() => {});
    }
    // (a phone has the worker for the notices it's sent, without the buttons)
    let opened = (e: MessageEvent) => {
      if (e.data?.type === 'fusion-open' && typeof e.data.link === 'string') {
        navigate(e.data.link);
      }
    };
    sw.addEventListener('message', opened);
    return () => sw.removeEventListener('message', opened);
  }, []);
  useEvents(ev => {
    if (ev?.type !== 'notify' || !ev.popup || !ev.note || ev.desktop) {
      return;
    }
    let n: Note = ev.note;
    let open = () => {
      post('/api/notifications/read', {ids: [n.id]}).catch(() => {});
      if (n.link) {
        navigate(n.link);
      }
    };
    if (document.visibilityState === 'visible' && document.hasFocus()) {
      ToastQueue.info(n.body ? `${n.title}: ${n.body}` : n.title, {
        timeout: 8000, actionLabel: n.link ? 'Open' : undefined, onAction: n.link ? open : undefined, shouldCloseOnAction: true
      });
    } else if (popupPermission() === 'granted') {
      if (popWithButtons(n)) {
        return;
      }
      try {
        let pop = new Notification(n.title, {body: n.body || undefined, tag: `fusion-${n.id}`});
        pop.onclick = () => {
          window.focus();
          open();
          pop.close();
        };
      } catch {
        // (a browser that only shows them from a service worker: the bell has it)
      }
    }
  });
}
