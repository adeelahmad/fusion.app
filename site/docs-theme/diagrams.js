/* Mermaid diagrams on the Fusion docs site.
 *
 * mkdocs.yml gives ```mermaid fences the class "diagram" (not "mermaid") so Material leaves them alone and this
 * script renders them in the page itself, where they can be scaled and zoomed:
 *   - each pre.diagram becomes figure.diagram > button.diagram-open + div.diagram-box holding the SVG;
 *   - a diagram inside a closed <details> renders when it is first opened (mermaid can't measure hidden text);
 *   - clicking a diagram or "Open full screen" opens a canvas: wheel or +/- zooms, drag pans, 0 fits, Esc closes;
 *   - colours are Fusion's brand tokens (brand/tokens.json) and follow the light/dark switch, re-rendering on change;
 *   - a diagram that fails to parse shows its source and the error, never a blank box.
 * Needs mermaid.min.js (copied from the mermaid npm package by rust/tools/docs_site.py) to load first.
 * Works with Material's instant navigation through document$ when it is on.
 */
(function () {
  'use strict';
  var counter = 0;
  var FONT = '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", system-ui, sans-serif';

  function dark() { return (document.body.getAttribute('data-md-color-scheme') || '') === 'slate'; }

  function vars() {
    var d = dark();
    var ink = d ? '#F1F1F1' : '#131313', ink2 = d ? '#B4B4B4' : '#505050', line = d ? '#4A4A4A' : '#C9C9C9';
    var surface = d ? '#1F1F1F' : '#FFFFFF', bg = d ? '#161616' : '#FFFFFF', accent = d ? '#5B82FF' : '#3B63FB';
    var tint = d ? '#1E2846' : '#EEF2FF', cluster = d ? '#1A1A1A' : '#F8F8F8';
    return {
      darkMode: d, background: bg, fontFamily: FONT, fontSize: '15px',
      primaryColor: tint, primaryTextColor: ink, primaryBorderColor: accent, lineColor: ink2,
      secondaryColor: surface, secondaryTextColor: ink, secondaryBorderColor: line,
      tertiaryColor: cluster, tertiaryTextColor: ink, tertiaryBorderColor: line,
      mainBkg: tint, nodeBorder: accent, nodeTextColor: ink, textColor: ink, titleColor: ink,
      clusterBkg: cluster, clusterBorder: line, edgeLabelBackground: bg,
      actorBkg: tint, actorBorder: accent, actorTextColor: ink, actorLineColor: line,
      signalColor: ink2, signalTextColor: ink, labelBoxBkgColor: tint, labelBoxBorderColor: accent, labelTextColor: ink,
      loopTextColor: ink, noteBkgColor: surface, noteBorderColor: accent, noteTextColor: ink,
      activationBkgColor: tint, activationBorderColor: accent, sequenceNumberColor: '#FFFFFF',
      attributeBackgroundColorOdd: surface, attributeBackgroundColorEven: cluster,
      errorBkgColor: surface, errorTextColor: ink
    };
  }

  function init() {
    window.mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', theme: 'base', themeVariables: vars(),
      flowchart: { htmlLabels: true, curve: 'basis', useMaxWidth: false }, sequence: { useMaxWidth: false },
      er: { useMaxWidth: false }, state: { useMaxWidth: false } });
  }

  function source(pre) {
    if (pre.dataset.src) { return pre.dataset.src; }
    var code = pre.querySelector('code') || pre;
    pre.dataset.src = code.textContent;
    return pre.dataset.src;
  }

  function hidden(el) {
    for (var n = el; n; n = n.parentElement) { if (n.tagName === 'DETAILS' && !n.open) { return n; } }
    return null;
  }

  function wrap(pre) {
    var fig = document.createElement('figure');
    fig.className = 'diagram';
    var btn = document.createElement('button');
    btn.type = 'button'; btn.className = 'diagram-open'; btn.textContent = 'Open full screen';
    var box = document.createElement('div');
    box.className = 'diagram-box'; box.setAttribute('role', 'img');
    fig.appendChild(btn); fig.appendChild(box);
    fig.dataset.src = source(pre);
    pre.replaceWith(fig);
    btn.addEventListener('click', function () { openCanvas(fig); });
    box.addEventListener('click', function () { if (!box.classList.contains('diagram-error')) { openCanvas(fig); } });
    return fig;
  }

  function draw(fig) {
    var box = fig.querySelector('.diagram-box');
    var id = 'fusion-diagram-' + (++counter);
    return window.mermaid.render(id, fig.dataset.src).then(function (out) {
      box.classList.remove('diagram-error');
      box.innerHTML = out.svg;
      var svg = box.querySelector('svg');
      if (svg) {
        var vb = svg.viewBox && svg.viewBox.baseVal;
        if (vb && vb.width) { svg.style.maxWidth = Math.ceil(vb.width) + 'px'; }
        svg.removeAttribute('height');
        var title = (fig.dataset.src.split('\n')[0] || 'Diagram').trim();
        box.setAttribute('aria-label', 'Diagram: ' + title + '. Open full screen to zoom.');
      }
      fig.dataset.done = '1';
    }).catch(function (err) {
      box.classList.add('diagram-error');
      box.textContent = 'This diagram could not be drawn: ' + (err && err.message ? err.message : err) + '\n\n' + fig.dataset.src;
      var stray = document.getElementById('d' + id);
      if (stray) { stray.remove(); }
    });
  }

  function renderAll(root) {
    if (!window.mermaid) { return; }
    init();
    (root || document).querySelectorAll('pre.diagram').forEach(wrap);
    (root || document).querySelectorAll('figure.diagram').forEach(function (fig) {
      if (fig.dataset.done) { return; }
      var d = hidden(fig);
      if (d) {
        if (!d.dataset.diagramWait) {
          d.dataset.diagramWait = '1';
          d.addEventListener('toggle', function () { if (d.open) { renderAll(d); } });
        }
        return;
      }
      draw(fig);
    });
  }

  function rerender() {
    document.querySelectorAll('figure.diagram').forEach(function (fig) { delete fig.dataset.done; });
    renderAll(document);
  }

  /* full-screen canvas */
  var dlg, stage, zoomLabel, state = { s: 1, x: 0, y: 0, w: 0, h: 0 };
  function apply() {
    var svg = stage.querySelector('svg');
    if (svg) { svg.style.transform = 'translate(' + state.x + 'px,' + state.y + 'px) scale(' + state.s + ')'; }
    zoomLabel.textContent = Math.round(state.s * 100) + '%';
  }
  function fit() {
    var r = stage.getBoundingClientRect();
    state.s = Math.min(r.width / state.w, r.height / state.h) * 0.95;
    state.x = (r.width - state.w * state.s) / 2; state.y = (r.height - state.h * state.s) / 2;
    apply();
  }
  function zoom(f, cx, cy) {
    var r = stage.getBoundingClientRect();
    if (cx === undefined) { cx = r.width / 2; cy = r.height / 2; }
    var s = Math.max(0.1, Math.min(8, state.s * f));
    state.x = cx - (cx - state.x) * (s / state.s); state.y = cy - (cy - state.y) * (s / state.s); state.s = s;
    apply();
  }
  function build() {
    dlg = document.createElement('dialog');
    dlg.className = 'diagram-canvas';
    dlg.setAttribute('aria-label', 'Diagram, full screen');
    dlg.innerHTML = '<div class="diagram-toolbar"><button type="button" data-z="out" aria-label="Zoom out">−</button>' +
      '<span class="diagram-zoom">100%</span><button type="button" data-z="in" aria-label="Zoom in">+</button>' +
      '<button type="button" data-z="fit">Fit</button><span class="diagram-hint">Scroll to zoom, drag to move, Esc to close</span>' +
      '<button type="button" data-z="close" aria-label="Close">×</button></div><div class="diagram-stage"></div>';
    document.body.appendChild(dlg);
    stage = dlg.querySelector('.diagram-stage'); zoomLabel = dlg.querySelector('.diagram-zoom');
    dlg.querySelector('.diagram-toolbar').addEventListener('click', function (e) {
      var z = e.target.getAttribute && e.target.getAttribute('data-z');
      if (z === 'in') { zoom(1.25); } else if (z === 'out') { zoom(0.8); } else if (z === 'fit') { fit(); } else if (z === 'close') { dlg.close(); }
    });
    stage.addEventListener('wheel', function (e) {
      e.preventDefault();
      var r = stage.getBoundingClientRect();
      zoom(e.deltaY < 0 ? 1.12 : 0.89, e.clientX - r.left, e.clientY - r.top);
    }, { passive: false });
    var drag = null;
    stage.addEventListener('pointerdown', function (e) { drag = { x: e.clientX - state.x, y: e.clientY - state.y }; stage.classList.add('dragging'); stage.setPointerCapture(e.pointerId); });
    stage.addEventListener('pointermove', function (e) { if (drag) { state.x = e.clientX - drag.x; state.y = e.clientY - drag.y; apply(); } });
    stage.addEventListener('pointerup', function () { drag = null; stage.classList.remove('dragging'); });
    dlg.addEventListener('keydown', function (e) {
      if (e.key === '+' || e.key === '=') { zoom(1.25); } else if (e.key === '-') { zoom(0.8); } else if (e.key === '0') { fit(); }
    });
    dlg.addEventListener('close', function () { document.documentElement.classList.remove('diagram-canvas-open'); stage.innerHTML = ''; });
  }
  function openCanvas(fig) {
    var svg = fig.querySelector('.diagram-box svg');
    if (!svg) { return; }
    if (!dlg) { build(); }
    var copy = svg.cloneNode(true);
    var vb = svg.viewBox.baseVal;
    state.w = vb && vb.width ? vb.width : svg.getBoundingClientRect().width;
    state.h = vb && vb.height ? vb.height : svg.getBoundingClientRect().height;
    copy.setAttribute('width', state.w); copy.setAttribute('height', state.h); copy.style.maxWidth = 'none';
    stage.innerHTML = ''; stage.appendChild(copy);
    document.documentElement.classList.add('diagram-canvas-open');
    dlg.showModal();
    fit();
  }

  function start() {
    renderAll(document);
    new MutationObserver(function (m) {
      for (var i = 0; i < m.length; i++) { if (m[i].attributeName === 'data-md-color-scheme') { rerender(); return; } }
    }).observe(document.body, { attributes: true });
  }
  if (window.document$ && window.document$.subscribe) {
    window.document$.subscribe(function () { renderAll(document); });
  } else if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', start);
  } else { start(); }
  if (window.document$) { document.addEventListener('DOMContentLoaded', function () {
    new MutationObserver(function () { rerender(); }).observe(document.body, { attributes: true, attributeFilter: ['data-md-color-scheme'] });
  }); }
  window.renderDiagrams = renderAll;
}());
