// What can be done to photos, here and in the viewer: favourite, delete (to the trash, with Undo), put away, share, save.
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post} from '../api';
import {download, inDesktopApp} from '../download';
import {plural} from '../format';
import {isVideo, Photo} from './model';

interface Done {done: string[]; left: {ref: string; why: string}[]}

const things = (n: number) => plural(n, 'item');
const failed = (e: any) => ToastQueue.negative(e.message);

export async function star(photos: Photo[], on: boolean, changed: (r: string, how: Partial<Photo>) => void) {
  photos.forEach(p => changed(p.r, {s: on ? 1 : undefined}));
  try {
    let r = await post<Done>('/api/files/star', {refs: photos.map(p => p.r), on});
    r.left.forEach(l => changed(l.ref, {s: on ? undefined : 1}));
    if (r.left.length) {
      ToastQueue.negative(r.left[0].why);
    }
  } catch (e) {
    photos.forEach(p => changed(p.r, {s: p.s}));
    failed(e);
  }
}

/** Into the trash, a Live Photo with its moving part: true when any of them went. */
export async function bin(photos: Photo[], after: () => void): Promise<boolean> {
  try {
    let r = await post<Done>('/api/files/trash', {refs: photos.flatMap(p => (p.l ? [p.r, p.l] : [p.r]))});
    let gone = photos.filter(p => r.done.includes(p.r)).length;
    if (gone) {
      ToastQueue.positive(`${things(gone)} moved to the trash`, {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => post('/api/files/restore', {refs: r.done}).then(after, failed)
      });
    }
    if (r.left.length) {
      ToastQueue.negative(`${things(r.left.length)} stayed: ${r.left[0].why}`, {timeout: 8000});
    }
    after();
    return gone > 0;
  } catch (e) {
    failed(e);
    return false;
  }
}

export async function putAway(photos: Photo[], on: boolean, after: () => void) {
  let refs = photos.map(p => p.r);
  let set = (to: boolean) => post('/api/gallery/archive', {refs, on: to}).then(after);
  try {
    await set(on);
    ToastQueue.positive(on ? `${things(refs.length)} put away: in albums and search, not on this page` : `${things(refs.length)} back on the page`, {
      timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => set(!on).catch(failed)
    });
  } catch (e) {
    failed(e);
  }
}

const full = (p: Photo) => (isVideo(p) ? `/api/files/${p.r.slice(1)}/audio?download=1` : `/api/gallery/full/${p.r}`);

export async function save(photos: Photo[]) {
  if (photos.length > 30) {
    ToastQueue.info('That’s a lot to download one by one: only the first 30 are saved. To take many, add them to a collection and copy its files.', {timeout: 9000});
  }
  for (let p of photos.slice(0, 30)) {
    await download(full(p), p.n);
    // (a browser drops downloads that start all at once)
    await new Promise(ok => setTimeout(ok, 250));
  }
}

export const canShare = typeof navigator !== 'undefined' && typeof navigator.canShare === 'function';

/** The phone's or computer's own Share menu, with the photos in it; saved instead where there's none. */
export async function share(photos: Photo[]) {
  if (!canShare || await inDesktopApp()) {
    return save(photos);
  }
  try {
    let files = await Promise.all(photos.slice(0, 20).map(async p => {
      let r = await fetch(full(p), {credentials: 'same-origin'});
      if (!r.ok) {
        throw new Error(`${p.n} couldn’t be read.`);
      }
      let b = await r.blob();
      let name = b.type === 'image/jpeg' ? p.n.replace(/\.[^.]+$/, '') + '.jpg' : p.n;
      return new File([b], name, {type: b.type});
    }));
    if (!navigator.canShare({files})) {
      return save(photos);
    }
    await navigator.share({files});
  } catch (e: any) {
    // (closed without sharing, or the browser wants a fresh press)
    if (e.name === 'NotAllowedError') {
      return save(photos);
    }
    e.name === 'AbortError' || failed(e);
  }
}
