//! `nsh-extra`'s modules in a Rust app, run headless (`nsh_testing`):
//! what their fakes answer for a device.

#[cfg(feature = "microphone")]
mod microphone;
#[cfg(feature = "share")]
mod share;
#[cfg(feature = "speech")]
mod speech;
