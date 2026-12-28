//! A phone's call to Fusion and its answer, locked so that only the two of them read it (ADR-170).
//!
//! The Cloudflare tunnel ends the browser's kind of encryption on Cloudflare's computers. Inside it, a call here is one
//! message of the Noise protocol's NK pattern (`Noise_NK_25519_ChaChaPoly_SHA256`): the phone knows Fusion's public key
//! from the pairing code, so nobody in between can answer for Fusion or read what it's asked. The answer is the pattern's
//! second message. Its keys are made for that one call, so a stolen key of Fusion's doesn't open answers kept from before.
//!
//! What travels, each way: `FSE1`, the length of the Noise message (2 bytes, big end first), the message, whose
//! contents are a fresh key, and then what's said, locked with that key in pieces of 64 KiB (the STREAM construction with
//! ChaCha20-Poly1305, which notices a piece left out, moved or cut off). What's said is the length of its head (4 bytes),
//! the head (JSON: [`Ask`] or [`Told`]) and the body.
//!
//! Fusion must refuse a call it had before: [`Seen`].

use std::collections::HashMap;

use chacha20poly1305::aead::stream::{DecryptorBE32, EncryptorBE32};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const PATTERN: &str = "Noise_NK_25519_ChaChaPoly_SHA256";
const MARK: &[u8] = b"FSE1";
/// Of what's said, in one piece; and what locking adds to each.
const PIECE: usize = 64 << 10;
const TAG: usize = 16;
/// How far a phone's clock may be from this computer's, in seconds.
pub const APART: i64 = 300;

/// A call.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ask {
    /// When, in seconds since 1970.
    pub at: i64,
    pub method: String,
    /// After `/phone/v1/`, with its question mark and what follows.
    pub path: String,
    pub token: Option<String>,
    /// What the body is; empty: there's none.
    pub kind: String,
    /// The part of a file asked for, as HTTP's `Range` says it; empty: all of it.
    pub range: String,
}

/// An answer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Told {
    pub status: u16,
    pub kind: String,
    /// Which part of a file this is, as HTTP's `Content-Range` says it.
    pub range: String,
}

/// Fusion's own pair of keys.
pub struct Keys {
    pub private: Zeroizing<Vec<u8>>,
    pub public: Vec<u8>,
}

fn params() -> Option<snow::params::NoiseParams> {
    PATTERN.parse().ok()
}

fn fresh() -> Option<Zeroizing<[u8; 32]>> {
    let mut k = Zeroizing::new([0u8; 32]);
    getrandom::fill(k.as_mut()).ok()?;
    Some(k)
}

pub fn keys() -> Option<Keys> {
    let k = snow::Builder::new(params()?).generate_keypair().ok()?;
    Some(Keys {
        private: Zeroizing::new(k.private),
        public: k.public,
    })
}

/// Locks what's said, piece by piece.
pub struct Sealer {
    with: EncryptorBE32<ChaCha20Poly1305>,
    held: Vec<u8>,
}

impl Sealer {
    // (each key locks one thing once, so the nonce counts from nothing)
    fn new(key: &[u8; 32]) -> Sealer {
        Sealer {
            with: EncryptorBE32::from_aead(ChaCha20Poly1305::new(key.into()), &[0u8; 7].into()),
            held: Vec::new(),
        }
    }

    /// More of it: what can go now. None: it can't be locked.
    pub fn push(&mut self, more: &[u8]) -> Option<Vec<u8>> {
        self.held.extend_from_slice(more);
        let mut out = Vec::new();
        // (the last piece is marked as the last, so a full one waits until there's more)
        while self.held.len() > PIECE {
            let rest = self.held.split_off(PIECE);
            let piece = std::mem::replace(&mut self.held, rest);
            out.extend(self.with.encrypt_next(piece.as_slice()).ok()?);
        }
        Some(out)
    }

    /// The end of it.
    pub fn finish(self) -> Option<Vec<u8>> {
        self.with.encrypt_last(self.held.as_slice()).ok()
    }
}

fn opened(key: &[u8; 32], sealed: &[u8]) -> Option<Vec<u8>> {
    let mut with = DecryptorBE32::from_aead(ChaCha20Poly1305::new(key.into()), &[0u8; 7].into());
    let mut out = Vec::with_capacity(sealed.len());
    let mut rest = sealed;
    while rest.len() > PIECE + TAG {
        let (piece, more) = rest.split_at(PIECE + TAG);
        out.extend(with.decrypt_next(piece).ok()?);
        rest = more;
    }
    out.extend(with.decrypt_last(rest).ok()?);
    Some(out)
}

fn head_of(head: &impl Serialize) -> Option<Vec<u8>> {
    let text = serde_json::to_vec(head).ok()?;
    let mut out = u32::try_from(text.len()).ok()?.to_be_bytes().to_vec();
    out.extend(text);
    Some(out)
}

/// The head, and the body after it.
fn parted<T: DeserializeOwned>(mut said: Vec<u8>) -> Option<(T, Vec<u8>)> {
    let n = u32::from_be_bytes(said.get(..4)?.try_into().ok()?) as usize;
    let end = n.checked_add(4)?;
    let head = serde_json::from_slice(said.get(4..end)?).ok()?;
    said.drain(..end);
    Some((head, said))
}

/// The Noise message with a fresh key in it, as it travels, and that key.
fn first_part(noise: &mut snow::HandshakeState) -> Option<(Vec<u8>, Zeroizing<[u8; 32]>)> {
    let key = fresh()?;
    let mut message = [0u8; 256];
    let n = noise.write_message(key.as_ref(), &mut message).ok()?;
    let mut out = MARK.to_vec();
    out.extend(u16::try_from(n).ok()?.to_be_bytes());
    out.extend_from_slice(&message[..n]);
    Some((out, key))
}

/// The Noise message and what follows it.
fn split(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let rest = bytes.strip_prefix(MARK)?;
    let n = u16::from_be_bytes(rest.get(..2)?.try_into().ok()?) as usize;
    rest.get(2..)?.split_at_checked(n)
}

fn key_in(noise: &mut snow::HandshakeState, message: &[u8]) -> Option<Zeroizing<[u8; 32]>> {
    let mut key = Zeroizing::new([0u8; 32]);
    let mut out = Zeroizing::new([0u8; 1024]);
    let n = noise.read_message(message, out.as_mut()).ok()?;
    key.copy_from_slice(out.get(..n).filter(|k| k.len() == 32)?);
    Some(key)
}

/// A call that was sent and waits for its answer.
pub struct Waiting(snow::HandshakeState);

/// A call locked for the Fusion whose public key this is.
pub fn ask(fusion: &[u8], ask: &Ask, body: &[u8]) -> Option<(Waiting, Vec<u8>)> {
    let mut noise = snow::Builder::new(params()?)
        .remote_public_key(fusion)
        .ok()?
        .build_initiator()
        .ok()?;
    let (mut out, key) = first_part(&mut noise)?;
    let mut with = Sealer::new(&key);
    out.extend(with.push(&head_of(ask)?)?);
    out.extend(with.push(body)?);
    out.extend(with.finish()?);
    Some((Waiting(noise), out))
}

impl Waiting {
    /// The answer. None: it isn't Fusion's, or not to this call, or not whole.
    pub fn told(mut self, bytes: &[u8]) -> Option<(Told, Vec<u8>)> {
        let (message, rest) = split(bytes)?;
        let key = key_in(&mut self.0, message)?;
        parted(opened(&key, rest)?)
    }
}

/// A call as Fusion opened it.
pub struct Asked {
    pub ask: Ask,
    pub body: Vec<u8>,
    /// No two calls have the same.
    pub mark: [u8; 32],
    /// Answers it.
    pub answer: Answering,
}

pub struct Answering(snow::HandshakeState);

/// Opens a call with Fusion's private key. None: it's for another key, or it was changed on the way.
pub fn open(private: &[u8], bytes: &[u8]) -> Option<Asked> {
    let (message, rest) = split(bytes)?;
    let mut noise = snow::Builder::new(params()?)
        .local_private_key(private)
        .ok()?
        .build_responder()
        .ok()?;
    let key = key_in(&mut noise, message)?;
    let (ask, body) = parted(opened(&key, rest)?)?;
    Some(Asked {
        ask,
        body,
        mark: message.get(..32)?.try_into().ok()?,
        answer: Answering(noise),
    })
}

impl Answering {
    /// The answer's beginning, and what locks its body as it comes.
    pub fn start(mut self, told: &Told) -> Option<(Vec<u8>, Sealer)> {
        let (mut out, key) = first_part(&mut self.0)?;
        let mut with = Sealer::new(&key);
        out.extend(with.push(&head_of(told)?)?);
        Some((out, with))
    }
}

/// The calls of the last minutes, so that none is taken twice.
#[derive(Default)]
pub struct Seen(HashMap<[u8; 32], i64>);

/// Why a call isn't taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum No {
    /// The phone's clock and this computer's are too far apart.
    Clock,
    Again,
}

impl Seen {
    pub fn take(&mut self, asked: &Asked, now: i64) -> Result<(), No> {
        if (now - asked.ask.at).abs() > APART {
            return Err(No::Clock);
        }
        self.0.retain(|_, at| (now - *at).abs() <= APART);
        match self.0.insert(asked.mark, asked.ask.at) {
            None => Ok(()),
            Some(_) => Err(No::Again),
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;

    fn an_ask() -> Ask {
        Ask {
            at: 1000,
            method: "POST".into(),
            path: "add?up=a&from=0&name=x".into(),
            token: Some("fph_invented".into()),
            kind: "application/octet-stream".into(),
            range: "bytes=0-1".into(),
        }
    }

    #[test]
    fn a_call_and_its_answer() {
        let k = keys().unwrap();
        for size in [0, 1, PIECE - 1, PIECE, PIECE + 1, 3 * PIECE + 5] {
            let body: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let (waiting, sent) = ask(&k.public, &an_ask(), &body).unwrap();
            let got = open(&k.private, &sent).unwrap();
            assert_eq!((&got.ask, &got.body), (&an_ask(), &body));
            let told = Told {
                status: 200,
                kind: "image/jpeg".into(),
                range: String::new(),
            };
            let (mut back, mut with) = got.answer.start(&told).unwrap();
            for part in body.chunks(1000) {
                back.extend(with.push(part).unwrap());
            }
            back.extend(with.finish().unwrap());
            assert_eq!(waiting.told(&back).unwrap(), (told, body));
        }
    }

    #[test]
    fn nothing_of_it_can_be_read_or_changed_on_the_way() {
        let (k, other) = (keys().unwrap(), keys().unwrap());
        let body = vec![7u8; 2 * PIECE];
        let (_, sent) = ask(&k.public, &an_ask(), &body).unwrap();
        for words in [&b"fph_invented"[..], b"add?up", &[7u8; 32]] {
            assert!(!sent.windows(words.len()).any(|w| w == words));
        }
        assert!(open(&other.private, &sent).is_none());
        for at in [5, 40, 120, 300, sent.len() - 1] {
            let mut changed = sent.clone();
            changed[at] ^= 1;
            assert!(open(&k.private, &changed).is_none(), "{at}");
        }
        // cut off at a piece's edge, or anywhere
        let start = sent.len() - (body.len() + 4 + head_of(&an_ask()).unwrap().len() - 4 + 3 * TAG);
        for end in [
            start + PIECE + TAG,
            start + 2 * (PIECE + TAG),
            sent.len() - 1,
            3,
            0,
        ] {
            assert!(open(&k.private, &sent[..end]).is_none(), "{end}");
        }
    }

    #[test]
    fn an_answer_is_for_its_call_and_from_that_fusion() {
        let (k, other) = (keys().unwrap(), keys().unwrap());
        let (one, sent_one) = ask(&k.public, &an_ask(), b"").unwrap();
        let (two, _) = ask(&k.public, &an_ask(), b"").unwrap();
        let (three, _) = ask(&other.public, &an_ask(), b"").unwrap();
        let (mut back, with) = open(&k.private, &sent_one)
            .unwrap()
            .answer
            .start(&Told::default())
            .unwrap();
        back.extend(with.finish().unwrap());
        assert!(two.told(&back).is_none());
        assert!(three.told(&back).is_none());
        assert!(one.told(&back).is_some());
    }

    #[test]
    fn a_call_is_taken_once_and_in_time() {
        let k = keys().unwrap();
        let (_, sent) = ask(&k.public, &an_ask(), b"").unwrap();
        let asked = || open(&k.private, &sent).unwrap();
        let mut seen = Seen::default();
        assert_eq!(seen.take(&asked(), 1000 + APART + 1), Err(No::Clock));
        assert_eq!(seen.take(&asked(), 1000 - APART - 1), Err(No::Clock));
        assert_eq!(seen.take(&asked(), 1010), Ok(()));
        assert_eq!(seen.take(&asked(), 1000 + APART), Err(No::Again));
    }
}
