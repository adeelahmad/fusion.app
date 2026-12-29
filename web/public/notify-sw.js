// Pop-ups with buttons: a browser shows Approve and Reject on a notification only when a service worker makes it. And
// the notices this computer's Fusion sends to a phone or a browser while its pages are closed (Web Push, ADR-199).
// Nothing else is done here: no caching, no requests taken over.
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));

const show = async (link) => {
  const open = await self.clients.matchAll({type: 'window', includeUncontrolled: true});
  if (open.length) {
    const page = await open[0].focus();
    page.postMessage({type: 'fusion-open', link});
  } else {
    await self.clients.openWindow(link || '/');
  }
};

self.addEventListener('push', e => {
  let said = {};
  try {
    said = e.data.json();
  } catch {
    // (nothing to read: a browser still wants something shown for each)
  }
  const n = said.notification || {};
  const {link = '/', kind} = n.data || {};
  const approval = kind === 'approval' ? Number(new URLSearchParams(link.split('?')[1]).get('id')) : 0;
  e.waitUntil(self.registration.showNotification(n.title || 'Fusion', {
    body: n.body, tag: n.tag, silent: !!n.silent, icon: '/icon-192.png',
    data: {link, note: (n.tag || '').replace('fusion-', ''), approval: approval || undefined},
    ...(approval ? {actions: [{action: 'approve', title: 'Approve'}, {action: 'reject', title: 'Reject'}]} : {})
  }));
});

self.addEventListener('notificationclick', e => {
  const {approval, link, note} = e.notification.data || {};
  e.notification.close();
  if (!approval || !['approve', 'reject'].includes(e.action)) {
    e.waitUntil(show(link));
    return;
  }
  e.waitUntil((async () => {
    let said = '';
    try {
      const r = await fetch(`/api/approvals/${approval}/answer`, {
        method: 'POST', credentials: 'same-origin', headers: {'Content-Type': 'application/json', 'X-Fusion': '1'},
        body: JSON.stringify({approve: e.action === 'approve', via: 'notification'})
      });
      if (!r.ok) {
        said = (await r.json().catch(() => ({}))).error || `Fusion answered ${r.status}`;
      }
    } catch {
      said = 'Fusion didn’t answer';
    }
    if (said) {
      // not recorded: say so, and let a click open the request
      await self.registration.showNotification('Your answer wasn’t recorded', {body: said, tag: `fusion-${note}`, data: {link}});
    }
  })());
});
