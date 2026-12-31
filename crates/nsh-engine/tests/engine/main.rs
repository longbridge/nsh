//! The engine's integration tests, one test binary: every module links the
//! bundler, QuickJS and the core, so separate binaries would each carry
//! their own copy (about a gigabyte of objects apiece in debug builds).
//!
//! Benchmarks are `#[ignore]`d tests, run in release one at a time (in
//! parallel they skew each other): `cargo test --release -p nsh-engine
//! --test engine bench_components -- --ignored --nocapture
//! --test-threads=1` (or `bench_gallery_scroll`, `bench_local_pump`).

use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use nsh_core::MountBatch;
use nsh_engine::MountSink;

mod assets;
mod base_writes;
mod canvas;
mod class_bench;
mod clock;
mod compiled;
mod component_bench;
mod components;
mod counter;
mod desktop_files;
mod errors;
mod extensions;
mod external_wake;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod extracted;
mod fetch;
mod first_poll;
mod focus;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod fs;
mod gc_bench;
mod handle_bench;
mod host;
mod host_channel;
mod host_modules;
mod hot;
mod hover;
mod idle_gc;
mod images;
mod js_touch;
mod keyboard;
mod keymap;
mod lazy_each;
mod list;
mod list_bench;
mod login_item;
mod logs;
mod media_session;
mod menu_hold;
mod native;
mod net;
mod notifications;
mod open_url;
mod package;
mod parity;
mod platform;
mod plot;
mod process;
mod pump_bench;
#[cfg(feature = "updater")]
mod relaunch;
mod resizable;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod rich_editor_paste;
mod roving;
mod runtime;
mod rust_animation;
mod rust_app;
mod rust_classes;
mod rust_host;
mod rust_inputs;
mod rust_lists;
mod rust_media;
mod rust_platform;
mod rust_popups;
mod rust_renderers;
mod rust_scrolling;
mod rust_styles;
mod rust_touch;
mod shader;
mod share_text;
mod shutdown;
mod sounds;
mod split;
mod split_view;
mod standard;
mod storage;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod system;
mod test_ui;
mod theme;
mod tooltips;
mod ui_scale;
mod url_scheme;
mod vm;
mod web_globals;
mod web_url_schemes;
mod websocket;
#[cfg(unix)]
mod window_scheme_bench;

/// Hands the engine's batches to the test.
struct ChannelSink(Sender<MountBatch>);

impl MountSink for ChannelSink {
    fn submit(&self, batch: MountBatch) {
        let _ = self.0.send(batch);
    }
}

/// Waits until `ready`, 30 seconds at most: some apps take a second of CPU
/// time to start, several times that on a busy machine. An app's first batch
/// can take longer there than a test waits for the batches after it: a test
/// that takes what comes within a moment waits for that one first.
#[track_caller]
fn wait_until(ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < deadline, "the app sent nothing in 30 s");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Where tests make their files: `TMPDIR`, or `~/.cache/nsh-benchs-test-tmp`
/// where none is set (CI's runners), never `/tmp`.
fn temporary_root() -> std::path::PathBuf {
    let root = std::env::var_os("TMPDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            // Windows names the home `USERPROFILE`.
            std::path::PathBuf::from(
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .expect("HOME or USERPROFILE"),
            )
            .join(".cache/nsh-benchs-test-tmp")
        });
    assert!(root.is_absolute() && !root.starts_with("/tmp"));
    root
}
