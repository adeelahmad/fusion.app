//! SentencePiece's unigram word pieces, read from a model file (`vocabulary.spm`) and used as SentencePiece uses
//! them: the likeliest way to cut a text into pieces, letters no piece has spelt out as bytes. Only what the small
//! language models here need: no normalising beyond spaces, since their files ask for none.

use std::collections::HashMap;

use crate::{MlError, Result};

const SPACE: char = '\u{2581}';

/// What kind of piece it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Normal,
    Unknown,
    /// Stands for something that isn't text (`<s>`): never made from a text, never shown.
    Control,
    /// Matched whole before anything else.
    Whole,
    Byte(u8),
}

/// A vocabulary.
pub struct Pieces {
    pieces: Vec<(String, Kind)>,
    /// Normal pieces and their likelihoods (as logarithms).
    by_text: HashMap<String, (u32, f32)>,
    whole: Vec<(String, u32)>,
    bytes: [Option<u32>; 256],
    unknown: u32,
    longest: usize,
    /// What a letter no piece has costs.
    worst: f32,
}

fn odd() -> MlError {
    MlError("the word pieces' file can't be read".into())
}

/// The next field of a protobuf message: its number, and its bytes, or its value when it's a number.
fn field<'a>(b: &mut &'a [u8]) -> Result<Option<(u64, &'a [u8], u64)>> {
    fn number(b: &mut &[u8]) -> Result<u64> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let (first, rest) = b.split_first().ok_or_else(odd)?;
            *b = rest;
            n |= u64::from(first & 127) << shift;
            if *first < 128 {
                return Ok(n);
            }
        }
        Err(odd())
    }
    // (the file is followed by zeros up to the next part of its bundle)
    if b.first().is_none_or(|f| *f == 0) {
        return Ok(None);
    }
    let tag = number(b)?;
    let long = match tag & 7 {
        0 => return Ok(Some((tag >> 3, &[], number(b)?))),
        1 => 8,
        2 => usize::try_from(number(b)?).map_err(|_| odd())?,
        5 => 4,
        _ => return Err(odd()),
    };
    let (v, rest) = b.split_at_checked(long).ok_or_else(odd)?;
    *b = rest;
    Ok(Some((tag >> 3, v, 0)))
}

impl Pieces {
    pub fn read(mut file: &[u8]) -> Result<Pieces> {
        let mut out = Pieces {
            pieces: Vec::new(),
            by_text: HashMap::new(),
            whole: Vec::new(),
            bytes: [None; 256],
            unknown: 0,
            longest: 0,
            worst: 0.0,
        };
        while let Some((n, mut piece, _)) = field(&mut file)? {
            if n != 1 {
                continue;
            }
            let (mut text, mut score, mut kind) = (String::new(), 0f32, 1);
            while let Some((n, v, number)) = field(&mut piece)? {
                match (n, v) {
                    (1, v) => text = String::from_utf8_lossy(v).into_owned(),
                    (2, [a, b, c, d]) => score = f32::from_le_bytes([*a, *b, *c, *d]),
                    (3, _) => kind = number,
                    _ => {}
                }
            }
            let id = u32::try_from(out.pieces.len()).map_err(|_| odd())?;
            let kind = match kind {
                2 => {
                    out.unknown = id;
                    Kind::Unknown
                }
                4 => {
                    out.whole.push((text.clone(), id));
                    Kind::Whole
                }
                6 => {
                    let hex = text.trim_start_matches("<0x").trim_end_matches('>');
                    let b = u8::from_str_radix(hex, 16).map_err(|_| odd())?;
                    out.bytes[usize::from(b)] = Some(id);
                    Kind::Byte(b)
                }
                1 => {
                    out.longest = out.longest.max(text.len());
                    out.worst = out.worst.min(score);
                    out.by_text.insert(text.clone(), (id, score));
                    Kind::Normal
                }
                _ => Kind::Control,
            };
            out.pieces.push((text, kind));
        }
        if out.by_text.is_empty() {
            return Err(odd());
        }
        out.whole.sort_by_key(|(t, _)| std::cmp::Reverse(t.len()));
        // (SentencePiece's own penalty)
        out.worst -= 10.0;
        Ok(out)
    }

    /// How many pieces there are.
    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The text cut into pieces, by number. Runs of spaces count as one, and those at the ends as none.
    pub fn encode(&self, text: &str) -> Vec<u32> {
        let mut s = String::with_capacity(text.len() + 8);
        for word in text.split(' ').filter(|w| !w.is_empty()) {
            s.push(SPACE);
            s.push_str(word);
        }
        let mut out = Vec::new();
        let mut rest = s.as_str();
        while !rest.is_empty() {
            // up to the next piece that is matched whole
            let next = self
                .whole
                .iter()
                .filter_map(|(t, id)| rest.find(t.as_str()).map(|at| (at, t.len(), *id)))
                .min_by_key(|(at, long, _)| (*at, std::cmp::Reverse(*long)));
            let (at, long, id) = match next {
                Some((at, long, id)) => (at, long, Some(id)),
                None => (rest.len(), 0, None),
            };
            self.likeliest(&rest[..at], &mut out);
            out.extend(id);
            rest = &rest[at + long..];
        }
        out
    }

    /// The likeliest way to cut `s` up (Viterbi over its letters).
    fn likeliest(&self, s: &str, out: &mut Vec<u32>) {
        if s.is_empty() {
            return;
        }
        // the best score of the text up to each place, where its last piece starts and which it is
        let mut best: Vec<Option<(f32, usize, Option<u32>)>> = vec![None; s.len() + 1];
        best[0] = Some((0.0, 0, None));
        for (from, letter) in s.char_indices() {
            let Some((so_far, _, _)) = best[from] else {
                continue;
            };
            let mut offer = |to: usize, score: f32, id: Option<u32>| {
                if best[to].is_none_or(|b| score > b.0) {
                    best[to] = Some((score, from, id));
                }
            };
            let one = from + letter.len_utf8();
            let mut to = from;
            for c in s[from..].chars() {
                to += c.len_utf8();
                if to - from > self.longest {
                    break;
                }
                if let Some((id, score)) = self.by_text.get(&s[from..to]) {
                    offer(to, so_far + score, Some(*id));
                }
            }
            if !self.by_text.contains_key(&s[from..one]) {
                offer(one, so_far + self.worst, None);
            }
        }
        let mut cuts = Vec::new();
        let mut at = s.len();
        while at > 0 {
            let Some((_, from, id)) = best[at] else { break };
            cuts.push((from, at, id));
            at = from;
        }
        for (from, to, id) in cuts.into_iter().rev() {
            match id {
                Some(id) => out.push(id),
                None => out.extend(
                    s[from..to]
                        .bytes()
                        .map(|b| self.bytes[usize::from(b)].unwrap_or(self.unknown)),
                ),
            }
        }
    }

    /// The pieces as text again.
    pub fn decode(&self, ids: &[u32]) -> String {
        let mut b: Vec<u8> = Vec::new();
        for id in ids {
            match self.pieces.get(*id as usize) {
                Some((_, Kind::Byte(v))) => b.push(*v),
                Some((t, Kind::Normal | Kind::Whole)) => b.extend(t.as_bytes()),
                _ => {}
            }
        }
        let s = String::from_utf8_lossy(&b).replace(SPACE, " ");
        s.strip_prefix(' ').map(str::to_string).unwrap_or(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(pieces: &[(&str, f32, u8)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (t, s, k) in pieces {
            let mut p = vec![0x0a, t.len() as u8];
            p.extend(t.as_bytes());
            p.push(0x15);
            p.extend(s.to_le_bytes());
            p.extend([0x18, *k]);
            out.extend([0x0a, p.len() as u8]);
            out.extend(p);
        }
        out.extend([0, 0, 0]);
        out
    }

    #[test]
    fn the_likeliest_pieces_whole_ones_and_bytes() {
        let p = Pieces::read(&file(&[
            ("<s>", 0.0, 3),
            ("<unk>", 0.0, 2),
            ("▁", -3.0, 1),
            ("▁the", -1.0, 1),
            ("▁there", -4.0, 1),
            ("re", -2.0, 1),
            ("▁<ctrl1>", 0.0, 4),
            ("<0xC3>", 0.0, 6),
            ("<0xA9>", 0.0, 6),
            ("\n", 0.0, 1),
        ]))
        .unwrap();
        assert_eq!(p.encode("there"), [3, 5]);
        assert_eq!(p.encode(" the   there\n <ctrl1>"), [3, 3, 5, 9, 6]);
        assert_eq!(p.encode("é"), [2, 7, 8]);
        assert_eq!(p.decode(&[0, 3, 2, 7, 8, 9]), "the é\n");
        assert!(Pieces::read(b"nothing").is_err());
    }
}
