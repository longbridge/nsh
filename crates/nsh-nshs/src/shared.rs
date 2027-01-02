//! What the host functions of an app share.

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use nsh_core::{NodeId, Op, Tag, platform::Environment};
use nshs::{Root, TsFunc};

use crate::{
    OnError, animation, bridge, calls, canvas, coverage, desktop, extensions, intl, keymap, limits,
    list, ui_sets, web,
};

/// The function the runtime gives events to: `(id, handler name, payload
/// as JSON)`.
pub(crate) type Dispatcher = TsFunc<(f64, String, String), ()>;

/// What decoding the props of an element takes. (Aligned to be read and
/// written at once: there is one for each element made.)
#[derive(Clone, Copy)]
#[repr(align(2))]
pub(crate) struct Element {
    pub(crate) tag: Tag,
    /// Whether the core has keys its `captureKeys` named.
    pub(crate) captures: bool,
}

impl From<Tag> for Element {
    fn from(tag: Tag) -> Self {
        Self {
            tag,
            captures: false,
        }
    }
}

/// What the host functions share with the [`App`](crate::App).
#[derive(Default)]
pub(crate) struct Shared {
    pub(crate) ops: Vec<Op>,
    /// Where in `ops` each update of a component's props begins and ends.
    pub(crate) runs: nsh_core::PropRuns,
    /// The elements made, for decoding their props.
    pub(crate) tags: rustc_hash::FxHashMap<NodeId, Element>,
    /// The static parts of the app's JSX that were made more than once
    /// (`keepTemplate`), and the one described last.
    pub(crate) templates: Vec<Rc<nsh_core::Template>>,
    pub(crate) template: nsh_core::Template,
    /// The nodes collected since the last [`App::take_ops`].
    pub(crate) released: Released,
    /// How many views were taken out since a collection for them
    /// ([`App::work_while_idle`]).
    pub(crate) removed: usize,
    /// The fewest elements there were since a collection was last asked for
    /// ([`App::work_while_idle`]), counted when it was and as some are freed.
    pub(crate) kept: usize,
    /// Told of the nodes collected, for what the runtime keeps by id.
    pub(crate) forget: Option<Root<TsFunc<(Vec<f64>,), ()>>>,
    pub(crate) dispatcher: Option<Root<Dispatcher>>,
    pub(crate) warned: std::collections::HashSet<String>,
    /// The UI sets' components.
    pub(crate) specs: Rc<ui_sets::Specs>,
    /// What the platform reports (`platform`, `colorScheme()`).
    pub(crate) env: Environment,
    /// Told when [`Shared::env`] changes (the runtime's signal).
    pub(crate) env_listener: Option<Root<TsFunc<(String,), ()>>>,
    /// Whether the platform's performance monitor measures
    /// (`fpsEnabled()`), and what it measured last (`perfStats()`, JSON).
    pub(crate) perf_monitor: bool,
    pub(crate) perf_stats: Option<String>,
    /// The design tokens `token()` reads: the app's theme's, then the
    /// core's (the embedding app's over them).
    pub(crate) tokens: Option<Arc<nsh_core::element::Tokens>>,
    /// The appearance the app set (`setColorScheme`, Rust's
    /// `set_color_scheme`): `colorScheme()` resolves the system's by it.
    pub(crate) appearance: nsh_core::platform::Appearance,
    /// What the user last gave the surface input with (`inputModality()`).
    pub(crate) input_modality: Option<&'static str>,
    /// What `appInfo()` reports (JSON).
    pub(crate) app_info: String,
    /// `nsh/desktop`'s part.
    pub(crate) desktop: desktop::Desktop,
    /// Puts the runtime's state right after the app's code was stopped, and
    /// whether it was.
    pub(crate) recover: Option<Root<TsFunc<(), ()>>>,
    /// Ends an update whose modules did not all run (`nsh:hot`).
    pub(crate) hot_failed: Option<Root<TsFunc<(), ()>>>,
    pub(crate) stopped: bool,
    /// What stops the app's code.
    pub(crate) budget: Rc<limits::Budget>,
    /// How a theme file is read, and the embedding app's tokens.
    pub(crate) theme: nsh_core::element::ThemeTokens,
    /// The most values a canvas's drawing may record.
    pub(crate) max_canvas_ops: usize,
    /// The theme file the app was built with.
    pub(crate) built_theme: Option<String>,
    /// What the app may do (`capabilities`).
    pub(crate) access: Arc<nsh_core::access::Access>,
    /// Wakes the engine (from any thread).
    pub(crate) wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Told what the app throws and does not catch.
    pub(crate) on_error: Option<OnError>,
    /// The embedding app's channel (`host`), when it has one.
    pub(crate) host: Option<Rc<dyn nsh_core::host_channel::HostBridge>>,
    /// Told of the embedding app's events and answers: `(kind, key,
    /// JSON)`, see [`App::host_event`].
    pub(crate) host_listener: Option<Root<HostListener>>,
    /// Whether an `<Each>` renders its rows as they come near
    /// ([`App::set_lazy_rows`]).
    pub(crate) lazy_rows: bool,
    /// The files of the event being dispatched (`brought_files`).
    pub(crate) brought: Vec<String>,
    /// And their bytes, of those it brings whole ([`crate::payload::files`]).
    pub(crate) brought_data: Vec<nsh_core::ImageData>,
    /// The UI sets' module functions, by module, name and whether it is a
    /// setter.
    pub(crate) functions: HashMap<String, HashMap<(String, bool), nsh_core::element::FunctionCall>>,
    /// The stand-ins `nsh test` gives module functions and static members of
    /// classes, by module (or class: [`ui_sets::class_key`]) and name.
    pub(crate) fakes: HashMap<(String, String), calls::StandIn>,
    /// The calls between Rust and TypeScript.
    pub(crate) calls: calls::Calls,
    /// What outlives such a call.
    pub(crate) bridge: Rc<bridge::Bridge>,
    /// The last call number given (0: none waits).
    pub(crate) last_call: u32,
    /// The UI sets' classes, by their sets and names ([`ui_sets::class_key`]).
    pub(crate) classes: HashMap<String, &'static nsh_core::element::ClassDef>,
    /// What canvas `measureText` measures with.
    pub(crate) canvas: canvas::Measurers,
    /// Runs the `requestAnimationFrame` callbacks (given how long ago the
    /// frame began, in ms), and tells whether any wait.
    pub(crate) frames: Option<Frames>,
    /// The URLs of the fonts imported, for the engine to load
    /// ([`App::take_fonts`]).
    pub(crate) fonts: Vec<String>,
    /// `nsh`'s animations (`runtime/animated.ts`).
    pub(crate) animations: animation::Animations,
    /// The native components' props bound to animated values, by element.
    pub(crate) bound_props: HashMap<(NodeId, String), nsh_core::animation::NodeId>,
    /// `keymap`'s bindings and action keymap (`runtime/keymap.ts`).
    pub(crate) keymap: keymap::Keymap,
    /// The app's translations (`nsh/i18n`).
    pub(crate) translations: nsh_core::i18n::Translations,
    /// Its languages and time zones (`Intl`).
    pub(crate) intl: Rc<RefCell<intl::IntlData>>,
    /// The web globals' requests (`fetch`).
    pub(crate) web: web::Web,
    /// The lists (`runtime/list.ts`).
    pub(crate) lists: list::Lists,
    /// `nsh/extensions`' part.
    pub(crate) extensions: extensions::Running,
    pub(crate) coverage: coverage::Counters,
}

impl Shared {
    /// The number of a call the core answers (never 0).
    pub(crate) fn next_call(&mut self) -> u32 {
        self.last_call = self.last_call.wrapping_add(1).max(1);
        self.last_call
    }
}

/// See [`Shared::released`]: apart from [`Shared`], which a host function
/// may be using when a collection runs.
pub(crate) type Released = Rc<RefCell<Vec<NodeId>>>;

/// What an element or text of the runtime holds (`ViewNode.held`): dropped
/// when it is collected, it has the core free the node, and those of its
/// template the runtime has no object for.
pub(crate) struct Held {
    /// The ids of the nodes: every other one.
    pub(crate) ids: std::ops::Range<NodeId>,
    pub(crate) released: Released,
}

impl Drop for Held {
    fn drop(&mut self) {
        let ids = self.ids.clone().step_by(2);
        self.released.borrow_mut().extend(ids);
    }
}

/// See [`Shared::frames`].
pub(crate) type Frames = (Root<TsFunc<(f64,), ()>>, Root<TsFunc<(), bool>>);

/// The function the runtime gives the embedding app's events (`"event"`,
/// the event's name) and answers (`"reply"` / `"error"`, the call's id) to,
/// with their data as JSON (an error's message).
pub(crate) type HostListener = TsFunc<(String, String), ()>;

impl Shared {
    pub(crate) fn warn(&mut self, message: String) {
        if self.warned.len() < 256 && self.warned.insert(message.clone()) {
            log::warn!(target: "js", "{message}");
        }
    }
}
