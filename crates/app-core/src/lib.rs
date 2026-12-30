//! Glue between the attendance crates and the UI: syncs, caches and builds the versioned DTOs.

pub mod build;
pub mod clock;
mod convert;
pub mod diagnostics;
pub mod links;
pub mod logging;
pub mod pairing;
pub mod policy;
pub mod service;

pub use build::Inputs;
pub use clock::Clock;
pub use service::{AppCore, AppError, Parts, settle_system};
