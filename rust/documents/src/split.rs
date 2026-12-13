//! Cutting a document into pieces: its pages (slides, sheets, chapters), its sections, or chunks of about a size,
//! cut at paragraph, line, sentence or word boundaries (in that order of preference), each chunk knowing the page
//! and heading it came from. Pieces go on to embedding, models and datasets.

use serde::Serialize;
use serde_json::Value;

use crate::read::{Doc, PartKind};

/// How to cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// Pages for PDFs, slides, sheets and chapters; sections for the rest.
    Auto,
    Page,
    Section,
    /// Chunks of at most `max_chars`, whatever the parts.
    Size,
}

impl By {
    pub fn parse(s: &str) -> Option<By> {
        match s {
            "auto" | "" => Some(By::Auto),
            "page" | "pages" => Some(By::Page),
            "section" | "sections" | "heading" | "headings" => Some(By::Section),
            "size" | "chunks" => Some(By::Size),
            _ => None,
        }
    }
}

/// One piece.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Piece {
    /// Its place, from 1.
    pub n: usize,
    /// The page (slide, sheet, chapter) it starts on, when the document has pages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<i64>,
    /// The heading it is under.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub text: String,
    pub chars: usize,
}

impl Piece {
    /// As an ADR-044 result item: a label to show, the page to find it on.
    pub fn item(&self) -> Value {
        let label = self
            .title
            .clone()
            .unwrap_or_else(|| first_words(&self.text, 8));
        let mut v = serde_json::json!({"n": self.n, "label": label, "text": self.text, "chars": self.chars});
        if let Some(p) = self.page
            && let Some(o) = v.as_object_mut()
        {
            o.insert("page".into(), p.into());
        }
        v
    }
}

fn first_words(t: &str, n: usize) -> String {
    let w: Vec<&str> = t.split_whitespace().take(n + 1).collect();
    if w.len() > n {
        format!("{}…", w[..n].join(" "))
    } else {
        w.join(" ")
    }
}

/// Cuts `doc`. Parts longer than `max_chars` are cut further; with `By::Size`, short neighbours are joined up to
/// `max_chars`, `overlap` characters of the end of each chunk starting the next.
pub fn split(doc: &Doc, by: By, max_chars: usize, overlap: usize) -> Vec<Piece> {
    let max = max_chars.max(200);
    let overlap = overlap.min(max / 2);
    let paged = matches!(
        doc.part_kind(),
        PartKind::Page | PartKind::Slide | PartKind::Sheet | PartKind::Chapter
    );
    let by = match by {
        By::Auto if paged => By::Page,
        By::Auto => By::Section,
        b => b,
    };
    let page_of = |n: i64| paged.then_some(n);
    let mut out: Vec<Piece> = Vec::new();
    match by {
        By::Page | By::Section | By::Auto => {
            for p in &doc.parts {
                let text = match &p.title {
                    Some(t) if by == By::Section && !p.text.starts_with(t.as_str()) => {
                        format!("{t}\n{}", p.text)
                    }
                    _ => p.text.clone(),
                };
                if text.trim().is_empty() {
                    continue;
                }
                for c in cut(&text, max, 0) {
                    out.push(Piece {
                        n: 0,
                        page: page_of(p.n),
                        title: p.title.clone(),
                        chars: c.chars().count(),
                        text: c,
                    });
                }
            }
        }
        By::Size => {
            let mut buf = String::new();
            let mut start: Option<(Option<i64>, Option<String>)> = None;
            let push = |out: &mut Vec<Piece>,
                        buf: &mut String,
                        start: &mut Option<(Option<i64>, Option<String>)>| {
                if buf.trim().is_empty() {
                    return;
                }
                let (page, title) = start.take().unwrap_or((None, None));
                for c in cut(buf, max, overlap) {
                    out.push(Piece {
                        n: 0,
                        page,
                        title: title.clone(),
                        chars: c.chars().count(),
                        text: c,
                    });
                }
                buf.clear();
            };
            for p in &doc.parts {
                let mut text = p.text.trim().to_string();
                if let Some(t) = &p.title
                    && !text.starts_with(t.as_str())
                {
                    text = format!("{t}\n{text}");
                }
                if text.trim().is_empty() {
                    continue;
                }
                if !buf.is_empty() && buf.chars().count() + text.chars().count() + 2 > max {
                    push(&mut out, &mut buf, &mut start);
                }
                if start.is_none() {
                    start = Some((page_of(p.n), p.title.clone()));
                }
                if !buf.is_empty() {
                    buf.push_str("\n\n");
                }
                buf.push_str(&text);
            }
            push(&mut out, &mut buf, &mut start);
        }
    }
    for (i, p) in out.iter_mut().enumerate() {
        p.n = i + 1;
    }
    out
}

/// Cuts text into pieces of at most `max` characters at the best boundary near the end, `overlap` characters of
/// each piece's end repeated at the start of the next.
pub fn cut(text: &str, max: usize, overlap: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return vec![text.trim().to_string()];
    }
    let mut out = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let end = (start + max).min(chars.len());
        let stop = if end == chars.len() {
            end
        } else {
            boundary(&chars[start..end]).map_or(end, |b| start + b)
        };
        let piece: String = chars[start..stop].iter().collect();
        let piece = piece.trim().to_string();
        if !piece.is_empty() {
            out.push(piece);
        }
        if stop >= chars.len() {
            break;
        }
        let next = stop.saturating_sub(overlap).max(start + 1);
        start = if overlap > 0 {
            word_start(&chars, next)
        } else {
            stop
        };
    }
    out
}

/// Where to cut a window: after the last paragraph break in its second half, else a line break, a sentence end, a
/// space.
fn boundary(w: &[char]) -> Option<usize> {
    let half = w.len() / 2;
    let find =
        |pred: &dyn Fn(usize) -> bool| (half..w.len()).rev().find(|&i| pred(i)).map(|i| i + 1);
    find(&|i| w[i] == '\n' && i > 0 && w[i - 1] == '\n')
        .or_else(|| find(&|i| w[i] == '\n'))
        .or_else(|| {
            find(&|i| {
                matches!(w[i], '.' | '!' | '?' | '。' | '؟' | '۔')
                    && w.get(i + 1).is_some_and(|c| c.is_whitespace())
            })
        })
        .or_else(|| find(&|i| w[i].is_whitespace()))
}

fn word_start(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && i > 0 && !chars[i - 1].is_whitespace() {
        i += 1;
    }
    i.min(chars.len())
}
