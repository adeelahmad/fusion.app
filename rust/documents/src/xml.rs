//! A small XML tree (quick-xml underneath) for the zip formats' parts. Names are matched by their local part
//! (`w:p` and `p` are both `p`), as the files' prefixes vary.

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::read::ReadError;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    /// The name as written (`w:p`).
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Child>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Child {
    Elem(Node),
    Text(String),
}

/// The local part of a name: `w:p` is `p`.
pub fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, l)| l)
}

impl Node {
    pub fn is(&self, l: &str) -> bool {
        local(&self.name) == l
    }

    /// An attribute by its local name.
    pub fn attr(&self, l: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| local(k) == l)
            .map(|(_, v)| v.as_str())
    }

    /// An attribute by its full name (`r:id`).
    pub fn attr_q(&self, q: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == q)
            .map(|(_, v)| v.as_str())
    }

    pub fn elems(&self) -> impl Iterator<Item = &Node> {
        self.children.iter().filter_map(|c| match c {
            Child::Elem(n) => Some(n),
            Child::Text(_) => None,
        })
    }

    /// The first child element with this local name.
    pub fn child(&self, l: &str) -> Option<&Node> {
        self.elems().find(|n| n.is(l))
    }

    /// Every element below with this local name, in document order (not looking inside a match).
    pub fn find_all<'a>(&'a self, l: &str, out: &mut Vec<&'a Node>) {
        for n in self.elems() {
            if n.is(l) {
                out.push(n);
            } else {
                n.find_all(l, out);
            }
        }
    }

    /// The first element below with this local name.
    pub fn find(&self, l: &str) -> Option<&Node> {
        for n in self.elems() {
            if n.is(l) {
                return Some(n);
            }
            if let Some(f) = n.find(l) {
                return Some(f);
            }
        }
        None
    }

    /// All the text below, as written.
    pub fn text(&self) -> String {
        let mut s = String::new();
        self.text_into(&mut s);
        s
    }

    fn text_into(&self, s: &mut String) {
        for c in &self.children {
            match c {
                Child::Text(t) => s.push_str(t),
                Child::Elem(n) => n.text_into(s),
            }
        }
    }
}

/// Parses an XML part into its root element.
pub fn parse(bytes: &[u8]) -> Result<Node, ReadError> {
    let mut reader = Reader::from_reader(bytes);
    let cfg = reader.config_mut();
    cfg.trim_text(false);
    cfg.check_end_names = false;
    let mut stack: Vec<Node> = vec![Node::default()];
    let mut buf = Vec::new();
    loop {
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|e| ReadError::broken(format!("the document's XML doesn't read: {e}")))?;
        match ev {
            Event::Start(e) => stack.push(node_of(&e)),
            Event::Empty(e) => {
                let n = node_of(&e);
                if let Some(top) = stack.last_mut() {
                    top.children.push(Child::Elem(n));
                }
            }
            Event::End(_) => {
                if stack.len() > 1
                    && let Some(n) = stack.pop()
                    && let Some(top) = stack.last_mut()
                {
                    top.children.push(Child::Elem(n));
                }
            }
            Event::Text(t) => {
                let s = t.xml10_content().into_owned();
                if let Some(top) = stack.last_mut() {
                    top.children.push(Child::Text(s));
                }
            }
            Event::GeneralRef(r) => {
                let name = r.to_string();
                let s = entity(&name).unwrap_or_default();
                if let Some(top) = stack.last_mut() {
                    top.children.push(Child::Text(s));
                }
            }
            Event::CData(t) => {
                if let Some(top) = stack.last_mut() {
                    top.children.push(Child::Text(t.to_string()));
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    while stack.len() > 1 {
        if let Some(n) = stack.pop()
            && let Some(top) = stack.last_mut()
        {
            top.children.push(Child::Elem(n));
        }
    }
    let doc = stack.pop().unwrap_or_default();
    doc.elems()
        .next()
        .cloned()
        .ok_or_else(|| ReadError::broken("the document's XML is empty"))
}

fn entity(name: &str) -> Option<String> {
    let s = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => n.parse().ok()?,
            };
            return char::from_u32(code).map(String::from);
        }
    };
    Some(s.to_string())
}

fn node_of(e: &quick_xml::events::BytesStart<'_>) -> Node {
    let name = e.name().as_ref().to_string();
    let attrs = e
        .attributes()
        .flatten()
        .map(|a| {
            let k = a.key.as_ref().to_string();
            let v = a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map(|v| v.into_owned())
                .unwrap_or_else(|_| a.value.to_string());
            (k, v)
        })
        .collect();
    Node {
        name,
        attrs,
        children: Vec::new(),
    }
}
