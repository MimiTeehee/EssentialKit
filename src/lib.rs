//! RUMBLE: a native drumkit creator for FL Studio.
//!
//! The crate is a library plus a thin binary so that integration tests can
//! drive the engines without opening a window. See `ARCHITECTURE.md`.

pub mod app;
pub mod config;
pub mod core;
pub mod database;
pub mod logging;
pub mod ui;
pub mod utils;
