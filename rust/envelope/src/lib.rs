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
//! `FSE2` puts a second lock on both ways (ADR-227): ML-KEM-768 (FIPS 203), whose secrets a quantum computer isn't known
//! to find, beside the one above, whose secrets it would. Who keeps a call today to open it in ten years has to break both.
//! After the call's Noise message come a secret locked for Fusion's ML-KEM key (1088 bytes) and a key made for this
//! call's answer (1184); after the answer's, a secret locked for that one. All of it is in the Noise pattern's prologue,
//! and the key of what's said is HKDF-SHA256 of both secrets and of a hash of everything before it. A phone gets
//! Fusion's ML-KEM key by an `FSE1` call and knows it by its hash ([`hash_of`]) from the pairing code.
//!
//! Fusion must refuse a call it had before: [`Seen`].

use std::collections::HashMap;

use chacha20poly1305::aead::stream::{DecryptorBE32, EncryptorBE32};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use hkdf::Hkdf;
use libcrux_ml_kem::mlkem768::{self, MlKem768Ciphertext, MlKem768KeyPair, MlKem768PublicKey};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const PATTERN: &str = "Noise_NK_25519_ChaChaPoly_SHA256";
const MARK: &[u8] = b"FSE1";
const MARK_2: &[u8] = b"FSE2";
/// How long ML-KEM-768's public key, its locked secret and what its private key is made from are.
pub const KEM_KEY: usize = 1184;
const KEM_SECRET: usize = 1088;
const KEM_SEED: usize = 64;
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

/// Fusion's own keys.
pub struct Keys {
    pub private: Zeroizing<Vec<u8>>,
    pub public: Vec<u8>,
}

/// Fusion's ML-KEM key. The private half is kept as what it's made from.
pub struct KemKeys {
    pub seed: Zeroizing<Vec<u8>>,
    pub public: Vec<u8>,
}

fn params() -> Option<snow::params::NoiseParams> {
    PATTERN.parse().ok()
}

fn random<const N: usize>() -> Option<Zeroizing<[u8; N]>> {
    let mut k = Zeroizing::new([0u8; N]);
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

pub fn kem_keys() -> Option<KemKeys> {
    let seed = random::<KEM_SEED>()?;
    Some(KemKeys {
        public: from_seed(seed.as_ref())?.pk().to_vec(),
        seed: Zeroizing::new(seed.to_vec()),
    })
}

fn from_seed(seed: &[u8]) -> Option<MlKem768KeyPair> {
    let seed: [u8; KEM_SEED] = seed.try_into().ok()?;
    Some(mlkem768::generate_key_pair(seed))
}

/// What a pairing code says of an ML-KEM key, which is too long for it.
pub fn hash_of(kem: &[u8]) -> [u8; 32] {
    Sha256::digest(kem).into()
}

/// An ML-KEM key that can be one.
pub fn kem_key_ok(kem: &[u8]) -> bool {
    <[u8; KEM_KEY]>::try_from(kem)
        .is_ok_and(|k| mlkem768::validate_public_key(&MlKem768PublicKey::from(k)))
}

/// A secret, and the same locked for whoever has this key's private half.
fn kem_lock(public: &[u8]) -> Option<(Vec<u8>, Zeroizing<[u8; 32]>)> {
    if !kem_key_ok(public) {
        return None;
    }
    let public = MlKem768PublicKey::from(<[u8; KEM_KEY]>::try_from(public).ok()?);
    let (locked, secret) = mlkem768::encapsulate(&public, *random::<32>()?);
    Some((locked.as_slice().to_vec(), Zeroizing::new(secret)))
}

fn kem_open(pair: &MlKem768KeyPair, locked: &[u8]) -> Option<Zeroizing<[u8; 32]>> {
    let locked = MlKem768Ciphertext::from(<[u8; KEM_SECRET]>::try_from(locked).ok()?);
    Some(Zeroizing::new(mlkem768::decapsulate(
        pair.private_key(),
        &locked,
    )))
}

fn hash(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_be_bytes());
        h.update(p);
    }
    h.finalize().into()
}

/// The key of what's said, from every secret there is: who misses one has nothing.
fn joined(secrets: &[&[u8; 32]], what: &str, before: &[u8; 32]) -> Option<Zeroizing<[u8; 32]>> {
    let mut all = Zeroizing::new(Vec::with_capacity(secrets.len() * 32));
    for s in secrets {
        all.extend_from_slice(*s);
    }
    let mut key = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, &all)
        .expand_multi_info(&[what.as_bytes(), before], key.as_mut())
        .ok()?;
    Some(key)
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
fn first_part(
    noise: &mut snow::HandshakeState,
    mark: &[u8],
) -> Option<(Vec<u8>, Zeroizing<[u8; 32]>)> {
    let key = random::<32>()?;
    let mut message = [0u8; 256];
    let n = noise.write_message(key.as_ref(), &mut message).ok()?;
    let mut out = mark.to_vec();
    out.extend(u16::try_from(n).ok()?.to_be_bytes());
    out.extend_from_slice(&message[..n]);
    Some((out, key))
}

/// The Noise message and what follows it.
fn split<'a>(bytes: &'a [u8], mark: &[u8]) -> Option<(&'a [u8], &'a [u8])> {
    let rest = bytes.strip_prefix(mark)?;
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

/// What both sides know of a call with the second lock, for its answer.
struct Second {
    secret: Zeroizing<[u8; 32]>,
    /// A hash of the call up to what's said in it.
    before: [u8; 32],
}

/// A call that was sent and waits for its answer.
pub struct Waiting {
    noise: snow::HandshakeState,
    second: Option<(Second, MlKem768KeyPair)>,
}

/// Fusion's public keys, as a phone has them.
#[derive(Clone, Copy)]
pub struct To<'a> {
    pub key: &'a [u8],
    /// The ML-KEM one; None: it isn't known yet, and the call has one lock.
    pub kem: Option<&'a [u8]>,
}

/// A call locked for the Fusion whose public keys these are.
pub fn ask(fusion: To<'_>, ask: &Ask, body: &[u8]) -> Option<(Waiting, Vec<u8>)> {
    let builder = snow::Builder::new(params()?)
        .remote_public_key(fusion.key)
        .ok()?;
    let (waiting, mut out, key) = match fusion.kem {
        None => {
            let mut noise = builder.build_initiator().ok()?;
            let (out, key) = first_part(&mut noise, MARK)?;
            let waiting = Waiting {
                noise,
                second: None,
            };
            (waiting, out, key)
        }
        Some(kem) => {
            let (locked, secret) = kem_lock(kem)?;
            let back = mlkem768::generate_key_pair(*random::<KEM_SEED>()?);
            let with = hash(&[MARK_2, kem, &locked, back.pk()]);
            let mut noise = builder.prologue(&with).ok()?.build_initiator().ok()?;
            let (mut out, one) = first_part(&mut noise, MARK_2)?;
            let before = hash(&[&with, &out]);
            let key = joined(&[&secret, &one], "fusion FSE2 ask", &before)?;
            out.extend(locked);
            out.extend_from_slice(back.pk());
            let waiting = Waiting {
                noise,
                second: Some((Second { secret, before }, back)),
            };
            (waiting, out, key)
        }
    };
    let mut with = Sealer::new(&key);
    out.extend(with.push(&head_of(ask)?)?);
    out.extend(with.push(body)?);
    out.extend(with.finish()?);
    Some((waiting, out))
}

impl Waiting {
    /// The answer. None: it isn't Fusion's, or not to this call, or not whole. One with fewer locks than the call isn't
    /// taken.
    pub fn told(mut self, bytes: &[u8]) -> Option<(Told, Vec<u8>)> {
        let Some((second, back)) = self.second else {
            let (message, rest) = split(bytes, MARK)?;
            let key = key_in(&mut self.noise, message)?;
            return parted(opened(&key, rest)?);
        };
        let (message, rest) = split(bytes, MARK_2)?;
        let (locked, rest) = rest.split_at_checked(KEM_SECRET)?;
        let one = key_in(&mut self.noise, message)?;
        let secret = kem_open(&back, locked)?;
        let key = answer_key(&second, &secret, &one, message, locked)?;
        parted(opened(&key, rest)?)
    }
}

/// The key of an answer: from its own two secrets, and the call's, which only that Fusion had.
fn answer_key(
    call: &Second,
    secret: &[u8; 32],
    one: &[u8; 32],
    message: &[u8],
    locked: &[u8],
) -> Option<Zeroizing<[u8; 32]>> {
    joined(
        &[secret, &call.secret, one],
        "fusion FSE2 answer",
        &hash(&[&call.before, message, locked]),
    )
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

pub struct Answering {
    noise: snow::HandshakeState,
    second: Option<(Second, Vec<u8>)>,
}

/// Fusion's private keys.
#[derive(Clone, Copy)]
pub struct Own<'a> {
    pub private: &'a [u8],
    /// What the ML-KEM one is made from; empty: there's none.
    pub seed: &'a [u8],
}

/// Opens a call with Fusion's private keys. None: it's for another key, or it was changed on the way.
pub fn open(own: Own<'_>, bytes: &[u8]) -> Option<Asked> {
    let builder = snow::Builder::new(params()?)
        .local_private_key(own.private)
        .ok()?;
    let (answer, message, key, rest) = if bytes.starts_with(MARK_2) {
        let (message, rest) = split(bytes, MARK_2)?;
        let first = bytes.get(..MARK_2.len() + 2 + message.len())?;
        let (locked, rest) = rest.split_at_checked(KEM_SECRET)?;
        let (back, rest) = rest.split_at_checked(KEM_KEY)?;
        let pair = from_seed(own.seed)?;
        let with = hash(&[MARK_2, pair.pk(), locked, back]);
        let mut noise = builder.prologue(&with).ok()?.build_responder().ok()?;
        let one = key_in(&mut noise, message)?;
        let secret = kem_open(&pair, locked)?;
        let before = hash(&[&with, first]);
        let key = joined(&[&secret, &one], "fusion FSE2 ask", &before)?;
        let answer = Answering {
            noise,
            second: Some((Second { secret, before }, back.to_vec())),
        };
        (answer, message, key, rest)
    } else {
        let (message, rest) = split(bytes, MARK)?;
        let mut noise = builder.build_responder().ok()?;
        let key = key_in(&mut noise, message)?;
        let answer = Answering {
            noise,
            second: None,
        };
        (answer, message, key, rest)
    };
    let (ask, body) = parted(opened(&key, rest)?)?;
    Some(Asked {
        ask,
        body,
        mark: message.get(..32)?.try_into().ok()?,
        answer,
    })
}

impl Answering {
    /// Whether the call had both locks.
    pub fn twice(&self) -> bool {
        self.second.is_some()
    }

    /// The answer's beginning, and what locks its body as it comes.
    pub fn start(mut self, told: &Told) -> Option<(Vec<u8>, Sealer)> {
        let (mut out, key) = match &self.second {
            None => first_part(&mut self.noise, MARK)?,
            Some((call, back)) => {
                let (locked, secret) = kem_lock(back)?;
                let (mut out, one) = first_part(&mut self.noise, MARK_2)?;
                let message = out.get(MARK_2.len() + 2..)?;
                let key = answer_key(call, &secret, &one, message, &locked)?;
                out.extend(locked);
                (out, key)
            }
        };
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

    /// A Fusion's keys; with one lock, or with both.
    struct All(Keys, KemKeys, bool);

    impl All {
        fn new(twice: bool) -> All {
            All(keys().unwrap(), kem_keys().unwrap(), twice)
        }
        fn to(&self) -> To<'_> {
            To {
                key: &self.0.public,
                kem: self.2.then_some(self.1.public.as_slice()),
            }
        }
        fn own(&self) -> Own<'_> {
            Own {
                private: &self.0.private,
                seed: &self.1.seed,
            }
        }
    }

    #[test]
    fn a_call_and_its_answer() {
        for twice in [false, true] {
            call_and_answer(&All::new(twice));
        }
    }

    fn call_and_answer(k: &All) {
        for size in [0, 1, PIECE - 1, PIECE, PIECE + 1, 3 * PIECE + 5] {
            let body: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let (waiting, sent) = ask(k.to(), &an_ask(), &body).unwrap();
            let got = open(k.own(), &sent).unwrap();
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
        for twice in [false, true] {
            unreadable(&All::new(twice), &All::new(twice));
        }
    }

    fn unreadable(k: &All, other: &All) {
        let body = vec![7u8; 2 * PIECE];
        let (_, sent) = ask(k.to(), &an_ask(), &body).unwrap();
        for words in [&b"fph_invented"[..], b"add?up", &[7u8; 32]] {
            assert!(!sent.windows(words.len()).any(|w| w == words));
        }
        assert!(open(other.own(), &sent).is_none());
        for at in [5, 40, 120, 300, 1190, 1300, 2300, sent.len() - 1] {
            let mut changed = sent.clone();
            changed[at] ^= 1;
            assert!(open(k.own(), &changed).is_none(), "{at}");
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
            assert!(open(k.own(), &sent[..end]).is_none(), "{end}");
        }
    }

    #[test]
    fn an_answer_is_for_its_call_and_from_that_fusion() {
        for twice in [false, true] {
            its_own(&All::new(twice), &All::new(twice));
        }
    }

    /// Someone who broke one of the two locks still has nothing: either half alone doesn't open a call.
    #[test]
    fn both_locks_have_to_be_opened() {
        let (k, other) = (All::new(true), All::new(true));
        let (waiting, sent) = ask(k.to(), &an_ask(), b"x").unwrap();
        assert!(sent.starts_with(MARK_2));
        for (private, seed) in [(&k.0.private, &other.1.seed), (&other.0.private, &k.1.seed)] {
            assert!(open(Own { private, seed }, &sent).is_none());
        }
        let private = &k.0.private;
        assert!(open(Own { private, seed: &[] }, &sent).is_none());
        let asked = open(k.own(), &sent).unwrap();
        assert!(asked.answer.twice());
        // an answer can't be made into one with a single lock
        let (mut back, with) = asked.answer.start(&Told::default()).unwrap();
        back.extend(with.finish().unwrap());
        let mut less = back.clone();
        less[3] = b'1';
        assert!(waiting.told(&less).is_none());
        // a key that can't be one isn't used
        let mut bad = k.1.public.clone();
        bad[..3].fill(0xff);
        assert!(!kem_key_ok(&bad) && !kem_key_ok(&bad[1..]) && kem_key_ok(&k.1.public));
        let to = To {
            key: &k.0.public,
            kem: Some(&bad),
        };
        assert!(ask(to, &an_ask(), b"").is_none());
    }

    fn its_own(k: &All, other: &All) {
        let (one, sent_one) = ask(k.to(), &an_ask(), b"").unwrap();
        let (two, _) = ask(k.to(), &an_ask(), b"").unwrap();
        let (three, _) = ask(other.to(), &an_ask(), b"").unwrap();
        let (mut back, with) = open(k.own(), &sent_one)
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
        let k = All::new(true);
        let (_, sent) = ask(k.to(), &an_ask(), b"").unwrap();
        let asked = || open(k.own(), &sent).unwrap();
        let mut seen = Seen::default();
        assert_eq!(seen.take(&asked(), 1000 + APART + 1), Err(No::Clock));
        assert_eq!(seen.take(&asked(), 1000 - APART - 1), Err(No::Clock));
        assert_eq!(seen.take(&asked(), 1010), Ok(()));
        assert_eq!(seen.take(&asked(), 1000 + APART), Err(No::Again));
    }
}
