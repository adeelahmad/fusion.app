//! The sound of a screen recording (ADR-157): the phone's own and the microphone's, made into one, a little later than
//! they come. iOS leaves protected video black in a recording but gives its sound: while the whole screen is black the
//! phone's own sound is left out too, so none of a protected film is kept.

use std::collections::VecDeque;

/// Frames a second, of what comes out.
pub const RATE: f64 = 48_000.0;
/// How much later it comes out, in seconds: a black screen is black for [`SURE`] before it's taken for one, and what
/// came before that is hushed too.
const LATER: f64 = 2.5;
const SURE: f64 = 1.5;
/// Two buffers this near are one after the other, whatever their clocks say.
const NEAR: f64 = 0.03;
/// With less of the screen than this lit, it's black.
const LIT: f32 = 0.005;

/// How a buffer's samples lie, as Core Audio says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pcm {
    pub rate: f64,
    pub channels: usize,
    pub bits: u32,
    pub float: bool,
    pub big_endian: bool,
    /// Each channel after the other, not frame by frame.
    pub apart: bool,
}

impl Pcm {
    /// One channel of samples from -1 to 1. None: a kind that isn't known.
    pub fn read(&self, bytes: &[u8]) -> Option<Vec<f32>> {
        let wide = (self.bits / 8) as usize;
        let one: fn(&[u8], bool) -> f32 = match (self.float, self.bits) {
            (false, 16) => |b, big| {
                let b = [b[0], b[1]];
                f32::from(if big {
                    i16::from_be_bytes(b)
                } else {
                    i16::from_le_bytes(b)
                }) / 32_768.0
            },
            (true, 32) => |b, big| {
                let b = [b[0], b[1], b[2], b[3]];
                if big {
                    f32::from_be_bytes(b)
                } else {
                    f32::from_le_bytes(b)
                }
            },
            _ => return None,
        };
        let c = self.channels.max(1);
        let frames = bytes.len() / wide / c;
        Some(
            (0..frames)
                .map(|i| {
                    let sum: f32 = (0..c)
                        .map(|k| {
                            let at = if self.apart {
                                k * frames + i
                            } else {
                                i * c + k
                            };
                            one(&bytes[at * wide..][..wide], self.big_endian)
                        })
                        .sum();
                    sum / c as f32
                })
                .collect(),
        )
    }
}

/// One of the two sounds, from the first frame that hasn't gone out.
#[derive(Debug, Default)]
struct Line {
    frames: VecDeque<f32>,
    /// Where the next buffer goes if it follows the last, in frames from the start.
    next: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    Phone,
    Microphone,
}

#[derive(Debug)]
pub struct Mix {
    start: f64,
    /// Frames that went out.
    out: i64,
    phone: Line,
    microphone: Line,
    /// Where the phone's own sound is left out, in frames; the last may still go on.
    hushed: Vec<(i64, Option<i64>)>,
}

impl Mix {
    /// `start`: the recording's first moment, by the clock the buffers come with.
    pub fn new(start: f64) -> Mix {
        Mix {
            start,
            out: 0,
            phone: Line::default(),
            microphone: Line::default(),
            hushed: Vec::new(),
        }
    }

    fn frame(&self, at: f64) -> i64 {
        ((at - self.start) * RATE).round() as i64
    }

    /// Sound that began at `at`.
    pub fn put(&mut self, from: From, at: f64, sound: &[f32], rate: f64) {
        if sound.is_empty() || rate < 1.0 {
            return;
        }
        let said = self.frame(at);
        let out = self.out;
        let line = match from {
            From::Phone => &mut self.phone,
            From::Microphone => &mut self.microphone,
        };
        let first = line
            .next
            .filter(|n| (n - said).abs() < (NEAR * RATE) as i64)
            .unwrap_or(said);
        let n = (sound.len() as f64 * RATE / rate).round() as i64;
        // (no more than half a minute ahead: a clock that jumped)
        if first - out > (30.0 * RATE) as i64 {
            return;
        }
        for i in 0..n {
            let Ok(place) = usize::try_from(first + i - out) else {
                // (it went out already)
                continue;
            };
            let x = i as f64 * rate / RATE;
            let k = (x as usize).min(sound.len() - 1);
            let next = sound[(k + 1).min(sound.len() - 1)];
            let v = sound[k] + (next - sound[k]) * (x - k as f64) as f32;
            if line.frames.len() <= place {
                line.frames.resize(place + 1, 0.0);
            }
            line.frames[place] = v;
        }
        line.next = Some(first + n);
    }

    /// Leave the phone's own sound out from `at`, or let it in again from there.
    pub fn hush(&mut self, at: f64, on: bool) {
        let f = self.frame(at);
        match self.hushed.last_mut() {
            Some((_, end @ None)) if !on => *end = Some(f),
            Some((_, None)) => {}
            _ if on => self.hushed.push((f, None)),
            _ => {}
        }
    }

    /// What can go out now: when it began and its frames, silence where neither made a sound. `all`: nothing more comes.
    pub fn take(&mut self, now: f64, all: bool) -> Option<(f64, Vec<f32>)> {
        let until = self.frame(if all { now } else { now - LATER });
        let n = usize::try_from(until - self.out)
            .ok()
            .filter(|n| *n >= 1024 || (all && *n > 0))?;
        let (a, b) = (&mut self.phone.frames, &mut self.microphone.frames);
        let mut made = Vec::with_capacity(n);
        for i in self.out..until {
            let quiet = self
                .hushed
                .iter()
                .any(|(from, to)| i >= *from && to.is_none_or(|t| i < t));
            let phone = a.pop_front().unwrap_or(0.0);
            let sum = b.pop_front().unwrap_or(0.0) + if quiet { 0.0 } else { phone };
            made.push(sum.clamp(-1.0, 1.0));
        }
        let at = self.start + self.out as f64 / RATE;
        self.out = until;
        self.hushed.retain(|(_, to)| to.is_none_or(|t| t > until));
        Some((at, made))
    }
}

/// How much of a picture is lit, from 0 to 1, by its luma (16 is black): some 4,000 points of it.
pub fn lit(luma: &[u8], width: usize, height: usize, row: usize) -> f32 {
    const ACROSS: usize = 48;
    const DOWN: usize = 88;
    let (mut lit, mut all) = (0u32, 0u32);
    for y in 0..DOWN {
        for x in 0..ACROSS {
            let at = (y * height / DOWN) * row + x * width / ACROSS;
            if let Some(v) = luma.get(at) {
                all += 1;
                lit += u32::from(*v > 24);
            }
        }
    }
    if all == 0 {
        1.0
    } else {
        lit as f32 / all as f32
    }
}

/// Watches for a screen that's black from edge to edge, as iOS leaves protected video.
#[derive(Debug, Default)]
pub struct Black {
    on: bool,
    /// Since when it's been the other way.
    turned: Option<f64>,
}

impl Black {
    /// A picture at `at` with this much of it lit. Some: it turned black, or stopped being so, and when.
    pub fn look(&mut self, at: f64, lit: f32) -> Option<(bool, f64)> {
        let black = lit < LIT;
        if black == self.on {
            self.turned = None;
            return None;
        }
        let since = *self.turned.get_or_insert(at);
        if at - since < SURE {
            return None;
        }
        self.on = black;
        self.turned = None;
        Some((black, since))
    }

    /// Nothing changes on a still screen, and iOS sends no picture then: time passes all the same.
    pub fn still(&mut self, at: f64) -> Option<(bool, f64)> {
        self.turned?;
        self.look(at, if self.on { 1.0 } else { 0.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_sounds_become_one() {
        let mut m = Mix::new(100.0);
        // the phone's at half the rate, the microphone's a tenth of a second later
        m.put(From::Phone, 100.0, &vec![0.25; 24_000], 24_000.0);
        m.put(From::Microphone, 100.1, &vec![0.5; 48_000], 48_000.0);
        assert!(m.take(101.0, false).is_none(), "not yet");
        let (at, s) = m.take(103.5, false).unwrap();
        assert_eq!((at, s.len()), (100.0, 48_000));
        assert_eq!((s[10], s[10_000]), (0.25, 0.75));
        let (at, s) = m.take(103.5, true).unwrap();
        assert_eq!(at, 101.0);
        assert_eq!((s[0], s[4_799], s[4_801]), (0.5, 0.5, 0.0));
    }

    #[test]
    fn buffers_that_follow_each_other_have_no_gap() {
        let mut m = Mix::new(0.0);
        for i in 0..10 {
            // (the clock is a millisecond off each time)
            let at = f64::from(i) * 0.02 + f64::from(i % 2) * 0.001;
            m.put(From::Microphone, at, &[0.5; 960], RATE);
        }
        let (_, s) = m.take(0.2, true).unwrap();
        assert!(s.iter().all(|v| *v == 0.5), "{}", s.len());
    }

    #[test]
    fn a_black_screen_has_no_sound_of_its_own() {
        let mut m = Mix::new(0.0);
        let mut b = Black::default();
        let mut told = Vec::new();
        for i in 0..100 {
            let at = f64::from(i) / 10.0;
            m.put(From::Phone, at, &[0.25; 4_800], RATE);
            m.put(From::Microphone, at, &[0.5; 4_800], RATE);
            let film = (3.0..7.0).contains(&at);
            if let Some((on, since)) = b.look(at, if film { 0.0 } else { 0.4 }) {
                m.hush(since, on);
                told.push((on, since));
            }
        }
        assert_eq!(told, [(true, 3.0), (false, 7.0)]);
        let (_, s) = m.take(10.0, true).unwrap();
        let at = |t: f64| s[(t * RATE) as usize];
        assert_eq!([at(2.9), at(3.1), at(6.9), at(7.1)], [0.75, 0.5, 0.5, 0.75]);
    }

    #[test]
    fn a_blink_isnt_a_film_and_a_still_picture_is_looked_at() {
        let mut b = Black::default();
        assert_eq!(b.look(0.0, 0.0), None);
        assert_eq!(b.look(1.0, 0.5), None);
        assert_eq!(b.look(2.0, 0.0), None);
        assert_eq!(b.still(3.0), None);
        assert_eq!(b.still(3.6), Some((true, 2.0)));
        assert_eq!(b.still(9.0), None, "still black");
    }

    #[test]
    fn what_is_lit_is_seen() {
        let mut p = vec![16u8; 100 * 200];
        assert_eq!(lit(&p, 90, 200, 100), 0.0);
        p[..100 * 20].fill(200);
        assert!((lit(&p, 90, 200, 100) - 0.1).abs() < 0.02);
    }

    #[test]
    fn samples_are_read_as_core_audio_lays_them() {
        let p = Pcm {
            rate: 44_100.0,
            channels: 2,
            bits: 16,
            float: false,
            big_endian: true,
            apart: false,
        };
        assert_eq!(
            p.read(&[0x40, 0, 0, 0, 0xc0, 0, 0xc0, 0]).unwrap(),
            [0.25, -0.5]
        );
        let f = Pcm {
            bits: 32,
            float: true,
            big_endian: false,
            apart: true,
            ..p
        };
        let b: Vec<u8> = [1.0f32, 0.0, 0.0, 0.5]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        assert_eq!(f.read(&b).unwrap(), [0.5, 0.25]);
        assert!(Pcm { bits: 24, ..p }.read(&b).is_none());
    }
}
