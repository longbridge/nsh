//! nsh's runtime on nshs (`--nshs`): an app's TypeScript compiled
//! by nshs, with nsh's JSX compiled by [`jsx::NshJsx`], against a
//! runtime written in TypeScript (`runtime/`: the reactive graph, the
//! renderer `nsh:rt`, `nsh`, `nsh/desktop`). The renderer tells the core
//! what to build through the host module `native:nsh`, whose functions
//! queue [`Op`](nsh_core::Op)s; [`App::take_ops`] hands them to the engine, and
//! [`App::dispatch_event`] gives the core's events to the handlers.
//!
//! Prop and style values are read where they are (`value.rs`), with the
//! core's decoders through [`HostInput`](nsh_core::js::host::HostInput).

mod animation;
mod app;
mod assets;
mod bridge;
mod calls;
mod canvas;
pub mod check;
mod command;
mod coverage;
mod desktop;
mod environment;
mod errors;
pub mod extensions;
pub mod hot;
mod i18n;
mod intl;
mod json;
pub mod jsx;
mod keymap;
mod limits;
mod list;
mod manifest;
mod native;
mod package;
mod payload;
mod redraw;
mod resolve;
mod shared;
mod sources;
mod start;
mod stubs;
mod style;
mod tokens;
mod tree;
mod ui_sets;
mod value;
mod vm;
mod web;

pub use app::{App, Error, OnError};
pub use canvas::{LineExtentMeasurer, TextMeasurer};
pub use coverage::Covered;
use json::Json;
pub use manifest::app_dir;
pub use nshs::{Bytes, map_file};
pub use package::{
    NSHS_VERSION, PACKAGE_VERSION, Package, package_main, update_code, update_package,
};
use shared::Shared;
pub use start::Options;
