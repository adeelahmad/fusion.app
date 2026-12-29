# Network activity: every connection Fusion can make

Fusion is local first. With a fresh install and nothing turned on, it talks to the internet only to **download
pinned models and tools the first time a feature needs them**. Everything else below is off until you set it up, including anonymous usage
statistics, which are opt-in ([usage-stats.md](usage-stats.md)). Fusion has no crash reporting or update check.

This list was made from the source (every outgoing URL in `rust/`) on 13 December 2026, and gone over again on 28 December. If you find a connection that
isn't here, that is a bug: please [report it](../SECURITY.md).

## What can leave your computer

| When | Where to | What is sent | On by default? | How to stop it |
|---|---|---|---|---|
| A model is needed for the first time (speech, voices, faces, pictures, OCR, embeddings, and Fusion's own chat model when AI is used with nothing set up) | `huggingface.co`, `github.com` release files, `ocrs-models.s3-accelerate.amazonaws.com` | A plain download request for a pinned file; the file is checked against its SHA-256 | Yes, on first use | Put the model files in place yourself, or don't use that feature |
| ffmpeg isn't on your computer | `github.com` (eugeneware/ffmpeg-static release b6.1.1) | A download request; checked by size and SHA-256 | Yes, only when no ffmpeg is found | `FUSION_FFMPEG_DOWNLOAD=0`, or install ffmpeg |
| The graph types and links names | `lookup.dbpedia.org` (and `api.dbpedia-spotlight.org` in *text* mode) | **Names only** (a person, place or thing's name) in *names* mode; transcript lines in *text* mode | No on a new install; installs from before 0.1.0 keep *names* | In Settings, find *DBpedia* and pick *off*, point it at your own DBpedia, or send it through one of your nodes (next row) |
| DBpedia through one of your nodes (Settings › Knowledge graph › *DBpedia through one of your nodes*) | Your own node, over the node link (Noise, the keys you trusted); the node answers only from services on its own network | The same names or lines as above, to your node only. The node refuses to forward them to a public address | No | Pick *DBpedia’s own services* there |
| DBpedia Spotlight's first start on a node | `*.dbpedia.org` (HTTPS) from inside the node's sandbox VM | A download of the English Spotlight model (about 2 GB), once; nothing of yours | No, only when you press *Start Spotlight* | Stop it; later starts have no network at all |
| You add an AI provider (Settings › AI) | The provider you chose: OpenAI, Azure OpenAI, Anthropic, OpenRouter, Google, or your own URL (Ollama and LM Studio stay on your computer) | The prompt: your question and the passages Fusion picked to answer it, the text a workflow node sends, or the text you tap the pencil for on Fusion's iPhone keyboard | No | Use a local model, or remove the provider |
| Learning at night with your connected AI writing the examples (Teach › Models in use, ADR-184; off by default) | The provider in Settings › AI, once you said yes to it by name | Passages of your files with no questions yet, up to 40 files a night, hidden numbers left out | No | Choose Models on this computer |
| Ask uses the web (a chat with *Web* ticked) | Your SearXNG, `api.search.brave.com`, `html.duckduckgo.com`, then the pages it reads | The search words and page requests | No (*Web* is off in a new chat) | Leave *Web* unticked |
| Web results beside a search (off until turned on, ADR-141) | The SearXNG server whose address you gave, and nowhere else | The words you typed and the web's own operators; people, folders, tags and collections are left out, and so is everything found. Whoever runs the server can see the words | No | Turn web results off, or remove the address |
| Telegram bot | `api.telegram.org` | Alerts, approval buttons, your questions and Fusion's answers | No | In Settings, find *Telegram* and remove the token |
| MCP tunnel for ChatGPT or another app | Cloudflare (`*.trycloudflare.com`) | Requests from the app you connected to Fusion's MCP tools, and their answers; with your OK for that app, datasets it makes | No | In Settings, find *MCP* and stop the tunnel |
| Opening Fusion from anywhere (Settings › MCP and remote access, ADR-140) | Cloudflare, which passes it on (`*.trycloudflare.com` or your own hostname); the browser you signed in with; the sign-in provider you chose (`accounts.google.com`, `github.com` and `api.github.com`, or yours) | What you open in the app; the provider gets a sign-in request, Fusion gets the account's id and e-mail address | No | Turn off *Open Fusion to the internet* there |
| A paired iPhone or iPad (Capture › Phone, ADR-139) | Your own device, through your Cloudflare tunnel (Cloudflare passes it on, locked end to end: it can't read it) or the mesh | Your dictionary and snippets both ways; the words you search for on it, and the lines of your archive that match; when **Library** is on, the text you tap the keyboard's pencil for, and what your AI made of it; the files, pictures, text and names you open in its app, when **Library** is on; what you say when you talk with Fusion, or dictate with its keyboard, in a language it doesn't hear by itself, and its first seconds to tell the language, when **Library** is on; what you record or add on it, when **Add and change** is on; your clipboard history only for a device you turned it on for. An Apple Watch asks through its iPhone. Siri speaks what you ask it for (Apple hears the words said to Siri). Another app on the device gets an answer only after you allow it. A web page you add on the device is fetched by the device | No | Capture › Phone: unpair the device |
| Sync between devices (Settings › Sync between devices, ADR-143) | The folder you chose: iCloud Drive, so Apple, or another synced folder. Fusion only writes files there; iCloud sends them | What you turned on, of your dictionary and snippets, clipboard history, and your files' words, names, places, dates and people, locked with your passphrase first. Readable without it: how many devices and parts, their sizes and times | No | Settings › Sync between devices: **Turn off and remove this computer's files** |
| Talking with Fusion on a Mac, in a language Apple's speech recognition has (ADR-155) | Apple, asked by macOS, not by Fusion | macOS downloads that language's speech model. What you say stays on the Mac | Yes, the first time you talk in a language | Settings › Voice › Who hears you: **Always Fusion’s own model** |
| Calendars you add (Home › Calendar, ADR-201) | The address you gave: Google, Apple, Outlook or another | A request for the calendar, every hour or as often as you say. Nothing is written to it | No | Remove the calendar, or turn it off there |
| Email | Your IMAP server | Your sign-in; messages are downloaded | No | Remove the account |
| Notices on your phone, watch or another browser (Settings › Notifications, ADR-199) | The service of that device's maker, and nowhere else: Apple (`*.push.apple.com`), Google (`fcm.googleapis.com`), Mozilla (`*.push.services.mozilla.com`) or Microsoft (`*.notify.windows.com`) | What the notice says (such as an email's sender and subject), locked for that device: the service can't read it. It sees which device, when, how long the message is, and a key that is this Fusion's | No | Remove the device there |
| Signing in to email with Google or Microsoft (ADR-167) | `accounts.google.com`, `oauth2.googleapis.com`, `login.microsoftonline.com` | A sign-in for the app you registered there | No | Remove the account, or take the app's access away there |
| *Email it to me* (ADR-167) | Your account's own mail server | What you sent, to that account's own address only | No | Don't use it |
| Websites and podcasts you follow (Capture, ADR-160) | Each site you added | A request for its feed, its new pages and episodes, every hour unless you set it otherwise | No | Turn the site off or stop following it |
| Words with pictures pasted into a page of notes | Each picture's own site | A request for that picture, from Fusion and without cookies. No service in between is used | Yes, when you paste them | Paste without formatting (Shift+Cmd+V or Ctrl+Shift+V) |
| GitHub repositories you follow (Library › Data, ADR-189) | `api.github.com` | Requests for the repositories you named: README, issues, pull requests, comments, commits, releases, stars; your GitHub token if you saved one under Marketplace | No | Press **Stop** beside each |
| Marketplace (Automate › Marketplace, ADR-124) | `api.github.com` and `codeload.github.com`, for the official registry and any you add | A request for the registry's files when you open the page. Publishing sends the workflow you chose as a pull request, with your GitHub token | Only when you open the page | Remove the registry, or don't open the page |
| Python packages you add for the Python node (ADR-161) | `pypi.org`, `files.pythonhosted.org` | A download request for that package | No | Don't add one |
| Rented machines (ADR-109) | Your cloud account's API (AWS or Lambda), then the machine over Noise | What starts, lists and stops machines; the files of the sandbox or step it runs | No: a pool, a grant and a budget first | Remove the pool; remove the key |
| AWS steps in a workflow (ADR-108) | The AWS services that step names, in your account | What the step sends | No | Edit the workflow; remove the key |
| *Make a picture* (ADR-167) | A ComfyUI you run: this computer, unless you allowed another address | The words you typed | No | Don't use it |
| Storage remotes, offload and backups | The remote you configured through rclone (S3, Drive, SFTP...) and `downloads.rclone.org` for rclone itself | Your files. Backups are encrypted by Fusion. So are catalogue snapshots once backups are set up. Copies in the default store and offloaded files are not: the service can read them unless the remote is a secure store | No | Remove the remote |
| Remote training (RunPod, AWS, Lambda, Azure, an OpenAI-compatible fine-tune API) | That provider's API | The dataset version you chose to train on, and the job | No | Don't start a remote run; remove the key |
| Publish an adapter | `huggingface.co` | The adapter's weights and numbers about it, never your text; the repository is private unless you say otherwise | No | Don't publish |
| Add a node (another machine of yours) | That machine over SSH and Noise; `api.github.com` and `github.com` for the newest release build at adeelahmad/fusion.app (public, no sign-in); CMake from `github.com` when building there | Fusion's binary, then work items sent to that machine | No | Remove the node |
| Mesh (phones and laptops by Nebula) | Your own devices | Fusion's web app and API, inside the encrypted tunnel | No | Settings › Mesh: revoke the device |
| Mesh: **Add a phone** (one QR) | Your phone, on your home network, over plain HTTP to a small listener on a random port (all interfaces), open only while the link is live | The join page and `fusion.yml`: the phone's certificate, the CA, its private key and the lighthouse address. Once only, for at most 10 minutes | No (only when you press *Add a phone*) | Press *Cancel*; or use *Keep the key on the phone* under the device form |
| Mesh: your Fusion machines joining by themselves, and relays (ADR-102) | Your own nodes (over the node link), then over the mesh; Fusion forwards two devices' already-encrypted tunnel when they can't meet directly | A node's public key and the certificate, CA and revoked list the hub signs for it; the node link and sandbox traffic inside the tunnel | No (only once you turn the mesh on) | Settings › Mesh: turn off *join by themselves*, *Leave* on a node, or revoke it |
| Sandbox tools (OpenRefine, Label Studio, Run a program) | `github.com` (OpenRefine release), Docker Hub (`heartexlabs/label-studio`, pinned by digest), the microVM image registry | Download requests; the VM may reach the network only as the tool needs | No | Don't start those tools |
| A sandbox set to run on a node (*Run on*, ADR-100) | Your own node, at its mesh or private address only | The folders (or file) that tool reads, its command, and what its writable folders changed coming back; its ports come back to 127.0.0.1 here | No (this computer is the default) | Pick *This computer* in *Run on* or Sandboxes › *Where they run* |
| Anonymous usage statistics, once you say yes (first-run question, Settings › Privacy, ADR-107) | `www.google-analytics.com` (GA4 Measurement Protocol) | Once a day: a random install id, Fusion's version, OS family, processor kind, install/update, and use counts per part of the app from a fixed list of names. Never file names, text, people or library content ([usage-stats.md](usage-stats.md)) | **No**: off until you say yes; never asked without the web app | Settings › Privacy, `fusion usage-stats off`, or `FUSION_NO_USAGE_STATS=1` / `DO_NOT_TRACK=1` |
| Webhooks and HTTP nodes in your workflows | The URLs you typed | What the workflow sends | No | Edit the workflow |

## What never leaves

Your recordings, transcripts, the catalogue, faces, voiceprints, the graph, datasets and settings stay in Fusion's
home folder unless one of the rows above sends them because you turned it on. Secrets (API keys, tokens,
passwords) stay in the OS keychain and are only sent to the service they belong to.

## Listening

The web app and API listen on `127.0.0.1:8765` only. Every request needs the token Fusion keeps in its home folder,
requests must name this machine as their host (no DNS rebinding), and changes need the `X-Fusion` header (no
cross-site forms). Setting `web_host` to `0.0.0.0` opens it to your network; the token is still required. Webhooks
(`/hooks/<id>`) answer only to their own secret. So do a paired phone's calls (`/phone/v1/`), the functions' invoke address
(off with no invoke keys, and never through a tunnel), a waiting state machine's task calls, and a podcast's address (off until
you ask for one).

While a phone link from Settings › Mesh › **Add a phone** is live, Fusion also listens on a random TCP port on all
network interfaces. That listener answers only `/join/<token>` (a 128-bit random token), serves the file once, and
closes after the download, after 10 minutes, or when you press **Cancel** or make a new link. The mesh itself listens
on UDP port 4242 while it is on.
