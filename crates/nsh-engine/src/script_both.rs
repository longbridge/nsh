//! The VM of an app in a build with both runtimes (features `js-core` and
//! `nshs`): QuickJS's, or nshs's for a [`BundleCode::Nshs`]. What
//! `nsh test` runs on: the test file on QuickJS, the app it opens on either.

use std::{
    ops::Range,
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use nsh_core::{EventKind, EventPayload, JsonValue, NodeId, Op, TextEngine, time::Instant};

use crate::{
    AppErrorKind, Bundle, BundleCode, Chunk, Environment, HotUpdate, Limits, MountSink,
    script::{Js, NetworkQueue, RequestId, SystemConfig},
    script_nshs::Script as Ts,
};

/// An app's VM (one of an engine: its size does not matter).
#[allow(clippy::large_enum_variant)]
pub(crate) enum Script {
    Js(Js),
    Ts(Ts),
}

/// Methods both VMs have.
macro_rules! both {
    ($(fn $name:ident(&self $(, $arg:ident: $ty:ty)* $(,)?) $(-> $ret:ty)?;)*) => {
        $(pub(crate) fn $name(&self $(, $arg: $ty)*) $(-> $ret)? {
            match self {
                Script::Js(script) => script.$name($($arg),*),
                Script::Ts(script) => script.$name($($arg),*),
            }
        })*
    };
}

impl Script {
    #[allow(clippy::too_many_arguments, reason = "as each one's")]
    pub(crate) fn start<M: TextEngine + 'static>(
        bundle: &Bundle,
        limits: Limits,
        ui_sets: &[nsh_core::element::Registry],
        posts: nsh_core::element::Posts,
        env: &Environment,
        displays: &[nsh_core::desktop::Display],
        tokens: Arc<nsh_core::element::Tokens>,
        theme: nsh_core::element::ThemeTokens,
        text_engine: Rc<M>,
        stop: Arc<AtomicBool>,
        sink: Rc<dyn MountSink>,
        system: SystemConfig,
    ) -> Option<(Script, u128)> {
        macro_rules! start {
            ($vm:ident, $made:path) => {
                $vm::start(
                    bundle,
                    limits,
                    ui_sets,
                    posts,
                    env,
                    displays,
                    tokens,
                    theme,
                    text_engine,
                    stop,
                    sink,
                    system,
                )
                .map(|(script, us)| ($made(script), us))
            };
        }
        match bundle.code {
            BundleCode::Nshs { .. } | BundleCode::NshsPackage(_) => start!(Ts, Script::Ts),
            _ => start!(Js, Script::Js),
        }
    }

    both! {
        fn report(&self, sink: &dyn MountSink, kind: AppErrorKind, what: &str, message: &str);
        fn chunk(&self, chunk: Result<Chunk, (String, String)>);
        fn take_chunk_requests(&self, out: &mut Vec<String>);
        fn hot_update(&self, update: HotUpdate, sink: &dyn MountSink);
        fn dispatch_event(&self, id: NodeId, event: EventKind, payload: &EventPayload);
        fn deliver(&self, event: nsh_core::element::JsEvent);
        fn bind_list(&self, list: NodeId, binds: &[(u32, u32)]);
        fn list_item_key(&self, list: NodeId, index: u32) -> nsh_core::selection::ListItemKey;
        fn list_item_type(&self, list: NodeId, index: u32) -> u32;
        fn set_lazy_rows(&self, lazy: bool);
        fn host_event(&self, name: &str, data: JsonValue);
        fn host_reply(&self, id: u64, result: Result<JsonValue, String>);
        fn throw_module_fake(&self, id: u64, e: &nsh_core::element::Exception);
        fn animations_finished(&self, finished: &[nsh_core::animation::Finished]);
        fn take_ops(&self, out: &mut Vec<Op>, runs: &mut Vec<Range<usize>>);
        fn run_posted(&self);
        fn has_posted(&self) -> bool;
        fn has_pending_ops(&self) -> bool;
        fn next_timer(&self) -> Option<Instant>;
        fn run_timers(&self, now: Instant);
        fn run_system(&self);
        fn wants_frame(&self) -> bool;
        fn run_frame(&self, at: Instant);
        fn set_environment(&self, environment: &Environment);
        fn set_displays(&self, displays: &[nsh_core::desktop::Display]);
        fn set_fps_enabled(&self, enabled: bool);
        fn set_perf_stats(&self, stats: Option<&nsh_core::platform::PerfStats>);
        fn set_input_modality(&self, modality: nsh_core::platform::InputModality);
        fn set_appearance(&self, appearance: nsh_core::platform::Appearance);
        fn set_tokens(&self, tokens: Arc<nsh_core::element::Tokens>);
        fn set_theme_tokens(&self, theme: nsh_core::element::ThemeTokens);
        fn take_fonts(&self, out: &mut Vec<String>);
        fn take_network(&self, out: &mut NetworkQueue);
        fn fetch_event(&self, id: RequestId, event: crate::FetchEvent);
        fn fetch_refused(&self, id: RequestId, message: &str, url: &str);
        fn collect_garbage(&self);
        fn work_while_idle(&self) -> bool;
        fn has_released(&self) -> bool;
        fn trim_memory(&self);
        fn take_auto_gcs(&self) -> (u32, Duration);
        fn keeps_garbage(&self) -> bool;
        fn heap_usage(&self) -> (u64, u64);
        fn heap_bytes(&self) -> u64;
        fn fatal(&self) -> Option<String>;
        fn stop(&self, reason: String);
    }

    #[cfg(not(target_arch = "wasm32"))]
    both! {
        fn cut_off(&self) -> bool;
        fn install_extension_done(
            &self,
            request_id: u64,
            result: Result<crate::updates::RuntimeExtensionInstall, (String, Option<&'static str>)>,
        ) -> bool;
        fn on_extension_activated(&self, id: &str) -> Option<Arc<crate::updates::ExtensionTrial>>;
        fn on_extension_restored(&self, id: &str);
        fn cancel_extension_trials(&self, id: &str);
        fn finalize_extension_uninstall(&self, id: &str) -> bool;
        fn uninstall_extension_done(
            &self,
            request_id: u64,
            id: &str,
            result: Result<(), (String, Option<&'static str>)>,
        );
        fn mark_extension_state(&self, id: &str, state: nsh_core::runtime::ExtensionState);
        fn set_system_asset_base(&self, base: Option<nsh_core::image::AssetBase>);
    }
}
