// Notices on this phone, tablet or browser while Fusion is closed (ADR-199): Web Push. The browser asks its maker's
// service for an address, and this computer's Fusion sends each notice there, locked for this device.
import {post} from '../api';

export interface PushDevice {
  id: string;
  name: string;
  added: number;
  told: number | null;
  problem: string | null;
  gone: boolean;
  through: string;
  origin: string;
}
export interface PushView {
  key: string;
  devices: PushDevice[];
  kinds: {kind: string; label: string; on: boolean; usual: boolean}[];
  qr?: string;
  id?: string;
  sent?: boolean;
}

const ID = 'fusion-push-id';
const AT = 'fusion-push-at';
const NOT_NOW = 'fusion-push-not-now';

function kept(k: string): string | null {
  try {
    return localStorage.getItem(k);
  } catch {
    return null;
  }
}
function keep(k: string, v: string | null) {
  try {
    if (v === null) {
      localStorage.removeItem(k);
    } else {
      localStorage.setItem(k, v);
    }
  } catch {
    // (a private window keeps nothing: it's asked again the next time)
  }
}

/** The device this browser was the last time it was turned on here. */
export const thisDevice = () => kept(ID);

export type Kind = 'iPhone' | 'iPad' | 'Android phone' | 'computer';
export function deviceKind(): Kind {
  let ua = navigator.userAgent;
  if (/iPhone|iPod/.test(ua)) {
    return 'iPhone';
  }
  // (an iPad says it's a Mac; a Mac has no touch screen)
  if (/iPad/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1)) {
    return 'iPad';
  }
  return /Android/.test(ua) ? 'Android phone' : 'computer';
}

export function onHomeScreen(): boolean {
  return window.matchMedia('(display-mode: standalone)').matches || (navigator as any).standalone === true;
}

/** Whether this browser can be told: no on an iPhone until Fusion is on the Home Screen, or without https. */
export function canPush(): boolean {
  return window.isSecureContext && 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;
}

/** Whether this page is on the computer Fusion runs on (its own pop-ups do there). */
export function atHome(): boolean {
  return ['localhost', '127.0.0.1', '[::1]'].includes(window.location.hostname);
}

async function subscribe(key: string): Promise<PushSubscription> {
  await navigator.serviceWorker.register('/notify-sw.js');
  let reg = await navigator.serviceWorker.ready;
  let old = await reg.pushManager.getSubscription();
  if (old) {
    let theirs = old.options?.applicationServerKey;
    let same = theirs && btoa(String.fromCharCode(...new Uint8Array(theirs))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '') === key;
    if (same) {
      return old;
    }
    await old.unsubscribe();
  }
  return reg.pushManager.subscribe({userVisibleOnly: true, applicationServerKey: key});
}

async function send(sub: PushSubscription): Promise<PushView> {
  let v = await post<PushView>('/api/push/devices', {
    subscription: sub.toJSON(), name: deviceKind() === 'computer' ? 'Browser' : deviceKind(), origin: window.location.origin, id: thisDevice()
  });
  keep(ID, v.id || null);
  keep(AT, sub.endpoint);
  return v;
}

/** Turn notices on here. Call it straight from a press: an iPhone only asks then. */
export async function turnOn(key: string): Promise<PushView> {
  let said = await Notification.requestPermission();
  if (said !== 'granted') {
    throw new Error(deviceKind() === 'computer' ? 'This browser blocks Fusion’s notices: allow them in its settings for this site.'
      : 'Notices are off for Fusion on this device: allow them in Settings › Notifications › Fusion, then try again.');
  }
  return send(await subscribe(key));
}

/** This browser is told no more. */
export async function turnOff() {
  let reg = 'serviceWorker' in navigator ? await navigator.serviceWorker.getRegistration('/notify-sw.js') : null;
  await (await reg?.pushManager?.getSubscription())?.unsubscribe();
  keep(ID, null);
  keep(AT, null);
}

/** A device's address changes now and then: Fusion hears of the new one when it's opened there. */
export async function keepTold(key: () => Promise<string>) {
  if (!thisDevice() || !canPush() || Notification.permission !== 'granted') {
    return;
  }
  let reg = await navigator.serviceWorker.getRegistration('/notify-sw.js');
  let sub = await reg?.pushManager.getSubscription();
  if (!sub || sub.endpoint !== kept(AT)) {
    await send(sub || await subscribe(await key()));
  }
}

export const notNow = () => keep(NOT_NOW, '1');
/** Whether to offer it when Fusion opens: from the Home Screen of a phone, not turned on and not put off yet. */
export const offerHere = () => deviceKind() !== 'computer' && onHomeScreen() && canPush() && !atHome()
  && Notification.permission !== 'denied' && !thisDevice() && !kept(NOT_NOW);
