//! `run_command`: a small, read-only shell over the folders a conversation may read. It is not a real
//! shell and runs no program: a few commands (ls, cat, head, tail, wc, grep, find, stat, sort, uniq,
//! pwd) are built in, joined with pipes. Every path goes through [`Folders::resolve`], which resolves
//! links and `..` before checking the path is inside an allowed folder, so nothing outside them can be
//! read or listed; secret-looking files and pytts's own home stay out, as for the other file tools.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use regex::RegexBuilder;

use crate::folders::{Folders, secret_name};

/// The most a command's output may be (characters); longer output is cut with a note.
pub const MAX_OUTPUT: usize = 30_000;
/// The most entries `find` and `grep -r` list.
const MAX_ENTRIES: usize = 1000;

pub const COMMANDS: &str = "ls, cat, head, tail, wc, grep, find, stat, sort, uniq, pwd";

/// Split a command line into stages (by `|`) of words, with '...', "..." and \ quoting. Anything that
/// would need a real shell (`;`, `&`, redirection, `$`, backticks) is refused.
pub fn parse(line: &str) -> Result<Vec<Vec<String>>, String> {
    let mut stages = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(x) => word.push(x),
                        None => return Err("a quote isn't closed".into()),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(x) => word.push(x),
                            None => return Err("a quote isn't closed".into()),
                        },
                        Some('$' | '`') => {
                            return Err(
                                "no variables or command substitution: this isn't a real shell"
                                    .into(),
                            );
                        }
                        Some(x) => word.push(x),
                        None => return Err("a quote isn't closed".into()),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(x) = chars.next() {
                    word.push(x);
                }
            }
            '|' => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
                if words.is_empty() {
                    return Err("a pipe needs a command on each side".into());
                }
                stages.push(std::mem::take(&mut words));
            }
            ';' | '&' | '>' | '<' | '`' | '$' | '\n' | '(' | ')' => {
                return Err(format!(
                    "'{c}' isn't allowed: one command, or commands joined with |, from: {COMMANDS}"
                ));
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    if words.is_empty() {
        if stages.is_empty() {
            return Err("no command".into());
        }
        return Err("a pipe needs a command on each side".into());
    }
    stages.push(words);
    Ok(stages)
}

/// Run a command line over the folders; its output (cut at [`MAX_OUTPUT`]).
pub fn run(f: &Folders, line: &str) -> Result<String, String> {
    if f.list.is_empty() {
        return Err("this conversation has no folders to run commands in".into());
    }
    let stages = parse(line)?;
    let mut input: Option<String> = None;
    for words in stages {
        let (cmd, args) = words.split_first().ok_or("no command")?;
        let out = match cmd.as_str() {
            "pwd" => Ok(f
                .list
                .iter()
                .map(|(s, p)| format!("{} = {}", s.label, p.display()))
                .collect::<Vec<_>>()
                .join("\n")),
            "ls" => ls(f, args),
            "cat" => cat(f, args, input.as_deref()),
            "head" | "tail" => head_tail(f, cmd == "head", args, input.as_deref()),
            "wc" => wc(f, args, input.as_deref()),
            "grep" | "egrep" | "fgrep" | "rg" => grep(f, cmd, args, input.as_deref()),
            "find" => find(f, args),
            "stat" => stat(f, args),
            "sort" => sort(args, input.as_deref()),
            "uniq" => uniq(args, input.as_deref()),
            other => Err(format!(
                "{other}: not available. This is a read-only command line over the conversation's folders with: {COMMANDS}"
            )),
        }?;
        input = Some(out);
    }
    let out = input.unwrap_or_default();
    if out.chars().count() > MAX_OUTPUT {
        let cut: String = out.chars().take(MAX_OUTPUT).collect();
        return Ok(format!(
            "{cut}\n… (output cut at {MAX_OUTPUT} characters: narrow it with grep, head or a subfolder)"
        ));
    }
    Ok(out)
}

/// Flags (`-n`, `-la`, `-n5`) and the rest; `with_value` are flags that take the next word.
fn split_args<'a>(
    args: &'a [String],
    with_value: &[char],
) -> (Vec<(char, Option<String>)>, Vec<&'a str>) {
    let (mut flags, mut rest) = (Vec::new(), Vec::new());
    let mut i = 0;
    let mut only_rest = false;
    while i < args.len() {
        let a = &args[i];
        if !only_rest && a == "--" {
            only_rest = true;
        } else if !only_rest && a.len() > 1 && a.starts_with('-') && !a.starts_with("--") {
            let body: Vec<char> = a[1..].chars().collect();
            if body.iter().all(char::is_ascii_digit) {
                flags.push(('n', Some(body.iter().collect())));
            } else {
                let mut j = 0;
                while j < body.len() {
                    let c = body[j];
                    if with_value.contains(&c) {
                        let v: String = body[j + 1..].iter().collect();
                        if v.is_empty() {
                            i += 1;
                            flags.push((c, args.get(i).cloned()));
                        } else {
                            flags.push((c, Some(v)));
                        }
                        break;
                    }
                    flags.push((c, None));
                    j += 1;
                }
            }
        } else if !only_rest && a.starts_with("--") {
            // long options are ignored, except a few common ones
            match a.as_str() {
                "--ignore-case" => flags.push(('i', None)),
                "--line-number" => flags.push(('n', None)),
                "--count" => flags.push(('c', None)),
                "--recursive" => flags.push(('r', None)),
                "--files-with-matches" => flags.push(('l', None)),
                _ => {}
            }
        } else {
            rest.push(a.as_str());
        }
        i += 1;
    }
    (flags, rest)
}

fn has(flags: &[(char, Option<String>)], c: char) -> bool {
    flags.iter().any(|(f, _)| *f == c)
}

fn value(flags: &[(char, Option<String>)], c: char) -> Option<String> {
    flags
        .iter()
        .rev()
        .find(|(f, _)| *f == c)
        .and_then(|(_, v)| v.clone())
}

fn read_text(f: &Folders, real: &Path, shown: &str) -> Result<String, String> {
    use std::io::Read;
    if !real.is_file() {
        return Err(format!("{shown}: not a file"));
    }
    let cap = f.caps.max_file_kb * 1024;
    let mut buf = Vec::new();
    std::fs::File::open(real)
        .and_then(|h| h.take(cap).read_to_end(&mut buf))
        .map_err(|e| format!("{shown}: {e}"))?;
    if buf.iter().take(8192).any(|b| *b == 0) {
        return Err(format!("{shown}: not text"));
    }
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if std::fs::metadata(real).map(|m| m.len()).unwrap_or(0) > cap {
        let _ = write!(
            text,
            "\n… ({shown} is longer than {} KB: the rest isn't read)",
            f.caps.max_file_kb
        );
    }
    Ok(text)
}

/// The paths given, resolved inside the folders; none: the folders themselves.
fn targets(f: &Folders, paths: &[&str]) -> Result<Vec<PathBuf>, String> {
    if paths.is_empty() {
        return Ok(f.list.iter().map(|(_, p)| p.clone()).collect());
    }
    paths
        .iter()
        .map(|p| f.resolve(p).map(|(real, _)| real))
        .collect()
}

fn ls(f: &Folders, args: &[String]) -> Result<String, String> {
    let (flags, paths) = split_args(args, &[]);
    let (all, long) = (has(&flags, 'a') || has(&flags, 'A'), has(&flags, 'l'));
    let many = paths.len() > 1 || (paths.is_empty() && f.list.len() > 1);
    let mut out = Vec::new();
    for real in targets(f, &paths)? {
        if real.is_file() {
            out.push(entry_line(f, &real, long, true));
            continue;
        }
        if many {
            out.push(format!("{}:", f.inside(&real)));
        }
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&real)
            .map_err(|e| format!("{}: {e}", f.inside(&real)))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| !secret_name(p) && !f.private(p))
            .filter(|p| {
                all || !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            })
            .collect();
        entries.sort();
        for p in entries.iter().take(MAX_ENTRIES) {
            out.push(entry_line(f, p, long, false));
        }
        if entries.len() > MAX_ENTRIES {
            out.push(format!("… ({} more)", entries.len() - MAX_ENTRIES));
        }
        if many {
            out.push(String::new());
        }
    }
    Ok(out.join("\n"))
}

fn entry_line(f: &Folders, p: &Path, long: bool, full: bool) -> String {
    let meta = std::fs::symlink_metadata(p).ok();
    let link = meta.as_ref().is_some_and(|m| m.file_type().is_symlink());
    let dir = !link && p.is_dir();
    let name = if full {
        f.inside(p)
    } else {
        p.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    let suffix = if dir {
        "/"
    } else if link {
        "@"
    } else {
        ""
    };
    if !long {
        return format!("{name}{suffix}");
    }
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let when = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| pycompat::datetime::local_strftime("%Y-%m-%d %H:%M", d.as_secs_f64()))
        .unwrap_or_default();
    let kind = if dir {
        'd'
    } else if link {
        'l'
    } else {
        '-'
    };
    format!("{kind} {size:>10} {when} {name}{suffix}")
}

fn cat(f: &Folders, args: &[String], input: Option<&str>) -> Result<String, String> {
    let (flags, paths) = split_args(args, &[]);
    let text = if paths.is_empty() {
        input.ok_or("cat: say which file")?.to_string()
    } else {
        let mut all = String::new();
        for p in &paths {
            let (real, _) = f.resolve(p)?;
            all.push_str(&read_text(f, &real, p)?);
        }
        all
    };
    if has(&flags, 'n') {
        return Ok(text
            .lines()
            .enumerate()
            .map(|(i, l)| format!("{:>6}\t{l}", i + 1))
            .collect::<Vec<_>>()
            .join("\n"));
    }
    Ok(text)
}

fn head_tail(
    f: &Folders,
    head: bool,
    args: &[String],
    input: Option<&str>,
) -> Result<String, String> {
    let (flags, paths) = split_args(args, &['n', 'c']);
    let n: usize = value(&flags, 'n')
        .map(|v| {
            v.trim_start_matches('+')
                .parse()
                .map_err(|_| format!("bad count {v}"))
        })
        .transpose()?
        .unwrap_or(10);
    let one = |text: &str| -> String {
        let lines: Vec<&str> = text.lines().collect();
        if head {
            lines[..n.min(lines.len())].join("\n")
        } else {
            lines[lines.len().saturating_sub(n)..].join("\n")
        }
    };
    if paths.is_empty() {
        return Ok(one(input.ok_or("say which file")?));
    }
    let mut out = Vec::new();
    for p in &paths {
        let (real, _) = f.resolve(p)?;
        let text = read_text(f, &real, p)?;
        if paths.len() > 1 {
            out.push(format!("==> {} <==", f.inside(&real)));
        }
        out.push(one(&text));
    }
    Ok(out.join("\n"))
}

fn wc(f: &Folders, args: &[String], input: Option<&str>) -> Result<String, String> {
    let (flags, paths) = split_args(args, &[]);
    let pick: Vec<char> = ['l', 'w', 'c', 'm']
        .into_iter()
        .filter(|c| has(&flags, *c))
        .collect();
    let count = |t: &str, name: &str| {
        let all = [
            ('l', t.lines().count()),
            ('w', t.split_whitespace().count()),
            ('c', t.len()),
            ('m', t.chars().count()),
        ];
        let nums: Vec<String> = all
            .iter()
            .filter(|(c, _)| {
                if pick.is_empty() {
                    *c != 'm'
                } else {
                    pick.contains(c)
                }
            })
            .map(|(_, n)| n.to_string())
            .collect();
        format!("{} {name}", nums.join(" ")).trim_end().to_string()
    };
    if paths.is_empty() {
        return Ok(count(input.ok_or("wc: say which file")?, ""));
    }
    let mut out = Vec::new();
    for p in &paths {
        let (real, _) = f.resolve(p)?;
        out.push(count(&read_text(f, &real, p)?, &f.inside(&real)));
    }
    Ok(out.join("\n"))
}

fn glob_regex(glob: &str, case: bool) -> Result<regex::Regex, String> {
    let mut re = String::from("^");
    for c in glob.chars() {
        match c {
            '*' => re.push_str(".*"),
            '?' => re.push('.'),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
    }
    re.push('$');
    RegexBuilder::new(&re)
        .case_insensitive(!case)
        .build()
        .map_err(|e| format!("bad name pattern {glob}: {e}"))
}

/// Files under `root` (itself, when it's a file), inside the folders: no links followed, no secrets.
fn files_under(f: &Folders, root: &Path, mut each: impl FnMut(&Path) -> bool) {
    if root.is_file() {
        each(root);
        return;
    }
    for entry in f.walker(root).flatten() {
        let p = entry.path();
        if !entry.file_type().is_some_and(|t| t.is_file()) || secret_name(p) || f.private(p) {
            continue;
        }
        if !each(p) {
            return;
        }
    }
}

fn grep(f: &Folders, cmd: &str, args: &[String], input: Option<&str>) -> Result<String, String> {
    let (flags, rest) = split_args(args, &['e', 'm', 'A', 'B', 'C']);
    let (pattern, paths) = match value(&flags, 'e') {
        Some(p) => (p, rest),
        None => {
            let (p, more) = rest.split_first().ok_or("grep: say what to look for")?;
            (p.to_string(), more.to_vec())
        }
    };
    let fixed = has(&flags, 'F') || cmd == "fgrep";
    let mut re = if fixed {
        regex::escape(&pattern)
    } else {
        pattern.clone()
    };
    if has(&flags, 'w') {
        re = format!(r"\b(?:{re})\b");
    }
    let ignore_case = has(&flags, 'i') || (cmd == "rg" && !pattern.chars().any(char::is_uppercase));
    let matcher = RegexBuilder::new(&re)
        .case_insensitive(ignore_case)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| format!("grep: bad pattern: {e}"))?;
    let invert = has(&flags, 'v');
    let numbers = has(&flags, 'n') || cmd == "rg";
    let (count, list) = (has(&flags, 'c'), has(&flags, 'l'));
    let max: Option<usize> = value(&flags, 'm').and_then(|v| v.parse().ok());
    let mut out = Vec::new();
    let mut one = |text: &str, name: Option<&str>| {
        let mut n = 0usize;
        for (i, l) in text.lines().enumerate() {
            if matcher.is_match(l) == invert {
                continue;
            }
            n += 1;
            if list {
                break;
            }
            if !count {
                let mut line = String::new();
                if let Some(name) = name {
                    let _ = write!(line, "{name}:");
                }
                if numbers {
                    let _ = write!(line, "{}:", i + 1);
                }
                line.push_str(&crate::retry::short(l, 1000));
                out.push(line);
            }
            if max.is_some_and(|m| n >= m) || out.len() >= MAX_ENTRIES {
                break;
            }
        }
        if list && n > 0 {
            out.push(name.unwrap_or("(input)").to_string());
        } else if count {
            out.push(match name {
                Some(name) => format!("{name}:{n}"),
                None => n.to_string(),
            });
        }
        out.len() < MAX_ENTRIES
    };
    if paths.is_empty() && input.is_some() && !has(&flags, 'r') && !has(&flags, 'R') {
        one(input.unwrap_or_default(), None);
    } else {
        let recursive = has(&flags, 'r') || has(&flags, 'R') || cmd == "rg";
        let roots = targets(f, &paths)?;
        let named = recursive || roots.len() > 1;
        'roots: for root in roots {
            if root.is_dir() && !recursive {
                return Err(format!("grep: {} is a folder (use -r)", f.inside(&root)));
            }
            let mut stop = false;
            files_under(f, &root, |p| {
                let Ok(text) = read_text(f, p, &f.inside(p)) else {
                    return true;
                };
                let name = f.inside(p);
                if !one(&text, named.then_some(name.as_str())) {
                    stop = true;
                    return false;
                }
                true
            });
            if stop {
                out.push(format!(
                    "… (stopped at {MAX_ENTRIES} lines: narrow the search)"
                ));
                break 'roots;
            }
        }
    }
    Ok(out.join("\n"))
}

fn find(f: &Folders, args: &[String]) -> Result<String, String> {
    let mut roots = Vec::new();
    let mut i = 0;
    while i < args.len() && !args[i].starts_with('-') {
        roots.push(args[i].as_str());
        i += 1;
    }
    let (mut name, mut kind, mut depth) = (None, None, None);
    while i < args.len() {
        let next = args.get(i + 1).cloned();
        match args[i].as_str() {
            "-name" => {
                name = Some(glob_regex(
                    &next.ok_or("find: -name needs a pattern")?,
                    true,
                )?)
            }
            "-iname" => {
                name = Some(glob_regex(
                    &next.ok_or("find: -iname needs a pattern")?,
                    false,
                )?)
            }
            "-type" => kind = Some(next.ok_or("find: -type needs f or d")?),
            "-maxdepth" => {
                depth = Some(
                    next.ok_or("find: -maxdepth needs a number")?
                        .parse::<usize>()
                        .map_err(|_| "find: -maxdepth needs a number")?,
                )
            }
            other => {
                return Err(format!(
                    "find: {other} isn't supported (-name, -iname, -type, -maxdepth are)"
                ));
            }
        }
        i += 2;
    }
    let mut out = Vec::new();
    for root in targets(f, &roots)? {
        let walk = ignore::WalkBuilder::new(&root)
            .standard_filters(false)
            .follow_links(false)
            .max_depth(depth)
            .build();
        for entry in walk.flatten() {
            let p = entry.path();
            if secret_name(p) || f.private(p) {
                continue;
            }
            let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
            match kind.as_deref() {
                Some("f") if is_dir => continue,
                Some("d") if !is_dir => continue,
                _ => {}
            }
            if let Some(re) = &name
                && !re.is_match(
                    &p.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                )
            {
                continue;
            }
            out.push(format!("{}{}", f.inside(p), if is_dir { "/" } else { "" }));
            if out.len() >= MAX_ENTRIES {
                out.push(format!(
                    "… (stopped at {MAX_ENTRIES}: narrow it with -name or a subfolder)"
                ));
                return Ok(out.join("\n"));
            }
        }
    }
    Ok(out.join("\n"))
}

fn stat(f: &Folders, args: &[String]) -> Result<String, String> {
    let (_, paths) = split_args(args, &[]);
    if paths.is_empty() {
        return Err("stat: say which file".into());
    }
    let mut out = Vec::new();
    for p in &paths {
        let (real, _) = f.resolve(p)?;
        out.push(entry_line(f, &real, true, true));
    }
    Ok(out.join("\n"))
}

fn sort(args: &[String], input: Option<&str>) -> Result<String, String> {
    let (flags, rest) = split_args(args, &[]);
    if !rest.is_empty() {
        return Err("sort: only sorts what's piped in (cat file | sort)".into());
    }
    let mut lines: Vec<&str> = input.ok_or("sort: pipe something in")?.lines().collect();
    if has(&flags, 'n') {
        let num = |l: &str| {
            l.split_whitespace()
                .next()
                .and_then(|w| w.parse::<f64>().ok())
                .unwrap_or(0.0)
        };
        lines.sort_by(|a, b| num(a).total_cmp(&num(b)));
    } else if has(&flags, 'f') {
        lines.sort_by_key(|l| l.to_lowercase());
    } else {
        lines.sort();
    }
    if has(&flags, 'u') {
        lines.dedup();
    }
    if has(&flags, 'r') {
        lines.reverse();
    }
    Ok(lines.join("\n"))
}

fn uniq(args: &[String], input: Option<&str>) -> Result<String, String> {
    let (flags, rest) = split_args(args, &[]);
    if !rest.is_empty() {
        return Err("uniq: only reads what's piped in".into());
    }
    let mut out: Vec<(usize, &str)> = Vec::new();
    for l in input.ok_or("uniq: pipe something in")?.lines() {
        match out.last_mut() {
            Some((n, last)) if *last == l => *n += 1,
            _ => out.push((1, l)),
        }
    }
    Ok(out
        .into_iter()
        .map(|(n, l)| {
            if has(&flags, 'c') {
                format!("{n:>7} {l}")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{FileCaps, FolderSetting};

    fn tree() -> (PathBuf, Folders) {
        let base = std::env::temp_dir().join(format!(
            "fusion-ask-shell-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        let notes = base.join("notes");
        std::fs::create_dir_all(notes.join("sub")).unwrap();
        std::fs::create_dir_all(base.join("outside")).unwrap();
        std::fs::create_dir_all(base.join("home/ask")).unwrap();
        std::fs::write(
            notes.join("plan.md"),
            "# Plan\nThe launch is in Lahore.\nbudget: 3 lakh\n",
        )
        .unwrap();
        std::fs::write(
            notes.join("sub/more.txt"),
            "lahore again\nnothing\nlahore\n",
        )
        .unwrap();
        std::fs::write(notes.join(".env"), "KEY=lahore-secret\n").unwrap();
        std::fs::write(base.join("outside/x.txt"), "lahore outside\n").unwrap();
        std::fs::write(base.join("home/ask/db.txt"), "private\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("outside"), notes.join("escape")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("outside/x.txt"), notes.join("x-link.txt")).unwrap();
        let f = Folders::new(&[], &FileCaps::default(), &base.join("home"))
            .with_chat(&[notes.to_string_lossy().into()], None);
        let _ = FolderSetting::default;
        (base, f)
    }

    #[test]
    fn commands_and_pipes_inside_the_folder() {
        let (base, f) = tree();
        let ls = run(&f, "ls").unwrap();
        assert!(
            ls.contains("plan.md") && ls.contains("sub/") && !ls.contains(".env"),
            "{ls}"
        );
        assert_eq!(
            run(&f, "cat notes/plan.md | head -n 2").unwrap(),
            "# Plan\nThe launch is in Lahore."
        );
        assert_eq!(run(&f, "tail -1 plan.md").unwrap(), "budget: 3 lakh");
        let g = run(&f, "grep -rin lahore .").unwrap();
        assert!(
            g.contains("notes/plan.md:2:") && g.contains("notes/sub/more.txt:1:"),
            "{g}"
        );
        assert!(!g.contains("secret") && !g.contains("outside"), "{g}");
        assert_eq!(run(&f, "grep -c lahore sub/more.txt").unwrap(), "2");
        assert_eq!(
            run(&f, "cat sub/more.txt | sort | uniq -c | wc -l").unwrap(),
            "3"
        );
        let found = run(&f, "find . -name '*.txt' -type f").unwrap();
        assert!(
            found.contains("notes/sub/more.txt") && !found.contains("x.txt\n"),
            "{found}"
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn nothing_outside_can_be_reached() {
        let (base, f) = tree();
        let outside = base.join("outside/x.txt").to_string_lossy().to_string();
        for line in [
            format!("cat {outside}"),
            "cat ../outside/x.txt".to_string(),
            "cat notes/../../outside/x.txt".to_string(),
            "ls ..".to_string(),
            "ls /".to_string(),
            "cat /etc/passwd".to_string(),
            "grep -r lahore ../outside".to_string(),
            "find .. -name x.txt".to_string(),
            "head ~/.ssh/id_rsa".to_string(),
        ] {
            let e = run(&f, &line).unwrap_err();
            assert!(e.contains("isn't in the folders"), "{line}: {e}");
        }
        #[cfg(unix)]
        {
            assert!(
                run(&f, "cat escape/x.txt")
                    .unwrap_err()
                    .contains("isn't in the folders")
            );
            assert!(
                run(&f, "cat x-link.txt")
                    .unwrap_err()
                    .contains("isn't in the folders")
            );
            assert!(
                !run(&f, "grep -r outside .")
                    .unwrap()
                    .contains("lahore outside")
            );
        }
        let home = base.join("home/ask/db.txt").to_string_lossy().to_string();
        assert!(run(&f, &format!("cat {home}")).is_err());
        assert!(
            run(&f, "cat .env")
                .unwrap_err()
                .contains("keys or passwords")
        );
        for bad in [
            "ls; cat /etc/passwd",
            "cat plan.md > x",
            "echo $(id)",
            "cat `id`",
            "rm plan.md",
            "bash -c ls",
            "ls && id",
        ] {
            assert!(run(&f, bad).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn attachments_inside_the_home_are_readable_and_nothing_else_there() {
        let (base, f) = tree();
        let att = base.join("home/ask/chats/7/files");
        std::fs::create_dir_all(&att).unwrap();
        std::fs::write(att.join("brief.txt"), "the brief\n").unwrap();
        let f = f.with_chat(&[], Some(&att));
        assert_eq!(run(&f, "cat attachments/brief.txt").unwrap(), "the brief\n");
        assert!(run(&f, "cat attachments/../../../db.txt").is_err());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn quoting_and_refusals() {
        assert_eq!(
            parse(r#"grep "a b" 'c|d' e\ f"#).unwrap(),
            vec![vec!["grep", "a b", "c|d", "e f"]]
        );
        assert_eq!(parse("cat x | wc -l").unwrap().len(), 2);
        assert!(parse("cat x |").is_err());
        assert!(parse("\"$HOME\"").is_err());
    }
}
