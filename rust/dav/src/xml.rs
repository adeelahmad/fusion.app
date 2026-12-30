//! XML as the servers send it, read into a small tree. Names lose their prefixes: every server picks its own, and no two
//! of the names asked for here differ only by theirs.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

#[derive(Clone, Debug, Default)]
pub struct Node {
    pub name: String,
    pub text: String,
    pub attrs: Vec<(String, String)>,
    pub kids: Vec<Node>,
}

const DEEPEST: usize = 64;

fn begun(e: &BytesStart) -> Node {
    Node {
        name: e.local_name().as_ref().to_string(),
        attrs: e
            .attributes()
            .flatten()
            .map(|a| (a.key.local_name().as_ref().to_string(), a.value.to_string()))
            .collect(),
        ..Node::default()
    }
}

/// The document's own element; None when it isn't XML.
pub fn parse(raw: &str) -> Option<Node> {
    let mut r = Reader::from_str(raw);
    let mut open = vec![Node::default()];
    loop {
        match r.read_event().ok()? {
            Event::Start(e) => {
                if open.len() > DEEPEST {
                    return None;
                }
                open.push(begun(&e));
            }
            Event::Empty(e) => open.last_mut()?.kids.push(begun(&e)),
            Event::End(_) => {
                let done = open.pop()?;
                open.last_mut()?.kids.push(done);
            }
            Event::Text(t) => open.last_mut()?.text.push_str(&t.xml10_content()),
            Event::CData(t) => open.last_mut()?.text.push_str(&t.xml10_content()),
            Event::GeneralRef(e) => {
                let c = match e.resolve_char_ref() {
                    Ok(Some(c)) => c,
                    _ => match &*e {
                        "amp" => '&',
                        "lt" => '<',
                        "gt" => '>',
                        "quot" => '"',
                        "apos" => '\'',
                        _ => continue,
                    },
                };
                open.last_mut()?.text.push(c);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let mut root = open.pop().filter(|_| open.is_empty())?;
    (root.kids.len() == 1).then(|| root.kids.remove(0))
}

impl Node {
    pub fn kid(&self, name: &str) -> Option<&Node> {
        self.kids.iter().find(|k| k.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.kids.iter().filter(move |k| k.name == name)
    }

    pub fn has(&self, name: &str) -> bool {
        self.kid(name).is_some()
    }

    pub fn said(&self) -> &str {
        self.text.trim()
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// The addresses below a property: `<href>` in it.
    pub fn hrefs(&self) -> Vec<String> {
        self.all("href").map(|h| h.said().to_string()).collect()
    }

    /// Whether anything below has this name.
    pub fn holds(&self, name: &str) -> bool {
        self.kids.iter().any(|k| k.name == name || k.holds(name))
    }
}

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
