//! `nsh-extra`'s modules in a Rust app, run headless (`nsh_testing`):
//! what their fakes answer for a device.

#[cfg(feature = "local_auth")]
mod local_auth;
#[cfg(feature = "secure_store")]
mod secure_store;
#[cfg(feature = "share")]
mod share;
#[cfg(feature = "speech")]
mod speech;
