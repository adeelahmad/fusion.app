//! The tunnel's cryptography, as Nebula's (`handshake/`, `noiseutil/`): a Noise IX handshake over Curve25519 with
//! SHA-256, no pre-shared key and an empty prologue; then each packet sealed with the handshake's split keys, the
//! 16-byte header as associated data and the header's message counter as the nonce.

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::ChaCha20Poly1305;

/// Nebula's `cipher:` setting. AES-GCM is its default and what Fusion's configs leave in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cipher {
    Aes,
    ChaChaPoly,
}

impl Cipher {
    pub fn noise_params(self) -> &'static str {
        match self {
            Cipher::Aes => "Noise_IX_25519_AESGCM_SHA256",
            Cipher::ChaChaPoly => "Noise_IX_25519_ChaChaPoly_SHA256",
        }
    }
}

/// A Noise IX handshake's first message, read by the responder.
pub struct Responding {
    state: snow::HandshakeState,
    /// The initiator's static key (its certificate's public key).
    pub peer_static: [u8; 32],
    /// What the initiator sent with it.
    pub payload: Vec<u8>,
}

/// Reads an initiator's first message (`msg`: what follows the header).
pub fn respond(cipher: Cipher, private_key: &[u8; 32], msg: &[u8]) -> Option<Responding> {
    let params = cipher.noise_params().parse().ok()?;
    let mut state = snow::Builder::new(params)
        .local_private_key(private_key)
        .ok()?
        .build_responder()
        .ok()?;
    let mut payload = vec![0u8; msg.len()];
    let n = state.read_message(msg, &mut payload).ok()?;
    payload.truncate(n);
    let peer_static = <[u8; 32]>::try_from(state.get_remote_static()?).ok()?;
    Some(Responding {
        state,
        peer_static,
        payload,
    })
}

/// The answer's bytes and the keys for what follows.
pub struct Answered {
    pub msg: Vec<u8>,
    /// Decrypts what the initiator sends.
    pub receive: Sealer,
    /// Encrypts what we send.
    pub send: Sealer,
}

impl Responding {
    /// Writes the second (last) IX message with `payload`.
    pub fn answer(mut self, cipher: Cipher, payload: &[u8]) -> Option<Answered> {
        let mut msg = vec![0u8; payload.len() + 256];
        let n = self.state.write_message(payload, &mut msg).ok()?;
        msg.truncate(n);
        if !self.state.is_handshake_finished() {
            return None;
        }
        // (initiator -> responder, responder -> initiator)
        let (k1, k2) = self.state.dangerously_get_raw_split();
        Some(Answered {
            msg,
            receive: Sealer::new(cipher, &k1)?,
            send: Sealer::new(cipher, &k2)?,
        })
    }
}

/// This machine's first Noise IX message to a peer, waiting for its answer.
pub struct Initiating {
    state: snow::HandshakeState,
    /// The first message's bytes (what follows the header).
    pub msg: Vec<u8>,
}

/// Starts a handshake: writes the first IX message carrying `payload`.
pub fn initiate(cipher: Cipher, private_key: &[u8; 32], payload: &[u8]) -> Option<Initiating> {
    let params = cipher.noise_params().parse().ok()?;
    let mut state = snow::Builder::new(params)
        .local_private_key(private_key)
        .ok()?
        .build_initiator()
        .ok()?;
    let mut msg = vec![0u8; payload.len() + 256];
    let n = state.write_message(payload, &mut msg).ok()?;
    msg.truncate(n);
    Some(Initiating { state, msg })
}

/// The peer's answer, read: its static key, what it sent, and the keys for what follows.
pub struct Finished {
    pub peer_static: [u8; 32],
    pub payload: Vec<u8>,
    /// Encrypts what we send.
    pub send: Sealer,
    /// Decrypts what the peer sends.
    pub receive: Sealer,
}

impl Initiating {
    /// Reads the responder's answer (`msg`: what follows the header).
    pub fn finish(mut self, cipher: Cipher, msg: &[u8]) -> Option<Finished> {
        let mut payload = vec![0u8; msg.len()];
        let n = self.state.read_message(msg, &mut payload).ok()?;
        payload.truncate(n);
        if !self.state.is_handshake_finished() {
            return None;
        }
        let peer_static = <[u8; 32]>::try_from(self.state.get_remote_static()?).ok()?;
        // (initiator -> responder, responder -> initiator)
        let (k1, k2) = self.state.dangerously_get_raw_split();
        Some(Finished {
            peer_static,
            payload,
            send: Sealer::new(cipher, &k1)?,
            receive: Sealer::new(cipher, &k2)?,
        })
    }
}

/// One direction's AEAD.
pub enum Sealer {
    Aes(Box<Aes256Gcm>),
    ChaChaPoly(Box<ChaCha20Poly1305>),
}

impl Sealer {
    pub fn new(cipher: Cipher, key: &[u8; 32]) -> Option<Sealer> {
        Some(match cipher {
            Cipher::Aes => Sealer::Aes(Box::new(Aes256Gcm::new_from_slice(key).ok()?)),
            Cipher::ChaChaPoly => {
                Sealer::ChaChaPoly(Box::new(ChaCha20Poly1305::new_from_slice(key).ok()?))
            }
        })
    }

    /// Noise's nonce: four zero bytes then the counter, big-endian for AES-GCM and little-endian for ChaChaPoly.
    fn nonce(&self, counter: u64) -> [u8; 12] {
        let mut n = [0u8; 12];
        match self {
            Sealer::Aes(_) => n[4..].copy_from_slice(&counter.to_be_bytes()),
            Sealer::ChaChaPoly(_) => n[4..].copy_from_slice(&counter.to_le_bytes()),
        }
        n
    }

    pub fn seal(&self, counter: u64, ad: &[u8], plaintext: &[u8]) -> Option<Vec<u8>> {
        let n = self.nonce(counter);
        let p = Payload {
            msg: plaintext,
            aad: ad,
        };
        match self {
            Sealer::Aes(c) => c.encrypt(&n.into(), p).ok(),
            Sealer::ChaChaPoly(c) => c.encrypt(&n.into(), p).ok(),
        }
    }

    pub fn open(&self, counter: u64, ad: &[u8], ciphertext: &[u8]) -> Option<Vec<u8>> {
        let n = self.nonce(counter);
        let p = Payload {
            msg: ciphertext,
            aad: ad,
        };
        match self {
            Sealer::Aes(c) => c.decrypt(&n.into(), p).ok(),
            Sealer::ChaChaPoly(c) => c.decrypt(&n.into(), p).ok(),
        }
    }
}

/// Nebula's replay window (`bits.go`): 8192 counters back from the highest seen.
pub struct Window {
    bits: Vec<bool>,
    current: u64,
}

pub const WINDOW: u64 = 8192;

impl Window {
    /// A window with the handshake's counters (1 to `handshake_messages`) already seen.
    pub fn new(handshake_messages: u64) -> Window {
        let mut w = Window {
            bits: vec![false; WINDOW as usize],
            current: 0,
        };
        for i in 1..=handshake_messages {
            w.update(i);
        }
        w
    }

    /// Whether `i` may be new.
    pub fn check(&self, i: u64) -> bool {
        if i > self.current {
            return true;
        }
        if i + WINDOW <= self.current || (self.current < WINDOW && i == 0) {
            return false;
        }
        !self.bits[(i % WINDOW) as usize]
    }

    /// Marks `i` seen; false when it was already, or is too old.
    pub fn update(&mut self, i: u64) -> bool {
        if i > self.current {
            let gap = i - self.current;
            if gap >= WINDOW {
                self.bits.iter_mut().for_each(|b| *b = false);
            } else {
                for n in self.current + 1..i {
                    self.bits[(n % WINDOW) as usize] = false;
                }
            }
            self.bits[(i % WINDOW) as usize] = true;
            self.current = i;
            return true;
        }
        if !self.check(i) {
            return false;
        }
        self.bits[(i % WINDOW) as usize] = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_refuses_replays_and_old_counters() {
        let mut w = Window::new(2);
        assert!(!w.check(1) && !w.check(2) && !w.check(0));
        assert!(w.update(3));
        assert!(!w.update(3));
        assert!(w.update(10_000));
        assert!(w.update(9_000));
        assert!(!w.update(9_000));
        assert!(!w.update(1_000));
        assert!(w.check(9_999));
    }

    #[test]
    fn sealed_packets_open_and_tampered_ones_do_not() {
        for c in [Cipher::Aes, Cipher::ChaChaPoly] {
            let s = Sealer::new(c, &[7u8; 32]).unwrap_or_else(|| unreachable!());
            let sealed = s.seal(3, b"header", b"hello").unwrap_or_default();
            assert_eq!(
                s.open(3, b"header", &sealed).as_deref(),
                Some(&b"hello"[..])
            );
            assert!(s.open(4, b"header", &sealed).is_none());
            assert!(s.open(3, b"headex", &sealed).is_none());
        }
    }

    #[test]
    fn an_ix_handshake_gives_both_sides_the_same_keys() {
        let (ipriv, _) = crate::cert::x25519_keypair().unwrap_or_else(|_| unreachable!());
        let (rpriv, _) = crate::cert::x25519_keypair().unwrap_or_else(|_| unreachable!());
        let params = Cipher::Aes
            .noise_params()
            .parse()
            .unwrap_or_else(|_| unreachable!());
        let mut init = snow::Builder::new(params)
            .local_private_key(&ipriv)
            .and_then(|b| b.build_initiator())
            .unwrap_or_else(|_| unreachable!());
        let mut m1 = vec![0u8; 512];
        let n = init.write_message(&[1u8; 300], &mut m1).unwrap_or_default();
        let r = respond(Cipher::Aes, &rpriv, &m1[..n]).unwrap_or_else(|| unreachable!());
        assert_eq!(r.payload, vec![1u8; 300]);
        let a = r
            .answer(Cipher::Aes, &[2u8; 200])
            .unwrap_or_else(|| unreachable!());
        let mut p = vec![0u8; 512];
        let n = init.read_message(&a.msg, &mut p);
        assert_eq!(p[..n.unwrap()].to_vec(), vec![2u8; 200]);
        let (k1, k2) = init.dangerously_get_raw_split();
        let isend = Sealer::new(Cipher::Aes, &k1).unwrap_or_else(|| unreachable!());
        let irecv = Sealer::new(Cipher::Aes, &k2).unwrap_or_else(|| unreachable!());
        let x = isend.seal(3, b"h", b"up").unwrap_or_default();
        assert_eq!(a.receive.open(3, b"h", &x).as_deref(), Some(&b"up"[..]));
        let y = a.send.seal(3, b"h", b"down").unwrap_or_default();
        assert_eq!(irecv.open(3, b"h", &y).as_deref(), Some(&b"down"[..]));
    }
}
