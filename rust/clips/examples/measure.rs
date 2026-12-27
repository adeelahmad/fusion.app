//! How the clipboard history does at a size: invented clips, `measure <folder> <texts> <pictures> <KB each>`.

use std::path::Path;
use std::time::Instant;

use fusion_clips::{App, Ask, Clips, Kind, New, Settings};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn word(&mut self) -> String {
        // common words often, rare ones seldom, as in writing
        let r = self.below(1000) as f64 / 1000.0;
        let n = (40_000f64.powf(r) - 1.0) as u64;
        let mut w = String::new();
        let mut x = n * 7919 + 17;
        for _ in 0..(2 + n % 3) {
            w.push(char::from(b"bcdfghklmnprstvz"[(x % 16) as usize]));
            w.push(char::from(b"aeiou"[(x / 16 % 5) as usize]));
            x = x / 80 + n;
        }
        w
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n / 8 + 1)
            .flat_map(|_| self.next().to_le_bytes())
            .collect()
    }
}

fn mb(p: &Path) -> f64 {
    fn size(p: &Path) -> u64 {
        match std::fs::read_dir(p) {
            Ok(d) => d.flatten().map(|f| size(&f.path())).sum(),
            Err(_) => p.metadata().map_or(0, |m| m.len()),
        }
    }
    size(p) as f64 / 1e6
}

/// The median and the slowest of 30, in milliseconds.
fn time(mut f: impl FnMut(usize)) -> String {
    let mut t: Vec<f64> = (0..30)
        .map(|i| {
            let s = Instant::now();
            f(i);
            s.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    t.sort_by(f64::total_cmp);
    format!("{:.2} ms (slowest {:.2})", t[15], t[29])
}

fn main() -> Result<(), String> {
    let a: Vec<String> = std::env::args().collect();
    let n = |i: usize| {
        a.get(i)
            .and_then(|x| x.parse::<usize>().ok())
            .unwrap_or(1000)
    };
    let home = Path::new(a.get(1).ok_or("give a folder")?);
    let (texts, pictures, kb) = (n(2), n(3), n(4));
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    let mut r = Rng(42);
    let mut c = Clips::open(home)?;
    let app = |i: usize| App {
        id: format!("com.example.app{}", i % 40),
        name: format!("App {}", i % 40),
    };
    let every = (texts / pictures.max(1)).max(1);
    let s = Instant::now();
    if c.size()?.clips == 0 {
        for i in 0..texts {
            let words = 3 + r.below(120) as usize;
            let t = (0..words).map(|_| r.word()).collect::<Vec<_>>().join(" ");
            let mut new = New {
                kind: Kind::Text,
                content: t.as_bytes(),
                mime: "text/plain",
                app: app(i),
            };
            c.add(&new, i as i64)?;
            if i % every == 0 {
                let size = (kb * 500) + r.below(kb as u64 * 1000) as usize;
                let b = r.bytes(size);
                (new.kind, new.mime, new.content) = (Kind::Picture, "image/png", &b);
                c.add(&new, i as i64)?;
            }
        }
        println!("filled in {:.0} s", s.elapsed().as_secs_f64());
    }
    drop(c);
    let s = Instant::now();
    let mut c = Clips::open(home)?;
    println!("open: {:.1} ms", s.elapsed().as_secs_f64() * 1000.0);
    let size = c.size()?;
    println!("{} clips, {:.2} GB", size.clips, size.bytes as f64 / 1e9);
    println!(
        "database {:.0} MB, all {:.0} MB",
        mb(&home.join("clips/clips.db")),
        mb(home)
    );
    let list = |c: &Clips, q: &str, kind, app: &str, before| {
        c.list(&Ask {
            q,
            kind,
            app,
            before,
            limit: 50,
        })
        .map(|p| p.items.len())
    };
    println!(
        "newest 50: {}",
        time(|_| drop(list(&c, "", None, "", None)))
    );
    println!(
        "50 from the middle: {}",
        time(|i| drop(list(&c, "", None, "", Some((texts / 2 + i) as i64))))
    );
    println!(
        "newest 50 pictures: {}",
        time(|_| drop(list(&c, "", Some(Kind::Picture), "", None)))
    );
    println!(
        "newest 50 of one app: {}",
        time(|_| drop(list(&c, "", None, "com.example.app7", None)))
    );
    let words: Vec<String> = (0..30).map(|_| r.word()).collect();
    println!(
        "search, any word: {}",
        time(|i| drop(list(&c, &words[i], None, "", None)))
    );
    println!(
        "search, two letters: {}",
        time(|i| drop(list(&c, &words[i][..2], None, "", None)))
    );
    println!(
        "search, two words: {}",
        time(|i| drop(list(
            &c,
            &format!("{} {}", words[i], words[29 - i]),
            None,
            "",
            None
        )))
    );
    println!(
        "search, a word nothing has: {}",
        time(|_| drop(list(&c, "qqqqxx", None, "", None)))
    );
    println!(
        "search a common word among pictures: {}",
        time(|_| drop(list(&c, "ba", Some(Kind::Picture), "", None)))
    );
    println!(
        "copy a text: {}",
        time(|i| {
            let t = format!("just copied {i} {}", r.next());
            drop(c.add(
                &New {
                    kind: Kind::Text,
                    content: t.as_bytes(),
                    mime: "text/plain",
                    app: app(i),
                },
                i as i64,
            ));
        })
    );
    let b = r.bytes(kb * 1000);
    println!(
        "copy a picture: {}",
        time(|i| {
            let mut b = b.clone();
            b[i] ^= 0x55;
            drop(c.add(
                &New {
                    kind: Kind::Picture,
                    content: &b,
                    mime: "image/png",
                    app: app(i),
                },
                i as i64,
            ));
        })
    );
    println!(
        "delete one: {}",
        time(|_| {
            let id = c
                .list(&Ask {
                    limit: 1,
                    ..Ask::default()
                })
                .map(|p| p.items[0].id.clone());
            drop(id.and_then(|id| c.delete(&id)));
        })
    );
    // half of it goes, 200 clips at a time as the app does it: how long, and the longest a copy would wait
    let limit = Settings {
        gb: c.size()?.bytes as f64 / 2e9,
        ..Settings::default()
    };
    let (s, mut longest) = (Instant::now(), 0.0f64);
    loop {
        let one = Instant::now();
        let more = c.prune(&limit, 0, 200)?;
        longest = longest.max(one.elapsed().as_secs_f64());
        if !more {
            break;
        }
    }
    println!(
        "delete the oldest half: {:.0} s (longest wait {:.2} s), all {:.0} MB after",
        s.elapsed().as_secs_f64(),
        longest,
        mb(home)
    );
    Ok(())
}
