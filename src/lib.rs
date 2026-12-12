#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod core;
pub mod ffi;
pub mod plugins;

uniffi::setup_scaffolding!();
