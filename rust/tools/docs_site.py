#!/usr/bin/env python3
"""Build the docs site (https://fusion.app.adeelahmad.net/docs/) with MkDocs Material.

    python3 rust/tools/docs_site.py --mermaid PATH/mermaid.min.js --out _site/docs
    python3 rust/tools/docs_site.py --stage-only        # only stage, for a quick look at what MkDocs gets

What it does:
  1. Stages docs/ (minus internal files) plus the repo-root pages in mkdocs.yml's nav (PRIVACY.md, SECURITY.md,
     CONTRIBUTING.md, CHANGES.md) into target/docs-site/src. Links are rewritten so they work from the staged place:
     links to staged pages stay relative, links to code or other repo files go to the file on GitHub.
  2. Writes the theme into target/docs-site/theme: site/docs-theme/main.html with the same Tag Manager and
     analytics snippets the brochure uses (site/gtm.html, site/track.js).
  3. Copies site/docs-theme/{fusion.css,diagrams.js,a11y.js}, mermaid.min.js and the brand icon into the staged assets/.
  4. Runs `mkdocs build --strict` (a broken link fails the build; a page missing from the menu is listed under
     "More pages" and named in the output, so add it to mkdocs.yml's nav), then checks that
     every docs page the brochure and the sitemap link to (site_build.py's DOCS list) exists in the output.

Needs mkdocs and mkdocs-material (site/docs-theme/requirements.txt) and the mermaid npm package, at build time
only. The pages.yml workflow installs both. Nothing here runs in the app.
"""
from __future__ import annotations

import argparse
import os
import posixpath
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / 'target' / 'docs-site'
STAGE = WORK / 'src'
THEME = WORK / 'theme'
REPO_URL = 'https://github.com/adeelahmad/fusion.app'
# repo-root pages that are part of the docs site (served as /docs/<NAME>.html)
ROOT_PAGES = ('PRIVACY.md', 'SECURITY.md', 'CONTRIBUTING.md', 'CHANGES.md')
# working notes for people building Fusion in threads; not for the public site
SKIP = {'docs/THREADS.md'}
LINK = re.compile(r'(!?\[([^\]]*)\]\()([^)\s#]+)((?:#[^)\s]*)?(?:\s+"[^"]*")?\))')
HTML_REF = re.compile(r'((?:src|href)=")([^"#:]+)((?:#[^"]*)?")')


def staged(repo_path: str) -> str | None:
    """Where a repo file sits in the staged docs tree, or None when it is not part of the site."""
    if repo_path in SKIP:
        return None
    if repo_path.startswith('docs/'):
        return repo_path[len('docs/'):]
    if repo_path in ROOT_PAGES:
        return repo_path
    return None


def rewrite(text: str, src: str) -> str:
    """Rewrite the links in repo file `src` so they work from where it is staged."""
    src_dir = posixpath.dirname(src)
    here = posixpath.dirname(staged(src) or '')

    def target_for(target: str) -> str | None:
        """The new link for `target`, or None when the repo file is missing (the public copy leaves some out)."""
        if re.match(r'^[a-z][a-z0-9+.-]*:', target, re.I) or target.startswith('/'):
            return target
        repo_path = posixpath.normpath(posixpath.join(src_dir, target))
        if repo_path.startswith('..'):
            return target
        if not (ROOT / repo_path).exists():
            return None
        to = staged(repo_path)
        if to is None:
            kind = 'tree' if (ROOT / repo_path).is_dir() else 'blob'
            return f'{REPO_URL}/{kind}/master/{repo_path}'
        return posixpath.relpath(to, here or '.')

    def fix(m: re.Match) -> str:
        new = target_for(m.group(3))
        if new is None:
            return m.group(2)  # keep the words, drop a link that would lead nowhere
        return m.group(1) + new + m.group(4)

    def fix_html(m: re.Match) -> str:
        new = target_for(m.group(2))
        return m.group(0) if new is None else m.group(1) + new + m.group(3)

    out, fence = [], False
    for line in text.split('\n'):
        if line.lstrip().startswith(('```', '~~~')):
            fence = not fence
        out.append(line if fence else HTML_REF.sub(fix_html, LINK.sub(fix, line)))
    return '\n'.join(out)


def stage(mermaid: Path | None) -> None:
    if WORK.exists():
        shutil.rmtree(WORK)
    STAGE.mkdir(parents=True)
    THEME.mkdir(parents=True)
    files = [p.relative_to(ROOT).as_posix() for p in (ROOT / 'docs').rglob('*') if p.is_file()]
    files += [f for f in ROOT_PAGES if (ROOT / f).exists()]
    for rp in sorted(files):
        to = staged(rp)
        if to is None:
            continue
        dst = STAGE / to
        dst.parent.mkdir(parents=True, exist_ok=True)
        if rp.endswith('.md'):
            dst.write_text(rewrite((ROOT / rp).read_text(encoding='utf-8'), rp), encoding='utf-8')
        else:
            shutil.copyfile(ROOT / rp, dst)
    assets = STAGE / 'assets'
    assets.mkdir(exist_ok=True)
    for f in ('fusion.css', 'diagrams.js', 'a11y.js'):
        shutil.copyfile(ROOT / 'site' / 'docs-theme' / f, assets / f)
    shutil.copyfile(ROOT / 'brand' / 'icon' / 'icon.svg', assets / 'icon.svg')
    if mermaid:
        shutil.copyfile(mermaid, assets / 'mermaid.min.js')
    else:
        (assets / 'mermaid.min.js').write_text('/* mermaid not bundled in this build: diagrams show as text */\n')
    gtm = (ROOT / 'site' / 'gtm.html').read_text(encoding='utf-8').strip()
    track = (ROOT / 'site' / 'track.js').read_text(encoding='utf-8').strip()
    main = (ROOT / 'site' / 'docs-theme' / 'main.html').read_text(encoding='utf-8')
    (THEME / 'main.html').write_text(main.replace('@GTM@', gtm).replace('@TRACK@', track), encoding='utf-8')


def staged_config() -> Path:
    """mkdocs.yml as MkDocs reads it: the same file, with any staged page the menu leaves out added under
    "More pages", so a page another change adds without a menu line is still reachable and never fails the build."""
    text = (ROOT / 'mkdocs.yml').read_text(encoding='utf-8')
    in_nav = set(re.findall(r'^\s*-\s+(?:[^\n]*?:\s+)?([\w./-]+\.md)\s*$', text.split('\nnav:', 1)[1], re.M))
    pages = sorted(p.relative_to(STAGE).as_posix() for p in STAGE.rglob('*.md'))
    extra = [p for p in pages if p not in in_nav and not p.startswith(('features/', 'logos/', 'screenshots/'))]
    if extra:
        print('docs_site: not in the mkdocs.yml menu, listed under "More pages": ' + ', '.join(extra))
        text = text.rstrip('\n') + '\n  - More pages:\n' + ''.join(f'      - {p}\n' for p in extra)
    cfg = WORK / 'mkdocs.yml'
    cfg.write_text(text.replace('docs_dir: target/docs-site/src', f'docs_dir: {STAGE}')
                   .replace('custom_dir: target/docs-site/theme', f'custom_dir: {THEME}'), encoding='utf-8')
    return cfg


def find_mermaid(arg: str | None) -> Path | None:
    cands = [Path(arg)] if arg else []
    cands += [ROOT / 'target' / 'docs-npm' / 'node_modules' / 'mermaid' / 'dist' / 'mermaid.min.js']
    for c in cands:
        if c.is_file():
            return c
    if arg:
        sys.exit(f'docs_site: {arg} not found. Install it with: npm install --prefix target/docs-npm mermaid@11.17.2')
    return None


def site_build_docs() -> list[str]:
    """The docs pages site_build.py links to (brochure, footer, sitemap), as paths under /docs/."""
    src = (ROOT / 'rust' / 'tools' / 'site_build.py').read_text(encoding='utf-8')
    return sorted(set(re.findall(r'"docs/([a-z0-9_/-]+\.html)"', src)))


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('--out', default=str(WORK / 'out'), help='where the built site goes (default target/docs-site/out)')
    ap.add_argument('--mermaid', help='path to mermaid.min.js from the mermaid npm package')
    ap.add_argument('--stage-only', action='store_true', help='stage the sources and theme, do not run MkDocs')
    a = ap.parse_args()
    stage(find_mermaid(a.mermaid))
    if a.stage_only:
        print(f'staged into {STAGE.relative_to(ROOT)}')
        return
    out = Path(a.out).resolve()
    env = dict(os.environ, NO_MKDOCS_2_WARNING='1')
    r = subprocess.run([sys.executable, '-m', 'mkdocs', 'build', '--strict', '-f', str(staged_config()), '-d', str(out)],
                       cwd=ROOT, env=env)
    if r.returncode:
        sys.exit('docs_site: mkdocs build failed (see the warnings above)')
    missing = [p for p in site_build_docs() if not (out / p).is_file()]
    for p in ('index.html', 'install-macos.html', 'threat-model.html', 'architecture.html', 'security/index.html',
              'extend/build-a-node.html', 'extend/build-a-plugin.html'):
        if not (out / p).is_file():
            missing.append(p)
    if missing:
        sys.exit('docs_site: pages the site links to are missing from the docs build: ' + ', '.join(sorted(set(missing))))
    print(f'docs built into {out}')


if __name__ == '__main__':
    main()
