//! What the bar above the keys offers from what was just typed, worked out here without the computer or any AI: a sum's
//! answer, a number in words, a phone number in groups, the end of an email address, a measure in another unit, a date
//! in words, an emoji for a word.

/// Something to put at the end of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub text: String,
    /// The end of the text before the cursor that it takes the place of ("": it's added).
    pub over: String,
}

fn offer(text: impl Into<String>, over: &str) -> Offer {
    Offer {
        text: text.into(),
        over: over.into(),
    }
}

/// What fits the end of `before`, best first; empty most of the time. `day_first`: 5/4 is 5 April, not May 4.
pub fn offers(before: &str, day_first: bool) -> Vec<Offer> {
    let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
    let last = line
        .rfind(char::is_whitespace)
        .map_or(line, |i| line[i..].trim_start());
    let word = last.trim_start_matches(['(', '"', '“', '\'']);
    for found in [
        email(word),
        phone(word),
        date(word, day_first),
        measure(line),
        sum(line),
        number(word),
    ] {
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

// ---------------------------------------------------------------------------------------------------- email

const MAIL: [&str; 6] = [
    "gmail.com",
    "outlook.com",
    "icloud.com",
    "yahoo.com",
    "hotmail.com",
    "proton.me",
];

fn email(word: &str) -> Vec<Offer> {
    let Some((name, end)) = word.split_once('@') else {
        return Vec::new();
    };
    let plain = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c))
    };
    // (a handle such as @sana has no name before it)
    if name.is_empty() || !plain(name) || !plain(end) {
        return Vec::new();
    }
    let low = end.to_ascii_lowercase();
    MAIL.iter()
        .filter(|m| m.starts_with(&low) && **m != low)
        .take(3)
        .map(|m| offer(*m, end))
        .collect()
}

// ---------------------------------------------------------------------------------------------------- numbers

/// Digits in groups of three: 1000000 as 1,000,000.
fn grouped(digits: &str) -> String {
    let n = digits.len();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (n - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
const SCALES: [(u64, &str); 4] = [
    (1_000_000_000_000, "trillion"),
    (1_000_000_000, "billion"),
    (1_000_000, "million"),
    (1_000, "thousand"),
];

fn small(n: u64) -> String {
    let at = |n: u64| usize::try_from(n).unwrap_or(0);
    match n {
        0..20 => ONES[at(n)].into(),
        20..100 if n.is_multiple_of(10) => TENS[at(n / 10)].into(),
        20..100 => format!("{}-{}", TENS[at(n / 10)], ONES[at(n % 10)]),
        _ if n.is_multiple_of(100) => format!("{} hundred", ONES[at(n / 100)]),
        _ => format!("{} hundred and {}", ONES[at(n / 100)], small(n % 100)),
    }
}

/// A number in words, below a thousand trillion.
fn in_words(n: u64) -> String {
    let mut rest = n;
    let mut out = Vec::new();
    for (size, name) in SCALES {
        if rest >= size {
            out.push(format!("{} {name}", small(rest / size)));
            rest %= size;
        }
    }
    if rest > 0 || out.is_empty() {
        let and = if !out.is_empty() && rest < 100 {
            "and "
        } else {
            ""
        };
        out.push(format!("{and}{}", small(rest)));
    }
    out.join(" ")
}

fn number(word: &str) -> Vec<Offer> {
    let digits: String = word.chars().filter(|c| *c != ',').collect();
    let whole = !digits.is_empty()
        && digits.len() <= 15
        && !digits.starts_with('0')
        && digits.bytes().all(|b| b.is_ascii_digit());
    // (its commas only where they belong)
    if !whole || (word.contains(',') && grouped(&digits) != word) {
        return Vec::new();
    }
    let Ok(n) = digits.parse::<u64>() else {
        return Vec::new();
    };
    // a year, a room, a PIN: nothing to say about it
    if n < 1000 || (1900..2100).contains(&n) && !word.contains(',') {
        return Vec::new();
    }
    let mut out = Vec::new();
    let words = in_words(n);
    if words.len() <= 32 {
        out.push(offer(words, word));
    }
    for (size, letter) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        if n >= size && (n * 10).is_multiple_of(size) {
            let short = if n.is_multiple_of(size) {
                format!("{}{letter}", n / size)
            } else {
                format!("{}.{}{letter}", n / size, n * 10 / size % 10)
            };
            out.push(offer(short, word));
            break;
        }
    }
    if !word.contains(',') {
        out.push(offer(grouped(&digits), word));
    }
    out
}

/// A number as short as it stays right: at most `places` after the point, no zeros at its end.
fn short(x: f64, places: usize) -> String {
    // (40C is 313.15 K, which the computer holds as a hair less: it still rounds up)
    let s = format!("{:.places$}", x + x.signum() * 1e-9);
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        &s
    };
    if s == "-0" { "0".into() } else { s.into() }
}

// ---------------------------------------------------------------------------------------------------- phone numbers

/// How a country writes its numbers after the code; others go in threes.
const PHONES: [(&str, &[usize]); 12] = [
    ("1", &[3, 3, 4]),
    ("33", &[1, 2, 2, 2, 2]),
    ("44", &[4, 6]),
    ("48", &[3, 3, 3]),
    ("61", &[3, 3, 3]),
    ("64", &[2, 3, 4]),
    ("65", &[4, 4]),
    ("91", &[5, 5]),
    ("92", &[3, 7]),
    ("880", &[4, 6]),
    ("966", &[2, 3, 4]),
    ("971", &[2, 3, 4]),
];

fn split(digits: &str, sizes: &[usize]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = digits;
    for n in sizes {
        let (a, b) = rest.split_at((*n).min(rest.len()));
        out.push(a.to_string());
        rest = b;
    }
    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    out
}

fn phone(word: &str) -> Vec<Offer> {
    let all = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let parts = if let Some(d) = word.strip_prefix('+').filter(|d| all(d)) {
        if !(9..=15).contains(&d.len()) {
            return Vec::new();
        }
        let known = PHONES
            .iter()
            .find(|(c, g)| d.starts_with(c) && d.len() == c.len() + g.iter().sum::<usize>());
        match known {
            Some((c, g)) => {
                let mut p = vec![format!("+{c}")];
                p.extend(split(&d[c.len()..], g));
                p
            }
            None => {
                let mut p = vec![format!("+{}", &d[..2])];
                p.extend(split(&d[2..], &[3, 3]));
                p
            }
        }
    } else if word.starts_with('0') && all(word) && matches!(word.len(), 10 | 11) {
        split(
            word,
            if word.len() == 10 {
                &[4, 3, 3]
            } else {
                &[4, 7]
            },
        )
    } else {
        return Vec::new();
    };
    vec![offer(parts.join(" "), word), offer(parts.join("-"), word)]
}

// ---------------------------------------------------------------------------------------------------- dates

const MONTHS: [(&str, u32); 12] = [
    ("January", 31),
    ("February", 29),
    ("March", 31),
    ("April", 30),
    ("May", 31),
    ("June", 30),
    ("July", 31),
    ("August", 31),
    ("September", 30),
    ("October", 31),
    ("November", 30),
    ("December", 31),
];

fn date(word: &str, day_first: bool) -> Vec<Offer> {
    // (what's open all the time)
    if word == "24/7" {
        return Vec::new();
    }
    let mark = match word.find(['/', '.', '-']) {
        Some(i) => word.as_bytes()[i] as char,
        None => return Vec::new(),
    };
    let parts: Vec<&str> = word.split(mark).collect();
    let digits = |p: &&str| (1..=4).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
    if !parts.iter().all(digits) {
        return Vec::new();
    }
    let n = |i: usize| parts[i].parse::<u32>().unwrap_or(0);
    let two = |i: usize| parts[i].len() == 2;
    let (a, b, year) = match parts.len() {
        // 5.5 is a number, 05.05 a date; 5-5 is a range
        2 if mark == '/' && parts.iter().all(|p| p.len() <= 2)
            || mark == '.' && two(0) && two(1) =>
        {
            (n(0), n(1), None)
        }
        // 2026-05-04 has one meaning
        3 if parts[0].len() == 4 && parts[1].len() <= 2 && parts[2].len() <= 2 => {
            return written(n(2), n(1), Some(n(0)), word, day_first);
        }
        3 if parts[0].len() <= 2 && parts[1].len() <= 2 && matches!(parts[2].len(), 2 | 4) => {
            let y = n(2);
            (n(0), n(1), Some(if two(2) { 2000 + y } else { y }))
        }
        _ => return Vec::new(),
    };
    let (day, month) = if day_first { (a, b) } else { (b, a) };
    // the other way round when that's the only way it's a date
    let (day, month) = if month > 12 {
        (month, day)
    } else {
        (day, month)
    };
    written(day, month, year, word, day_first)
}

fn written(day: u32, month: u32, year: Option<u32>, word: &str, day_first: bool) -> Vec<Offer> {
    let Some((name, days)) = month
        .checked_sub(1)
        .and_then(|m| MONTHS.get(usize::try_from(m).ok()?))
    else {
        return Vec::new();
    };
    if !(1..=*days).contains(&day) {
        return Vec::new();
    }
    let y = |with: &str| year.map_or(String::new(), |y| format!("{with}{y}"));
    let one = format!("{day} {name}{}", y(" "));
    let other = format!("{name} {day}{}", y(", "));
    let digits = if day_first {
        format!("{day}/{month}{}", y("/"))
    } else {
        format!("{month}/{day}{}", y("/"))
    };
    let mut out = if day_first {
        vec![one, other]
    } else {
        vec![other, one]
    };
    out.push(digits);
    out.retain(|t| t != word);
    out.into_iter().map(|t| offer(t, word)).collect()
}

// ---------------------------------------------------------------------------------------------------- measures

type Turn = (&'static str, fn(f64) -> f64, usize);

/// What a unit is in others: `(name, how, places)`.
fn turns(unit: &str) -> &'static [Turn] {
    const C: &[Turn] = &[("°F", |x| x * 1.8 + 32.0, 1), (" K", |x| x + 273.15, 1)];
    const F: &[Turn] = &[
        ("°C", |x| (x - 32.0) / 1.8, 1),
        (" K", |x| (x - 32.0) / 1.8 + 273.15, 1),
    ];
    const MPH: &[Turn] = &[
        (" km/h", |x| x * 1.609_344, 2),
        (" m/s", |x| x * 0.447_04, 3),
    ];
    const KMH: &[Turn] = &[(" mph", |x| x / 1.609_344, 2), (" m/s", |x| x / 3.6, 2)];
    match unit {
        "C" | "°C" | "°c" => C,
        "F" | "°F" | "°f" => F,
        "mph" => MPH,
        "km/h" | "kmh" | "kph" => KMH,
        "km" => &[(" miles", |x| x / 1.609_344, 2)],
        "mi" | "mile" | "miles" => &[(" km", |x| x * 1.609_344, 2)],
        "kg" => &[(" lb", |x| x / 0.453_592_37, 1)],
        "lb" | "lbs" => &[(" kg", |x| x * 0.453_592_37, 1)],
        "cm" => &[(" inches", |x| x / 2.54, 1)],
        "ft" => &[(" m", |x| x * 0.3048, 2)],
        "oz" => &[(" g", |x| x * 28.349_523_125, 0)],
        _ => &[],
    }
}

fn measure(line: &str) -> Vec<Offer> {
    let digit = |c: char| c.is_ascii_digit();
    let Some(end) = line.rfind(digit).map(|i| i + 1) else {
        return Vec::new();
    };
    let start = line[..end]
        .rfind(|c: char| !digit(c) && c != '.' && c != ',')
        .map_or(0, |i| {
            i + line[i..].chars().next().map_or(1, char::len_utf8)
        });
    // a minus counts only on its own ("5-10C" is a range)
    let minus = line[..start].ends_with('-')
        && line[..start - 1]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
    let start = if minus { start - 1 } else { start };
    // letters stuck to its front: a name, such as A4C
    if line[..start]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric())
    {
        return Vec::new();
    }
    let unit = line[end..].strip_prefix(' ').unwrap_or(&line[end..]);
    let Ok(x) = line[start..end].replace(',', "").parse::<f64>() else {
        return Vec::new();
    };
    turns(unit)
        .iter()
        .map(|(name, how, places)| {
            offer(format!("{}{name}", short(how(x), *places)), &line[start..])
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------- sums

struct Sum<'a> {
    rest: std::iter::Peekable<std::str::Chars<'a>>,
    deep: usize,
}

impl Sum<'_> {
    fn eat(&mut self, any: &[char]) -> Option<char> {
        while self.rest.next_if(|c| *c == ' ').is_some() {}
        self.rest.next_if(|c| any.contains(c))
    }

    fn all(&mut self) -> Option<f64> {
        let mut x = self.product()?;
        while let Some(op) = self.eat(&['+', '-', '−']) {
            let y = self.product()?;
            x = if op == '+' { x + y } else { x - y };
        }
        Some(x)
    }

    fn product(&mut self) -> Option<f64> {
        let mut x = self.signed()?;
        while let Some(op) = self.eat(&['*', '×', '/', '÷']) {
            let y = self.signed()?;
            x = if matches!(op, '*' | '×') {
                x * y
            } else {
                x / y
            };
        }
        Some(x)
    }

    fn signed(&mut self) -> Option<f64> {
        self.deep += 1;
        // (what's typed may be anything: no sum has fifty brackets inside each other)
        if self.deep > 50 {
            return None;
        }
        let x = if self.eat(&['-', '−']).is_some() {
            -self.signed()?
        } else {
            let base = self.one()?;
            if self.eat(&['^']).is_some() {
                base.powf(self.signed()?)
            } else {
                base
            }
        };
        self.deep -= 1;
        Some(x)
    }

    fn one(&mut self) -> Option<f64> {
        let mut x = if self.eat(&['(']).is_some() {
            let x = self.all()?;
            self.eat(&[')'])?;
            x
        } else {
            self.eat(&[]);
            let mut digits = String::new();
            while let Some(c) = self
                .rest
                .next_if(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
            {
                if c != ',' {
                    digits.push(c);
                }
            }
            digits.parse().ok()?
        };
        while self.eat(&['%']).is_some() {
            x /= 100.0;
        }
        Some(x)
    }
}

fn work_out(s: &str) -> Option<f64> {
    let mut sum = Sum {
        rest: s.chars().peekable(),
        deep: 0,
    };
    let x = sum.all()?;
    sum.eat(&[]);
    (sum.rest.next().is_none() && x.is_finite()).then_some(x)
}

fn sum(line: &str) -> Vec<Offer> {
    let part = |c: char| c.is_ascii_digit() || " .,+-−*×/÷^()%=".contains(c);
    let at = line
        .char_indices()
        .rev()
        .find(|(_, c)| !part(*c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    // letters stuck to its front: a name, such as B12+3
    let whole = if at > 0 && !line[at..].starts_with(' ') {
        line[at..].split_once(' ').map_or("", |(_, r)| r)
    } else {
        &line[at..]
    };
    // (a comma or full stop left over from the words before it)
    let whole = whole.trim_start_matches([' ', ',', '.', '=']);
    let asked = whole.trim_end().ends_with('=');
    let s = whole.trim_end().trim_end_matches('=').trim_end();
    if s.contains('=') || !s.ends_with(|c: char| c.is_ascii_digit() || matches!(c, ')' | '%')) {
        return Vec::new();
    }
    let inside = s.trim_start_matches(['-', '−']);
    let marks: Vec<char> = inside.chars().filter(|c| "+-−*×/÷^".contains(*c)).collect();
    // 2-3 may be a range, 24/7 a saying and 03-9123-4567 a phone: those are sums when "=" says so
    let sure = marks.iter().any(|c| "+*×÷^".contains(*c))
        || marks.contains(&'/') && (marks.len() > 1 || s.contains(' '))
        || s.contains(" - ");
    if marks.is_empty() || !(asked || sure) {
        return Vec::new();
    }
    let Some(x) = work_out(s) else {
        return Vec::new();
    };
    let answer = if x != 0.0 && (x.abs() < 1e-4 || x.abs() >= 1e15) {
        format!("{x:.4e}")
    } else if x.abs() < 1.0 {
        short(x, 5)
    } else {
        short(x, 4)
    };
    let spaced = whole.contains(' ');
    let equals = match (asked, spaced) {
        (true, true) => format!(" {answer}"),
        (true, false) => answer.clone(),
        (false, true) => format!(" = {answer}"),
        (false, false) => format!("={answer}"),
    };
    let equals = if asked && whole.ends_with(' ') {
        answer.clone()
    } else {
        equals
    };
    vec![offer(answer, whole), offer(equals, "")]
}

// ---------------------------------------------------------------------------------------------------- emoji

#[rustfmt::skip]
const EMOJI: &[(&str, [&str; 3])] = &[
    ("happy", ["😊", "😁", "🥳"]), ("glad", ["😊", "😄", "🙂"]), ("love", ["❤️", "😍", "🥰"]),
    ("sad", ["😢", "😔", "💔"]), ("sorry", ["🙏", "😔", "🥺"]), ("thanks", ["🙏", "😊", "❤️"]),
    ("thank", ["🙏", "😊", "❤️"]), ("shukriya", ["🙏", "😊", "❤️"]), ("please", ["🙏", "🥺", "😊"]),
    ("haha", ["😂", "🤣", "😆"]), ("hahaha", ["😂", "🤣", "😆"]), ("lol", ["😂", "🤣", "😆"]),
    ("funny", ["😂", "🤣", "😆"]), ("laugh", ["😂", "🤣", "😆"]), ("angry", ["😠", "😡", "🤬"]),
    ("tired", ["😴", "🥱", "😩"]), ("sleep", ["😴", "🛌", "🌙"]), ("sick", ["🤒", "🤢", "😷"]),
    ("birthday", ["🎂", "🎉", "🥳"]), ("party", ["🎉", "🥳", "🎊"]), ("congratulations", ["🎉", "👏", "🥳"]),
    ("congrats", ["🎉", "👏", "🥳"]), ("mubarak", ["🎉", "🌙", "🤲"]), ("eid", ["🌙", "🕌", "🤲"]),
    ("ramadan", ["🌙", "🕌", "🤲"]), ("dua", ["🤲", "🙏", "❤️"]), ("diwali", ["🪔", "✨", "🎆"]),
    ("vaisakhi", ["🌾", "🎉", "🥁"]), ("christmas", ["🎄", "🎅", "🎁"]), ("gift", ["🎁", "🎉", "😊"]),
    ("coffee", ["☕", "😋", "🥐"]), ("tea", ["🍵", "☕", "😋"]), ("chai", ["☕", "🍵", "😋"]),
    ("food", ["🍽️", "😋", "🍛"]), ("dinner", ["🍽️", "🍛", "😋"]), ("lunch", ["🥪", "🍽️", "😋"]),
    ("breakfast", ["🍳", "🥐", "☕"]), ("pizza", ["🍕", "😋", "🧀"]), ("biryani", ["🍛", "😋", "🔥"]),
    ("cake", ["🎂", "🍰", "😋"]), ("hungry", ["😋", "🍽️", "🤤"]), ("home", ["🏠", "🏡", "❤️"]),
    ("ghar", ["🏠", "🏡", "❤️"]), ("work", ["💼", "💻", "👔"]), ("school", ["🏫", "📚", "🎒"]),
    ("car", ["🚗", "🚙", "🛣️"]), ("drive", ["🚗", "🛣️", "🚙"]), ("train", ["🚆", "🚉", "🚄"]),
    ("flight", ["✈️", "🛫", "🧳"]), ("travel", ["✈️", "🧳", "🌍"]), ("holiday", ["🏖️", "✈️", "😎"]),
    ("beach", ["🏖️", "🌊", "☀️"]), ("sun", ["☀️", "😎", "🌞"]), ("sunny", ["☀️", "😎", "🌞"]),
    ("rain", ["🌧️", "☔", "🌦️"]), ("cold", ["🥶", "❄️", "🧣"]), ("hot", ["🥵", "🔥", "☀️"]),
    ("snow", ["❄️", "☃️", "🌨️"]), ("music", ["🎵", "🎶", "🎧"]), ("song", ["🎵", "🎤", "🎶"]),
    ("dance", ["💃", "🕺", "🎶"]), ("film", ["🎬", "🍿", "🎥"]), ("movie", ["🎬", "🍿", "🎥"]),
    ("book", ["📖", "📚", "🤓"]), ("football", ["⚽", "🏟️", "🥅"]), ("cricket", ["🏏", "🏆", "🇵🇰"]),
    ("win", ["🏆", "🎉", "💪"]), ("gym", ["💪", "🏋️", "🔥"]), ("run", ["🏃", "👟", "💨"]),
    ("dog", ["🐶", "🐕", "🐾"]), ("cat", ["🐱", "🐈", "🐾"]), ("baby", ["👶", "🍼", "🥰"]),
    ("family", ["👪", "❤️", "🏡"]), ("friend", ["🤝", "😊", "👯"]), ("money", ["💰", "💵", "🤑"]),
    ("time", ["⏰", "🕒", "⌛"]), ("late", ["⏰", "🏃", "😬"]), ("call", ["📞", "📱", "🤙"]),
    ("photo", ["📷", "📸", "🖼️"]), ("idea", ["💡", "🤔", "✨"]), ("think", ["🤔", "💭", "🧠"]),
    ("great", ["👍", "🎉", "😄"]), ("good", ["👍", "😊", "👌"]), ("yes", ["👍", "✅", "😊"]),
    ("no", ["❌", "🙅", "👎"]), ("ok", ["👌", "👍", "🙂"]), ("okay", ["👌", "👍", "🙂"]),
    ("done", ["✅", "🎉", "👌"]), ("wow", ["😮", "🤩", "😲"]), ("fire", ["🔥", "🚒", "😎"]),
    ("morning", ["🌅", "☀️", "☕"]), ("night", ["🌙", "😴", "✨"]), ("luck", ["🍀", "🤞", "🙏"]),
    ("hug", ["🤗", "🫂", "❤️"]), ("kiss", ["😘", "💋", "🥰"]), ("miss", ["🥺", "❤️", "😢"]),
    ("flowers", ["💐", "🌸", "🌹"]), ("shopping", ["🛍️", "🛒", "💳"]), ("doctor", ["👩‍⚕️", "🩺", "🏥"]),
];

/// Emoji for the last word, whether its space is there yet or not.
pub fn emoji(before: &str) -> &'static [&'static str] {
    let words = before.strip_suffix(' ').unwrap_or(before);
    let last = words
        .rsplit(|c: char| !c.is_alphabetic())
        .next()
        .unwrap_or_default()
        .to_lowercase();
    EMOJI
        .iter()
        .find(|(w, _)| *w == last)
        .map_or(&[], |(_, e)| e)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(before: &str) -> Vec<String> {
        offers(before, true).into_iter().map(|o| o.text).collect()
    }

    #[test]
    fn sums() {
        assert_eq!(of("1256/(54+3)^2"), ["0.38658", "=0.38658"]);
        assert_eq!(of("That's 12.5 * 4"), ["50", " = 50"]);
        assert_eq!(offers("That's 12.5 * 4", true)[0].over, "12.5 * 4");
        assert_eq!(of("45-20="), ["25", "25"]);
        assert_eq!(of("Total: 1,200 + 15%"), ["1200.15", " = 1200.15"]);
        assert_eq!(of("2^3^2"), ["512", "=512"]);
        assert_eq!(of("-3+5"), ["2", "=2"]);
        for not in [
            "24/7",
            "2-3",
            "03-9123-4567",
            "10",
            "(5)",
            "1+",
            "5/0*2",
            "a+b",
            "B12+3",
            "",
            "=",
            "1=1+2",
            "0/0+1",
            "9^9^9^9",
        ] {
            assert!(of(not).is_empty(), "{not}: {:?}", of(not));
        }
        let deep = "(".repeat(5000) + "1" + &")".repeat(5000) + "+1";
        assert!(of(&deep).is_empty());
    }

    #[test]
    fn numbers() {
        assert_eq!(of("1000000"), ["one million", "1M", "1,000,000"]);
        assert_eq!(
            of("I owe 2500"),
            ["two thousand five hundred", "2.5K", "2,500"]
        );
        assert_eq!(of("1,000,000"), ["one million", "1M"]);
        assert_eq!(in_words(1_000_005), "one million and five");
        assert_eq!(
            in_words(999_121),
            "nine hundred and ninety-nine thousand one hundred and twenty-one"
        );
        for not in ["2026", "999", "0123", "1,00,000", "12345678901234567890"] {
            assert!(of(not).is_empty(), "{not}");
        }
    }

    #[test]
    fn phones_and_email() {
        assert_eq!(of("+48720123456"), ["+48 720 123 456", "+48-720-123-456"]);
        assert_eq!(of("+61412345678")[0], "+61 412 345 678");
        assert_eq!(of("call 0412345678")[0], "0412 345 678");
        assert_eq!(of("+35312345678")[0], "+35 312 345 678");
        assert_eq!(of("+61 412").len(), 0);
        assert_eq!(
            of("Text me at roman@"),
            ["gmail.com", "outlook.com", "icloud.com"]
        );
        assert_eq!(offers("roman@ya", true), [offer("yahoo.com", "ya")]);
        assert!(of("@").is_empty() && of("roman@gmail.com").is_empty() && of("a@b@").is_empty());
    }

    #[test]
    fn measures() {
        assert_eq!(
            of("In Berlin, the temperature was 40C"),
            ["104°F", "313.2 K"]
        );
        assert_eq!(of("-40°F")[0], "-40°C");
        assert_eq!(of("He drove over 30mph"), ["48.28 km/h", "13.411 m/s"]);
        assert_eq!(offers("ran 10 km", true), [offer("6.21 miles", "10 km")]);
        assert_eq!(of("5-10C")[0], "50°F", "the end of a range");
        for not in ["A4C", "vitamin C", "40Cs", "10 m", "é5"] {
            assert!(of(not).is_empty(), "{not}");
        }
        assert_eq!(of("é 5C")[0], "41°F");
    }

    #[test]
    fn dates() {
        assert_eq!(of("Let's meet at 05.05"), ["5 May", "May 5", "5/5"]);
        assert_eq!(of("4/5"), ["4 May", "May 4"]);
        assert_eq!(offers("4/5", false)[0].text, "April 5");
        assert_eq!(
            of("5/25"),
            ["25 May", "May 25", "25/5"],
            "only one way round"
        );
        assert_eq!(of("2026-12-29")[0], "29 December 2026");
        assert_eq!(of("29/12/26")[0], "29 December 2026");
        for not in ["5.5", "31/4", "0/5", "13/13", "./."] {
            assert!(of(not).is_empty(), "{not}: {:?}", of(not));
        }
    }

    #[test]
    fn emoji_for_a_word() {
        assert_eq!(emoji("some happy "), ["😊", "😁", "🥳"]);
        assert_eq!(emoji("Chai"), ["☕", "🍵", "😋"]);
        assert!(emoji("some unhappy ").is_empty() && emoji("").is_empty());
    }
}
