//! The day a picture's name says it was taken: `IMG-20240712-WA0003.jpg`, `PXL_20230105_101112345.jpg`,
//! `Screenshot 2024-05-06 at 12.13.14.png`. Messengers take the date out of the picture itself, so its name is often
//! all that's left of it.

/// A local moment as digits, `20240712153000`: it sorts by time and needs no time zone.
pub type Wall = i64;

/// The day (`20240712`) of a moment.
pub fn day(w: Wall) -> i64 {
    w / 1_000_000
}

fn days_in(y: i64, m: i64) -> i64 {
    match m {
        4 | 6 | 9 | 11 => 30,
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        _ => 31,
    }
}

/// A moment from its parts, when there was such a day.
fn wall(d: &[i64; 6]) -> Option<Wall> {
    let [y, mo, da, h, mi, s] = *d;
    let there = (1980..=2100).contains(&y)
        && (1..=12).contains(&mo)
        && (1..=days_in(y, mo)).contains(&da)
        && (0..24).contains(&h)
        && (0..60).contains(&mi)
        && (0..60).contains(&s);
    there.then(|| ((((y * 100 + mo) * 100 + da) * 100 + h) * 100 + mi) * 100 + s)
}

/// The moment a file's name says, if it says one.
pub fn in_name(name: &str) -> Option<Wall> {
    // (the runs of digits, and what stands before each)
    let mut runs: Vec<(String, String)> = Vec::new();
    let (mut gap, mut run) = (String::new(), String::new());
    for c in name.chars() {
        if c.is_ascii_digit() {
            run.push(c);
        } else {
            if !run.is_empty() {
                runs.push((std::mem::take(&mut gap), std::mem::take(&mut run)));
            }
            gap.push(c);
        }
    }
    if !run.is_empty() {
        runs.push((gap, run));
    }
    let num = |t: &str| t.parse::<i64>().ok();
    let near = |g: &str| {
        matches!(
            g.trim(),
            "-" | "_" | "." | "" | "at" | "T" | "_at_" | "-at-"
        )
    };
    for (i, (_, r)) in runs.iter().enumerate() {
        let next = |n: usize| runs.get(i + n);
        // 20240712, maybe with 153000 after it
        let (date, after) = if r.len() == 8 || r.len() == 14 {
            let Some(d) = parts(r) else { continue };
            (d, i + 1)
        } else if r.len() == 4
            && let (Some((g1, m)), Some((g2, d))) = (next(1), next(2))
            && (g1 == "-" || g1 == "_" || g1 == ".")
            && g1 == g2
            && m.len() == 2
            && d.len() == 2
        {
            let (Some(y), Some(m), Some(d)) = (num(r), num(m), num(d)) else {
                continue;
            };
            ([y, m, d, 12, 0, 0], i + 3)
        } else {
            continue;
        };
        if wall(&date).is_none() {
            continue;
        }
        let mut at = date;
        if r.len() == 14 {
            return wall(&at);
        }
        // (the time: 153000, 153000123 or 15.30.00)
        if let Some((g, t)) = runs.get(after)
            && near(g)
        {
            let clock = if t.len() == 6 || t.len() == 9 {
                [num(&t[..2]), num(&t[2..4]), num(&t[4..6])]
            } else if t.len() == 2 {
                let two = |n: usize| {
                    runs.get(after + n)
                        .filter(|(g, t)| t.len() == 2 && [".", "-", ":", "_"].contains(&g.as_str()))
                        .and_then(|(_, t)| num(t))
                };
                [num(t), two(1), two(2)]
            } else {
                [None; 3]
            };
            if let [Some(h), Some(m), Some(s)] = clock {
                at[3..].copy_from_slice(&[h, m, s]);
                // (12.13.14 PM: the hour of a twelve-hour clock)
                let end = name.to_ascii_lowercase();
                if end.contains("pm") && h < 12 {
                    at[3] += 12;
                } else if end.contains(" am") && h == 12 {
                    at[3] = 0;
                }
            }
        }
        return wall(&at).or_else(|| wall(&date));
    }
    None
}

/// `20240712` or `20240712153000` as its parts; noon when it has no time.
fn parts(r: &str) -> Option<[i64; 6]> {
    let n = |a: usize, b: usize| r.get(a..b).and_then(|t| t.parse::<i64>().ok());
    let mut d = [n(0, 4)?, n(4, 6)?, n(6, 8)?, 12, 0, 0];
    if r.len() == 14 {
        d[3..].copy_from_slice(&[n(8, 10)?, n(10, 12)?, n(12, 14)?]);
    }
    Some(d)
}

/// Whether a picture is of a screen, by the names computers and phones give those.
pub fn screenshot(name: &str) -> bool {
    let n = name.to_lowercase();
    [
        "screenshot",
        "screen shot",
        "screen_shot",
        "screencapture",
        "bildschirmfoto",
        "capture d’écran",
        "capture d'écran",
        "captura de pantalla",
        "captura de tela",
    ]
    .iter()
    .any(|w| n.starts_with(w))
}
