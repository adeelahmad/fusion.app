#!/usr/bin/env python3
"""Write site/index.html, the project site's front page (the brochure), from docs/features/brochure.json, site/brochure.css
and docs/screenshots/brochure/. --check fails when site/index.html is stale. The technical catalogue is site/catalogue.html,
which reads docs/features/features.json in the browser."""
import json,html,re,os,sys
ROOT=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
os.chdir(ROOT)
e=html.escape
G=json.load(open('docs/features/brochure.json'))
CATALOGUE=sum(len(a['rows']) for a in json.load(open('docs/features/features.json'))['areas'])
css=open('site/brochure.css').read()
# status colours and columns
css=css.replace('tr[data-s=a] .ok{background:var(--a)}tr[data-s=b] .ok{background:var(--b)}tr[data-s=s] .ok{background:var(--s)}',
 'tr[data-s=v] .ok{background:var(--sv)}tr[data-s=u] .ok{background:var(--su)}tr[data-s=x] .ok{background:var(--sx)}tr[data-s=s] .ok{background:var(--ss)}')
css=css.replace('.c{width:9.5em;','.c{width:8.2em;')
css=css.replace('.c{width:8.5em}thead th{white-space:nowrap}','.c{width:7.2em}thead th{white-space:nowrap;font-size:11px}')
extra='''
:root{--sv:light-dark(#05834E,#44C98E);--su:light-dark(#3B63FB,#5B82FF);--sx:light-dark(#b45309,#fbbf24);--ss:light-dark(#6b7280,#9ca3af)}
.stat.v b{color:var(--sv)}.stat.u b{color:var(--su)}.stat.x b{color:var(--sx)}.stat.s b{color:var(--ss)}
.pill{display:none;margin-top:6px;font-size:12.5px;font-weight:600;padding:2px 9px;border-radius:999px;width:max-content}
tr[data-s=v] .pill{color:var(--sv);background:color-mix(in srgb,var(--sv) 12%,var(--bg))}tr[data-s=u] .pill{color:var(--su);background:color-mix(in srgb,var(--su) 12%,var(--bg))}tr[data-s=x] .pill{color:var(--sx);background:color-mix(in srgb,var(--sx) 14%,var(--bg))}tr[data-s=s] .pill{color:var(--ss);background:color-mix(in srgb,var(--ss) 14%,var(--bg))}
.eyebrow{font-size:18px;font-weight:700;color:var(--fa);margin:0 0 10px}
.headline{font-size:clamp(34px,5vw,56px);line-height:1.04;letter-spacing:-.025em;font-weight:900;margin:0 0 18px;text-wrap:balance}
.verbs{font-weight:800;font-size:19px;margin:0 0 14px}.verbs span{color:var(--fa)}
.status{display:flex;flex-wrap:wrap;gap:8px;margin:0}.status span{font-size:14px;padding:5px 12px;border-radius:999px;background:var(--soft);color:var(--ink)}
.shots{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:18px;margin-top:6px}
.shot{margin:0}.shot img{display:block;width:100%;height:auto;border-radius:12px;border:1px solid var(--rule);box-shadow:0 1px 2px rgba(0,0,0,.06)}
.shot figcaption{font-size:14.5px;color:var(--mute);margin-top:8px}.shot figcaption b{color:var(--ink);display:block;font-size:16px}
.see h2{font-size:clamp(26px,3.4vw,36px);letter-spacing:-.02em;margin:0 0 6px;font-weight:900}.see p.sub{color:var(--mute);margin:0 0 20px;max-width:70ch}
.legend2{display:grid;grid-template-columns:repeat(auto-fit,minmax(13em,1fr));gap:10px;margin:0 0 18px}
.legend2 div{font-size:14px;color:var(--mute);line-height:1.45}.legend2 b{color:var(--ink);display:flex;align-items:center;gap:7px}
.count-note{font-size:14px;color:var(--mute);max-width:80ch;margin:0 0 18px}
@media screen and (max-width:700px){.c,thead th:not(:first-child){display:none}.pill{display:block}tr.f th{padding-right:0}.shots{grid-template-columns:1fr}}
@media print{.see{padding-top:0;padding-bottom:6px}thead small{display:none}thead th{font-size:11px!important}tr.f th{padding:5px 6px 5px 0!important}.see+header{padding-top:10px}.stats{margin-bottom:10px}.see h2{font-size:24px}.shots{gap:10px}.shot figcaption{font-size:11px}.shot figcaption b{font-size:12.5px}.headline{font-size:29px;margin-bottom:10px}.what{font-size:12.5px;margin-bottom:8px}.hero-top{grid-template-columns:minmax(0,1.5fr) minmax(0,1fr);gap:22px}.bigloop{padding:10%}.hero .kicker{margin-top:14px}.loop{margin-top:10px}.loop li{padding:10px 9px}.loop p{margin-bottom:6px}.pillars{margin-top:8px}.eyebrow{font-size:14px}.verbs{font-size:14px}.status span{font-size:11px;padding:3px 9px}.legend2 div{font-size:11px}.count-note{font-size:11px}.legend2{margin-bottom:10px}}
'''
css=css.replace('/* VOICE work: a public product page, plain and friendly','/* VOICE work: an investor and early-user brochure, plain and friendly',1)
css+=extra+'.cta{display:flex;flex-wrap:wrap;gap:10px;margin:18px 0 0}.btn{display:inline-block;padding:10px 18px;border-radius:999px;font-weight:700;text-decoration:none;background:var(--fa);color:#fff}.btn.alt{background:var(--soft);color:var(--ink)}@media print{.cta{display:none}}.topnav{display:flex;flex-wrap:wrap;gap:6px 20px;justify-content:flex-end;max-width:1180px;margin:0 auto;padding:16px max(5vw,16px) 0;font-weight:600;font-size:15px}.topnav a{color:var(--ink);text-decoration:none}.topnav a:hover{color:var(--fa)}.count-note a,.foot a{color:var(--fa)}.footnav{display:flex;flex-wrap:wrap;gap:6px 18px;margin:0 0 12px;font-weight:600}@media print{.topnav{display:none}}'
S=[('v','Verified','Used for real'),('u','Built','Tested, not yet verified'),('x','Experimental','Needs real accounts or hardware'),('s','Coming soon','On the roadmap')]
LAB={k:n for k,n,_ in S}
rows=[r for g in G for r in g['rows']]
tot={k:sum(1 for r in rows if r[3]==k) for k,_,_ in S}
n=len(rows)
chips="".join(f'<a href="#{g["id"]}"><span>{g["icon"]}</span>{e(g["name"])}</a>' for g in G)
body=""
for g in G:
    body+=f'<tbody id="{g["id"]}" style="--g:{g["col"]}"><tr class="gh"><th colspan="5" scope="rowgroup"><div class="gh-in"><span class="tile">{g["icon"]}</span><span><b>{e(g["name"])}</b><small>{e(g["tag"])}</small></span><span class="cnt">{len(g["rows"])} features</span></div></th></tr>'
    for em,t,d,st in g['rows']:
        cells="".join(f'<td class="c" data-l="{lab}">{"<span class=ok aria-label=Yes>✓</span>" if st==k else "<span class=no aria-hidden=true>–</span>"}</td>' for k,lab,_ in S)
        body+=f'<tr class="f" data-s="{st}"><th scope="row"><span class="em">{em}</span><span><b>{e(t)}</b><small>{e(d)}</small><span class="pill">{LAB[st]}</span></span></th>{cells}</tr>'
    body+='</tbody>'
thead='<thead><tr><th scope="col">Feature</th>'+''.join(f'<th scope="col"><span class="k" style="background:var(--s{k})"></span>{n_}<small>{d}</small></th>' for k,n_,d in S)+'</tr></thead>'
P='M 100,50 C 77,15 55,5 32,18 C -5,39 12,89 44,83 C 67,79 83,53 100,30 C 117,7 145,8 164,24 C 193,49 174,88 146,83 C 125,80 112,64 100,50'
logo=f'<div class="brand"><svg class="mk" viewBox="0 0 192 96" aria-hidden="true"><path transform="translate(-4 2)" d="{P}" fill="none" stroke="currentColor" stroke-width="15" stroke-linecap="round" stroke-linejoin="round"/></svg><b>Fusion</b></div>'
steps=[("📥","Capture","Everything you record, receive and read, gathered on your own computer.",["Watched folders, local or remote","Email accounts","Screen and meeting capture, when you turn it on","Documents, pictures and videos of every common kind"]),
("🧠","Understand","Local models read, listen and look, so every file becomes searchable.",["Transcription with speakers named","Text, objects, scenes and captions in pictures and video","Documents read, scans OCR'd","Search by words, meaning, picture or sound"]),
("🕸️","Connect","People are the hub: voices, faces, names and mentions meet in one place.",["One page per person, with voices and faces","A knowledge graph of people, places and things","Topics, homes and kinds to organise it all","Your day on one page"]),
("🎓","Learn","Your knowledge becomes clean datasets and small models you own.",["Datasets made and reviewed from your own data","Blind picks that become training data","Fine-tuning for search, speech and chat","Evals that show what got better"]),
("🔁","Repeat","Workflows and agents run the loop again on every new file.",["A visual workflow canvas, no code needed","AI agents with tools you choose, in a sandbox","Approvals, budgets and webhooks","Connect ChatGPT and other AI apps, with your OK"])]
loop=''.join(f'<li><span class="ic">{a}</span><h3>{t}.</h3><p>{d}</p><ul>{"".join(f"<li>{x}</li>" for x in xs)}</ul></li>' for a,t,d,xs in steps)
pill=[("🏠","Local first","Your data and models stay on your computer. Cloud AI only if you choose it."),
("📦","One app","One download for Mac and Linux, with nothing else to install. Windows is coming soon."),
("🔐","Private by design","Face recognition and screen capture are off until you turn them on. Secrets live in your keychain.")]
pills=''.join(f'<div class="pillar"><span class="ic">{a}</span><span><b>{t}</b>{d}</span></div>' for a,t,d in pill)
hero=f'''<section class="band hero" aria-label="About Fusion">
{logo}
<div class="hero-top"><div>
<p class="eyebrow">Personal AI Infrastructure</p>
<h1 class="headline">Turn your knowledge into AI models you own.</h1>
<p class="what"><b>Don't just store your knowledge.</b> Fusion is a platform for building AI that learns from your life, on infrastructure you control. It takes in your recordings, videos, pictures, documents and email, understands them with models on your own computer, connects them around the people in them, and turns your corrections into datasets and models you own.</p>
<p class="verbs">Capture. Understand. Connect. Learn. <span>Repeat.</span></p>
<p class="status"><span>Public alpha</span><span>Mac and Linux today, Windows coming soon</span><span>Learning loop built in</span></p>
<p class="why"><b>Why it exists.</b> What you know lives in your recordings, files and the corrections you make every day, and today that knowledge trains other people's models in other people's clouds. Fusion keeps it on your computer and turns it into datasets and models that are yours to keep, check and switch off.</p>
{{CTA}}
</div>
<div class="bigloop"><svg viewBox="-12 -6 214 108" aria-hidden="true"><path d="{P}" fill="none" stroke="currentColor" stroke-width="15" stroke-linecap="round" stroke-linejoin="round"/></svg></div></div>
<p class="kicker">The Fusion loop</p>
<ol class="loop">{loop}</ol>
<div class="pillars">{pills}</div>
</section>
'''
shots=[("player","Recording player","Waveform with who spoke when, chapters, a summary and action items, and Ask beside it."),
("filetall","A recording's page","Chapters on the left, the player and transcript in the middle, summary, speakers and mentions on the right."),
("filemore","Everything about a file","More on the right: notes, similar, chat, graph, tags, page, fields, history, files, faces, datasets, metadata."),
("graph","Knowledge graph","People, places and things from your files, and how they connect."),
("graph3d","The graph in 3D","Tick 3D and turn the map; force, groups and tree layouts, list and table views."),
("graphtree","Tree view","Everything reached from one person, step by step, top-down, left-right or radial."),
("graphgroups","Groups","People, things and recordings that hang together, found level by level."),
("graphrefine","Refine with AI","Box-select on the map, then have AI read their recordings again."),
("person","Person page","Everything about one person: who they talk with, places, where they come up, every quote."),
("search","Search","Words, meaning and speakers across everything, each hit opening at the moment it was said."),
("askmodes","Ask: quick or deep research","Pick quick answers or deep research with its steps and minutes, or build a collection."),
("asksources","Ask: sources and models","Folders you allow, web search (your SearXNG, Brave, DuckDuckGo) and several models with a fallback."),
("workflows","Workflows","Built-in flows for audio, video, pictures and datasets; copy one or make your own."),
("canvas","Workflow canvas","Steps connected on a canvas: what runs on every new file."),
("sandboxes","Sandboxes","The microVMs Fusion runs tools in: the chat's shell, OpenRefine, Label Studio, training."),
("nodes","Nodes","Other machines of yours running Fusion, with their own workers and schedules."),
("dashboard","Dashboard","What's in your archive, how much is transcribed, and how it's used over time."),
("topics","Topics","Every topic in your library at a glance: pick some and generate a dataset from them."),
("datasets","Dataset builder","Examples as plain sentences: keep, fix or throw out, then make more and finish."),
("refine","Finish and clean","Finish a version, or open it in OpenRefine or Label Studio and bring the changes back."),
("labelstudio","Label Studio, set up for you","A labelling screen made for your dataset, which you can change; Fusion starts Label Studio itself."),
("makedata","Make data","Turn documents, topics and pictures into Q&A, dialogues, eval questions and more."),
("samevoice","Same or not?","Two voices, faces or pictures, judged blind with one key: your answers become training data."),
("learning","Learning","Your corrections train a new model, scored on held-out answers against the one in use."),
("remote","Remote access","A Cloudflare quick tunnel or your own domain, for the AI-app connection only."),
("mesh","Mesh","A private network for your phones, laptops and other Fusion machines, Nebula compatible.")]
import hashlib
def shot(k):
    """A screenshot's served name carries its content hash, so a changed or re-sent picture is never a stale cached copy."""
    h=hashlib.sha256(open(f'docs/screenshots/brochure/{k}.jpg','rb').read()).hexdigest()[:10]
    return f'screenshots/brochure/{k}-{h}.jpg'
fig=''.join(f'<figure class="shot"><img src="{shot(k)}" alt="{e(t)}: {e(d)}" width="1480" height="1125" loading="lazy" decoding="async"><figcaption><b>{e(t)}</b>{e(d)}</figcaption></figure>' for k,t,d in shots if os.path.exists(f'docs/screenshots/brochure/{k}.jpg'))
# the scroll tour: chapters in order, each with its screens (name, zoom point x% y%, zoom). site/tour.js animates it.
LOGO={k:'data:image/svg+xml;base64,'+__import__('base64').b64encode(open(f'docs/logos/{k}.svg','rb').read()).decode() for k in ('openrefine','label-studio')}
TOUR=[("capture","1 · Capture","Everything comes in by itself.",
  "Point Fusion at folders, email accounts and recordings. Built-in workflows pick up audio, video, pictures and documents as they arrive, and the Dashboard shows what is in your archive.",
  ["Watched folders, local or remote","Email accounts over IMAP","Built-in flows for audio, video, pictures and documents"],
  [("workflows",30,40,1.5),("dashboard",30,37,1.5)],[]),
 ("understand","2 · Understand","Every file becomes something you can read.",
  "Local models transcribe with speakers named. A recording's page has chapters on the left, the player and transcript in the middle, and on the right its summary, speakers, mentions, look-alikes, chat, notes, history, files and more.",
  ["Transcription with speakers named","Who spoke when, chapters, summary and action items","Every file's own tools, one click away"],
  [("player",30,70,1.7),("filetall",70,40,1.6),("filemore",62,30,1.7)],[]),
 ("connect","3 · Connect","People are the hub.",
  "Voices, faces, names and mentions point to one person. The graph links people, places and things across your files, and a person's page shows who they talk with and every quote.",
  ["One page per person, with voices and faces","A knowledge graph of people, places and things","Quotes highlighted in the transcript"],
  [("graph",50,70,1.6),("person",75,40,1.6)],[]),
 ("graph","4 · Explore","Turn the graph, walk it, refine it.",
  "See the graph in 3D, as groups, as a tree from one person, or as a list and table. Box or lasso a selection, find the path between two, and have AI read their recordings again to refine it.",
  ["3D, force, groups and tree layouts","Groups, claims, possible duplicates and snapshots","Refine a selection with AI"],
  [("graph3d",50,62,1.6),("graphtree",45,72,1.6),("graphgroups",45,45,1.6),("graphrefine",82,78,1.8)],[]),
 ("find","5 · Find and ask","Find it, then ask about it.",
  "Search everything at once by words, meaning or speaker. Ask answers with citations, does deep research over many steps and writes a report, with the models and sources you pick.",
  ["Words, meaning, pictures and sounds","Quick answers or deep research, with a report","Several models, folders you allow, web search"],
  [("search",80,70,1.7),("askmodes",60,30,1.9),("asksources",50,40,1.6)],[]),
 ("automate","6 · Automate","Compose what happens, safely.",
  "Every workflow is steps connected on a canvas, with loops, approvals, budgets and AI steps. Tools run in microVM sandboxes, on this computer or another of yours.",
  ["No code needed","Sandboxed tools and agents","Run on your other machines"],
  [("canvas",33,62,1.6),("sandboxes",40,40,1.5),("nodes",35,45,1.6)],[]),
 ("curate","7 · Curate","Turn what you know into datasets.",
  "Pick topics from your library and generate examples from them. Read each one as a plain sentence: keep it, fix it or throw it out. Clean it further in OpenRefine or label it in Label Studio: Fusion starts them for you and brings the changes back.",
  ["Examples you can read and fix","OpenRefine and Label Studio, set up for you","Versions you can export"],
  [("topics",34,60,1.6),("datasets",33,66,1.6),("refine",40,80,1.7),("labelstudio",50,40,1.5)],
  [("openrefine","OpenRefine"),("label-studio","Label Studio")]),
 ("learn","8 · Learn","Your answers train a better model.",
  "Answer Same or not? for faces, voices and pictures. Fusion trains a small model on your answers, scores it on held-out answers against the one in use, and uses it only with your OK. In the demo: 0.889 to 1.000.",
  ["Blind judging with one key","Scored on answers it never saw","Your OK to switch, one click to roll back"],
  [("samevoice",50,45,1.6),("learning",45,78,1.8),("makedata",28,47,1.5)],[]),
 ("reach","9 · Reach","Yours, from anywhere, privately.",
  "A Cloudflare quick tunnel or your own domain lets AI apps reach Fusion's MCP server, and only it. The mesh joins your phones, laptops and other Fusion machines on a private network.",
  ["Quick tunnel or your own domain","Nebula-compatible mesh, devices added by QR","The app itself never goes behind a tunnel"],
  [("remote",50,40,1.6),("mesh",50,40,1.6)],[])]
# the parts of a screen that come together at the start of the tour, as [x, y, w, h] in % of the picture
TILES={"workflows":[[0,0,100,7.1],[4,10,66,15],[3,26,57,12.5],[4.4,41,91.2,13.4],[4.4,55.6,91.2,12.1],[4.4,69,91.2,15.2],[4.4,85.4,91.2,12]]}
def logos_html(lg):
    """Logos of tools Fusion works with: whole, on a light chip, beside their names (docs/logos/README.md)."""
    if not lg: return ''
    return '<p class="tc-logos">Works with '+''.join(f'<span class="logo"><img src="{LOGO[k]}" alt="{e(n_)} logo" height="22" width="{88 if k=="label-studio" else 22}">{"" if k=="label-studio" else f"<span>{e(n_)}</span>"}</span>' for k,n_ in lg)+'</p>'
def tour_html():
    """The tour section: a plain list of chapters that site/tour.js turns into a pinned, scroll-driven stage."""
    SHOT={a:(b,c) for a,b,c in shots}
    ch=f'''<li class="tc tc-intro" id="tour-loop"><p class="tc-eye">The Fusion loop</p><h3>One recording, all the way to a model you own.</h3><p>Follow it: Fusion captures it, understands it with models on your own computer, connects it around the people in it, turns it into dataset rows you curate, and trains a small model on your corrections that is measured before it is used. Then it does it again for every new file.</p><ul class="tc-verbs"><li>Capture.</li><li>Understand.</li><li>Connect.</li><li>Learn.</li><li>Repeat.</li></ul></li>'''
    for k,eye,t,d,xs,sh,lg in TOUR:
        ims=''.join(f'<img src="{shot(n)}" alt="{e(SHOT[n][0])}: {e(SHOT[n][1])}" data-fx="{x}" data-fy="{y}" data-z="{z}"{f" data-tiles='{json.dumps(TILES[n],separators=(',',':'))}'" if n in TILES else ""} width="1480" height="1125" loading="lazy">' for n,x,y,z in sh if os.path.exists(f'docs/screenshots/brochure/{n}.jpg'))
        ch+=f'<li class="tc" id="tour-{k}"><div><p class="tc-eye">{eye}</p><h3>{e(t)}</h3><p>{e(d)}</p><ul>{"".join(f"<li>{e(x)}</li>" for x in xs)}</ul>{logos_html(lg)}</div><div class="tc-shots">{ims}</div></li>'
    ch+=f'''<li class="tc tc-end" id="tour-repeat"><p class="tc-eye">Repeat</p><h3>All of it, on your computer.</h3><p>One app for Mac and Linux, local models by default, and cloud AI only if you choose it. Fusion is open source and in public alpha.</p><p class="tc-cta"><a href="{REPO}/releases">Download for Mac or Linux</a><a href="#areas">Everything it can do</a></p></li>'''
    return f'''<section class="tour" id="tour" aria-labelledby="tour-h"><a class="tour-skip" href="#see">Skip the tour</a><div class="tour-head"><h2 id="tour-h">See how it works</h2><p>A walk through Fusion, screen by screen, with invented example data.</p></div><ol class="tour-ch">{ch}</ol></section>'''
FLY=[("🎙️","A recording","comes in and is transcribed, with speakers named."),
("🕸️","Connected","its people, places and quotes join your graph."),
("🧹","Curated","its lines become dataset rows you keep, fix or throw out."),
("⚖️","Judged","you answer Same or not? and Better answer?: blind picks."),
("🎓","Trained","a small model learns from those answers on your computer."),
("📈","Measured","it is scored against the model in use on answers it never saw, and used only with your OK.")]
fly=f'''<section class="band fly" id="flywheel" aria-labelledby="fly-h"><p class="kicker">The flywheel</p><h2 id="fly-h">Every correction makes your model better.</h2>
<p class="sub">One journey, end to end on your own computer: from a recording to a curated dataset to a trained model, then round again with every new file.</p>
<ol class="fly-steps">{''.join(f'<li><span class="ic">{a}</span><b>{e(t)}</b><span>{e(d)}</span></li>' for a,t,d in FLY)}</ol>
<figure class="fly-result"><img src="{shot('learning')}" alt="The Learning page: the new faces model scores 1.000 on held-out answers against 0.889 for the one in use" width="1480" height="1125" loading="lazy"><figcaption><b>Measured, not claimed.</b> In the demo, 100 answers on Same or not? (invented faces) trained a new faces model. On held-out answers it never saw, it scored <b>1.000</b> against <b>0.889</b> for the model in use (<b>+0.111</b>). Fusion waits for your OK before using it, and one click rolls it back.</figcaption></figure></section>'''
see=f'''<section class="band see" id="see" aria-label="Screens"><h2>See it working</h2><p class="sub">Real screens from the current build, with invented example data.</p><div class="shots">{fig}</div></section>'''
legend=''.join(f'<div><b><span class="k" style="background:var(--s{k})"></span>{n_}</b>{d}</div>' for k,n_,d in [
('v','Verified','Built, and used for real on a real computer, with real accounts where it needs one.'),
('u','Built','Built and covered by automated tests, often end to end with real models, but not yet used for real.'),
('x','Experimental','Built, but never run for real, because it needs real accounts, rented GPUs or a trained model.'),
('s','Coming soon','Planned. Timing may change.')])
REPO="https://github.com/adeelahmad/fusion.app"
GTM=open('site/gtm.html').read().strip()
DOMAIN="https://fusion.app.adeelahmad.net"
TITLE="Fusion: personal AI infrastructure, open source and local first"
DESC=("Fusion is a platform for building AI that learns from your life, on infrastructure you control. It transcribes, "
      "searches and connects your recordings, videos, pictures, documents and email around people, and turns your "
      "corrections into datasets and models you own. Open source, MIT, Mac and Linux.")
CAT_TITLE="Fusion: technical catalogue of every feature"
CAT_DESC=("Every Fusion feature by area, with user journeys, marked verified, built, planned or idea. "
          "Fusion is open-source personal AI infrastructure that runs on your own computer.")
def head(title, desc, path, ld=None):
    """The <head> both pages share: Tag Manager, title, description, canonical URL, icons, Open Graph, Twitter card,
    and JSON-LD describing Fusion as a SoftwareApplication."""
    url=f"{DOMAIN}/{path}"
    up="../"*path.count("/")
    ld=json.dumps(ld,ensure_ascii=False) if ld else json.dumps({"@context":"https://schema.org","@type":"SoftwareApplication","name":"Fusion",
        "applicationCategory":"MultimediaApplication","operatingSystem":"macOS, Linux","softwareVersion":"0.1.0",
        "description":DESC,"url":DOMAIN+"/","downloadUrl":f"{REPO}/releases","codeRepository":REPO,
        "license":"https://opensource.org/licenses/MIT","isAccessibleForFree":True,
        "offers":{"@type":"Offer","price":"0","priceCurrency":"USD"},
        "image":f"{DOMAIN}/brand/opengraph-light.png","screenshot":[f"{DOMAIN}/{shot(k)}" for k,_,_ in shots]},
        ensure_ascii=False)
    return f'''{GTM}
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{e(title)}</title>
<meta name="description" content="{e(desc)}">
<link rel="canonical" href="{url}">
<meta name="keywords" content="{e(KEYWORDS)}">
<meta name="robots" content="index,follow">
<meta name="theme-color" content="#3B63FB">
<link rel="icon" href="{up}favicon.ico" sizes="32x32">
<link rel="icon" href="{up}brand/icon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="{up}brand/icon-180.png">
<link rel="manifest" href="{up}site.webmanifest">
<link rel="alternate" type="text/plain" title="Fusion for LLMs" href="{up}llms.txt">
<meta property="og:type" content="website">
<meta property="og:site_name" content="Fusion">
<meta property="og:title" content="{e(title)}">
<meta property="og:description" content="{e(desc)}">
<meta property="og:url" content="{url}">
<meta property="og:image" content="{DOMAIN}/brand/opengraph-light.png">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta property="og:image:alt" content="Fusion: Capture. Understand. Connect. Learn. Repeat.">
<meta name="twitter:card" content="summary_large_image">
<meta name="twitter:title" content="{e(title)}">
<meta name="twitter:description" content="{e(desc)}">
<meta name="twitter:image" content="{DOMAIN}/brand/opengraph-light.png">
<script type="application/ld+json">{ld}</script>'''
# ---- the docs, as pages on the site (search engines can't read GitHub's file pages) ----
KEYWORDS=("personal AI infrastructure, local-first AI, private AI, transcription, speaker identification, face recognition, "
          "knowledge graph, personal knowledge management, dataset curation, fine-tuning, training data, local LLM, "
          "MCP server, open source, macOS, Linux")
# (source, served path, section); a link to any of these from another doc becomes a link on the site
DOC_SECTIONS=[("start","Start"),("guide","User guide"),("flows","Workflows and nodes"),("trust","Privacy and security")]
DOCS=([("docs/install-macos.md","docs/install-macos.html","start"),("docs/user/guide.md","docs/user/guide.html","start"),
       ("docs/user/getting-around.md","docs/user/getting-around.html","start"),("docs/releases.md","docs/releases.html","start"),
       ("CONTRIBUTING.md","contributing.html","start")]
      +[(f"docs/user/{f}",f"docs/user/{f[:-3]}.html","guide") for f in sorted(os.listdir('docs/user')) if f.endswith('.md') and f not in ('guide.md','getting-around.md')]
      +[(f"docs/{f}.md",f"docs/{f}.html","flows") for f in ('workflows','hooks-and-triggers','approvals','flow-control','search-by-meaning','search-metadata-tags')]
      +[(f"docs/nodes/{f}",f"docs/nodes/{f[:-3]}.html","flows") for f in sorted(os.listdir('docs/nodes')) if f.endswith('.md')]
      +[("PRIVACY.md","privacy.html","trust"),("docs/network.md","docs/network.html","trust"),("docs/threat-model.md","docs/threat-model.html","trust"),
        ("SECURITY.md","security.html","trust"),("docs/security/scan.md","docs/security/scan.html","trust")])
DOCS=[d for d in DOCS if os.path.exists(d[0])]
SERVED={src:out for src,out,_ in DOCS}
def rel(target, out):
    """target (a served path) as a link from the page served at out."""
    return os.path.relpath(target, os.path.dirname(out) or '.').replace(os.sep,'/')
def slug(t):
    """GitHub's heading anchors, so links like guide.md#the-knowledge-graph keep working."""
    t=re.sub(r'<[^>]+>','',t).strip().lower()
    return re.sub(r'[^\w\- ]','',t).replace(' ','-')
def link_to(href, src, out):
    """A Markdown link target in the doc at src, as the page served at out writes it."""
    if re.match(r'^[a-z]+:|^#',href): return href
    path,_,frag=href.partition('#')
    tgt=os.path.normpath(os.path.join(os.path.dirname(src),path))
    f='#'+frag if frag else ''
    if tgt in SERVED: return rel(SERVED[tgt],out)+f
    if tgt=='README.md': return rel('index.html',out)
    if tgt=='docs/FEATURES.md': return rel('catalogue.html',out)+'#features'
    if tgt.startswith('docs/screenshots/brochure/') and tgt.endswith('.jpg') and os.path.exists(tgt):
        return rel(shot(os.path.basename(tgt)[:-4]),out)
    if os.path.exists(tgt): return f"{REPO}/{'tree' if os.path.isdir(tgt) else 'blob'}/master/{tgt}"+f
    return href
def inline(t, src, out):
    """Inline Markdown: code, images, links, bold, italic, autolinks. Everything else is escaped."""
    keep=[]
    def k(x):
        keep.append(x); return f'\x00{len(keep)-1}\x00'
    t=re.sub(r'(`+)(.+?)\1',lambda m:k('<code>'+e(m.group(2).strip())+'</code>'),t)
    def img(m):
        a,h=m.group(1),link_to(m.group(2),src,out)
        size=' width="1480" height="1125"' if 'screenshots/brochure/' in h else ''
        return k(f'<img src="{e(h)}" alt="{e(a)}"{size} loading="lazy" decoding="async">')
    t=re.sub(r'!\[([^\]]*)\]\(([^)\s]+)\)',img,t)
    t=re.sub(r'\[([^\]]+)\]\(([^)\s]+)\)',lambda m:k(f'<a href="{e(link_to(m.group(2),src,out))}">')+m.group(1)+k('</a>'),t)
    t=re.sub(r'<(https?://[^>\s]+)>',lambda m:k(f'<a href="{e(m.group(1))}">{e(m.group(1))}</a>'),t)
    t=e(t,quote=False)
    t=re.sub(r'\*\*(.+?)\*\*',r'<strong>\1</strong>',t)
    t=re.sub(r'(?<![\w*])\*(?![\s*])(.+?)(?<![\s*])\*(?![\w*])',r'<em>\1</em>',t)
    t=re.sub(r'(?<!\w)_(?![\s_])(.+?)(?<![\s_])_(?!\w)',r'<em>\1</em>',t)
    while '\x00' in t:
        t=re.sub(r'\x00(\d+)\x00',lambda m:keep[int(m.group(1))],t)
    return t
LIST=re.compile(r'^(\s*)([-*+]|\d+[.)])\s+(.*)$')
def md(text, src, out, ids=None):
    """A small Markdown renderer for our own docs: headings, paragraphs, nested lists, code, tables, quotes, rules."""
    L=text.split('\n'); i=0; h=[]; buf=[]
    ids={} if ids is None else ids
    def hid(t):
        b=slug(t); n_=ids.get(b,0); ids[b]=n_+1
        return b if n_==0 else f'{b}-{n_}'
    def para():
        if buf: h.append('<p>'+inline(' '.join(x.strip() for x in buf),src,out)+'</p>'); buf.clear()
    def lists(items):
        res=[]; stack=[]
        for ind,ordered,txt in items:
            while stack and ind<stack[-1][0]:
                res.append('</li></'+stack.pop()[1]+'>')
            if not stack or ind>stack[-1][0]:
                tag='ol' if ordered else 'ul'; stack.append((ind,tag)); res.append(f'<{tag}><li>')
            else:
                res.append('</li><li>')
            res.append(inline(txt,src,out))
        while stack: res.append('</li></'+stack.pop()[1]+'>')
        return ''.join(res)
    while i<len(L):
        l=L[i]
        if re.match(r'^\s*```',l):
            para(); ind=len(l)-len(l.lstrip()); lang=l.strip()[3:].strip(); i+=1; code=[]
            while i<len(L) and not re.match(r'^\s*```',L[i]):
                code.append(L[i][ind:] if L[i][:ind].strip()=='' else L[i]); i+=1
            i+=1
            cls=f' class="language-{e(lang)}"' if lang else ''
            h.append(f'<pre><code{cls}>'+e('\n'.join(code))+'</code></pre>'); continue
        m=re.match(r'^(#{1,6})\s+(.*?)\s*#*\s*$',l)
        if m:
            para(); n_=len(m.group(1)); t=m.group(2)
            h.append(f'<h{n_} id="{hid(t)}">{inline(t,src,out)}</h{n_}>'); i+=1; continue
        if re.match(r'^\s*([-*_])(\s*\1){2,}\s*$',l):
            para(); h.append('<hr>'); i+=1; continue
        if l.lstrip().startswith('|') and i+1<len(L) and re.match(r'^\s*\|?\s*:?-{2,}',L[i+1]):
            para()
            cells=lambda r:[c.strip().replace('\\|','|') for c in re.split(r'(?<!\\)\|',r.strip().strip('|'))]
            hd=cells(l); i+=2; rows=[]
            while i<len(L) and L[i].lstrip().startswith('|'):
                rows.append(cells(L[i])); i+=1
            h.append('<div class="tbl"><table><thead><tr>'+''.join(f'<th>{inline(c,src,out)}</th>' for c in hd)+'</tr></thead><tbody>'
                     +''.join('<tr>'+''.join(f'<td>{inline(c,src,out)}</td>' for c in r)+'</tr>' for r in rows)+'</tbody></table></div>'); continue
        if l.startswith('>'):
            para(); q=[]
            while i<len(L) and L[i].startswith('>'):
                q.append(L[i][1:].lstrip()); i+=1
            h.append('<blockquote>'+md('\n'.join(q),src,out,ids)+'</blockquote>'); continue
        if LIST.match(l):
            para(); items=[]
            while i<len(L):
                m=LIST.match(L[i])
                if m:
                    items.append([len(m.group(1)),m.group(2)[0].isdigit(),m.group(3)]); i+=1; continue
                if L[i].strip() and L[i].startswith(' ') and not re.match(r'^\s*```',L[i]):
                    items[-1][2]+=' '+L[i].strip(); i+=1; continue
                if not L[i].strip() and i+1<len(L) and LIST.match(L[i+1]):
                    i+=1; continue
                break
            h.append(lists(items)); continue
        if re.match(r'^\s*<!--',l):
            para()
            while i<len(L) and '-->' not in L[i]: i+=1
            i+=1; continue
        if not l.strip():
            para(); i+=1; continue
        buf.append(l); i+=1
    para()
    return '\n'.join(h)
DOC_CSS=""":root{color-scheme:light dark;--bg:light-dark(#fff,#121417);--ink:light-dark(#1f1f1f,#e8eaed);--mute:light-dark(#5f6368,#9aa0a6);--rule:light-dark(#e3e5e8,#2c3036);--soft:light-dark(#f6f8fc,#1b1e23);--fa:light-dark(#3B63FB,#7d9bff)}
*{box-sizing:border-box;min-width:0}body{margin:0;background:var(--bg);color:var(--ink);font:17px/1.6 -apple-system,BlinkMacSystemFont,"SF Pro Text","Segoe UI",Figtree,system-ui,sans-serif}
a{color:var(--fa)}.topnav{display:flex;flex-wrap:wrap;align-items:center;gap:6px 20px;max-width:1180px;margin:0 auto;padding:16px max(5vw,16px);font-weight:600;font-size:15px}.topnav a{color:var(--ink);text-decoration:none}.topnav a:hover{color:var(--fa)}.topnav .home{margin-right:auto;font-weight:900;font-size:20px;letter-spacing:-.02em}
.doc{max-width:860px;margin:0 auto;padding:8px max(5vw,16px) 40px}.crumbs{font-size:14px;color:var(--mute);margin:0 0 6px}.crumbs a{color:var(--mute)}
h1{font-size:clamp(30px,4.4vw,42px);line-height:1.1;letter-spacing:-.02em;margin:.2em 0 .5em}h2{font-size:26px;margin:1.6em 0 .4em;letter-spacing:-.01em}h3{font-size:20px;margin:1.4em 0 .3em}h4,h5,h6{font-size:17px;margin:1.2em 0 .3em}
code{font:.88em ui-monospace,SFMono-Regular,Menlo,monospace;background:var(--soft);padding:.1em .35em;border-radius:5px}pre{background:var(--soft);padding:14px 16px;border-radius:10px;overflow-x:auto;line-height:1.45}pre code{background:none;padding:0}
.tbl{overflow-x:auto}table{border-collapse:collapse;font-size:15px;margin:1em 0}th,td{border:1px solid var(--rule);padding:6px 10px;text-align:left;vertical-align:top}th{background:var(--soft)}
blockquote{margin:1em 0;padding:4px 16px;border-left:4px solid var(--fa);background:var(--soft);border-radius:0 8px 8px 0}img{max-width:100%;height:auto;border-radius:10px;border:1px solid var(--rule)}hr{border:0;border-top:1px solid var(--rule);margin:2em 0}
.sec{columns:2 20em;gap:32px}.sec section{break-inside:avoid;margin-bottom:18px}.sec h2{font-size:21px;margin:.4em 0}.sec ul{margin:0;padding-left:1.1em}.sec li{margin:.35em 0}.sec li span{display:block;color:var(--mute);font-size:14.5px;line-height:1.45}
.foot{max-width:1180px;margin:0 auto;padding:28px max(5vw,16px) 40px;border-top:1px solid var(--rule);font-size:14.5px;color:var(--mute)}.foot nav{display:flex;flex-wrap:wrap;gap:6px 18px;margin-bottom:10px}.foot a{color:var(--ink)}"""
def first_para(text):
    """The first plain paragraph, as a meta description of at most about 155 characters."""
    for blk in re.split(r'\n\s*\n',re.sub(r'```.*?```','',text,flags=re.S)):
        b=blk.strip()
        if b and not b.startswith(('#','|','>','- ','* ','<','!','1.')):
            t=re.sub(r'\s+',' ',re.sub(r'[`*]','',re.sub(r'\[([^\]]+)\]\([^)]*\)',r'\1',b)))
            return t if len(t)<=158 else t[:155].rsplit(' ',1)[0]+'…'
    return ''
def doc_meta(src):
    text=open(src).read()
    m=re.search(r'^#\s+(.+)$',text,re.M)
    t=re.sub(r'[`*]','',m.group(1)).strip() if m else os.path.basename(src)[:-3]
    return text,t,first_para(text) or f"{t}: part of the Fusion documentation."
def site_nav(out):
    r=lambda t: rel(t,out)
    return (f'<nav class="topnav" aria-label="Site"><a class="home" href="{r("index.html")}">Fusion</a><a href="{r("docs/index.html")}">Docs</a>'
            f'<a href="{r("docs/install-macos.html")}">Install</a><a href="{r("catalogue.html")}">Catalogue</a><a href="{r("privacy.html")}">Privacy</a>'
            f'<a href="{REPO}/releases">Download</a><a href="{REPO}">GitHub</a></nav>')
FOOT_LINKS=[("docs/index.html","Documentation"),("docs/user/guide.html","User guide"),("docs/install-macos.html","Install on a Mac"),
            ("catalogue.html","Technical catalogue"),("privacy.html","Privacy"),("docs/network.html","Network connections"),
            ("docs/threat-model.html","Threat model"),("security.html","Security"),("contributing.html","Contributing")]
def foot_links(out):
    return ''.join(f'<a href="{rel(p,out)}">{e(n_)}</a>' for p,n_ in FOOT_LINKS)
def site_foot(out):
    return (f'<footer class="foot"><nav aria-label="More">{foot_links(out)}<a href="{REPO}">Source on GitHub</a></nav>'
            '<p>Fusion is MIT licensed. This website uses Google Tag Manager to count visits; the Fusion app itself has no trackers or analytics.</p></footer>')
def doc_page(src,out,sec):
    text,t,d=doc_meta(src)
    ld={"@context":"https://schema.org","@graph":[
        {"@type":"TechArticle","headline":t,"description":d,"url":f"{DOMAIN}/{out}","inLanguage":"en",
         "isPartOf":{"@type":"WebSite","name":"Fusion","url":DOMAIN+"/"},"about":{"@type":"SoftwareApplication","name":"Fusion"}},
        {"@type":"BreadcrumbList","itemListElement":[{"@type":"ListItem","position":1,"name":"Fusion","item":DOMAIN+"/"},
         {"@type":"ListItem","position":2,"name":"Docs","item":f"{DOMAIN}/docs/index.html"},
         {"@type":"ListItem","position":3,"name":t,"item":f"{DOMAIN}/{out}"}]}]}
    return f'''<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
{head(f"{t} · Fusion docs", d, out, ld)}
<style>{DOC_CSS}</style></head><body>
{site_nav(out)}
<main class="doc"><p class="crumbs"><a href="{rel("docs/index.html",out)}">Docs</a> &rsaquo; {e(dict(DOC_SECTIONS)[sec])}</p>
{md(text,src,out)}
<p class="crumbs" style="margin-top:2em">Source: <a href="{REPO}/blob/master/{src}">{e(src)} on GitHub</a></p></main>
{site_foot(out)}
</body></html>'''
def docs_index():
    out="docs/index.html"
    def item(s,o):
        _,t,d=doc_meta(s)
        return f'<li><a href="{rel(o,out)}">{e(t)}</a><span>{e(d)}</span></li>'
    secs=''.join(f'<section><h2>{e(n_)}</h2><ul>'+''.join(item(s,o) for s,o,k in DOCS if k==key)+'</ul></section>' for key,n_ in DOC_SECTIONS)
    t="Fusion documentation"
    d="Install Fusion, learn every page of the app, compose workflows, and read how Fusion keeps your data private: every Fusion guide in one place."
    ld={"@context":"https://schema.org","@type":"CollectionPage","name":t,"description":d,"url":f"{DOMAIN}/{out}"}
    return f'''<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
{head(t, d, out, ld)}
<style>{DOC_CSS}</style></head><body>
{site_nav(out)}
<main class="doc" style="max-width:1100px"><h1>{t}</h1><p>{d} New here? Start with <a href="install-macos.html">installing on a Mac</a> and <a href="user/getting-around.html">getting around the app</a>.</p>
<div class="sec">{secs}</div></main>
{site_foot(out)}
</body></html>'''
def docs_pages():
    pages={"docs/index.html":docs_index()}
    for s,o,k in DOCS: pages[o]=doc_page(s,o,k)
    return pages
def sitemap():
    def u(loc,pr,extra=''):
        return f'  <url><loc>{DOMAIN}/{loc}</loc><changefreq>weekly</changefreq><priority>{pr}</priority>{extra}</url>'
    imgs=''.join(f'\n    <image:image><image:loc>{DOMAIN}/{shot(k)}</image:loc></image:image>' for k,_,_ in shots if os.path.exists(f'docs/screenshots/brochure/{k}.jpg'))
    lines=[u('','1.0',imgs+'\n  '),u('catalogue.html','0.7'),u('docs/index.html','0.8')]+[u(o,'0.6') for _,o,_ in DOCS]+[u('llms-full.txt','0.3')]
    return ('<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" '
            'xmlns:image="http://www.google.com/schemas/sitemap-image/1.1">\n'+'\n'.join(lines)+'\n</urlset>\n')
nav=f'''<nav class="topnav" aria-label="Site"><a href="{REPO}/releases">Download</a><a href="{REPO}">Source on GitHub</a><a href="docs/index.html">Docs</a><a href="docs/install-macos.html">Install</a><a href="catalogue.html">Technical catalogue</a><a href="privacy.html">Privacy</a></nav>'''
hero=hero.replace('{CTA}',f'<p class="cta"><a class="btn" href="{REPO}/releases">Download for Mac or Linux</a><a class="btn alt" href="#areas">Everything it can do</a></p>')
page=f'''<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
{head(TITLE, DESC, "")}
<style>{css}{open('site/tour.css').read()}</style></head><body>
{nav}
{hero}{fly}{tour_html()}{see}
<header class="band">
<h2 style="font-size:clamp(30px,4.4vw,46px);line-height:1.05;letter-spacing:-.02em;margin:0 0 12px;font-weight:900">Everything Fusion can do</h2>
<p class="lede">Every feature, grouped by what it works on, and how far along each one honestly is.</p>
<div class="stats">
<div class="stat"><b>{n}</b><span>features in {len(G)} areas</span></div>
<div class="stat v"><b>{tot["v"]}</b><span>verified</span></div>
<div class="stat u"><b>{tot["u"]}</b><span>built, being verified</span></div>
<div class="stat x"><b>{tot["x"]}</b><span>experimental</span></div>
<div class="stat s"><b>{tot["s"]}</b><span>coming soon</span></div>
</div>
<div class="legend2">{legend}</div>
<p class="count-note">Why {n} and not {CATALOGUE}? The <a href="catalogue.html">full technical catalogue</a> has {CATALOGUE} entries, one per piece of work. Here, entries that make one thing you'd use are grouped into one feature, some are split so each feature does one job, and build and release plumbing is folded into "Regular updates".</p>
<nav class="chips" id="areas" aria-label="Areas">{chips}</nav>
<div class="tools"><input type="search" id="q" placeholder="Search features" aria-label="Search features"></div>
</header>
<main class="wrap">
<table>
{thead}
{body}
</table>
<p class="empty" id="none" hidden>No feature matches that search.</p>
</main>
<footer class="band foot">
<nav class="footnav" aria-label="More">{foot_links("index.html")}</nav>
<p>Everything runs on your own computer by default. Face recognition and screen recording are off until you turn them on, and cloud AI is used only if you choose it. Fusion is a public alpha: read what's verified before relying on a feature, and keep backups. This website uses Google Tag Manager to count visits; the Fusion app itself has no trackers or analytics. Fusion is MIT licensed and made in the open at <a href="{REPO}">GitHub</a>.</p>
</footer>
<script>
{{const q=document.getElementById("q"),none=document.getElementById("none");
q.addEventListener("input",()=>{{const t=q.value.trim().toLowerCase();let any=0;
for(const tb of document.querySelectorAll("tbody")){{let v=0;const gm=tb.querySelector(".gh").textContent.toLowerCase().includes(t);
for(const r of tb.querySelectorAll("tr.f")){{const ok=!t||gm||r.textContent.toLowerCase().includes(t);r.hidden=!ok;v+=ok}}
tb.hidden=!v;any+=v}}none.hidden=!!any}})}}
</script>
<script>{open('site/tour.js').read()}</script>
</body></html>'''
# the catalogue page keeps its own body; its head is the shared one
cat=open('site/catalogue.html').read()
a=cat.index('<meta charset="utf-8">')+len('<meta charset="utf-8">'); b=cat.index('<style>')
catalogue=cat[:a]+"\n"+head(CAT_TITLE, CAT_DESC, "catalogue.html")+"\n"+cat[b:]
for src,o in SERVED.items():
    catalogue=re.sub(r'https://github\.com/adeelahmad/[\w.]+/blob/master/'+re.escape(src)+r'(?=["#])',o,catalogue)
# what search engines and language models read
cat_rows=json.load(open('docs/features/features.json'))['areas']
LABEL={'v':'Verified','u':'Built','x':'Experimental','s':'Coming soon'}
full=[f"# Fusion\n\n> {DESC}\n",
      "Status: public alpha 0.1.0. Mac (Apple Silicon) and Linux (x86-64); Windows coming soon.",
      f"Website: {DOMAIN}/  Source: {REPO}  Downloads: {REPO}/releases  Licence: MIT\n",
      "Statuses: Verified = used for real on a real computer; Built = covered by automated tests, not yet used for real; "
      "Experimental = built but needs real accounts or hardware to run; Coming soon = planned.\n"]
for g in G:
    full.append(f"## {g['name']}\n\n{g['tag']}\n")
    full+= [f"- **{t}** ({LABEL[st]}): {d}" for _,t,d,st in g['rows']]
    full.append("")
full.append("## Technical catalogue\n")
for area in cat_rows:
    full.append(f"### {area['area']}\n")
    full+= [f"- {r['feature']}" for r in area['rows']]
    full.append("")
outputs={'site/index.html':page,'site/catalogue.html':catalogue,'site/llms-full.txt':"\n".join(full).rstrip()+"\n",'site/sitemap.xml':sitemap()}
# the docs pages are written at deploy time only (pages.yml: --docs _site); --check renders them to catch errors
docs=docs_pages()
if '--docs' in sys.argv:
    dest=sys.argv[sys.argv.index('--docs')+1]
    for k,v in docs.items():
        os.makedirs(os.path.join(dest,os.path.dirname(k)),exist_ok=True); open(os.path.join(dest,k),'w').write(v)
    print(len(docs),'docs pages in',dest); sys.exit(0)
stale=[k for k,v in outputs.items() if not os.path.exists(k) or open(k).read()!=v]
if '--check' in sys.argv:
    if stale:
        sys.exit(f"{', '.join(stale)} stale: run python3 -I rust/tools/site_build.py")
else:
    for k,v in outputs.items():
        open(k,'w').write(v)
    print(n,tot)
