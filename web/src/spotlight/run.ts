// Doing what was picked in the box that finds everything: opening it, copying it, or starting something in the app.
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {api, get, post} from '../api';
import {askAssistant, openAssistant} from '../assistant/dock';
import {pausedUntil, pauseClips, resumeClips} from '../capture/clips';
import {act, PauseOverview} from '../components/Pause';
import {navigate} from '../router';
import {intend} from './intent';
import {Item, remember} from './model';

let scheme: (() => void) | null = null;
/** The page that knows the look says how to switch it (Spotlight.tsx). */
export const canSwitch = (f: (() => void) | null) => {
  scheme = f;
};

/** The clipboard history paused for an hour, or resumed; its page when it's off. */
async function clips() {
  let v = await get<{settings: {on: boolean}; paused: boolean}>('/api/clips/settings');
  if (!v.settings.on) {
    return navigate('/clipboard');
  }
  if (v.paused) {
    await resumeClips();
    ToastQueue.positive('Clipboard history is on again.', {timeout: 4000});
  } else {
    let now = await pauseClips(60) as {until: number};
    ToastQueue.positive(`Clipboard history: ${pausedUntil(now.until).toLowerCase()}. Nothing you copy until then is kept.`, {timeout: 6000});
  }
}

/** Opens an address of the app, or does what one beginning `!` names. `?do=` is taken off: the page is told in memory. */
export function follow(href: string, text = '') {
  switch (href) {
    case '!assistant':
      return openAssistant(true);
    case '!agent':
      return askAssistant(text);
    case '!scheme':
      return scheme?.();
    case '!pause':
      return void get<PauseOverview>('/api/pause').then(p => act(p.here.paused.paused ? 'resume' : 'finish', 'here'), e => ToastQueue.negative(e.message));
    case '!clips':
      return void clips().catch(e => ToastQueue.negative(e.message));
  }
  if (!href.startsWith('/') || href.startsWith('//')) {
    return;
  }
  let url = new URL(href, window.location.origin);
  let what = url.searchParams.get('do');
  if (!what) {
    return navigate(href);
  }
  let rest = Object.fromEntries(url.searchParams);
  if (what === 'ask') {
    url.searchParams.delete('do');
  } else {
    url.search = '';
  }
  intend({...rest, do: what});
  navigate(url.pathname + url.search);
}

async function copy(i: Item) {
  try {
    if (i.picture) {
      let b = await (await fetch(`/api/clips/${i.id}/content`, {credentials: 'same-origin'})).blob();
      await navigator.clipboard.write([new ClipboardItem({[b.type]: b})]);
    } else {
      await navigator.clipboard.writeText(i.cut ? await api<string>(`/api/clips/${i.id}/content`) : i.text || i.title);
    }
    if (i.kind === 'clip') {
      post(`/api/clips/${i.id}/used`).catch(() => {});
    } else if (i.kind === 'entry') {
      post(`/api/dictionary/${i.id}/used`).catch(() => {});
    }
    ToastQueue.positive('Copied.', {timeout: 3000});
  } catch (e: any) {
    ToastQueue.negative(`It couldn’t be copied: ${e?.message || e}`, {timeout: 6000});
  }
}

export const copies = (i: Item) => i.kind === 'answer' || i.kind === 'entry' || i.kind === 'clip';

/** Picks one: words are copied, everything else opens. `open`: opens where copied words are kept instead. */
export function pick(i: Item, open = false) {
  if (copies(i) && !(open && i.href)) {
    return void copy(i);
  }
  remember(i);
  follow(i.href, i.text || '');
}

declare global {
  interface Window {
    /** Quick Search (the Mac app's window) opens and does things here with this; a page of another site can't call it. */
    fusionDo?: (href: string, text?: string) => void;
    /** Find Anything… in the desktop app's menu opens the box with this. */
    fusionFind?: () => void;
  }
}
window.fusionDo = follow;
