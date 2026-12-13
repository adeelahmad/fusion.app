// Downloads and exports, one way everywhere. A browser saves them itself: a link with `download`, on the page
// while it's clicked. The desktop app's window doesn't save files (it shows text inline, and drops blob links),
// so there Fusion saves the file into the Downloads folder (POST /api/downloads/save) and says where, with a
// button that shows it in Finder / Explorer.
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {ApiError, get, post} from './api';

type Info = {desktop?: boolean; platform?: string};
type Saved = {path: string; name: string; folder: string; bytes: number};

let info: Promise<Info> | null = null;
function about(): Promise<Info> {
  if (!info) {
    info = get<Info>('/api/info').catch(() => {
      info = null;  // asked again next time
      return {};
    });
  }
  return info;
}

/** True in the desktop app's window (its requests carry the token; a browser has the cookie). */
export async function inDesktopApp(): Promise<boolean> {
  return !!(await about()).desktop;
}

function revealLabel(platform?: string) {
  return platform === 'darwin' ? 'Show in Finder' : platform === 'win32' ? 'Show in Explorer' : 'Show in folder';
}

function size(bytes: number) {
  return bytes < 1024 ? `${bytes} B` : bytes < 1048576 ? `${(bytes / 1024).toFixed(0)} KB` : `${(bytes / 1048576).toFixed(1)} MB`;
}

async function savedToast(saved: Saved) {
  let platform = (await about()).platform;
  ToastQueue.positive(`Saved ${saved.name} (${size(saved.bytes)}) to ${saved.folder}`, {
    timeout: 8000,
    actionLabel: revealLabel(platform),
    shouldCloseOnAction: true,
    onAction: () => {
      post('/api/downloads/reveal', {path: saved.path}).catch(e => ToastQueue.negative(e.message, {timeout: 6000}));
    }
  });
}

function failed(e: any) {
  ToastQueue.negative(`Couldn't download: ${e?.message || e}`, {timeout: 8000});
}

function clickLink(href: string, name?: string) {
  let a = document.createElement('a');
  a.href = href;
  a.download = name || '';
  a.rel = 'noopener';
  a.style.display = 'none';
  document.body.appendChild(a);  // (a link that isn't on the page isn't followed everywhere)
  a.click();
  setTimeout(() => a.remove(), 0);
}

/** Download what a Fusion URL (/api/..., /media/...) answers with. `name`: the file's name, when the answer
 * doesn't give one. Resolves once it's saved (desktop) or handed to the browser. */
export async function download(url: string, name?: string): Promise<void> {
  if (await inDesktopApp()) {
    try {
      let saved = await post<Saved>('/api/downloads/save', {url, name});
      await savedToast(saved);
    } catch (e) {
      failed(e);
    }
    return;
  }
  clickLink(url, name);
}

/** Download something made here (a picture of the graph, a CSV of a query, keys to keep). */
export async function downloadBlob(blob: Blob, name: string): Promise<void> {
  if (await inDesktopApp()) {
    try {
      let res = await fetch(`/api/downloads/save?name=${encodeURIComponent(name)}`, {
        method: 'POST',
        headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': blob.type || 'application/octet-stream'},
        body: blob,
        credentials: 'same-origin'
      });
      let data = await res.json().catch(() => ({}));
      if (!res.ok) {
        throw new ApiError(data?.error || res.statusText, res.status, data);
      }
      await savedToast(data as Saved);
    } catch (e) {
      failed(e);
    }
    return;
  }
  let href = URL.createObjectURL(blob);
  clickLink(href, name);
  setTimeout(() => URL.revokeObjectURL(href), 60000);  // (revoked at once, some browsers drop the download)
}

/** Download text made here. */
export function downloadText(text: string, name: string, type = 'text/plain') {
  return downloadBlob(new Blob([text], {type: `${type};charset=utf-8`}), name);
}
