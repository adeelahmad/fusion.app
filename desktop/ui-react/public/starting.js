// The small window while fusion starts. The app says what to show in the URL's fragment:
// #missing (Fusion isn't installed) #failed:<detail> (it didn't start)
// or #away:<folder> (its drive isn't connected); src-tauri/src/fusion.rs.
window.fusionShow = (what, detail) => {
  for (const s of document.querySelectorAll('main > section')) {
    s.hidden = s.id !== what;
  }
  const w = document.getElementById('where');
  if (w && what === 'away') {
    w.textContent = detail;
    return;
  }
  const d = document.getElementById('detail');
  if (d) {
    d.textContent = detail ? `${detail.charAt(0).toUpperCase()}${detail.slice(1)}.` : '';
  }
};

function fromHash() {
  const h = location.hash.slice(1);
  if (!h) return;
  const i = h.indexOf(':');
  const what = i < 0 ? h : h.slice(0, i);
  let detail = i < 0 ? '' : h.slice(i + 1);
  try {
    detail = decodeURIComponent(detail);
  } catch {
    // a detail that isn't percent-encoded: shown as it is
  }
  if (document.getElementById(what)) window.fusionShow(what, detail);
}
window.addEventListener('hashchange', fromHash);
fromHash();
