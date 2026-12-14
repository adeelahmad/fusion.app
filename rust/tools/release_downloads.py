#!/usr/bin/env python3
"""How many times each release file was downloaded from GitHub (docs/analytics.md). Reads the public releases API;
GITHUB_TOKEN, if set, raises the rate limit. --json prints the rows as JSON; --repo owner/name picks the repository."""
import json,os,sys,urllib.request
repo=sys.argv[sys.argv.index('--repo')+1] if '--repo' in sys.argv else 'adeelahmad/fusion.app'
rows=[]; page=1
while True:
    req=urllib.request.Request(f'https://api.github.com/repos/{repo}/releases?per_page=100&page={page}',
                               headers={'Accept':'application/vnd.github+json','User-Agent':'fusion-release-downloads'})
    if os.environ.get('GITHUB_TOKEN'): req.add_header('Authorization','Bearer '+os.environ['GITHUB_TOKEN'])
    with urllib.request.urlopen(req,timeout=30) as r: batch=json.load(r)
    if not batch: break
    for rel in batch:
        for a in rel.get('assets',[]):
            rows.append({'release':rel['tag_name'],'published':(rel.get('published_at') or '')[:10],'file':a['name'],
                         'downloads':a['download_count'],'size_mb':round(a['size']/1e6,1)})
    if len(batch)<100: break
    page+=1
if '--json' in sys.argv:
    print(json.dumps(rows,indent=1)); sys.exit(0)
if not rows: sys.exit(f'{repo}: no release files yet')
w=max(len(r['file']) for r in rows)
for tag in dict.fromkeys(r['release'] for r in rows):
    rs=[r for r in rows if r['release']==tag]
    print(f"{tag}  ({rs[0]['published']})  {sum(r['downloads'] for r in rs)} downloads")
    for r in sorted(rs,key=lambda r:-r['downloads']):
        print(f"  {r['file']:<{w}}  {r['downloads']:>7}  {r['size_mb']:>8} MB")
print(f"all releases: {sum(r['downloads'] for r in rows)} downloads")
