/* Accessibility fixes for what MkDocs Material writes (docs/ACCESSIBILITY.md). Each one is a finding of
   rust/tools/a11y_check.py that the theme's own markup gets wrong; the page works the same without this script. */
(function () {
  function fix() {
    // the search overlay is a dialog with no name: screen readers announce just "dialog"
    document.querySelectorAll('.md-search[role="dialog"]').forEach(function (d) {
      if (!d.getAttribute('aria-label')) d.setAttribute('aria-label', 'Search the docs');
    });
    // the search results list takes focus even while the search is shut (Material gives it tabindex=0): inert until open
    var toggle = document.getElementById('__search');
    var results = document.querySelector('.md-search__scrollwrap');
    if (toggle && results && !toggle.dataset.a11y) {
      var sync = function () { results.inert = !toggle.checked; };
      toggle.addEventListener('change', sync);
      toggle.dataset.a11y = '1';
      sync();
    }
    // a task list's ticks are read-only checkboxes with no label: name each by its line
    document.querySelectorAll('.task-list-item input[type="checkbox"]').forEach(function (c) {
      if (!c.getAttribute('aria-label')) {
        var line = (c.closest('.task-list-item').textContent || '').trim().replace(/\s+/g, ' ').slice(0, 120);
        c.setAttribute('aria-label', (c.checked ? 'Done: ' : 'Not done: ') + line);
      }
    });
    // wide code blocks and tables scroll sideways: a keyboard user must be able to reach and scroll them
    document.querySelectorAll('.md-typeset pre, .md-typeset__scrollwrap').forEach(function (el) {
      if (el.scrollWidth > el.clientWidth + 1 && !el.hasAttribute('tabindex') && !el.querySelector('a,button,input,[tabindex]')) {
        el.setAttribute('tabindex', '0');
        if (!el.getAttribute('aria-label')) el.setAttribute('aria-label', el.matches('pre') ? 'Code, scrolls sideways' : 'Table, scrolls sideways');
        if (!el.getAttribute('role')) el.setAttribute('role', 'region');
      }
    });
    // a table whose first header cell is blank (a row-label column): give it a name screen readers can read
    document.querySelectorAll('.md-typeset table th').forEach(function (th) {
      if (!th.textContent.trim() && !th.getAttribute('aria-label')) {
        th.innerHTML = '<span class="fu-sr-only">' + (th.cellIndex === 0 ? 'Item' : 'Value') + '</span>';
      }
    });
  }
  // Material swaps pages without a reload (navigation.instant): run on each page it shows
  if (window.document$ && window.document$.subscribe) window.document$.subscribe(fix);
  else if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', fix);
  else fix();
})();
