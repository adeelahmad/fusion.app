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
css+=extra+'.cta{display:flex;flex-wrap:wrap;gap:10px;margin:18px 0 0}.btn{display:inline-block;padding:10px 18px;border-radius:999px;font-weight:700;text-decoration:none;background:var(--fa);color:#fff}.btn.alt{background:var(--soft);color:var(--ink)}@media print{.cta{display:none}}.topnav{display:flex;flex-wrap:wrap;gap:6px 20px;justify-content:flex-end;max-width:1180px;margin:0 auto;padding:16px max(5vw,16px) 0;font-weight:600;font-size:15px}.topnav a{color:var(--ink);text-decoration:none}.topnav a:hover{color:var(--fa)}.count-note a,.foot a{color:var(--fa)}@media print{.topnav{display:none}}'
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
fig=''.join(f'<figure class="shot"><img src="{shot(k)}" alt="{e(t)}: {e(d)}" loading="eager"><figcaption><b>{e(t)}</b>{e(d)}</figcaption></figure>' for k,t,d in shots if os.path.exists(f'docs/screenshots/brochure/{k}.jpg'))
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
    return '<p class="tc-logos">Works with '+''.join(f'<span class="logo"><img src="{LOGO[k]}" alt="{e(n_)}" height="22">{"" if k=="label-studio" else f"<span>{e(n_)}</span>"}</span>' for k,n_ in lg)+'</p>'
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
def head(title, desc, path):
    """The <head> both pages share: Tag Manager, title, description, canonical URL, icons, Open Graph, Twitter card,
    and JSON-LD describing Fusion as a SoftwareApplication."""
    url=f"{DOMAIN}/{path}"
    ld=json.dumps({"@context":"https://schema.org","@type":"SoftwareApplication","name":"Fusion",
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
<meta name="robots" content="index,follow">
<meta name="theme-color" content="#3B63FB">
<link rel="icon" href="favicon.ico" sizes="32x32">
<link rel="icon" href="brand/icon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="brand/icon-180.png">
<link rel="manifest" href="site.webmanifest">
<link rel="alternate" type="text/plain" title="Fusion for LLMs" href="llms.txt">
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
nav=f'''<nav class="topnav" aria-label="Site"><a href="{REPO}/releases">Download</a><a href="{REPO}">Source on GitHub</a><a href="catalogue.html">Technical catalogue</a><a href="{REPO}/blob/master/PRIVACY.md">Privacy</a></nav>'''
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
outputs={'site/index.html':page,'site/catalogue.html':catalogue,'site/llms-full.txt':"\n".join(full).rstrip()+"\n"}
stale=[k for k,v in outputs.items() if not os.path.exists(k) or open(k).read()!=v]
if '--check' in sys.argv:
    if stale:
        sys.exit(f"{', '.join(stale)} stale: run python3 -I rust/tools/site_build.py")
else:
    for k,v in outputs.items():
        open(k,'w').write(v)
    print(n,tot)
