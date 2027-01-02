//! Code shared by `nsh-platform-macos` and `nsh-platform-ios` (and their
//! release runners: `unified_log`): both build on the same Apple frameworks
//! for these. A crate of its own so each backend builds from its published
//! package (a `#[path]` into a sibling crate does not ship with it).
#![cfg(any(target_os = "macos", target_os = "ios"))]

// Outlines with the same segments, for the iOS backend's animations, no API of
// apps': hidden from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod animated_path;
pub mod audio;
// `backgroundClip: "text"` painting of the macOS and iOS text views, no API
// of apps': hidden from the docs, so it stays out of what NSH keeps
// compatible.
#[doc(hidden)]
pub mod background_clip;
pub mod body_stream;
// The sides of borders that differ, for the backends' decorations, no API of
// apps': hidden from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod border_parts;
// The colors the macOS and iOS canvases paint with, kept across replays, no
// API of apps': hidden from the docs, so it stays out of what NSH keeps
// compatible.
#[doc(hidden)]
pub mod canvas_colors;
pub mod canvas_image;
// Cached blurred shadows of the macOS and iOS canvases, no API of apps':
// hidden from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod canvas_shadow;
// CoreText attribute keys, RTL decoration spans and truncated-line alignment
// shared by `nsh-platform-macos` and `nsh-platform-ios`, no API of apps':
// hidden from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod core_text;
// Two generations of the fonts and paragraph styles the macOS and iOS text
// engines make, no API of apps': hidden from the docs, so it stays out of
// what NSH keeps compatible.
#[doc(hidden)]
pub mod generations;
// The colors of the macOS and iOS backends' gradient layers, no API of apps':
// hidden from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod gradient_layer;
pub mod handoff;
// How far glyphs reach below a box under a fixed `lineHeight`, for the macOS
// and iOS text engines, no API of apps': hidden from the docs, so it stays
// out of what NSH keeps compatible.
#[doc(hidden)]
pub mod ink;
// Keeping every window of an AppKit app off the screen while it draws, for
// the macOS and GPUI development hosts' `--headless`, no API of apps': hidden
// from the docs, so it stays out of what NSH keeps compatible.
#[cfg(target_os = "macos")]
#[doc(hidden)]
pub mod headless;
// Shared by the macOS and iOS network stacks, as `http_store` is.
#[doc(hidden)]
pub mod head_deadline;
// The cookies, credentials and HTTP cache of the sessions behind `fetch`, for
// the macOS and iOS network stacks, no API of apps': hidden from the docs, so
// it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod http_store;
// Which images of a decoded file the macOS and iOS backends show, no API of
// apps': hidden from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod image_source;
// Pictures of layer trees for the macOS and iOS shader views, shared elements
// and page transitions, no API of apps': hidden from the docs, so it stays out
// of what NSH keeps compatible.
#[doc(hidden)]
pub mod layer_picture;
// Where layer trees draw and which backdrop readers share one picture, for
// the macOS and iOS shader views, no API of apps': hidden from the docs, so
// it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod layer_reach;
// The user's short date format behind `localeSettings()`'s
// `shortDatePattern`, read by the backends' environments, no API of apps':
// hidden from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod locale;
#[doc(hidden)]
pub mod media_session;
// The path monitor and the cellular data permission behind `network()`,
// read by the backends' environments, no API of apps': hidden from the
// docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod network;
pub mod notifications;
// Rounded boxes as Core Graphics paths, for the backends' decorations, no API
// of apps': hidden from the docs, so it stays out of what NSH keeps
// compatible.
#[doc(hidden)]
pub mod outline;
// ImageIO's decoding and encoding of the images the macOS and iOS pickers
// prepare, no API of apps': hidden from the docs, so it stays out of what
// NSH keeps compatible.
#[doc(hidden)]
pub mod picked_image;
// The videos `nsh-extra`'s `Photos.pickVideo` hands over, no API of apps':
// hidden from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod picked_video;
// Pixel buffers as Core Graphics images for the macOS and iOS image loaders,
// no API of apps': hidden from the docs, so it stays out of what NSH keeps
// compatible.
#[doc(hidden)]
pub mod rgba;
// Rust's bytes as `NSData` without a copy, for the backends' images and
// request bodies, no API of apps': hidden from the docs, so it stays out of
// what NSH keeps compatible.
#[doc(hidden)]
pub mod shared_data;
// Whether a view shows through the ancestors that clip it, for the backends'
// view trees, no API of apps': hidden from the docs, so it stays out of what
// NSH keeps compatible.
#[doc(hidden)]
pub mod sight;
// How drawn text splits into screen reader elements on macOS and iOS, no API
// of apps': hidden from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod text_access;
// How far a text's shadow reaches past its view on macOS and iOS, no API of
// apps': hidden from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod text_shadow;
// The logger NSH's release runners and its iOS SDK install, no API of apps':
// hidden from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod unified_log;
mod unnamed_files;
// The dialogs of web pages iOS and macOS share, no API of apps': hidden
// from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod web_dialog;
// The `WKDownload` transport iOS and macOS share, no API of apps': hidden
// from the docs, so it stays out of what NSH keeps compatible.
#[doc(hidden)]
pub mod web_download;
pub mod web_evaluation;
pub mod web_frame;
pub mod web_scheme;
// The segmenter behind `nsh_core::words`, installed by the backends, no API
// of apps'.
#[doc(hidden)]
pub mod words;
