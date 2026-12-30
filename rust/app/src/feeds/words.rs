//! A post as something to read: the article of a saved page without the site around it, its addresses whole, ready for
//! [`fusion_mail::html::clean`], which leaves out whatever runs.

use std::fmt::Write as _;

use fusion_mail::html::{Clean, escaped};
use scraper::{ElementRef, Html, Node, Selector};

/// The site around an article, not the article.
const AROUND: [&str; 16] = [
    "script", "style", "noscript", "template", "nav", "footer", "aside", "form", "button",
    "select", "input", "iframe", "svg", "object", "embed", "dialog",
];
/// Kept as written with nothing inside.
const EMPTY: [&str; 4] = ["br", "hr", "img", "wbr"];
/// Where a picture that loads late keeps its address.
const LATE: [&str; 4] = [
    "data-src",
    "data-original",
    "data-lazy-src",
    "data-orig-file",
];

fn first<'a>(page: &'a Html, q: &str) -> Option<ElementRef<'a>> {
    let s = Selector::parse(q).ok()?;
    page.select(&s).max_by_key(|e| length(*e))
}

fn length(e: ElementRef<'_>) -> usize {
    e.text().map(|t| t.trim().len()).sum()
}

/// Letters an article has at least: some sites have an empty one, or one for each teaser.
const ARTICLE: usize = 200;
/// Letters that say something of a post ("Comments" doesn't).
const SAYS: usize = 40;

/// Where a page's article is, and whether the page says so itself. Else it's what holds the most paragraphs.
fn found(page: &Html) -> Option<(ElementRef<'_>, bool)> {
    if let Some(e) = ["article", "main", "[role='main']"]
        .iter()
        .filter_map(|q| first(page, q))
        .find(|e| length(*e) > ARTICLE)
    {
        return Some((e, true));
    }
    let p = Selector::parse("p").ok()?;
    let mut held = std::collections::HashMap::new();
    for e in page.select(&p) {
        if let Some(over) = e.parent().and_then(ElementRef::wrap) {
            held.entry(over.id()).or_insert((over, 0)).1 += length(e);
        }
    }
    held.into_values()
        .max_by_key(|(_, n)| *n)
        .filter(|(_, n)| *n > ARTICLE)
        .map(|(e, _)| (e, false))
}

fn told(root: ElementRef<'_>, base: Option<&str>, title: &str) -> String {
    let base = base.and_then(|b| url::Url::parse(b).ok());
    let mut out = String::new();
    write(root, base.as_ref(), title.trim(), 0, &mut out);
    out
}

/// What there is to read of a post, and where it's from.
#[derive(Debug, PartialEq, Eq)]
pub enum Better {
    /// The article of its page.
    Page(String),
    /// What the feed says of it.
    Own(String),
}

/// The better of a post's page and what its feed says, as plain HTML. `title` is said over it already, so it's left out
/// where it opens the article. A page behind a wall says less than the feed did; a comic's or a video's page has no
/// article at all, and its feed has the picture or the description.
pub fn better(page: Option<&str>, own: Option<&str>, base: Option<&str>, title: &str) -> Better {
    let own = own
        .map(|o| told(Html::parse_document(o).root_element(), base, title))
        .unwrap_or_default();
    let Some(page) = page else {
        return Better::Own(own);
    };
    let page = Html::parse_document(page);
    let (n, picture) = (letters(&own), own.contains("<img"));
    match found(&page) {
        Some((e, sure)) if sure || !picture => {
            let a = told(e, base, title);
            if n > letters(&a) {
                Better::Own(own)
            } else {
                Better::Page(a)
            }
        }
        _ if picture || n >= SAYS => Better::Own(own),
        _ => Better::Page(told(
            first(&page, "body").unwrap_or_else(|| page.root_element()),
            base,
            title,
        )),
    }
}

/// How deep a page is followed: past it only the words are taken (a page can nest without end).
const DEEP: usize = 200;

/// The page a post is read on, in the app's own colours: a reading column in letters of a size to read.
pub fn page(clean: &Clean) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><meta name=\"referrer\" content=\"no-referrer\">\
         <base target=\"_blank\"><title>Post</title>\
         <style>html{{background:var(--page,#fff);color:var(--ink,#1f1f1f);color-scheme:light dark}}\
         body{{margin:0;padding:2px;font:17px/1.65 system-ui,-apple-system,\"Segoe UI\",Roboto,sans-serif;\
         overflow-wrap:anywhere}}img{{max-width:100%;height:auto;border-radius:8px}}figure{{margin:1em 0}}\
         figcaption{{font-size:14px;opacity:.8}}pre{{overflow-x:auto;padding:12px;border:1px solid;border-radius:8px}}\
         pre,code{{font-size:14px;overflow-wrap:normal}}table{{border-collapse:collapse;display:block;overflow-x:auto}}\
         td,th{{border:1px solid;padding:4px 8px;text-align:start}}h1,h2,h3{{line-height:1.3}}\
         blockquote{{margin:0;padding-left:16px;border-left:3px solid}}a{{color:var(--link,#0b57d0)}}</style>\
         </head><body data-plain>{}</body></html>",
        clean.html
    )
}

/// How many letters there are to read.
pub fn letters(html: &str) -> usize {
    length(Html::parse_fragment(html).root_element())
}

fn whole(base: Option<&url::Url>, v: &str) -> Option<String> {
    let v = v.trim();
    if v.starts_with("data:image/") {
        return Some(v.to_string());
    }
    let u = match base {
        Some(b) => b.join(v).ok()?,
        None => url::Url::parse(v).ok()?,
    };
    matches!(u.scheme(), "http" | "https" | "mailto").then(|| u.to_string())
}

fn write(e: ElementRef<'_>, base: Option<&url::Url>, title: &str, deep: usize, out: &mut String) {
    if deep > DEEP {
        out.extend(e.text().map(escaped));
        return;
    }
    for child in e.children() {
        match child.value() {
            Node::Text(t) => out.push_str(&escaped(t)),
            Node::Element(el) => {
                let name = el.name();
                let Some(c) = ElementRef::wrap(child) else {
                    continue;
                };
                let hidden = el.attr("hidden").is_some() || el.attr("aria-hidden") == Some("true");
                if AROUND.contains(&name) || (hidden && name != "img") {
                    continue;
                }
                if matches!(name, "h1" | "h2")
                    && !title.is_empty()
                    && c.text()
                        .flat_map(str::split_whitespace)
                        .eq(title.split_whitespace())
                {
                    continue;
                }
                let mut attrs = String::new();
                let mut put = |k: &str, v: &str| {
                    let _ = write!(attrs, " {k}=\"{}\"", escaped(v));
                };
                match name {
                    "a" => {
                        if let Some(h) = el.attr("href").and_then(|v| whole(base, v)) {
                            put("href", &h);
                        }
                    }
                    "img" => {
                        let src = LATE
                            .iter()
                            .filter_map(|k| el.attr(k))
                            .chain(el.attr("src"))
                            .find_map(|v| whole(base, v).filter(|u| !u.starts_with("data:")));
                        let Some(src) = src else { continue };
                        // (a dot that counts readers)
                        if ["width", "height"]
                            .iter()
                            .any(|k| matches!(el.attr(k), Some("0" | "1" | "1px")))
                        {
                            continue;
                        }
                        put("src", &src);
                        for k in ["alt", "title", "width", "height"] {
                            if let Some(v) = el.attr(k) {
                                put(k, v);
                            }
                        }
                    }
                    "td" | "th" => {
                        for k in ["colspan", "rowspan"] {
                            if let Some(v) = el.attr(k) {
                                put(k, v);
                            }
                        }
                    }
                    "ol" => {
                        if let Some(v) = el.attr("start") {
                            put("start", v);
                        }
                    }
                    _ => {}
                }
                let _ = write!(out, "<{name}{attrs}>");
                if !EMPTY.contains(&name) {
                    write(c, base, title, deep + 1, out);
                    let _ = write!(out, "</{name}>");
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_article_without_the_site_around_it() {
        let page = format!(
            r#"<html><body><nav>Home</nav><article>Teaser</article><article><h1>Roses  in
winter</h1><p>{}</p><p>See <a href="/more">more</a><script>x()</script></p>
<img data-src="r.jpg" src="data:image/gif;base64,AA" alt="A rose"><img src="/count.gif" width="1" height="1"><form>Subscribe</form></article></body></html>"#,
            "Prune them. ".repeat(30)
        );
        let Better::Page(a) = better(
            Some(&page),
            Some("Prune them."),
            Some("https://garden.example/blog/roses"),
            "Roses in winter",
        ) else {
            panic!("the page has the article")
        };
        assert!(a.trim_start().starts_with("<p>Prune"), "{a}");
        assert!(
            a.contains(r#"<a href="https://garden.example/more">more</a>"#),
            "{a}"
        );
        assert!(
            a.contains(r#"<img src="https://garden.example/blog/r.jpg" alt="A rose">"#),
            "{a}"
        );
        for gone in ["Home", "Teaser", "x()", "count.gif", "Subscribe"] {
            assert!(!a.contains(gone), "{gone}: {a}");
        }
        assert_eq!(letters("<p>Two <b>words</b></p>"), 8);
        // (an address that runs something goes nowhere)
        assert_eq!(
            better(None, Some(r#"<a href="javascript:x()">a</a>"#), None, ""),
            Better::Own("<head></head><body><a>a</a></body>".into())
        );
    }

    #[test]
    fn a_page_without_an_article() {
        let long = "Words of it. ".repeat(30);
        // (nothing names the article: it's what holds the paragraphs)
        let page = format!("<body><div>Menu</div><div><p>{long}</p><p>End</p></div></body>");
        assert_eq!(
            better(Some(&page), Some("Comments"), None, ""),
            Better::Page(format!("<p>{long}</p><p>End</p>"))
        );
        // a comic, a video: the feed has it
        for own in [
            "<img src=\"https://comic.example/1.png\">",
            "What the video is about, in its own words.",
        ] {
            let b = better(
                Some("<body><div>Terms Privacy</div></body>"),
                Some(own),
                None,
                "",
            );
            assert!(matches!(b, Better::Own(_)), "{b:?}");
        }
        // nested without end
        let deep = format!("<article>{}{long}</article>", "<div>".repeat(5000));
        assert!(
            matches!(better(Some(&deep), None, None, ""), Better::Page(a) if a.contains("Words of it."))
        );
    }
}
