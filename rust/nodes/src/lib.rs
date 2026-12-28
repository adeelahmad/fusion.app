//! Unit 7, nodes: other machines running pytts, kept in step over Noise_XX (pytts/peer.py,
//! replicate.py, nodes.py, sends.py, service.py, web/nodes_api.py). The bytes on the wire and the
//! replicated documents are the original's, so a Rust node and a Python node sync with each other
//! (rust/tools/nodes_parity.py checks both ways).

#![forbid(unsafe_code)]

pub mod crossbuild;
pub mod handed;
pub mod kept;
pub mod meshlink;
pub mod nodes;
pub mod nodes_api;
pub mod peer;
pub mod releases;
pub mod rented;
pub mod replicate;
pub mod sandboxes;
pub mod sealed;
pub mod sends;
pub mod service;
pub mod steps;
pub mod turn;
