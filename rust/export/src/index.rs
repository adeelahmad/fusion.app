//! `Start here.html`: what's in the export and what opens it, for someone who has never seen Fusion. One file, with
//! nothing fetched from anywhere.

use crate::out::Missing;
use crate::{Part, SUMS};

pub struct Page<'a> {
    pub when: &'a str,
    /// The namespace's name; empty when there's only one.
    pub space: &'a str,
    pub made: &'a [(&'a Part, usize)],
    pub left_out: &'a [&'a Part],
    pub own_files: bool,
    pub missing: &'a [Missing],
    pub files: usize,
    pub bytes: u64,
}

fn esc(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A number with its thousands apart.
fn count(n: usize) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn size(n: u64) -> String {
    let x = n as f64;
    if x >= 1e12 {
        format!("{:.1} TB", x / 1e12)
    } else if x >= 1e9 {
        format!("{:.1} GB", x / 1e9)
    } else if x >= 1e6 {
        format!("{:.0} MB", x / 1e6)
    } else {
        format!("{:.0} KB", (x / 1e3).ceil())
    }
}

const STYLE: &str = ":root{color-scheme:light dark}body{background:#fff;color:#1c1c1c}a{color:#0b57d0}\
    @media(prefers-color-scheme:dark){body{background:#161616;color:#eee}a{color:#a8c7fa}}body{font:16px/1.5 system-ui,sans-serif;max-width:46rem;margin:2.5rem \
    auto;padding:0 1.25rem}h1{font-size:1.75rem;margin:0 0 .25rem}h2{font-size:1.15rem;margin:2rem 0 .5rem}\
    p{margin:.5rem 0}dl{margin:0}dt{margin-top:1rem;font-weight:600}dd{margin:0}.n{font-weight:400;opacity:.75}\
    li{margin:.25rem 0}code{font-size:.95em}";

pub fn page(p: &Page) -> String {
    let day = p.when.get(..10).unwrap_or(p.when);
    let mut out = format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" \
         content=\"width=device-width,initial-scale=1\"><title>Your data from Fusion</title><style>{STYLE}</style></head>\
         <body>\n<h1>Your data from Fusion</h1>\n<p>{}Exported on {}: {} files, {}. None of it needs Fusion.</p>\n",
        if p.space.is_empty() {
            String::new()
        } else {
            format!("Namespace: {}. ", esc(p.space))
        },
        esc(day),
        count(p.files),
        size(p.bytes)
    );
    out.push_str(
        "<p><strong>Anyone who has this folder can read it.</strong> It isn't locked, even if your library is. Keep it \
         somewhere safe.</p>\n<h2>What's here</h2>\n<dl>\n",
    );
    for (part, n) in p.made.iter().filter(|(_, n)| *n > 0) {
        out.push_str(&format!(
            "<dt><a href=\"{}/\">{}</a> <span class=\"n\">{}</span></dt><dd>{}</dd>\n",
            esc(part.folder),
            esc(part.name),
            count(*n),
            esc(part.about)
        ));
    }
    out.push_str("</dl>\n");
    let empty: Vec<&str> = p
        .made
        .iter()
        .filter(|(_, n)| *n == 0)
        .map(|(p, _)| p.name)
        .collect();
    if !empty.is_empty() {
        out.push_str(&format!(
            "<p>There was nothing in: {}.</p>\n",
            esc(&empty.join(", "))
        ));
    }
    out.push_str("<h2>What isn't here</h2>\n<ul>\n");
    for part in p.left_out {
        let why = part.off.unwrap_or("You left it out.");
        out.push_str(&format!("<li>{}. {}</li>\n", esc(part.name), esc(why)));
    }
    if !p.own_files {
        out.push_str(
            "<li>Files in your own folders. They're where they were; the tables here say where each one is.</li>\n",
        );
    }
    out.push_str(
        "<li>Passwords, keys, sign-ins and the links you shared. They open things, so they stay in Fusion.</li>\n\
         <li>The trash, and what Fusion can make again from your files (small copies, search indexes).</li>\n</ul>\n",
    );
    if !p.missing.is_empty() {
        out.push_str(&format!(
            "<h2>What couldn't be exported</h2>\n<p>{} of them, each with the reason, in <a \
             href=\"What's missing.csv\">What's missing.csv</a>.</p>\n",
            count(p.missing.len())
        ));
    }
    out.push_str(&format!(
        "<h2>To check that nothing changed</h2>\n<p><code>{SUMS}</code> has a checksum for every file. In this folder, run \
         <code>shasum -a 256 -c {SUMS}</code> on a Mac or <code>sha256sum -c {SUMS}</code> on Linux.</p>\n</body></html>\n"
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_sizes() {
        assert_eq!(count(7), "7");
        assert_eq!(count(1234), "1,234");
        assert_eq!(count(1_234_567), "1,234,567");
        assert_eq!(size(10), "1 KB");
        assert_eq!(size(2_500_000_000), "2.5 GB");
    }
}
