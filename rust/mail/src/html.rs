//! An email's HTML, made safe to show. A message is a stranger's page: what runs (scripts, `on…`), what loads by
//! itself (pictures from the web say the message was opened, and where), what posts (forms) and what takes the reader
//! elsewhere (`<base>`, a refresh) are left out here, and the page that shows it is told again to allow none of them
//! ([`POLICY`]). Pictures the message brought with it are put in; the web's only when the reader asks.
//!
//! The words are cut into tags by html5ever, as a browser cuts them, and written out again from its tokens, so nothing
//! that only looks harmless as text gets through.

use std::cell::RefCell;
use std::fmt::Write as _;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};

/// What the browser is told of the page: nothing runs, loads or posts, and links open outside.
pub const POLICY: &str = "default-src 'none'; img-src data:; style-src 'unsafe-inline'; form-action 'none'; \
     base-uri 'none'; frame-ancestors 'self'; sandbox allow-same-origin allow-popups allow-popups-to-escape-sandbox";
/// The same with the web's pictures, once the reader asked for them.
pub const POLICY_PICTURES: &str = "default-src 'none'; img-src data: https: http:; style-src 'unsafe-inline'; \
     form-action 'none'; base-uri 'none'; frame-ancestors 'self'; \
     sandbox allow-same-origin allow-popups allow-popups-to-escape-sandbox";

/// A picture the message carries, found by its Content-ID.
pub struct Inline {
    pub id: String,
    pub mime: String,
    pub data: Vec<u8>,
}

/// HTML made safe, and how many of the web's pictures were left out.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Clean {
    pub html: String,
    pub blocked: usize,
}

/// Left out with everything inside.
const GONE: &[&str] = &[
    "script",
    "iframe",
    "frame",
    "frameset",
    "object",
    "embed",
    "applet",
    "noscript",
    "template",
    "svg",
    "math",
    "audio",
    "video",
    "canvas",
    "select",
    "textarea",
    "title",
    "xmp",
    "noembed",
    "noframes",
    "plaintext",
    "dialog",
    "portal",
];
/// The tags kept; any other is left out and what's inside it stays.
const KEPT: &[&str] = &[
    "a",
    "abbr",
    "address",
    "article",
    "b",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "br",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "dd",
    "del",
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "font",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "mark",
    "nav",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "samp",
    "section",
    "small",
    "span",
    "strike",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "time",
    "tr",
    "tt",
    "u",
    "ul",
    "var",
    "wbr",
];
/// The attributes kept, on any tag.
const ATTRS: &[&str] = &[
    "align",
    "alt",
    "bgcolor",
    "border",
    "cellpadding",
    "cellspacing",
    "class",
    "color",
    "colspan",
    "dir",
    "face",
    "height",
    "id",
    "lang",
    "nowrap",
    "rowspan",
    "size",
    "span",
    "start",
    "style",
    "title",
    "type",
    "valign",
    "width",
];
const EMPTY: &[&str] = &["br", "col", "hr", "img", "wbr"];

/// What makes it past [`clean`] in a message being written: no styles, no classes, no pictures from the web.
#[derive(Clone, Copy, PartialEq, Eq)]
enum For {
    Reading {
        pictures: bool,
    },
    /// Kept while it's written: with its links to things here (what was tagged with @).
    Writing,
    /// The same as it leaves: a thing here is only its name.
    Sending,
}

struct Out {
    html: String,
    blocked: usize,
    /// Inside one of [`GONE`]: its name, and how deep.
    gone: Option<(String, usize)>,
    in_style: bool,
}

struct Sink<'a> {
    inline: &'a [Inline],
    how: For,
    out: RefCell<Out>,
}

fn escape(out: &mut String, text: &str, quotes: bool) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if quotes => out.push_str("&quot;"),
            '\0' => {}
            c => out.push(c),
        }
    }
}

/// Text as HTML shows it.
pub fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    escape(&mut out, text, true);
    out
}

/// A link's address, when it's one that opens a page, a letter or a call (a browser leaves out spaces and control
/// characters inside the scheme, so they are here too before it's looked at).
fn link(href: &str) -> Option<String> {
    let plain: String = href.trim().chars().filter(|c| !c.is_control()).collect();
    let low: String = plain
        .chars()
        .filter(|c| !c.is_whitespace())
        .take(12)
        .collect::<String>()
        .to_ascii_lowercase();
    ["https://", "http://", "mailto:", "tel:"]
        .iter()
        .any(|s| low.starts_with(s))
        .then_some(plain)
}

/// Styles without what loads from the web, and without what lifts a part out of the message's own box.
fn styles(css: &str, pictures: bool) -> Option<String> {
    // (escapes hide words from the look below: a style with one is left out)
    let low = css.to_ascii_lowercase();
    if low.contains('\\')
        || low.contains("expression(")
        || low.contains("javascript:")
        || low.contains("-moz-binding")
        || low.contains("behavior:")
        || low.contains("@import")
    {
        return None;
    }
    if !pictures && (low.contains("url(") || low.contains("image-set(")) {
        return None;
    }
    Some(css.to_string())
}

impl Sink<'_> {
    fn tag(&self, t: &Tag) -> Option<RawKind> {
        let name = t.name.as_ref();
        let mut o = self.out.borrow_mut();
        let start = t.kind == TagKind::StartTag;
        if let Some((what, deep)) = &mut o.gone {
            if what == name {
                if start && !t.self_closing {
                    *deep += 1;
                } else if !start {
                    *deep -= 1;
                }
                if *deep == 0 {
                    o.gone = None;
                }
            }
            return None;
        }
        if GONE.contains(&name) {
            // (`<svg/>` closes itself; an HTML tag never does)
            if start
                && !(t.self_closing && matches!(name, "svg" | "math"))
                && name != "embed"
                && name != "frame"
            {
                o.gone = Some((name.to_string(), 1));
            }
            return match name {
                "script" if start => Some(RawKind::ScriptData),
                "title" | "textarea" if start => Some(RawKind::Rcdata),
                "iframe" | "xmp" | "noembed" | "noframes" if start => Some(RawKind::Rawtext),
                _ => None,
            };
        }
        if !KEPT.contains(&name) {
            return None;
        }
        if name == "style" {
            if !matches!(self.how, For::Reading { .. }) {
                if start {
                    o.gone = Some((name.to_string(), 1));
                    return Some(RawKind::Rawtext);
                }
                return None;
            }
            o.in_style = start;
            o.html.push_str(if start { "<style>" } else { "</style>" });
            return start.then_some(RawKind::Rawtext);
        }
        if !start {
            if !EMPTY.contains(&name) {
                let _ = write!(o.html, "</{name}>");
            }
            return None;
        }
        let pictures = matches!(self.how, For::Reading { pictures: true });
        let mut attrs = String::new();
        let mut put = |k: &str, v: &str| {
            attrs.push(' ');
            attrs.push_str(k);
            attrs.push_str("=\"");
            escape(&mut attrs, v, true);
            attrs.push('"');
        };
        let mut blocked = 0;
        for a in &t.attrs {
            let k = a.name.local.as_ref();
            let v: &str = &a.value;
            match (name, k) {
                ("a", "href") => {
                    if self.how == For::Writing && here(v) {
                        put("href", v);
                    } else if let Some(l) = link(v) {
                        put("href", &l);
                        if matches!(self.how, For::Reading { .. }) {
                            put("target", "_blank");
                            put("rel", "noopener noreferrer nofollow");
                        }
                    }
                }
                ("img", "src") => {
                    let v = v.trim();
                    let low = v.to_ascii_lowercase();
                    if let Some(id) = low.starts_with("cid:").then(|| v.get(4..)).flatten() {
                        if let Some(p) = self
                            .inline
                            .iter()
                            .find(|p| p.id.eq_ignore_ascii_case(id) && picture(&p.mime))
                        {
                            put("src", &data_url(&p.mime, &p.data));
                        }
                    } else if low.starts_with("data:image/") && !low.starts_with("data:image/svg") {
                        put("src", v);
                    } else if low.starts_with("https://") || low.starts_with("http://") {
                        if pictures {
                            put("src", v);
                            put("referrerpolicy", "no-referrer");
                        } else {
                            blocked += 1;
                        }
                    }
                }
                (_, "background") => {
                    if v.trim().to_ascii_lowercase().starts_with("http") {
                        if pictures {
                            put("background", v);
                        } else {
                            blocked += 1;
                        }
                    }
                }
                (_, "style") => {
                    if let Some(s) = styles(v, pictures) {
                        put("style", &s);
                    } else {
                        blocked += usize::from(v.to_ascii_lowercase().contains("url("));
                    }
                }
                (_, "class" | "id") if !matches!(self.how, For::Reading { .. }) => {}
                (_, k) if ATTRS.contains(&k) => put(k, v),
                _ => {}
            }
        }
        o.blocked += blocked;
        let _ = write!(o.html, "<{name}{attrs}>");
        None
    }
}

impl TokenSink for Sink<'_> {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        match token {
            Token::TagToken(t) => {
                if let Some(raw) = self.tag(&t) {
                    return TokenSinkResult::RawData(raw);
                }
            }
            Token::CharacterTokens(text) => {
                let mut o = self.out.borrow_mut();
                if o.gone.is_some() {
                    return TokenSinkResult::Continue;
                }
                if o.in_style {
                    let pictures = matches!(self.how, For::Reading { pictures: true });
                    // (a style's words aren't escaped; `</` can't be in them, as the tokenizer ends there)
                    match styles(&text, pictures) {
                        Some(css) => o.html.push_str(&css.replace('<', "")),
                        None => o.html.push_str(&without_urls(&text)),
                    }
                } else {
                    escape(&mut o.html, &text, false);
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

/// A stylesheet whose rules that load something are left out, the others kept (a newsletter's layout is in them).
fn without_urls(css: &str) -> String {
    let mut out = String::new();
    for part in css.split_inclusive('}') {
        if let Some(ok) = styles(part, false) {
            out.push_str(&ok.replace('<', ""));
        } else if part.trim_start().starts_with('@') || part.trim() == "}" {
            // (keeps the braces even: the rule's own block goes with what opened it)
            if let Some((head, _)) = part.split_once('{')
                && styles(head, false).is_some()
            {
                out.push_str(&head.replace('<', ""));
                out.push('{');
            }
        }
    }
    out
}

fn picture(mime: &str) -> bool {
    matches!(
        mime,
        "image/png"
            | "image/jpeg"
            | "image/jpg"
            | "image/gif"
            | "image/webp"
            | "image/bmp"
            | "image/avif"
    )
}

/// Bytes as a `data:` address.
pub fn data_url(mime: &str, data: &[u8]) -> String {
    use base64::Engine as _;
    format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(data)
    )
}

fn run(html: &str, inline: &[Inline], how: For) -> Clean {
    let sink = Sink {
        inline,
        how,
        out: RefCell::new(Out {
            html: String::with_capacity(html.len()),
            blocked: 0,
            gone: None,
            in_style: false,
        }),
    };
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(html));
    let tok = Tokenizer::new(sink, TokenizerOpts::default());
    // (the tokenizer hands back at a script's end; there are none that run here, so it just goes on)
    while !matches!(tok.feed(&input), html5ever::TokenizerResult::Done) {}
    tok.end();
    let mut o = tok.sink.out.into_inner();
    if o.in_style {
        o.html.push_str("</style>");
    }
    Clean {
        html: o.html,
        blocked: o.blocked,
    }
}

/// A message's HTML, safe to show. `pictures`: with the web's pictures.
pub fn clean(html: &str, inline: &[Inline], pictures: bool) -> Clean {
    run(html, inline, For::Reading { pictures })
}

/// What someone wrote in the compose window, as it's kept and sent: words, links, lists and plain styles.
pub fn written(html: &str) -> String {
    run(html, &[], For::Writing).html
}

/// What was written, as it's sent: a link to something here is only its name.
pub fn sending(html: &str) -> String {
    run(html, &[], For::Sending).html
}

/// The address of a page here (`/graph/node/v5`), which is how something tagged with @ is kept.
fn here(v: &str) -> bool {
    v.starts_with('/')
        && !v.starts_with("//")
        && v.len() <= 500
        && !v.contains(['\\', '\n', '\t', '\r'])
}

/// The page a message is shown in, inside its own frame.
pub fn page(clean: &Clean) -> String {
    // (with no colours of its own it can take the app's, light or dark)
    let low = clean.html.to_ascii_lowercase();
    let colours = ["color", "background", "<img"]
        .iter()
        .any(|x| low.contains(x));
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><meta name=\"referrer\" content=\"no-referrer\">\
         <base target=\"_blank\"><title>Email</title>\
         <style>html{{background:var(--page,#fff);color:var(--ink,#1f1f1f);color-scheme:light}}\
         body{{margin:0;padding:2px;font:14px/1.55 system-ui,-apple-system,\"Segoe UI\",Roboto,sans-serif;\
         overflow-wrap:anywhere}}img{{max-width:100%;height:auto}}\
         blockquote{{margin:0 0 0 8px;padding-left:12px;border-left:2px solid #ccc}}a{{color:var(--link,#0b57d0)}}</style>\
         </head><body data-blocked=\"{}\"{}>{}</body></html>",
        clean.blocked,
        if colours { "" } else { " data-plain" },
        clean.html
    )
}

/// Plain words as HTML: a paragraph a block, links that open.
pub fn of_text(text: &str) -> String {
    let mut out = String::new();
    for block in text.replace("\r\n", "\n").split("\n\n") {
        if block.trim().is_empty() {
            continue;
        }
        out.push_str("<p>");
        for (i, line) in block.trim_matches('\n').split('\n').enumerate() {
            if i > 0 {
                out.push_str("<br>");
            }
            for (j, word) in line.split(' ').enumerate() {
                if j > 0 {
                    out.push(' ');
                }
                let bare = word.trim_end_matches(['.', ',', ')', ';', ':', '!', '?']);
                let tail = word.get(bare.len()..).unwrap_or_default();
                if bare.starts_with("https://") || bare.starts_with("http://") {
                    let e = escaped(bare);
                    let _ = write!(out, "<a href=\"{e}\">{e}</a>");
                    escape(&mut out, tail, false);
                } else {
                    escape(&mut out, word, false);
                }
            }
        }
        out.push_str("</p>");
    }
    out
}

/// HTML as plain words.
pub fn to_text(html: &str) -> String {
    // (the reader ends a line only at <br> and </p>: the other blocks end theirs too, and paragraphs stand apart)
    let mut h = html.replace("<li>", "<li>- ").replace("</p>", "</p><br>");
    for block in [
        "div",
        "li",
        "h1",
        "h2",
        "h3",
        "h4",
        "tr",
        "blockquote",
        "ul",
        "ol",
        "figcaption",
        "figure",
        "section",
        "header",
        "time",
        "table",
    ] {
        let end = format!("</{block}>");
        h = h.replace(&end, &format!("{end}<br>"));
    }
    for cell in ["</td>", "</th>"] {
        h = h.replace(cell, &format!(" {cell}"));
    }
    let text = mail_parser::decoders::html::html_to_text(&h);
    let mut out = String::with_capacity(text.len());
    let mut empty = 0;
    for l in text.trim().lines() {
        let l = l.trim_end();
        empty = if l.is_empty() { empty + 1 } else { 0 };
        if empty < 2 {
            out.push_str(l);
            out.push('\n');
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(h: &str) -> String {
        clean(h, &[], false).html
    }

    #[test]
    fn what_runs_loads_or_posts_is_left_out() {
        for (bad, good) in [
            ("<p onclick=\"x()\">Hi</p>", "<p>Hi</p>"),
            ("a<script>alert('</p>')</script>b", "ab"),
            ("a<SCRIPT/x>alert(1)</script >b", "ab"),
            ("<a href=\"java\tscript:alert(1)\">x</a>", "<a>x</a>"),
            ("<a href=' JaVaScRiPt:x'>x</a>", "<a>x</a>"),
            (
                "<meta http-equiv=refresh content='0;url=https://e.example'>x",
                "x",
            ),
            ("<base href='https://e.example/'>x", "x"),
            ("<link rel=stylesheet href='https://e.example/a.css'>x", "x"),
            (
                "<form action='https://e.example'><input name=a><b>go</b></form>",
                "<b>go</b>",
            ),
            ("<iframe src='https://e.example'><p>in</p></iframe>x", "x"),
            ("<svg><script>1</script><a href=x>y</a></svg>z", "z"),
            ("<svg/><b>z</b>", "<b>z</b>"),
            (
                "<style>@import 'https://e.example/a.css';</style>x",
                "<style></style>x",
            ),
            (
                "<div style=\"background:u\\72l(https://e.example/a)\">x</div>",
                "<div>x</div>",
            ),
            ("<!-- <b>no</b> -->x &lt;b&gt; &amp;", "x &lt;b&gt; &amp;"),
            (
                "<style><!--</style><img src=x onerror=1>",
                "<style>!--</style><img>",
            ),
            ("<title><b></title><b>x</b>", "<b>x</b>"),
        ] {
            assert_eq!(read(bad), good, "{bad}");
        }
    }

    #[test]
    fn pictures_from_the_web_wait_until_asked_for() {
        let h = "<img src='https://e.example/p.png' width=1><img src='cid:Logo@x'><td background='http://e.example/b'>";
        let inline = [Inline {
            id: "logo@x".into(),
            mime: "image/png".into(),
            data: b"abc".to_vec(),
        }];
        let no = clean(h, &inline, false);
        assert_eq!(no.blocked, 2);
        assert!(!no.html.contains("e.example"));
        assert!(no.html.contains("data:image/png;base64,YWJj"));
        let yes = clean(h, &inline, true);
        assert_eq!(yes.blocked, 0);
        assert!(yes.html.contains("https://e.example/p.png"));
        assert!(POLICY.contains("default-src 'none'") && !POLICY.contains("script"));
    }

    #[test]
    fn a_stylesheet_keeps_the_rules_that_load_nothing() {
        let css = "<style>.a{color:red}.b{background:url(https://e.example/x)}.c{margin:0}</style>";
        assert_eq!(read(css), "<style>.a{color:red}.c{margin:0}</style>");
    }

    #[test]
    fn words_become_html_and_back() {
        assert_eq!(
            of_text("Hi <Ada>,\n\nsee https://e.example/a?b=1&c=2.\nBye"),
            "<p>Hi &lt;Ada&gt;,</p><p>see <a href=\"https://e.example/a?b=1&amp;c=2\">https://e.example/a?b=1&amp;c=2</a>.<br>Bye</p>"
        );
        assert_eq!(
            to_text("<p>One</p><div>Two</div><div>Three</div><ul><li>Four</li></ul>"),
            "One\n\nTwo\nThree\n- Four"
        );
        assert_eq!(
            written(
                "<p class=x style=\"color:red\">a<img src='https://e.example/p'><style>p{}</style></p>"
            ),
            "<p style=\"color:red\">a<img></p>"
        );
    }
}
