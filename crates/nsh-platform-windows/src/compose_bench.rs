//! A benchmark of the frames that change how many layers a window's
//! composition has ([`crate::compose`]). In a window of 3840 × 2160 pixels,
//! composed items come in front of translucent content, which then goes into
//! a layer, and go again: 0 → 1, 1 → 2, 2 → 1 and 1 → 0 layers, round after
//! round. For each change it prints how long its frame took on the window's
//! thread, how long the frames it caused took in all (the frame and the
//! ones it asked for while DWM composed it), and how many frames it asked
//! for that way (`WM_NSH_PAINT`: the second step of a change, none on a
//! window that waits for the composition instead). It does so for changes
//! one right after the other, then with three frames between them (a layer
//! takes its spare swap chain again only then); then it prints the frames of
//! a window whose layers stay as they are, and the peak memory of the
//! process and of the graphics adapter.
//!
//! The window shows, without taking the focus: a hidden one does not paint
//! what it asks for. Each frame is painted as the window paints one it asked
//! for: the `WM_PAINT` the change queued is let go first, or it would draw
//! the frame again.
//!
//! Ignored by default: run it in release on a Windows desktop, on the code
//! to compare.
//!
//! ```text
//! cargo test -p nsh-platform-windows --release --lib compose_bench -- --ignored --nocapture
//! ```

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use nsh_core::{Color, ViewKind};
use windows::{
    Win32::{
        Graphics::{
            DirectComposition::IDCompositionVisual2,
            Dwm::DwmFlush,
            Dxgi::{
                DXGI_MEMORY_SEGMENT_GROUP, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
                DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, IDXGIAdapter3, IDXGIDevice,
            },
            Gdi::ValidateRect,
        },
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        },
        UI::WindowsAndMessaging::{
            DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SW_SHOWNOACTIVATE,
            ShowWindow, TranslateMessage,
        },
    },
    core::Interface,
};

use crate::view::{Hosted, Native, NshView};

/// The window's size, in pixels at 100 %.
const SIZE: (i32, i32) = (3840, 2160);
/// Rounds measured, after one to warm up.
const ROUNDS: usize = 40;
/// The frames between changes in the second pass: more than the two after
/// which a layer takes its spare swap chain again.
const GAP: usize = 3;

/// A composed item: a visual of its own, nothing drawn.
struct Composed(IDCompositionVisual2);

impl Hosted for Composed {
    fn draw(&self, _cx: &mut crate::render::DrawCx<'_>, _size: (f32, f32)) {}
    fn composed(&self) -> bool {
        true
    }
    fn visual(&self) -> Option<IDCompositionVisual2> {
        Some(self.0.clone())
    }
}

#[test]
#[ignore = "a benchmark: run it in release on a Windows desktop"]
fn layer_changes() {
    let Ok(gfx) = crate::gfx::get() else {
        println!("compose_bench: no graphics device");
        return;
    };
    let app = crate::app::AppView::new(
        None,
        crate::app::AppOptions {
            size: SIZE,
            skip_taskbar: true,
            ..Default::default()
        },
    )
    .unwrap();
    // SAFETY: the benchmark's own window, shown without the focus.
    let _ = unsafe { ShowWindow(app.hwnd(), SW_SHOWNOACTIVATE) };
    assert!(
        crate::window::is_paintable(app.hwnd()),
        "the window paints what it asks for"
    );
    let surface = app.surface().clone();
    // Kept for the whole run: the window keeps its composition with no
    // composed item in it too.
    let composition = surface.compose().unwrap();
    let (width, height) = surface.pixel_size();
    let scale = surface.scale();
    let (w, h) = (width as f32 / scale, height as f32 / scale);
    surface.root.state_mut().frame = crate::geom::rect(0.0, 0.0, w, h);
    let view = |id: u32, frame, color: Option<Color>| {
        let view = NshView::new(id, ViewKind::View);
        let mut state = view.state_mut();
        state.frame = frame;
        if let Some(color) = color {
            state.style.background_color = color;
        }
        drop(state);
        view
    };
    let background = view(
        10,
        crate::geom::rect(0.0, 0.0, w, h),
        Some(Color::rgba(245, 245, 245, 255)),
    );
    background.insert_before(&surface.root, None);
    // Translucent, so that what shows twice for a frame would show.
    let contents = [
        view(
            11,
            crate::geom::rect(0.0, 0.0, w * 0.75, h * 0.75),
            Some(Color::rgba(37, 99, 235, 160)),
        ),
        view(
            12,
            crate::geom::rect(w * 0.25, h * 0.25, w * 0.75, h * 0.75),
            Some(Color::rgba(220, 38, 38, 160)),
        ),
    ];
    for content in &contents {
        content.insert_before(&surface.root, None);
    }
    let items: Vec<NshView> = (0..2)
        .map(|i| {
            let frame = crate::geom::rect(100.0 + 600.0 * i as f32, 100.0, 480.0, 270.0);
            let item = view(20 + i as u32, frame, None);
            // SAFETY: a visual on the window's own composition device.
            let visual = unsafe { composition.device().CreateVisual() }.unwrap();
            item.state_mut().natives.push(Native {
                item: Rc::new(Composed(visual)) as Rc<dyn Hosted>,
                rect: crate::geom::rect(0.0, 0.0, 480.0, 270.0),
            });
            item
        })
        .collect();
    // An item goes in front of its content, which then goes into a layer.
    let add = |i: usize| items[i].insert_before(&surface.root, Some(&contents[i]));
    let remove = |i: usize| items[i].unparent();
    let steps: [(&str, &dyn Fn()); 4] = [
        ("0 → 1", &|| add(0)),
        ("1 → 2", &|| add(1)),
        ("2 → 1", &|| remove(1)),
        ("1 → 0", &|| remove(0)),
    ];
    let hwnd = app.hwnd();
    // A frame as the window paints one it asked for (`WM_NSH_PAINT`): the
    // `WM_PAINT` queued by what changed would only draw it again.
    let paint = || {
        // SAFETY: a plain call on the benchmark's own window.
        let _ = unsafe { ValidateRect(Some(hwnd), None) };
        surface.paint();
    };
    // A frame of the whole window with nothing changed.
    let again = || {
        surface.invalidate_damage();
        paint();
    };
    let mut memory = Memory::new(&gfx);
    paint();
    settle();
    memory.sample();
    let at_start = memory.clone();
    let mut passes = Vec::new();
    for gap in [0, GAP] {
        let mut changes: Vec<Vec<(Duration, Duration, usize)>> = vec![Vec::new(); steps.len()];
        for round in 0..=ROUNDS {
            for (index, (_, change)) in steps.iter().enumerate() {
                change();
                let started = Instant::now();
                paint();
                let frame = started.elapsed();
                let (waited, asked) = settle_counting();
                memory.sample();
                if round > 0 {
                    changes[index].push((frame, frame + waited, asked));
                }
                for _ in 0..gap {
                    again();
                    settle();
                }
            }
        }
        passes.push((gap, changes));
    }
    // A window whose layers stay as they are: one layer, painted again.
    add(0);
    paint();
    settle();
    let mut steady = Vec::with_capacity(ROUNDS);
    for _ in 0..ROUNDS {
        let started = Instant::now();
        again();
        steady.push(started.elapsed());
        settle();
        memory.sample();
    }
    println!(
        "compose_bench: a window of {width} × {height} pixels, {ROUNDS} rounds (ms: p50 / p95 / max)"
    );
    for (gap, changes) in &passes {
        println!("  {gap} frames between changes:");
        for ((name, _), measured) in steps.iter().zip(changes) {
            let frames: Vec<Duration> = measured.iter().map(|m| m.0).collect();
            let caused: Vec<Duration> = measured.iter().map(|m| m.1).collect();
            let asked: usize = measured.iter().map(|m| m.2).sum();
            println!(
                "    {name} layers: its frame {}; the frames it caused {}; frames it asked for {asked} in {} changes",
                spread(&frames),
                spread(&caused),
                measured.len()
            );
        }
    }
    println!("  1 layer, no change: a frame {}", spread(&steady));
    println!(
        "  memory, peak (at start): process private {:.1} MB ({:.1} MB), adapter local {:.1} MB ({:.1} MB), non-local {:.1} MB ({:.1} MB)",
        mb(memory.process_peak()),
        mb(at_start.private),
        mb(memory.local),
        mb(at_start.local),
        mb(memory.non_local),
        mb(at_start.non_local),
    );
    app.stop();
    // SAFETY: the benchmark's own window.
    let _ = unsafe { DestroyWindow(app.hwnd()) };
    drop(composition);
}

/// Lets DWM compose three times, running the frames the window asks for
/// meanwhile; the time those frames took.
fn settle() -> Duration {
    settle_counting().0
}

/// [`settle`], and how many frames the window asked for
/// (`WM_NSH_PAINT`).
fn settle_counting() -> (Duration, usize) {
    let (mut frames, mut asked) = (Duration::ZERO, 0);
    for _ in 0..3 {
        // SAFETY: a plain call; it returns after DWM's next composition.
        let _ = unsafe { DwmFlush() };
        let started = Instant::now();
        asked += pump();
        frames += started.elapsed();
    }
    (frames, asked)
}

/// Runs the messages queued; how many asked for a frame.
fn pump() -> usize {
    let mut msg = MSG::default();
    let mut asked = 0;
    // SAFETY: dispatching messages taken from this thread's queue.
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            asked += usize::from(msg.message == crate::window::WM_NSH_PAINT);
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    asked
}

/// The peak memory seen (bytes).
#[derive(Clone)]
struct Memory {
    adapter: Option<IDXGIAdapter3>,
    private: usize,
    local: u64,
    non_local: u64,
}

impl Memory {
    fn new(gfx: &crate::gfx::Gfx) -> Memory {
        let adapter = gfx
            .d3d
            .cast::<IDXGIDevice>()
            .ok()
            // SAFETY: a plain query of a live device.
            .and_then(|device| unsafe { device.GetAdapter() }.ok())
            .and_then(|adapter| adapter.cast::<IDXGIAdapter3>().ok());
        Memory {
            adapter,
            private: 0,
            local: 0,
            non_local: 0,
        }
    }

    fn sample(&mut self) {
        self.private = self.private.max(process().PagefileUsage);
        let Some(adapter) = &self.adapter else {
            return;
        };
        let usage = |group: DXGI_MEMORY_SEGMENT_GROUP| {
            let mut info = Default::default();
            // SAFETY: a plain query of a live adapter into a local value.
            unsafe { adapter.QueryVideoMemoryInfo(0, group, &mut info) }
                .map_or(0, |()| info.CurrentUsage)
        };
        self.local = self.local.max(usage(DXGI_MEMORY_SEGMENT_GROUP_LOCAL));
        self.non_local = self
            .non_local
            .max(usage(DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL));
    }

    /// The most private memory the process committed in the run.
    fn process_peak(&self) -> usize {
        process().PeakPagefileUsage.max(self.private)
    }
}

fn process() -> PROCESS_MEMORY_COUNTERS {
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: the current process's pseudo handle; a local out value of the
    // size given.
    let _ = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    counters
}

fn mb(bytes: impl TryInto<u64>) -> f64 {
    bytes.try_into().unwrap_or(0) as f64 / (1024.0 * 1024.0)
}

/// `p50 / p95 / max` of `times`, in milliseconds.
fn spread(times: &[Duration]) -> String {
    let mut ms: Vec<f64> = times.iter().map(|t| t.as_secs_f64() * 1000.0).collect();
    ms.sort_by(f64::total_cmp);
    let at = |q: f64| {
        ms.get(((ms.len() as f64 - 1.0) * q).round() as usize)
            .copied()
    };
    match (at(0.5), at(0.95), ms.last()) {
        (Some(p50), Some(p95), Some(max)) => format!("{p50:.2} / {p95:.2} / {max:.2}"),
        _ => "-".into(),
    }
}
