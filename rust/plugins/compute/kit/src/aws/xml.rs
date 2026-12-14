//! A small XML reader for AWS's answers (S3's REST-XML, the Query APIs: STS, SNS, EC2, IAM).
//!
//! It reads what AWS sends: one root element, child elements, text, attributes, `<?xml ...?>`, comments, CDATA
//! and the five named entities plus numeric ones. Namespace prefixes are dropped from names (`<s3:Key>` is
//! `Key`). No DTDs. Built by hand so the kit stays small and builds for `wasm32-wasip1` with no extra crates.

/// One element: its name (without a namespace prefix), attributes, children and text (the text directly
/// inside it, joined).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    /// The first child named `name`.
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    /// Every child named `name`.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// The element at a path of child names (`["Error", "Code"]`).
    pub fn at(&self, path: &[&str]) -> Option<&Element> {
        path.iter().try_fold(self, |e, name| e.child(name))
    }

    /// The text of the element at a path, trimmed (None when there's no such element).
    pub fn text_at(&self, path: &[&str]) -> Option<&str> {
        self.at(path).map(|e| e.text.trim())
    }

    /// The first element named `name` anywhere below (depth first), this one included.
    pub fn find(&self, name: &str) -> Option<&Element> {
        if self.name == name {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(name))
    }

    /// The text of the first element named `name` anywhere below.
    pub fn find_text(&self, name: &str) -> Option<&str> {
        self.find(name).map(|e| e.text.trim())
    }
}

/// Reads a document; Err says where it stopped making sense.
pub fn parse(text: &str) -> Result<Element, String> {
    let mut p = Parser {
        s: text.as_bytes(),
        i: 0,
        src: text,
    };
    p.skip_prolog()?;
    let root = p.element(0)?;
    p.skip_misc()?;
    if p.i < p.s.len() {
        return Err(format!("text after the root element at byte {}", p.i));
    }
    Ok(root)
}

/// `&`, `<`, `>`, `"` and `'` written as entities, for building a request body.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

const MAX_DEPTH: usize = 64;

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    src: &'a str,
}

impl Parser<'_> {
    fn starts(&self, pat: &str) -> bool {
        self.s[self.i..].starts_with(pat.as_bytes())
    }

    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    /// Past the next `end`; Err when it never comes.
    fn past(&mut self, end: &str) -> Result<usize, String> {
        let from = self.i;
        match self.src[self.i..].find(end) {
            Some(n) => {
                self.i += n + end.len();
                Ok(from + n)
            }
            None => Err(format!("`{end}` never comes after byte {from}")),
        }
    }

    fn skip_misc(&mut self) -> Result<(), String> {
        loop {
            self.ws();
            if self.starts("<?") {
                self.past("?>")?;
            } else if self.starts("<!--") {
                self.past("-->")?;
            } else {
                return Ok(());
            }
        }
    }

    fn skip_prolog(&mut self) -> Result<(), String> {
        if self.starts("\u{feff}") {
            self.i += 3;
        }
        loop {
            self.skip_misc()?;
            if self.starts("<!DOCTYPE") {
                self.past(">")?;
            } else {
                return Ok(());
            }
        }
    }

    fn name(&mut self) -> Result<String, String> {
        let from = self.i;
        while self.i < self.s.len() {
            let b = self.s[self.i];
            if b.is_ascii_whitespace() || matches!(b, b'>' | b'/' | b'=') {
                break;
            }
            self.i += 1;
        }
        if from == self.i {
            return Err(format!("a name was expected at byte {from}"));
        }
        Ok(self.src[from..self.i].to_string())
    }

    fn element(&mut self, depth: usize) -> Result<Element, String> {
        if depth > MAX_DEPTH {
            return Err("elements nest too deep".into());
        }
        if !self.starts("<") {
            return Err(format!("an element was expected at byte {}", self.i));
        }
        self.i += 1;
        let qname = self.name()?;
        let mut el = Element {
            name: local(&qname).to_string(),
            ..Element::default()
        };
        loop {
            self.ws();
            if self.starts("/>") {
                self.i += 2;
                return Ok(el);
            }
            if self.starts(">") {
                self.i += 1;
                break;
            }
            let key = self.name()?;
            self.ws();
            if !self.starts("=") {
                return Err(format!("`=` was expected after `{key}` at byte {}", self.i));
            }
            self.i += 1;
            self.ws();
            let q = match self.s.get(self.i) {
                Some(b'"') => "\"",
                Some(b'\'') => "'",
                _ => return Err(format!("a quoted value was expected at byte {}", self.i)),
            };
            self.i += 1;
            let start = self.i;
            let end = self.past(q)?;
            el.attrs
                .push((local(&key).to_string(), unescape(&self.src[start..end])?));
        }
        loop {
            if self.i >= self.s.len() {
                return Err(format!("<{qname}> is never closed"));
            }
            if self.starts("</") {
                self.i += 2;
                let close = self.name()?;
                self.ws();
                if close != qname || !self.starts(">") {
                    return Err(format!("<{qname}> is closed by </{close}>"));
                }
                self.i += 1;
                return Ok(el);
            }
            if self.starts("<!--") {
                self.past("-->")?;
            } else if self.starts("<![CDATA[") {
                self.i += 9;
                let start = self.i;
                let end = self.past("]]>")?;
                el.text.push_str(&self.src[start..end]);
            } else if self.starts("<?") {
                self.past("?>")?;
            } else if self.starts("<") {
                let child = self.element(depth + 1)?;
                el.children.push(child);
            } else {
                let start = self.i;
                while self.i < self.s.len() && self.s[self.i] != b'<' {
                    self.i += 1;
                }
                el.text.push_str(&unescape(&self.src[start..self.i])?);
            }
        }
    }
}

/// A name without its namespace prefix.
fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, l)| l)
}

/// Entities turned back into characters.
fn unescape(s: &str) -> Result<String, String> {
    if !s.contains('&') {
        return Ok(s.to_string());
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let end = after
            .find(';')
            .ok_or_else(|| format!("`&` without `;` in `{s}`"))?;
        let ent = &after[..end];
        let c = match ent {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let n = if let Some(h) = ent.strip_prefix("#x").or(ent.strip_prefix("#X")) {
                    u32::from_str_radix(h, 16).ok()
                } else if let Some(d) = ent.strip_prefix('#') {
                    d.parse().ok()
                } else {
                    None
                };
                n.and_then(char::from_u32)
                    .ok_or_else(|| format!("unknown entity `&{ent};`"))?
            }
        };
        out.push(c);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_s3_listing() {
        let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <Name>bucket</Name><KeyCount>2</KeyCount><IsTruncated>true</IsTruncated>
  <Contents><Key>a &amp; b.txt</Key><Size>10</Size><ETag>&quot;abc&quot;</ETag></Contents>
  <Contents><Key><![CDATA[c<d>.txt]]></Key><Size>0</Size></Contents>
  <NextContinuationToken>tok&#x2F;1</NextContinuationToken>
  <!-- a comment -->
</ListBucketResult>"#;
        let e = parse(doc).unwrap();
        assert_eq!(e.name, "ListBucketResult");
        assert_eq!(e.attrs[0].0, "xmlns");
        let keys: Vec<&str> = e
            .all("Contents")
            .filter_map(|c| c.text_at(&["Key"]))
            .collect();
        assert_eq!(keys, ["a & b.txt", "c<d>.txt"]);
        assert_eq!(e.text_at(&["Contents", "ETag"]), Some("\"abc\""));
        assert_eq!(e.text_at(&["NextContinuationToken"]), Some("tok/1"));
        assert_eq!(e.find_text("KeyCount"), Some("2"));
    }

    #[test]
    fn reads_a_query_error_and_prefixes() {
        let e = parse(
            "<ErrorResponse><Error><Type>Sender</Type><Code>Throttling</Code>\
             <Message>Rate exceeded</Message></Error><RequestId>1</RequestId></ErrorResponse>",
        )
        .unwrap();
        assert_eq!(e.text_at(&["Error", "Code"]), Some("Throttling"));
        let p = parse("<s:Root xmlns:s='x'><s:A k='v &lt; w'/></s:Root>").unwrap();
        assert_eq!(p.name, "Root");
        assert_eq!(p.child("A").unwrap().attrs, [("k".into(), "v < w".into())]);
    }

    #[test]
    fn says_what_is_wrong() {
        assert!(parse("<a><b></a>").unwrap_err().contains("closed by"));
        assert!(parse("<a>").unwrap_err().contains("never closed"));
        assert!(parse("<a>&nope;</a>").unwrap_err().contains("entity"));
        assert!(parse("<a/><b/>").unwrap_err().contains("after the root"));
        assert!(parse("").is_err());
        let deep = "<a>".repeat(100) + &"</a>".repeat(100);
        assert!(parse(&deep).unwrap_err().contains("deep"));
    }

    #[test]
    fn escapes() {
        assert_eq!(escape("<a & 'b'>"), "&lt;a &amp; &apos;b&apos;&gt;");
        assert_eq!(unescape(&escape("x<y>&\"'")).unwrap(), "x<y>&\"'");
    }
}
