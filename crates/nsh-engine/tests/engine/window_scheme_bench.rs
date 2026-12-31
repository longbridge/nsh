//! Benchmark of a window's own color scheme (`colorScheme`): 1,000 rows
//! styled by classes with `dark:` variants and a Rust component reading the
//! theme's colors, in the app's one window (`one`), in a second window that
//! follows the app (`second`), or in a second window with a scheme of its
//! own (`own`). It times creating the rows, switching the app's color
//! scheme with them shown, 100,000 reads of `theme()`'s background
//! resolved in the window's scheme, and 100,000 reads of TSX's
//! `colorScheme()`, `accentColor()` and `token("background")` each, made
//! in the window's content as its components make them; and gives the
//! process's peak memory.
//! The core runs as the engine runs it, on one thread with the app's JS, as
//! on macOS; nothing is drawn.
//!
//! Run each case in a process of its own, for its peak memory:
//! `cargo test --release -p nsh-engine --test engine window_scheme_bench::one -- --ignored --exact --nocapture`
//! (and `::second`, `::own`); the numbers are in `docs/dev/performance.md`.
//!
//! The instructions of making the rows and of switching the scheme, under
//! callgrind (`::one_turns`, `::second_turns`: those turns alone, fewer):
//! `valgrind --tool=callgrind --toggle-collect='*window_scheme_bench*make_rows*' <the engine test binary> window_scheme_bench::one_turns --ignored --exact`
//! (and `*switch_scheme*`), divided by the turns made ([`TURNS`]).

use std::time::{Duration, Instant};

use nsh_base::theme;
use nsh_core::{
    ApproxTextEngine, Core, Size,
    element::Registry,
    geometry::px,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_js::Host;

/// The module the app imports [`ThemeReads`] from.
const SPECIFIER: &str = "bench/scheme";

/// What [`ThemeReads`] does.
#[derive(Debug, Clone, PartialEq, Props)]
pub(crate) struct ThemeReadsProps {
    /// How many times it reads the theme's background in the window's
    /// scheme.
    pub(crate) reads: Prop<u32>,
}

/// Reads `color(theme().background)` `reads` times, as a component of
/// `nsh/base` resolves its colors, and shows what it read.
#[component]
pub(crate) fn ThemeReads(props: ThemeReadsProps) -> impl IntoElement {
    let reads = props.reads;
    text(move || {
        let mut sum = 0u64;
        for _ in 0..reads.get() {
            let background = nsh_core::Color::from(color(theme().background));
            sum = sum.wrapping_add(u64::from(background.0));
        }
        format!("read {sum}")
    })
}

fn registry() -> Registry {
    let mut registry = Registry::ui_set(SPECIFIER);
    registry.register::<ThemeReads>();
    registry
}

/// The app of case `case`.
fn app(case: &str) -> String {
    let content = "<Content />";
    let (main, second) = match case {
        "one" => (content.to_owned(), String::new()),
        "second" => (
            "<View />".to_owned(),
            format!("<Window id=\"second\" title=\"Second\">{content}</Window>"),
        ),
        _ => (
            "<View />".to_owned(),
            format!(
                "<Window id=\"second\" title=\"Second\" colorScheme=\"dark\">{content}</Window>"
            ),
        ),
    };
    format!(
        r#"import {{ accentColor, colorScheme, mount, setColorScheme, signal, Text, token, View }} from "nsh";
import {{ Window }} from "nsh/desktop";
import {{ ThemeReads }} from "{SPECIFIER}";

const rows = signal(0);
const reads = signal(0);
const js = signal({{ what: "", n: 0 }});
(globalThis as any).bench = {{
  rows: (n: number) => rows.set(n),
  scheme: (s: "light" | "dark") => setColorScheme(s),
  reads: (n: number) => reads.set(n),
  js: (what: string, n: number) => js.set({{ what, n }}),
}};

// `n` reads of what `js` names, as a component in the window makes them.
function jsReads() {{
  const {{ what, n }} = js();
  let sum = 0;
  if (what === "scheme") {{
    for (let i = 0; i < n; i++) sum += colorScheme().length;
  }} else if (what === "accent") {{
    for (let i = 0; i < n; i++) sum += (accentColor() ?? "").length;
  }} else if (what === "token") {{
    for (let i = 0; i < n; i++) sum += String(token("background")).length;
  }}
  return `js ${{what}} ${{sum}}`;
}}

function Content() {{
  return (
    <View class="flex-1">
      <ThemeReads reads={{reads()}} />
      <Text>{{jsReads}}</Text>
      <View class="flex-1">
        {{() =>
          Array.from({{ length: rows() }}, (_, i) => (
            <View class="flex-row items-center gap-2 px-3 py-1 bg-white dark:bg-zinc-900 border-b border-zinc-200 dark:border-zinc-800">
              <Text class="text-sm text-zinc-900 dark:text-zinc-100">{{`Row ${{i}}`}}</Text>
            </View>
          ))}}
      </View>
    </View>
  );
}}

mount(() => (
  <Window id="main">
    {main}
    {second}
  </Window>
));
"#
    )
}

fn bytecode(case: &str) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!(
        "nsh-window-scheme-bench-{}-{case}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("App.tsx"), app(case)).unwrap();
    let ui_sets = [registry()];
    let bundle = nsh_bundler::bundle(&nsh_bundler::BundleOptions {
        entry: dir.join("App.tsx"),
        minify: false,
        split: false,
        ui_sets: ui_sets.iter().map(Into::into).collect(),
        ..Default::default()
    })
    .unwrap();
    nsh_js::compile_bytecode_with(
        &bundle.code,
        true,
        &ui_sets.iter().map(Into::into).collect::<Vec<_>>(),
    )
    .unwrap()
}

struct App {
    host: Host,
    core: Core<ApproxTextEngine>,
    ops: Vec<nsh_core::Op>,
    /// The core's part of the last turn.
    native: Duration,
}

impl App {
    fn new() -> Self {
        let window = Size::new(px(1280.0), px(800.0));
        let environment = nsh_js::Environment {
            window,
            os: Os::MacOs,
            idiom: Idiom::Desktop,
            ..Default::default()
        };
        let host = Host::with_options(nsh_js::HostOptions {
            ui_sets: vec![registry()],
            ..Default::default()
        })
        .unwrap();
        // The runtime reads the environment while it loads.
        host.set_environment(&environment);
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_components(registry());
        core.set_environment(nsh_core::element::Environment {
            window,
            os: Os::MacOs,
            idiom: Idiom::Desktop,
            ..Default::default()
        });
        Self {
            host,
            core,
            ops: Vec::new(),
            native: Duration::ZERO,
        }
    }

    /// Runs `script`, then applies its ops and commits: the time of the
    /// whole turn.
    fn turn(&mut self, script: &str) -> Duration {
        let t = Instant::now();
        assert!(self.host.eval_script("bench", script).is_ok(), "{script}");
        self.host.run_jobs();
        self.ops.extend(self.host.take_ops().ops);
        let native = Instant::now();
        for op in self.ops.drain(..) {
            self.core.apply(op).unwrap();
        }
        let _ = self.core.commit();
        self.native = native.elapsed();
        t.elapsed()
    }
}

/// `min / median`.
fn stats(mut v: Vec<Duration>) -> String {
    v.sort();
    format!("{:?} / {:?}", v[0], v[v.len() / 2])
}

/// The process's peak resident memory, in MiB.
fn peak_mib() -> f64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: fills the struct it is given.
    let usage = unsafe {
        libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr());
        usage.assume_init()
    };
    // Bytes on macOS, KiB on Linux.
    let bytes = if cfg!(target_os = "macos") {
        usage.ru_maxrss as f64
    } else {
        usage.ru_maxrss as f64 * 1024.0
    };
    bytes / (1024.0 * 1024.0)
}

/// The turn that makes the 1,000 rows: a function of its own, which
/// callgrind counts the instructions of.
#[inline(never)]
fn make_rows(app: &mut App) -> Duration {
    app.turn("bench.rows(1000)")
}

/// The turn that switches the app's scheme with the rows shown (to dark,
/// else light), as [`make_rows`].
#[inline(never)]
fn switch_scheme(app: &mut App, dark: bool) -> Duration {
    app.turn(if dark {
        "bench.scheme(\"dark\")"
    } else {
        "bench.scheme(\"light\")"
    })
}

/// The app of case `case`, loaded and drawn once.
fn started(case: &str) -> App {
    let code = bytecode(case);
    let mut app = App::new();
    assert!(app.host.eval_bytecode(&code).is_ok());
    app.turn("0");
    app
}

fn run(case: &str) {
    let t = Instant::now();
    let mut app = started(case);
    let first = t.elapsed();
    let (mut create, mut create_core) = (Vec::new(), Vec::new());
    for _ in 0..20 {
        create.push(make_rows(&mut app));
        create_core.push(app.native);
        app.turn("bench.rows(0)");
    }
    app.turn("bench.rows(1000)");
    let mut switch = Vec::new();
    for i in 0..20 {
        switch.push(switch_scheme(&mut app, i % 2 == 0));
    }
    let mut reads = Vec::new();
    for i in 0..20 {
        reads.push(app.turn(&format!("bench.reads({})", 100_000 + i)));
    }
    // Before the TSX reads, which keep what they track.
    let peak = peak_mib();
    let mut js = Vec::new();
    for what in ["scheme", "accent", "token"] {
        let mut times = Vec::new();
        for i in 0..20 {
            times.push(app.turn(&format!("bench.js(\"{what}\", {})", 100_000 + i)));
        }
        js.push(stats(times));
    }
    println!(
        "{case:6} first frame {first:?}; 1,000 rows {} (core {}); switch the app's scheme {}; 100,000 theme reads {}; peak {:.1} MiB",
        stats(create),
        stats(create_core),
        stats(switch),
        stats(reads),
        peak
    );
    println!(
        "{case:6} 100,000 TSX reads: colorScheme() {}; accentColor() {}; token() {}; peak {:.1} MiB",
        js[0],
        js[1],
        js[2],
        peak_mib()
    );
}

/// How many times [`turns`] makes the rows, and switches the scheme.
const TURNS: usize = 10;

/// [`make_rows`] and [`switch_scheme`] [`TURNS`] times each, and nothing
/// else to time: for callgrind, which counts their instructions.
fn turns(case: &str) {
    let mut app = started(case);
    for _ in 0..TURNS {
        make_rows(&mut app);
        app.turn("bench.rows(0)");
    }
    app.turn("bench.rows(1000)");
    for i in 0..TURNS {
        switch_scheme(&mut app, i % 2 == 0);
    }
}

#[test]
#[ignore]
fn one() {
    run("one");
}

#[test]
#[ignore]
fn one_turns() {
    turns("one");
}

#[test]
#[ignore]
fn second_turns() {
    turns("second");
}

#[test]
#[ignore]
fn second() {
    run("second");
}

#[test]
#[ignore]
fn own() {
    run("own");
}
