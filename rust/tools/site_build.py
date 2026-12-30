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
 'tr[data-s=v] .ok{background:var(--sv)}tr[data-s=r] .ok{background:var(--sr)}tr[data-s=u] .ok{background:var(--su)}tr[data-s=x] .ok{background:var(--sx)}tr[data-s=s] .ok{background:var(--ss)}')
css=css.replace('.c{width:9.5em;','.c{width:8.2em;')
css=css.replace('.c{width:8.5em}thead th{white-space:nowrap}','.c{width:7.2em}thead th{white-space:nowrap;font-size:11px}')
extra='''
:root{--fa-ink:light-dark(#fff,#131313);--sv:light-dark(#05834E,#44C98E);--sr:light-dark(#3B63FB,#5B82FF);--su:light-dark(#7B4FD8,#A98BF0);--sx:light-dark(#b45309,#fbbf24);--ss:light-dark(#6b7280,#9ca3af)}
.stat.v b{color:var(--sv)}.stat.r b{color:var(--sr)}.stat.u b{color:var(--su)}.stat.x b{color:var(--sx)}.stat.s b{color:var(--ss)}
.pill{display:none;margin-top:6px;font-size:12.5px;font-weight:600;padding:2px 9px;border-radius:999px;width:max-content}
tr[data-s=v] .pill{color:var(--sv);background:color-mix(in srgb,var(--sv) 12%,var(--bg))}tr[data-s=r] .pill{color:var(--sr);background:color-mix(in srgb,var(--sr) 12%,var(--bg))}tr[data-s=u] .pill{color:var(--su);background:color-mix(in srgb,var(--su) 12%,var(--bg))}tr[data-s=x] .pill{color:var(--sx);background:color-mix(in srgb,var(--sx) 14%,var(--bg))}tr[data-s=s] .pill{color:var(--ss);background:color-mix(in srgb,var(--ss) 14%,var(--bg))}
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
@media screen and (max-width:700px){.c,thead th:not(:first-child){display:none}.pill{display:block}tr.f th{padding-right:0}.shots{grid-template-columns:1fr}table,tbody,tr,tr.f th,.gh th{display:block;width:auto}thead{display:none}tbody[hidden],tr[hidden]{display:none}tr.f{margin:10px 0;border:1px solid var(--rule);border-radius:14px;background:var(--bg)}tr.f th{display:flex;padding:14px 14px;border-bottom:0}tr.f th small{font-size:14.5px}.gh th{padding:26px 0 10px}.gh-in b{font-size:21px}}
@media print{.see{padding-top:0;padding-bottom:6px}thead small{display:none}thead th{font-size:11px!important}tr.f th{padding:5px 6px 5px 0!important}.see+header{padding-top:10px}.stats{margin-bottom:10px}.see h2{font-size:24px}.shots{gap:10px}.shot figcaption{font-size:11px}.shot figcaption b{font-size:12.5px}.headline{font-size:29px;margin-bottom:10px}.what{font-size:12.5px;margin-bottom:8px}.hero-top{grid-template-columns:minmax(0,1.5fr) minmax(0,1fr);gap:22px}.bigloop{padding:10%}.hero .kicker{margin-top:14px}.loop{margin-top:10px}.loop li{padding:10px 9px}.loop p{margin-bottom:6px}.pillars{margin-top:8px}.eyebrow{font-size:14px}.verbs{font-size:14px}.status span{font-size:11px;padding:3px 9px}.legend2 div{font-size:11px}.count-note{font-size:11px}.legend2{margin-bottom:10px}}
'''
css=css.replace('/* VOICE work: a public product page, plain and friendly','/* VOICE work: an investor and early-user brochure, plain and friendly',1)
css+=extra+'.cta{display:flex;flex-wrap:wrap;gap:10px;margin:18px 0 0}.btn{display:inline-block;padding:10px 18px;border-radius:999px;font-weight:700;text-decoration:none;background:var(--fa);color:var(--fa-ink)}.btn.alt{background:var(--soft);color:var(--ink)}@media print{.cta{display:none}}.topnav{display:flex;flex-wrap:wrap;gap:6px 20px;justify-content:flex-end;max-width:1180px;margin:0 auto;padding:16px max(5vw,16px) 0;font-weight:600;font-size:15px}.topnav a{color:var(--ink);text-decoration:none}.topnav a:hover{color:var(--fa)}.count-note a,.foot a{color:var(--fa)}.footnav{display:flex;flex-wrap:wrap;gap:6px 18px;margin:0 0 12px;font-weight:600}@media print{.topnav{display:none}}'
S=[('v','Developed and tested','Used for real'),('r','Tested on a Mac','With invented files'),('u','Developed','Automated tests only'),('x','Experimental','Needs real accounts or hardware'),('s','Open','Coming soon')]
LAB={k:n for k,n,_ in S}
rows=[r for g in G for r in g['rows']]
tot={k:sum(1 for r in rows if r[3]==k) for k,_,_ in S}
n=len(rows)
chips="".join(f'<a href="#{g["id"]}"><span>{g["icon"]}</span>{e(g["name"])}</a>' for g in G)
body=""
for g in G:
    body+=f'<tbody id="{g["id"]}" style="--g:{g["col"]}"><tr class="gh"><th colspan="6" scope="rowgroup"><div class="gh-in"><span class="tile">{g["icon"]}</span><span><b>{e(g["name"])}</b><small>{e(g["tag"])}</small></span><span class="cnt">{len(g["rows"])} features</span></div></th></tr>'
    for em,t,d,st in g['rows']:
        cells="".join(f'<td class="c" data-l="{lab}">{"<span class=ok aria-label=Yes>✓</span>" if st==k else "<span class=no aria-hidden=true>–</span>"}</td>' for k,lab,_ in S)
        body+=f'<tr class="f" data-s="{st}"><th scope="row"><span class="em">{em}</span><span><b>{e(t)}</b><small>{e(d)}</small><span class="pill">{LAB[st]}</span></span></th>{cells}</tr>'
    body+='</tbody>'
thead='<thead><tr><th scope="col">Feature</th>'+''.join(f'<th scope="col"><span class="k" style="background:var(--s{k})"></span>{n_}<small>{d}</small></th>' for k,n_,d in S)+'</tr></thead>'
logo=f'<div class="brand"><svg class="mk" viewBox="8 16 84 63" aria-hidden="true"><path d="M14 34v28M28 22v52M42 30v36" fill="none" stroke="currentColor" stroke-width="9" stroke-linecap="round"/><path d="M42 48 64 28 82 56 60 72Z" fill="none" stroke="currentColor" stroke-width="5" stroke-linejoin="round"/><circle cx="64" cy="28" r="8" fill="currentColor"/><circle cx="82" cy="56" r="8" fill="currentColor"/><circle cx="60" cy="72" r="7" fill="currentColor"/></svg><b>Fusion</b></div>'
steps=[("📥","Capture","Everything you record, receive and read, gathered on your own computer.",["Watched folders, local or remote","Email accounts","Screen and meeting capture, when you turn it on","Documents, pictures and videos of every common kind"]),
("🧠","Understand","Local models read, listen and look, so every file becomes searchable.",["Transcription with speakers named","Text, objects, scenes and captions in pictures and video","Documents read, scans OCR'd","Search by words, meaning, picture or sound"]),
("🕸️","Connect","People are the hub: voices, faces, names and mentions meet in one place.",["One page per person, with voices and faces","A knowledge graph of people, places and things","Topics, homes and kinds to organise it all","Your day on one page"]),
("🎓","Learn","Your knowledge becomes clean datasets and small models you own.",["Datasets made and reviewed from your own data","Blind picks that become training data","Fine-tuning for search, speech and chat","Evals that show what got better"]),
("🔁","Repeat","Workflows and agents run the loop again on every new file.",["A visual workflow canvas, no code needed","AI agents with tools you choose, in a sandbox","Approvals, budgets and webhooks","Connect ChatGPT and other AI apps, with your OK"])]
loop=''.join(f'<li><span class="ic">{a}</span><h3>{t}.</h3><p>{d}</p><ul>{"".join(f"<li>{x}</li>" for x in xs)}</ul></li>' for a,t,d,xs in steps)
pill=[("✦","Agents do the work","An assistant on every page uses Fusion for you, step by step with Undo, and asks before anything risky."),("🏠","Local first","Your data and models stay on your computer. Cloud AI only if you choose it."),
("📦","One app","One download for Mac, Linux or Windows, with nothing else to install."),
("🔐","Private by design","Face recognition and screen capture are off until you turn them on. Secrets live in your keychain.")]
pills=''.join(f'<div class="pillar"><span class="ic">{a}</span><span><b>{t}</b>{d}</span></div>' for a,t,d in pill)
hero=f'''<section class="band hero" aria-label="About Fusion">
{logo}
<div class="hero-top"><div>
<p class="eyebrow">The Agentic AI Factory</p>
<h1 class="headline">Your own AI engineers and ML team.</h1>
<p class="subhead">No ML knowledge needed. Agents turn your knowledge into AI models you own.</p>
<p class="what"><b>Tell Fusion what you want, and its agents do the work: find and curate your data, mask what's private, train and check the model, and ask you before anything risky.</b> Knowledge transfer from humans to AI: <b>most AI apps help people use what AI knows. Fusion works the other way: it helps AI learn what you know.</b> Fusion is a platform for building AI that learns from your life, on infrastructure you control. It takes in your recordings, videos, pictures, documents and email, understands them with models on your own computer, connects them around the people in them, and turns your corrections into datasets and models you own.</p>
<p class="verbs">Capture. Understand. Connect. Learn. <span>Repeat.</span></p>
<p class="status"><span>Public alpha</span><span>Mac, Linux and Windows</span><span>Learning loop built in</span></p>
<p class="why"><b>Why it exists.</b> What you know lives in your recordings, files and the corrections you make every day, and today that knowledge trains other people's models in other people's clouds. Fusion keeps it on your computer and turns it into datasets and models that are yours to keep, check and switch off.</p>
{{CTA}}
</div>
<div class="bigloop"><svg viewBox="8 16 84 63" aria-hidden="true"><path d="M14 34v28M28 22v52M42 30v36" fill="none" stroke="currentColor" stroke-width="9" stroke-linecap="round"/><path d="M42 48 64 28 82 56 60 72Z" fill="none" stroke="currentColor" stroke-width="5" stroke-linejoin="round"/><circle cx="64" cy="28" r="8" fill="currentColor"/><circle cx="82" cy="56" r="8" fill="currentColor"/><circle cx="60" cy="72" r="7" fill="currentColor"/></svg></div></div>
<p class="kicker">The Fusion loop</p>
<ol class="loop">{loop}</ol>
<div class="pillars">{pills}</div>
</section>
'''
shots=[("home","Home","One box to search or ask, and what's waiting for you underneath."),
("review","To review","Everything waiting for your word in one list: names, approvals, homes and answers to check."),
("noticed","Worth knowing","Things no single file says: a guest's allergy in one call and a cake recipe in another, side by side with where each came from."),
("player","Recording player","Waveform with who spoke when, chapters, a summary and action items, and Ask beside it."),
("filetall","A recording's page","Chapters on the left, the player and transcript in the middle, summary, speakers and mentions on the right."),
("filemore","Everything about a file","More on the right: notes, similar, chat, graph, tags, page, fields, history, files, faces, datasets, metadata."),
("mood","Mood and sounds","The tone of each line from its words, and SenseVoice's tags on each line's audio (an estimate, not a verified feeling)."),
("library","Library","Recordings, videos, pictures, documents and web pages together, in the order they happened."),
("photos","Photos","Every photo and video by day, with people, places, albums and this day in other years."),
("videoplayer","Video player","Any video with its frames, transcript and what's in it, played in the app."),
("scenes","Scene search","Say what you'd see, such as a clock tower in a city, and get the shots that show it."),
("makecopy","Make a copy","With subtitles, with faces blurred, in parts, smaller or sharper: the original never changes."),
("capture","Capture","Record a talk, a screen or several cameras, add files or paste a link, and see what comes in by itself."),
("inbox","Email inbox","A whole mail app: folders, conversations, answers, and one press to file what's attached."),
("timeline","Timeline","Everything you have, day by day."),
("notes","Knowledge editor","A BlockSuite page on any recording, person or topic: / for blocks, @ for people, # for recordings."),
("notescanvas","Whiteboard","The same page as an endless canvas, to arrange your thinking in space."),
("persontone","Notes on a person","A person's page with your own notes in the middle, beside what Fusion found."),
("graph","Knowledge graph","People, places and things from your files, and how they connect."),
("graph3d","The graph in 3D","Tick 3D and turn the map; force, groups and tree layouts, list and table views."),
("graphtree","Tree view","Everything reached from one person, step by step, top-down, left-right or radial."),
("graphgroups","Groups","People, things and recordings that hang together, found level by level."),
("graphrefine","Refine with AI","Box-select on the map, then have AI read their recordings again."),
("person","Person page","Everything about one person: who they talk with, places, where they come up, every quote."),
("catchup","Catch up","What you and a person said you'd do for each other, and what to ask them about, each with the moment it was said."),
("family","Family","Who is what to whom. Say it once, or answer the question, and it reads both ways."),
("papers","Family documents","Passports, school letters and leases filed under the person they belong to, with what runs out soon."),
("search","Search","Words, meaning and speakers across everything, each hit opening at the moment it was said."),
("advanced","Advanced search","Every way to narrow a search, as a form, for when you don't remember the operators."),
("answers","AI answers","An answer above the results, made on your own computer, with the recording and second it came from."),
("spotlight","Search from anywhere","Press Ctrl+K, or Cmd+K on a Mac, on any page and type."),
("askmodes","Ask: quick or deep research","Pick quick answers or deep research with its steps and minutes, or build a collection."),
("asksources","Ask: sources and models","Folders you allow, web search (your SearXNG, Brave, DuckDuckGo) and several models with a fallback."),
("assistant","Assistant","Beside every page: say what you want done, and it does it in Fusion, asking first as often as you like."),
("makeout","Make something new","A letter, a summary or a page written from your own files by Fusion's own model."),
("homes","Homes","Projects and areas of your life, with the recordings, people and to-dos that belong to them."),
("todos","To-dos","What was said you'd do, from every recording, in one list."),
("dictionary","Dictionary and snippets","Names and words to spell your way, and short codes that become longer text."),
("clipboard","Clipboard history","What you copied, searchable, kept only on your computer."),
("workflows","Workflows","What waits for you, your own workflows step by step, and the built-in ones for audio, video, pictures and documents."),
("canvas","Workflow canvas","Steps connected on a canvas: what runs on every new file."),
("approvals","Approvals","A workflow can stop and ask you first, here or in Telegram."),
("functions","Functions","AWS Lambda functions run in a sandbox on your own machine."),
("sandboxes","Sandboxes","The microVMs Fusion runs tools in: the chat's shell, OpenRefine, Label Studio, training."),
("nodes","Nodes","Other machines of yours running Fusion, with their own workers and schedules."),
("dashboard","Dashboard","What's in your archive, how much is transcribed, and how it's used over time."),
("topics","Topics","Every topic in your library at a glance: pick some and generate a dataset from them."),
("datasets","Dataset builder","Examples as plain sentences: keep, fix or throw out, then make more and finish."),
("refine","Finish and clean","Finish a version, or open it in OpenRefine or Label Studio and bring the changes back."),
("labelstudio","Label Studio, set up for you","A labelling screen made for your dataset, which you can change; Fusion starts Label Studio itself."),
("makedata","Make data","Turn documents, topics and pictures into Q&A, dialogues, eval questions and more."),
("playground","Playground","One prompt to up to three models side by side: local ones, remote ones, or both."),
("prefer","Better answer?","Questions about your own archive, answered by several models; you pick the best and the worst, blind."),
("leaderboard","Arena leaderboard","Your blind picks rank the models (Elo, wins, losses) and become fine-tuning rows. Picks here are invented demo data."),
("samevoice","Same or not?","Two voices, faces or pictures, judged blind with one key: your answers become training data."),
("learning","Learning","Your corrections train a new model, scored on held-out answers against the one in use."),
("remote","Remote access","A Cloudflare quick tunnel or your own domain, for AI apps and, behind a sign-in, for Fusion itself."),
("mesh","Mesh","A private network for your phones, laptops and other Fusion machines, Nebula compatible."),
("phone","Add a phone","One QR: the phone gets Mobile Nebula and a one-time link to its Fusion site, then joins your mesh."),
("aws","AWS steps","S3, Lambda, SQS, SNS, Step Functions, DynamoDB, Batch, ECS and SageMaker as steps on the canvas, run against your own AWS account."),
("states","State machine","AWS Step Functions definitions run as one node: Choice, Wait, Parallel, Map, Retry and Catch, with Fusion steps and workflows as Tasks."),
("privacy","Privacy","Anonymous usage statistics stay off unless you say yes, and the card shows exactly what the next send would be."),
("backups","Backups","Encrypted copies, checked after each run, with what was saved and when."),
("sync","Sync between devices","Clipboard, dictionary and search shared through a folder your devices already sync, sealed with your passphrase."),
("share","Share","A package of only the files you allow, with phone numbers, addresses and names covered in the words if you like."),
("settings","Settings","Every setting by subject, with a search box."),
("try","Try everything","A guided tour on an invented family: each step runs for real and is marked as working or not."),
("phoneweb","On a phone","The whole app in a phone's browser: home, search and capture."),
("tabletweb","On a tablet","A recording's page on a tablet."),
("linux","On Linux, and from the command line","The same program on Linux: search, speakers and totals in a terminal."),
("costs","Costs","Everything that costs money is estimated first and checked against your budgets. Rented machines and training wait for your OK."),
("pools","Rented machines","A pool rents machines from your cloud account when work waits, and stops them when they have nothing to do.")]
import hashlib
def shot(k):
    """A screenshot's served name carries its content hash, so a changed or re-sent picture is never a stale cached copy."""
    h=hashlib.sha256(open(f'docs/screenshots/brochure/{k}.jpg','rb').read()).hexdigest()[:10]
    return f'screenshots/brochure/{k}-{h}.jpg'
fig=''.join(f'<figure class="shot"><img src="{shot(k)}" alt="{e(t)}: {e(d)}" width="1480" height="1125" loading="lazy" decoding="async"><figcaption><b>{e(t)}</b>{e(d)}</figcaption></figure>' for k,t,d in shots if os.path.exists(f'docs/screenshots/brochure/{k}.jpg'))
# the scroll tour: chapters in order, each with its screens (name, zoom point x% y%, zoom). site/tour.js animates it.
LOGO={k:'data:image/svg+xml;base64,'+__import__('base64').b64encode(open(f'docs/logos/{k}.svg','rb').read()).decode() for k in ('openrefine','label-studio')}
TOUR=[("capture","1 · Capture","Everything comes in by itself.",
  "Point Fusion at folders, email accounts and recordings. Built-in workflows pick up audio, video, pictures and documents as they arrive, and Home › Dashboard shows what is in your archive.",
  ["Watched folders, local or remote","Email accounts over IMAP","Built-in flows for audio, video, pictures and documents"],
  [("workflows",55,31,1.5),("dashboard",55,42,1.5)],[]),
 ("understand","2 · Understand","Every file becomes something you can read.",
  "Local models transcribe with speakers named, estimate the emotion in each spoken line and read the tone of its words. A recording's page has chapters on the left, the player and transcript in the middle, and on the right its summary, speakers, mentions, look-alikes, chat, notes, history, files and more.",
  ["Transcription with speakers named","Emotion estimates from the voice, sentiment from the words","Every file's own tools, one click away"],
  [("player",30,60,1.6),("filetall",80,45,1.6),("filemore",88,65,1.7),("mood",83,55,1.7)],[]),
 ("connect","3 · Connect","People are the hub.",
  "Voices, faces, names and mentions point to one person. The graph links people, places and things across your files, and a person's page shows who they talk with and every quote.",
  ["One page per person, with voices and faces","A knowledge graph of people, places and things","What you promised each other, and what to ask next time"],
  [("graph",52,65,1.6),("person",48,45,1.5),("catchup",47,55,1.5),("family",58,65,1.5)],[]),
 ("write","4 · Write","A knowledge workspace beside everything Fusion found.",
  "Every recording, person, topic and collection has a page you write on, in the editor AFFiNE is built on (BlockSuite). Switch it to a whiteboard to arrange ideas in space. Type @ for a person and # for a recording, and each page lists the pages that link to it.",
  ["A rich editor on everything","Whiteboards for spatial thinking","Connected notes with backlinks"],
  [("notes",45,52,1.5),("notescanvas",47,84,1.5),("persontone",48,60,1.6)],[]),
 ("graph","5 · Explore","Turn the graph, walk it, refine it.",
  "See the graph in 3D, as groups, as a tree from one person, or as a list and table. Box or lasso a selection, find the path between two, and have AI read their recordings again to refine it.",
  ["3D, force, groups and tree layouts","Groups, claims, possible duplicates and snapshots","Refine a selection with AI"],
  [("graph3d",52,68,1.6),("graphtree",52,68,1.6),("graphgroups",45,57,1.5),("graphrefine",85,68,1.7)],[]),
 ("find","6 · Find and ask","Find it, then ask about it.",
  "Search everything at once by words, meaning or speaker. Ask answers with citations, does deep research over many steps and writes a report, with the models and sources you pick.",
  ["Words, meaning, pictures and sounds","Quick answers or deep research, with a report","Shots of your videos, found by what you'd see"],
  [("search",36,60,1.7),("askmodes",60,45,1.7),("asksources",48,55,1.5),("answers",33,42,1.7),("scenes",45,70,1.5),("noticed",30,55,1.5)],[]),
 ("automate","7 · Automate","Compose what happens, safely.",
  "Every workflow is steps connected on a canvas, with loops, approvals, budgets and AI steps. Tools run in microVM sandboxes, on this computer or another of yours.",
  ["No code needed","Sandboxed tools and agents","Run on your other machines"],
  [("canvas",42,65,1.6),("approvals",62,47,1.7),("aws",52,63,1.7),("states",58,63,1.7),("costs",55,63,1.5),("sandboxes",62,53,1.6),("nodes",62,48,1.5)],[]),
 ("curate","8 · Curate","Turn what you know into datasets.",
  "Pick topics from your library and generate examples from them. Read each one as a plain sentence: keep it, fix it or throw it out. Clean it further in OpenRefine or label it in Label Studio: Fusion starts them for you and brings the changes back.",
  ["Examples you can read and fix","OpenRefine and Label Studio, set up for you","Versions you can export"],
  [("topics",62,72,1.6),("datasets",62,85,1.6),("refine",62,78,1.6),("labelstudio",50,42,1.5)],
  [("openrefine","OpenRefine"),("label-studio","Label Studio")]),
 ("compare","9 · Compare","Your questions decide which model is best.",
  "Ask several models the same thing in the Playground. On Better answer? they answer questions about your own archive and you pick the best and the worst without seeing who wrote which. The leaderboard ranks them by your picks, and every pick is a fine-tuning row. Every model Fusion runs, with its purpose, size and licence, is listed under Models at the top of this page.",
  ["Local and remote models side by side","Blind picks, ranked by Elo","Each pick becomes SFT and DPO rows"],
  [("playground",50,82,1.5),("prefer",64,60,1.5),("leaderboard",62,82,1.7)],[]),
 ("learn","10 · Learn","Your answers train a better model.",
  "Answer Same or not? for faces, voices and pictures. Fusion trains a small model on your answers, scores it on held-out answers against the one in use, and uses it only with your OK. In the demo: 0.889 to 1.000.",
  ["Blind judging with one key","Scored on answers it never saw","Your OK to switch, one click to roll back"],
  [("samevoice",63,60,1.6),("learning",60,75,1.6),("makedata",62,45,1.5)],[]),
 ("reach","11 · Scale and reach","One application, multiple machines.",
  "Spread the work over machines you own: for example, a NAS takes recordings in, your Mac runs the models, a GPU server transcribes and trains. They talk over the Nebula network Fusion runs itself. A Cloudflare tunnel lets AI assistants reach the MCP server, and lets you open the whole app behind a sign-in.",
  ["Distributed computing over your own machines (works today)","A private Nebula mesh Fusion runs itself (works today)","A queue shared over your machines, with more started as it grows (built)"],
  [("nodes",62,48,1.5),("mesh",60,50,1.5),("phone",30,74,1.7),("pools",45,75,1.5),("remote",62,45,1.5),("phoneweb",50,50,1.2),("linux",40,30,1.5)],[])]
# the parts of a screen that come together at the start of the tour, as [x, y, w, h] in % of the picture
TILES={"workflows":[[0,0,7.3,100],[8,0,92,7],[8.5,9,19.5,67],[29,9,69.5,8],[29,19,69.5,16.5],[29,37.8,69.5,4.6],[28,44.6,71.5,41.8]]}
def logos_html(lg):
    """Logos of tools Fusion works with: whole, on a light chip, beside their names (docs/logos/README.md)."""
    if not lg: return ''
    return '<p class="tc-logos">Works with '+''.join(f'<span class="logo"><img src="{LOGO[k]}" alt="{e(n_)} logo" height="22" width="{88 if k=="label-studio" else 22}">{"" if k=="label-studio" else f"<span>{e(n_)}</span>"}</span>' for k,n_ in lg)+'</p>'
def tour_html():
    """The tour section: a plain list of chapters that site/tour.js turns into a pinned, scroll-driven stage."""
    SHOT={a:(b,c) for a,b,c in shots}
    ch=f'''<li class="tc tc-intro" id="tour-loop"><p class="tc-eye">The Fusion loop</p><h3>Knowledge transfer from you to AI, one recording at a time.</h3><p>Follow one recording all the way to a model you own: Fusion captures it, understands it with models on your own computer, connects it around the people in it, turns it into dataset rows you curate, and trains a small model on your corrections that is measured before it is used. Then it does it again for every new file.</p><ul class="tc-verbs"><li>Capture.</li><li>Understand.</li><li>Connect.</li><li>Learn.</li><li>Repeat.</li></ul></li>'''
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
# distributed infrastructure: what works today and what is coming, all over the mesh Fusion runs itself
CAPS=[("🖧","Distributed computing","Working","ok","Spread the work over machines you own. Each Fusion machine shares the recordings to process: the fastest free one (a GPU server before a laptop) takes each recording first, a busy one is skipped, and each is done once. Sandboxed tools and training can be placed on a chosen machine."),
("🕸️","Private mesh networking","Working","ok","Fusion runs its own Nebula network. It issues the certificates, adds machines and phones by QR, relays between them when there is no direct route, and keeps it editable in Settings › Mesh. No VPN to configure, no commercial mesh provider."),
("📈","Intelligent auto-scaling","Built","ok","Transcription queues are shared over your own machines first. A rented one starts when they are all busy, within your budget. Tested with pretend machines.")]
infra=f'''<section class="band infra" id="infrastructure" aria-labelledby="infra-h"><p class="kicker">Personal, distributed AI infrastructure</p><h2 id="infra-h">One application. Multiple machines. One private, self-managed AI infrastructure.</h2>
<p class="sub">Process recordings on your NAS, run models on your Mac and train on a GPU server, all from one app. Every machine talks over the private Nebula network Fusion sets up and manages itself, so there is no networking to do by hand.</p>
<div class="caps">{''.join(f'<div class="cap"><span class="ic">{a}</span><b>{e(t)}</b><span class="st st-{c}">{e(st)}</span><p>{e(d)}</p></div>' for a,t,st,c,d in CAPS)}</div></section>'''
# the architecture: one app, your machines on its own mesh, a tunnel and an MCP server for assistants
ARCH_SVG='''<svg viewBox="0 0 960 360" role="img" aria-labelledby="arch-t"><title id="arch-t">Your machines (a NAS, a Mac, a GPU server, phones) joined by Fusion's own Nebula mesh; a Cloudflare tunnel carries the MCP server to AI assistants such as ChatGPT and Claude.</title>
<defs><marker id="ah" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0L10,5L0,10z" fill="currentColor"/></marker></defs>
<g font-family="inherit" font-size="15" fill="currentColor">
<rect x="10" y="20" width="560" height="320" rx="22" fill="none" stroke="currentColor" stroke-opacity=".25" stroke-dasharray="6 6"/>
<text x="30" y="50" font-weight="700">Your private Nebula mesh, run by Fusion</text>
<text x="30" y="72" font-size="13" opacity=".7">certificates, QR enrolment, relays: no VPN to set up</text>
<g><rect x="40" y="100" width="150" height="70" rx="14" fill="#eef3ff" stroke="#3B63FB"/><text x="115" y="130" text-anchor="middle" font-weight="700">NAS</text><text x="115" y="152" text-anchor="middle" font-size="13">takes in recordings</text></g>
<g><rect x="215" y="160" width="150" height="80" rx="14" fill="#3B63FB"/><text x="290" y="194" text-anchor="middle" font-weight="800" fill="#fff">Fusion on your Mac</text><text x="290" y="216" text-anchor="middle" font-size="13" fill="#fff">runs models, the app</text></g>
<g><rect x="390" y="100" width="160" height="70" rx="14" fill="#eef3ff" stroke="#3B63FB"/><text x="470" y="130" text-anchor="middle" font-weight="700">GPU server</text><text x="470" y="152" text-anchor="middle" font-size="13">transcribes, trains</text></g>
<g><rect x="215" y="270" width="150" height="50" rx="14" fill="#eef3ff" stroke="#3B63FB"/><text x="290" y="300" text-anchor="middle" font-weight="700">Phones, laptops</text></g>
<g stroke="#3B63FB" stroke-width="2.5" color="#3B63FB"><line x1="190" y1="140" x2="215" y2="180" marker-end="url(#ah)"/><line x1="390" y1="140" x2="365" y2="180" marker-end="url(#ah)"/><line x1="290" y1="270" x2="290" y2="240" marker-end="url(#ah)"/></g>
<g color="#f38020"><line x1="365" y1="200" x2="640" y2="200" stroke="#f38020" stroke-width="2.5" marker-end="url(#ah)"/></g>
<rect x="640" y="165" width="140" height="70" rx="14" fill="#fff4e8" stroke="#f38020"/><text x="710" y="195" text-anchor="middle" font-weight="700">Cloudflare</text><text x="710" y="215" text-anchor="middle" font-size="13">tunnel, HTTPS</text>
<text x="500" y="190" text-anchor="middle" font-size="13">MCP only, OAuth 2.1</text>
<g color="#137333"><line x1="780" y1="200" x2="820" y2="200" stroke="#137333" stroke-width="2.5" marker-end="url(#ah)"/></g>
<rect x="820" y="140" width="130" height="120" rx="14" fill="#e6f4ea" stroke="#137333"/><text x="885" y="178" text-anchor="middle" font-weight="700">AI assistants</text><text x="885" y="202" text-anchor="middle" font-size="13">ChatGPT, Claude,</text><text x="885" y="220" text-anchor="middle" font-size="13">Cursor, your own</text><text x="885" y="242" text-anchor="middle" font-size="13">49 tools that read</text>
</g></svg>'''
LAYERS=[("🕸️","Self-managed Nebula mesh","Private access and distributed computing across your own devices. Fusion is the certificate authority, adds machines and phones by QR and relays between them."),
("🌐","Built-in Cloudflare tunnel","Remote HTTPS access with no inbound ports opened: a quick tunnel with nothing to sign up for, or your own domain. AI assistants reach the MCP server through it; you reach the whole app, behind a sign-in."),
("🔌","Built-in MCP server","Connect ChatGPT, Claude and other assistants to your knowledge, recordings and search with 49 tools that read, 6 that make datasets for you to review, and OAuth 2.1 sign-in.")]
arch=f'''<section class="band arch" id="architecture" aria-labelledby="arch-h"><p class="kicker">A self-hosted personal AI cloud</p><h2 id="arch-h">Your machines, one private network, any assistant.</h2>
<p class="sub">Fusion connects the computers you own over a private network it runs itself, and opens one narrow, signed-in door for the AI assistants you choose.</p>
<figure class="arch-fig">{ARCH_SVG}</figure>
<div class="caps">{''.join(f'<div class="cap"><span class="ic">{a}</span><b>{e(t)}</b><p>{e(d)}</p></div>' for a,t,d in LAYERS)}</div>
<p class="sub"><a href="mcp.html">What assistants can do with Fusion's MCP server →</a></p></section>'''
# the MCP page: the tools as the code has them (rust/mcp/src/tools.rs and the recordings' tools from Ask)
MCP_TOOLS=[("Knowledge graph",["graph_ask","graph_find","graph_walk"],"Ask the graph a question, find people, places and things, and walk how they connect."),
("Search by words and meaning",["search_words","search_meaning","search_results","search_everything"],"Every word said, what was meant, what Fusion's nodes found in every file, and everything at once."),
("Pictures and video",["search_faces","search_pictures","similar_pictures","nearby_pictures","video_frames","search_scenes"],"Faces, photos by what they show, look-alikes, what was taken nearby, what was on screen and the shots of videos."),
("Sound and voices",["search_sounds","list_speakers"],"Moments by how they sound (applause, rain) and the named voices."),
("People and days",["get_person","person_suggestions","get_dossier","get_day","catch_up","list_documents","list_family"],"A person, a topic or place as its page shows it, one day, what was promised, family papers and how people are related."),
("Recordings",["list_recordings","read_recording","recording_info","find_duplicates","partial_recordings"],"List, read and open recordings, with every quote cited to its moment."),
("Documents, email and files",["read_document","read_conversation","list_files","list_languages"],"A file's text page by page, a whole email conversation, and files by kind or language."),
("Decisions",["decide"],"One of the answers you give, a yes or no, or a score about a text, by a small model on your computer."),
("How things are organised",["tags","list_collections","list_namespaces","list_kinds","get_kind","list_homes","get_home","resource_info"],"Tags, collections, namespaces (Work, Home), kinds of things, homes and any file's page."),
("Your Ask conversations",["list_chats","export_chat"],"What you asked Fusion before, as chat messages or Markdown."),
("Datasets",["list_datasets","get_dataset","read_examples"],"Your datasets, their versions and examples."),
("Storage",["storage_features"],"What each part of Fusion takes, when you last used it and whether it's on."),
("Infrastructure and learning",["mesh_status","job_status","learning_status"],"Your private network, background jobs and whether a better model is waiting for your OK.")]
# the tools that change something: datasets' (with a scope of their own) and those only Fusion's own token gets
MCP_MAKES=["create_dataset","add_examples","edit_example","new_dataset_version","freeze_dataset_version","export_dataset_version"]
MCP_DOES=["find_actions","look_with_action","do_action","action_result","undo_action"]
MCP_OWNER=["use_apps","apps_status","apps_stop","transcribe_rest","tag_files","confirm_person_suggestions","reject_person_suggestions","turn_feature","ask_to_remove_from_storage","ask_chat","change_chat","delete_chats","import_chats","undo_chat_import","find_login","lock_logins"]
PROMPTS=["What did John and I decide about the London trip? Quote the moment.","Who do I talk with most about launches, and what do they usually say?",
"Find the meeting where a whiteboard was on screen and show me the frames.","What happened on 2 March 2024? Recordings, files and who was there.",
"Find photos of receipts from last month and anything taken near them.","Is my GPU machine online on the mesh, and is the faces model waiting for my OK?"]
MCP_TITLE="Fusion for AI assistants: an MCP server over your own knowledge"
MCP_DESC="Fusion's built-in MCP server gives ChatGPT, Claude and other assistants 49 tools to search and read your recordings, people, graph, pictures, video, sounds and documents, signed in with OAuth 2.1."
# the builder's own use: totals only, never names, content or screens of that archive
USE=[("36,116","recordings"),("2,016","hours of audio"),("1,387","hours transcribed"),("111,999","transcript lines"),("268","AI notes, summaries and reports")]
usage=f'''<section class="band usage" id="in-use" aria-labelledby="use-h"><p class="kicker">In daily use</p><h2 id="use-h">Used every day by its builder.</h2>
<div class="nums">{''.join(f'<div><b>{n_}</b><span>{e(t)}</span></div>' for n_,t in USE)}</div>
<p class="sub">Totals from the builder's own archive, as of December 2026. Only these counts are shared: no names, content or screens from it. It shows Fusion working at a real scale on one person's data; use by other people is still to be proven, which is what the public alpha is for.</p></section>'''
see=f'''<section class="band see" id="see" aria-label="Screens"><h2>See it working</h2><p class="sub">Real screens from the current build, with invented example data.</p><div class="shots">{fig}</div></section>'''
legend=''.join(f'<div><b><span class="k" style="background:var(--s{k})"></span>{n_}</b>{d}</div>' for k,n_,d in [
('v','Developed and tested','Built, and used for real on a real computer, with real accounts where it needs one.'),
('r','Tested on a Mac',"Built, and run on its maker's Mac with invented files, where it worked. Nobody has used it for their own things yet."),
('u','Developed, not yet tested for real','Built and covered by automated tests, often end to end with real models, but not yet used for real.'),
('x','Experimental','Built, but never run for real, because it needs real accounts, rented GPUs or a trained model.'),
('s','Open (coming soon)','Not built yet. Timing may change.')])
REPO="https://github.com/adeelahmad/fusion.app"
GTM=open('site/gtm.html').read().strip()
TRACK=open('site/track.js').read().strip()  # analytics events, docs/analytics.md
DOMAIN="https://fusion.app.adeelahmad.net"
TITLE="Fusion: knowledge transfer from humans to AI, on infrastructure you own"
DESC=("Fusion moves knowledge from people to AI: a platform for building AI that learns from your life, on infrastructure you control. It transcribes, "
      "searches and connects your recordings, videos, pictures, documents and email around people, and turns your "
      "corrections into datasets and models you own. Open source, MIT, Mac, Linux and Windows.")
CAT_TITLE="Fusion: technical catalogue of every feature"
CAT_DESC=("Every Fusion feature by area, with user journeys, marked verified, built, planned or idea. "
          "Fusion is open-source personal AI infrastructure that runs on your own computer.")
def head(title, desc, path, ld=None):
    """The <head> both pages share: Tag Manager, title, description, canonical URL, icons, Open Graph, Twitter card,
    and JSON-LD describing Fusion as a SoftwareApplication."""
    url=f"{DOMAIN}/{path}"
    up="../"*path.count("/")
    ld=json.dumps(ld,ensure_ascii=False) if ld else json.dumps({"@context":"https://schema.org","@type":"SoftwareApplication","name":"Fusion",
        "applicationCategory":"MultimediaApplication","operatingSystem":"macOS, Linux, Windows","softwareVersion":"0.6.0",
        "description":DESC,"url":DOMAIN+"/","downloadUrl":f"{REPO}/releases","codeRepository":REPO,
        "license":"https://opensource.org/licenses/MIT","isAccessibleForFree":True,
        "offers":{"@type":"Offer","price":"0","priceCurrency":"USD"},
        "image":f"{DOMAIN}/brand/opengraph-light.png","screenshot":[f"{DOMAIN}/{shot(k)}" for k,_,_ in shots]},
        ensure_ascii=False)
    return f'''{GTM}
<script>{TRACK}</script>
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
DOCS=([("docs/install.md","docs/install.html","start"),("docs/install-macos.md","docs/install-macos.html","start"),("docs/setup-steps.md","docs/setup-steps.html","start"),("docs/user/guide.md","docs/user/guide.html","start"),
       ("docs/user/getting-around.md","docs/user/getting-around.html","start"),("docs/releases.md","docs/releases.html","start"),("docs/models.md","docs/models.html","start"),
       ("CONTRIBUTING.md","contributing.html","start")]
      +[(f"docs/user/{f}",f"docs/user/{f[:-3]}.html","guide") for f in sorted(os.listdir('docs/user')) if f.endswith('.md') and f not in ('guide.md','getting-around.md')]
      +[(f"docs/{f}.md",f"docs/{f}.html","flows") for f in ('workflows','hooks-and-triggers','approvals','flow-control','search-by-meaning','search-metadata-tags')]
      +[(f"docs/nodes/{f}",f"docs/nodes/{f[:-3]}.html","flows") for f in sorted(os.listdir('docs/nodes')) if f.endswith('.md')]
      +[("PRIVACY.md","privacy.html","trust"),("docs/network.md","docs/network.html","trust"),("docs/threat-model.md","docs/threat-model.html","trust"),("docs/analytics.md","docs/analytics.html","trust"),("docs/usage-stats.md","docs/usage-stats.html","trust"),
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
            h.append(f'<pre tabindex="0"><code{cls}>'+e('\n'.join(code))+'</code></pre>'); continue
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
code{font:.88em ui-monospace,SFMono-Regular,Menlo,monospace;background:var(--soft);padding:.1em .35em;border-radius:5px}pre{background:var(--soft);padding:14px 16px;border-radius:10px;overflow-x:auto;line-height:1.45}pre code{background:none;padding:0}:not(pre)>code{overflow-wrap:anywhere}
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
            '<p>Fusion is MIT licensed. This website uses Google Tag Manager to count visits. The Fusion app sends anonymous usage statistics only if you say yes (off by default).</p></footer>')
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
    lines=[u('','1.0',imgs+'\n  '),u('mcp.html','0.8'),u('catalogue.html','0.7'),u('docs/index.html','0.8')]+[u(o,'0.6') for _,o,_ in DOCS]+[u('llms-full.txt','0.3')]
    return ('<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" '
            'xmlns:image="http://www.google.com/schemas/sitemap-image/1.1">\n'+'\n'.join(lines)+'\n</urlset>\n')
nav=f'''<nav class="topnav" aria-label="Site"><a href="{REPO}/releases">Download</a><a href="{REPO}">Source on GitHub</a><a href="docs/index.html">Docs</a><a href="mcp.html">AI assistants (MCP)</a><a href="docs/models.html">Models</a><a href="catalogue.html">Technical catalogue</a><a href="privacy.html">Privacy</a></nav>'''
INSTALL=f"curl -fsSL {DOMAIN}/install.sh | sh"
install_line=(f'<p class="install-line">Or paste this in Terminal (Mac) or a terminal (Linux): <code>{INSTALL}</code> '
              f'<a href="docs/install.html">what it does</a></p>')
hero=hero.replace('{CTA}',f'<p class="cta"><a class="btn" href="{REPO}/releases">Download for Mac or Linux</a><a class="btn alt" href="#areas">Everything it can do</a></p>'+install_line)
page=f'''<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
{head(TITLE, DESC, "")}
<style>{css}{open('site/tour.css').read()}</style></head><body>
{nav}
{hero}{arch}{usage}{fly}{infra}{tour_html()}{see}
<header class="band">
<h2 style="font-size:clamp(30px,4.4vw,46px);line-height:1.05;letter-spacing:-.02em;margin:0 0 12px;font-weight:900">Everything Fusion can do</h2>
<p class="lede">Every feature, grouped by what it works on, and how far along each one honestly is.</p>
<div class="stats">
<div class="stat"><b>{n}</b><span>features in {len(G)} areas</span></div>
<div class="stat v"><b>{tot["v"]}</b><span>used for real</span></div>
<div class="stat r"><b>{tot["r"]}</b><span>tested on a Mac</span></div>
<div class="stat u"><b>{tot["u"]}</b><span>built, not yet tested for real</span></div>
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
<p>Everything runs on your own computer by default. Face recognition and screen recording are off until you turn them on, and cloud AI is used only if you choose it. Fusion is a public alpha: read what's verified before relying on a feature, and keep backups. This website uses Google Tag Manager to count visits. The Fusion app sends anonymous usage statistics only if you say yes; they are off by default. Fusion is MIT licensed and made in the open at <a href="{REPO}">GitHub</a>.</p>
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
LABEL={'v':'Developed and tested','r':'Tested on a Mac','u':'Developed, not yet tested for real','x':'Experimental','s':'Open (coming soon)'}
full=[f"# Fusion\n\n> {DESC}\n",
      "Status: public alpha 0.6.0. Mac (Apple Silicon), Linux (x86-64) and Windows (x86-64).",
      f"Website: {DOMAIN}/  Source: {REPO}  Downloads: {REPO}/releases  Licence: MIT\n",
      "Statuses: Developed and tested = used for real on a real computer; Tested on a Mac = run on its maker's Mac with invented files, where it worked; Developed, not yet tested for real = covered by automated tests only; "
      "Experimental = built but needs real accounts or hardware to run; Open (coming soon) = not built yet.\n"]
for g in G:
    full.append(f"## {g['name']}\n\n{g['tag']}\n")
    full+= [f"- **{t}** ({LABEL[st]}): {d}" for _,t,d,st in g['rows']]
    full.append("")
full.append("## Technical catalogue\n")
for area in cat_rows:
    full.append(f"### {area['area']}\n")
    full+= [f"- {r['feature']}" for r in area['rows']]
    full.append("")
n_tools=sum(len(t) for _,t,_ in MCP_TOOLS)
mcp_page=f'''<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
{head(MCP_TITLE, MCP_DESC, "mcp.html")}
<style>{css}</style></head><body>
{nav}
<main>
<section class="band hero mcp-hero"><p class="eyebrow"><a href="./">Fusion</a> · for AI assistants</p><h1 class="headline">Your knowledge, in the assistant you already use.</h1>
<p class="what">Fusion has a built-in MCP server. Connect ChatGPT, Claude, Cursor or any MCP client and it can search and read what Fusion knows about your life: conversations, people, the graph, pictures, video frames, sounds, and your own machines. <b>{n_tools} tools only read.</b> If you allow it when you sign the assistant in, {len(MCP_MAKES)} more make datasets, and what they add waits for your review. None deletes a file or sends anything by itself.</p></section>
<section class="band"><h2>The tools</h2><p class="sub">As the code has them today. With several namespaces (Work, Home), the recordings' tools take a namespace or "all". Answers cite recordings as [#id @ hh:mm:ss] and files as [x12 p.3].</p>
<div class="caps mcp-caps">{''.join(f'<div class="cap"><b>{e(t)}</b><p>{e(d)}</p><p class="tools">{"".join(f"<code>{x}</code>" for x in ts)}</p></div>' for t,ts,d in MCP_TOOLS+[('Make datasets, if you allow it',MCP_MAKES,'New datasets and examples from what it finds. Each waits for your review.'),('Do things, if you allow it',MCP_DOES,'What you do on Fusion’s pages, done for you. Risky steps wait for your yes.'),("With Fusion\'s own token only",MCP_OWNER,'Use the apps on your Mac (off until you turn it on, and you say yes to each task), transcribe the parts left out, tag files, say yes or no to who someone is, ask in Chats and tidy your chats, and point to a login in your password manager without seeing it.')])}</div></section>
<section class="band"><h2>Connect an assistant</h2><ol class="steps">
<li><b>Turn it on.</b> In Fusion, open Settings › MCP and remote access and turn on the MCP server. On this computer (Claude Code, Claude Desktop, Cursor, VS Code), copy the client setup shown there, with its token.</li>
<li><b>For assistants on the web</b> (ChatGPT, Claude's custom connectors), turn on Remote access: a Cloudflare quick tunnel or your own domain. Fusion itself goes through it only if you open it, behind a sign-in.</li>
<li><b>Add the https://…/mcp address</b> in the assistant as an MCP server with OAuth. Fusion is its own sign-in server (OAuth 2.1 with PKCE): press Allow in Fusion when it asks.</li>
<li><b>Disconnect any time</b> from the same settings: its tokens stop working at once.</li></ol>
<p class="sub">Full steps and the endpoints for developers: <a href="docs/user/mcp-oauth.html">OAuth setup</a> · <a href="docs/user/mcp.html">the MCP page in the docs</a>.</p></section>
<section class="band"><h2>Things to ask</h2><ul class="prompts">{''.join(f"<li>“{e(x)}”</li>" for x in PROMPTS)}</ul>
<p class="sub">An assistant you let do things can add a to-do, draft an email or start a workflow too. What deletes, sends or costs money waits for your yes in Fusion.</p></section>
</main>
</body></html>'''
outputs={'site/mcp.html':mcp_page,'site/index.html':page,'site/catalogue.html':catalogue,'site/llms-full.txt':"\n".join(full).rstrip()+"\n",'site/sitemap.xml':sitemap()}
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
