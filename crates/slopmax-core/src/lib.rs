//! slopmax's engine: connected accounts and signing in, the providers, the
//! pool that picks an account for each request, the ledger and what is read
//! from it, the report, and the files they keep. The daemon
//! (`slopmax-daemon`) serves it; the CLI uses it directly only while no
//! daemon runs.
//!
//! The crates beneath it are re-exported under the names the modules here
//! use.

pub mod account;
pub mod agent;
pub mod api;
pub mod auth;
pub mod background;
pub mod blocking;
pub mod browse;
pub mod config;
pub mod doctor;
pub mod error;
pub mod fsx;
pub mod history;
pub mod import;
pub mod ledger;
pub mod limits;
pub mod notify;
pub mod oom;
pub mod paths;
pub mod pool;
pub mod pricing;
#[cfg(test)]
mod prop_invariants;
#[cfg(test)]
mod prop_regressions;
pub mod provider;
pub mod quota;
pub mod report;
pub mod route;
pub mod service;
pub mod state;
pub mod summary;
pub mod table;
pub mod tailscale;
#[cfg(test)]
mod testkit;
pub mod update;
pub mod usage;
pub mod waste;

pub use slopmax_common::{clock, human, ids, log, time};
pub use slopmax_net as net;
pub use slopmax_wire as wire;
