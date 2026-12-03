//! HTTP plumbing shared by the proxy, OAuth flows, and usage polls.

pub mod body;
pub mod client;
mod dial;
pub mod form;
pub mod headers;
pub mod peer;
mod pool;
pub mod server;
pub mod ws;

#[cfg(kani)]
mod kani_proofs;
#[cfg(test)]
mod prop_invariants;

pub use client::{Client, Origins};
pub use dial::reachable;
