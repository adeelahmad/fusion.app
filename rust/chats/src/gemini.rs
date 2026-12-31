//! Gemini, out of Google Takeout. Google gives no conversations, only what was asked and answered and when, under My
//! Activity, as a page or as JSON. Where an entry has its chat's address, entries with the same one are one chat; else
//! what was asked within half an hour of the last is. Google AI Studio's prompts, which Drive keeps, are chats already.

use std::collections::BTreeMap;

use fusion_notes::md;
use scraper::{ElementRef, Html, Node};
use serde_json::Value;

use crate::{App, Attached, Chat, Look, Message, Role, What, aside, dates, print_of, whole};

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

/// The longest wait for the next question in the same chat, in seconds, when Google doesn't say which chat it was.
const TOGETHER: f64 = 30.0 * 60.0;

/// What an entry's words start with before the question, in the languages seen.
const ASKED: [&str; 10] = [
    "Prompted ",
    "Eingegebener Prompt: ",
    "Eingegebener Prompt ",
    "Prompt saisi : ",
    "Requête : ",
    "Prompt inviato: ",
    "Petición: ",
    "Has enviado la petición ",
    "Comando enviado: ",
    "Asked ",
];

/// What starts an entry that isn't a question.
const NOT_ASKED: [&str; 6] = [
    "Used ",
    "Created ",
    "Gave ",
    "Selected ",
    "Visited ",
    "Viewed ",
];

#[derive(Debug, Clone)]
struct Asked {
    /// The chat's id in Gemini, where Google says it.
    chat: String,
    at: f64,
    /// Where it was in the file, for entries whose time can't be read.
    n: usize,
    question: String,
    answer: String,
    files: Vec<Attached>,
}

/// Everything asked, until the whole export is read: a chat's questions can be in several files, newest first.
#[derive(Debug, Default)]
pub(crate) struct Activity(Vec<Asked>);

fn chat_in(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    if !path.contains("gemini.google.com") && !path.contains("bard.google.com") {
        return String::new();
    }
    let id = path.rsplit('/').next().unwrap_or_default();
    if id.len() >= 8 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        id.trim_start_matches("c_").to_string()
    } else {
        String::new()
    }
}

fn is_gemini(t: &str) -> bool {
    t.contains("Gemini") || t.contains("Bard")
}

fn markdown(html: &str) -> String {
    md::html(html, &mut |_, _| None).trim().to_string()
}

impl Activity {
    /// Takes an entry of the JSON activity; false: it isn't one.
    pub fn take(&mut self, v: &Value, look: &Look) -> bool {
        let Some(at) = v.get("time") else {
            return false;
        };
        let here = is_gemini(s(v, "header"))
            || v["products"]
                .as_array()
                .is_some_and(|p| p.iter().filter_map(Value::as_str).any(is_gemini));
        if !here {
            return v.get("header").is_some();
        }
        let at = dates::secs(at);
        let chat = chat_in(s(v, "titleUrl"));
        let title = s(v, "title").replace('\u{a0}', " ");
        let mut add = |question: &str, answer: String, files: Vec<Attached>| {
            let n = self.0.len();
            self.0.push(Asked {
                chat: chat.clone(),
                at,
                n,
                question: question.trim().to_string(),
                answer,
                files,
            });
        };
        // a question and its answer by name
        let named = |list: &Value, key: &str| {
            list.as_array().and_then(|l| {
                l.iter()
                    .find(|d| s(d, "name").eq_ignore_ascii_case(key))
                    .and_then(|d| d["value"].as_str().map(str::to_string))
            })
        };
        if let Some(q) = named(&v["details"], "Request") {
            add(
                &q,
                named(&v["details"], "Response").unwrap_or_default(),
                Vec::new(),
            );
            return true;
        }
        if let Some(l) = v["userInteractions"].as_array() {
            for i in l {
                let i = &i["userInteraction"];
                add(s(i, "request"), s(i, "response").to_string(), Vec::new());
            }
            return true;
        }
        let answer = v["safeHtmlItem"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|h| h["html"].as_str())
            .map(markdown)
            .collect::<Vec<_>>()
            .join("\n\n");
        let prefix = ASKED.iter().find(|p| title.starts_with(**p));
        if prefix.is_none() && (answer.is_empty() || NOT_ASKED.iter().any(|p| title.starts_with(p)))
        {
            return true;
        }
        let question = prefix.map_or(title.as_str(), |p| &title[p.len()..]);
        let mut files: Vec<Attached> = Vec::new();
        for f in ["attachedFiles", "imageFile"]
            .iter()
            .flat_map(|k| match &v[*k] {
                Value::Array(a) => a.clone(),
                Value::Null => Vec::new(),
                one => vec![one.clone()],
            })
        {
            if let Some(n) = f.as_str().or_else(|| f["name"].as_str()) {
                files.push(Attached {
                    name: n.rsplit('/').next().unwrap_or(n).into(),
                    what: look.name(n),
                });
            }
        }
        add(question, answer, files);
        true
    }

    /// Takes the entries of the activity page.
    pub fn page(&mut self, text: &str, path: &str, look: &Look) {
        const CELL: &str = "<div class=\"outer-cell";
        let ours = is_gemini(path);
        // (an entry at a time: the whole page at once takes ten times its size)
        for cell in text.split(CELL).skip(1) {
            let html = Html::parse_fragment(&format!("{CELL}{cell}"));
            let first = |q: &str| md::select(q).and_then(|q| html.select(&q).next());
            let header = first(".header-cell")
                .map(|h| h.text().collect::<String>())
                .unwrap_or_default();
            if !(is_gemini(&header) || ours && header.is_empty()) {
                continue;
            }
            if let Some(c) = first(".content-cell")
                && let Some(mut a) = entry(c, look)
            {
                a.n = self.0.len();
                self.0.push(a);
            }
        }
    }

    pub fn chats(self) -> Vec<Chat> {
        let mut all = self.0;
        // the page and the JSON of the same export, or two exports that overlap
        let mut seen = std::collections::HashSet::new();
        all.retain(|a| a.at <= 0.0 || seen.insert((a.at as i64, a.question.clone())));
        // Google has the newest first
        all.sort_by(|a, b| a.at.total_cmp(&b.at).then(b.n.cmp(&a.n)));
        let mut by: BTreeMap<String, Vec<Asked>> = BTreeMap::new();
        let mut open = String::new();
        let mut last = 0.0;
        for a in all {
            if !a.chat.is_empty() {
                by.entry(a.chat.clone()).or_default().push(a);
                continue;
            }
            if open.is_empty() || a.at <= 0.0 || a.at - last > TOGETHER {
                // (from its first question: a later export has it too)
                open = format!(
                    "~{}",
                    print_of(&[&format!("{:.0}", a.at.floor()), &a.question])
                );
            }
            last = a.at;
            by.entry(open.clone()).or_default().push(a);
        }
        let mut out: Vec<Chat> = by
            .into_iter()
            .filter_map(|(id, asked)| {
                let known = !id.starts_with('~');
                let mut messages = Vec::new();
                for a in &asked {
                    let mut q = Message::new(Role::User, a.question.clone(), a.at);
                    q.files = a.files.clone();
                    messages.push(q);
                    messages.push(Message::new(Role::Assistant, a.answer.clone(), a.at));
                }
                whole(Chat {
                    app: App::Gemini,
                    url: if known {
                        format!("https://gemini.google.com/app/{id}")
                    } else {
                        String::new()
                    },
                    key: id.trim_start_matches('~').into(),
                    title: String::new(),
                    created: asked.first().map_or(0.0, |a| a.at),
                    updated: 0.0,
                    starred: false,
                    messages,
                })
            })
            .collect();
        out.sort_by(|a, b| a.created.total_cmp(&b.created));
        out
    }
}

/// `Prompted&nbsp;<question><br>Attached 1 file.<br>- <a href="photo.jpg">…</a><br>Dec 3, 2025, 10:00:00 AM AEDT<br>
/// <answer>`: the line with the time tells the question from the answer.
fn entry(cell: ElementRef<'_>, look: &Look) -> Option<Asked> {
    let mut lines: Vec<String> = vec![String::new()];
    let mut files = Vec::new();
    let mut chat = String::new();
    let mut at = None;
    let mut answer = String::new();
    for n in cell.children() {
        if at.is_some() {
            match n.value() {
                Node::Text(t) => answer.push_str(&t.replace('&', "&amp;").replace('<', "&lt;")),
                Node::Element(_) => {
                    if let Some(e) = ElementRef::wrap(n) {
                        answer.push_str(&e.html());
                    }
                }
                _ => {}
            }
            continue;
        }
        let mut words = String::new();
        match n.value() {
            Node::Text(t) => words.push_str(t),
            Node::Element(e) if e.name() == "br" => {
                lines.push(String::new());
                continue;
            }
            Node::Element(_) => {
                if let Some(e) = ElementRef::wrap(n) {
                    // (`e` itself comes first)
                    for x in e.descendent_elements() {
                        let to = x.attr("href").or_else(|| x.attr("src")).unwrap_or_default();
                        if to.starts_with("http") {
                            if chat.is_empty() {
                                chat = chat_in(to);
                            }
                        } else if !to.is_empty() {
                            let name = md::decode(to.rsplit('/').next().unwrap_or(to));
                            // (a picture and the link around it are one file)
                            if !files.iter().any(|f: &Attached| f.name == name) {
                                let what = look.name(&name);
                                files.push(Attached { name, what });
                            }
                        }
                    }
                    words = e.text().collect();
                }
            }
            _ => continue,
        }
        if let Some(t) = dates::line(&words) {
            at = Some(t);
            continue;
        }
        if let Some(l) = lines.last_mut() {
            l.push_str(&words);
        }
    }
    let at = at?;
    let said = lines.join("\n");
    let said = said.trim();
    // the word before the question, whatever the language: Google puts a space that doesn't break after it
    let (before, question) = match said.split_once('\u{a0}') {
        Some((b, q)) if b.chars().count() <= 40 && !b.contains('\n') => (b.trim(), q),
        _ => match ASKED.iter().find(|p| said.starts_with(**p)) {
            Some(p) => (p.trim(), &said[p.len()..]),
            None => ("", said),
        },
    };
    let answer = markdown(&answer);
    if NOT_ASKED
        .iter()
        .any(|p| p.trim() == before || before.starts_with(p))
        || before.is_empty() && answer.is_empty()
    {
        return None;
    }
    // the lines that only name what was attached
    let mut question: Vec<&str> = question.lines().collect();
    if !files.is_empty() {
        let named = question.iter().rposition(|l| {
            let l = l.trim();
            l.ends_with('.') && l.chars().any(|c| c.is_ascii_digit()) && l.chars().count() < 60
        });
        if let Some(i) = named.filter(|i| {
            question[*i + 1..]
                .iter()
                .all(|l| l.trim().is_empty() || l.trim_start().starts_with('-'))
        }) {
            question.truncate(i);
        }
    }
    Some(Asked {
        chat,
        at,
        n: 0,
        question: question.join("\n").replace('\u{a0}', " ").trim().into(),
        answer,
        files,
    })
}

/// A prompt saved by Google AI Studio.
pub(crate) fn studio(v: &Value, name: &str) -> Option<Chat> {
    let chunks = v["chunkedPrompt"]["chunks"].as_array()?;
    let model = s(&v["runSettings"], "model").trim_start_matches("models/");
    let mut p = crate::parts::Parts::default();
    for c in chunks {
        let at = dates::secs(&c["createTime"]);
        let text = s(c, "text");
        if s(c, "role") == "user" {
            let files = [
                "driveImage",
                "driveDocument",
                "driveVideo",
                "driveAudio",
                "inlineImage",
            ]
            .iter()
            .filter(|k| c.get(**k).is_some())
            .map(|k| Attached {
                name: k.trim_start_matches("drive").to_lowercase(),
                what: What::Missing,
            })
            .collect();
            p.user(text, at, files);
        } else if c["isThought"] == true {
            p.step(aside("thinking", text), at);
        } else {
            p.says(text, at);
        }
    }
    for m in &mut p.all {
        if m.role == Role::Assistant {
            m.model = model.into();
        }
    }
    let key = print_of(&[name, p.all.first().map_or("", |m| m.text.as_str())]);
    whole(Chat {
        app: App::Gemini,
        key,
        title: name.into(),
        created: 0.0,
        updated: 0.0,
        url: String::new(),
        starred: false,
        messages: p.all,
    })
}
