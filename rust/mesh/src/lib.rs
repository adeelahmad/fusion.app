//! Fusion's mesh (ADR-080, plan §0 "Node-to-node"): Fusion machines and the user's phones and laptops reach each
//! other privately over a Nebula-compatible overlay, with nothing for the user to run.
//!
//! Part 1 (this crate today): the certificate authority in the binary. Fusion signs Nebula certificates byte for byte
//! as slackhq/nebula does ([`cert`]), keeps its state and keys ([`mesh`]), and hands devices what they need to join
//! ([`enroll`]): QR codes for Mobile Nebula, a config for `nebula` on a laptop. `/api/mesh` ([`api`]), `fusion mesh`
//! and Settings › Mesh drive it.
//!
//! Planned (part 2): the tunnel in user space (Nebula's handshake and lighthouse, relays, and Fusion served at its
//! mesh address), so phones reach Fusion with no outside program.

#![forbid(unsafe_code)]

pub mod api;
pub mod cert;
pub mod cli;
pub mod enroll;
pub mod mesh;
pub mod phone;
pub mod tunnel;
