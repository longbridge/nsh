//! Benchmarks of the frames that change how many layers a window's
//! composition has ([`crate::compose`]). In a window of 3840 × 2160 pixels,
//! composed items come in front of translucent content, which then goes into
//! a layer, and go again: 0 → 1, 1 → 2, 2 → 1 and 1 → 0 layers, round after
//! round, the changes one right after the other, then with three frames
//! between them.
//!
//! [`layer_changes`] prints, for each change, how long its frame took on the
//! window's thread, how long the frames it caused took in all (the frame and
//! the ones it asked for while DWM composed it), and how many frames it asked
//! for that way (`WM_NSH_PAINT`); then the frames of a window whose layers
//! stay as they are, and the peak memory of the process and of the graphics
//! adapter.
//!
//! [`layer_changes_on_screen`] records what the screen shows, frame by frame,
//! at points of the translucent content while the layers change (Desktop
//! Duplication; where it is not available, such as in a remote session or
//! on a software adapter, the screen copied once after each composition,
//! which may miss frames), and prints
//! for each change how many frames showed content missing (the background
//! where it is) or shown twice (darker than it is). The window moves to the
//! top left of its monitor, above the others, no larger than the monitor:
//! keep the pointer and other windows off it. The process is made aware of
//! each monitor's DPI for it, so that the window's pixels are the screen's,
//! and the window shows without DWM's animation; the screen is read once it
//! shows whole.
//!
//! [`first_and_last_layer_on_screen`] records the same for the first layer
//! coming and the last going alone, many more times.
//!
//! The window shows, without taking the focus: a hidden one does not paint
//! what it asks for. Each frame is painted as the window paints one it asked
//! for: the `WM_PAINT` the change queued is let go first, or it would draw
//! the frame again.
//!
//! Ignored by default: run them in release on a Windows desktop, on the code
//! to compare.
//!
//! ```text
//! cargo test -p nsh-platform-windows --release --lib compose_bench::layer_changes -- --ignored --nocapture --exact
//! cargo test -p nsh-platform-windows --release --lib compose_bench::layer_changes_on_screen -- --ignored --nocapture
//! cargo test -p nsh-platform-windows --release --lib compose_bench::first_and_last_layer_on_screen -- --ignored --nocapture
//! ```

use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_core::{Color, ViewKind};
use windows::{
    Win32::{
        Foundation::{POINT, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_FLAG, D3D11_MAP_READ,
                D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11DeviceContext, ID3D11Texture2D,
            },
            DirectComposition::IDCompositionVisual2,
            Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute},
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_WAIT_TIMEOUT,
                DXGI_MEMORY_SEGMENT_GROUP, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
                DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter3,
                IDXGIDevice, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
            },
            Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CreateCompatibleDC,
                CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC,
                GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO,
                MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject, ValidateRect,
            },
        },
        System::{
            Performance::QueryPerformanceCounter,
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        },
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            WindowsAndMessaging::{
                DestroyWindow, DispatchMessageW, GetClientRect, HWND_TOPMOST, MSG, PM_REMOVE,
                PeekMessageW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetWindowPos, ShowWindow,
                TranslateMessage,
            },
        },
    },
    core::Interface,
};

use crate::view::{Hosted, Native, NshView};

/// The window's size, in pixels at 100 %.
const SIZE: (i32, i32) = (3840, 2160);
/// Rounds measured, after one to warm up.
const ROUNDS: usize = 40;
/// The frames between changes in the second pass.
const GAP: usize = 3;
/// The changes of a round, in order ([`Scene::change`]).
const STEPS: [&str; 4] = ["0 → 1", "1 → 2", "2 → 1", "1 → 0"];
/// The rounds of the first layer coming and the last going alone
/// ([`first_and_last_layer_on_screen`]).
const FIRST_AND_LAST_ROUNDS: usize = 200;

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

/// The benchmarks' window: a light background, a translucent blue panel
/// and a red one over it, and two composed items, each of which comes in
/// front of a panel (which then goes into a layer) and goes again.
struct Scene {
    app: Rc<crate::app::AppView>,
    surface: Rc<crate::surface::Surface>,
    /// Kept for the whole run: the window keeps its composition with no
    /// composed item in it too.
    composition: Rc<crate::compose::Composition>,
    contents: [NshView; 2],
    items: [NshView; 2],
    /// The window's size in points.
    size: (f32, f32),
}

impl Scene {
    /// Shows the window; `fit`: for the screen to be read, at the top left
    /// of its monitor, above the other windows, no larger than the monitor,
    /// in a process aware of each monitor's DPI (the window's pixels are the
    /// screen's), and without DWM's animation as it shows.
    fn new(fit: bool) -> Scene {
        if fit {
            // SAFETY: a plain call, before the window is made; it fails, and
            // changes nothing, when the process has its DPI awareness already.
            let _ = unsafe {
                SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
            };
        }
        let app = crate::app::AppView::new(
            None,
            crate::app::AppOptions {
                size: SIZE,
                skip_taskbar: true,
                ..Default::default()
            },
        )
        .unwrap();
        let hwnd = app.hwnd();
        if fit {
            let off: i32 = 1;
            // SAFETY: a BOOL-sized attribute value, on the benchmark's own
            // window.
            let _ = unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_TRANSITIONS_FORCEDISABLED,
                    &off as *const i32 as *const _,
                    size_of::<i32>() as u32,
                )
            };
        }
        // SAFETY: the benchmark's own window, shown without the focus.
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        if fit {
            let mut monitor = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: plain calls on the benchmark's own window, into a
            // local value of the size given.
            unsafe {
                let _ = GetMonitorInfoW(
                    MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                    &mut monitor,
                );
                let area = monitor.rcMonitor;
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    area.left,
                    area.top,
                    (area.right - area.left).min(SIZE.0),
                    (area.bottom - area.top).min(SIZE.1),
                    SWP_NOACTIVATE,
                );
            }
            pump();
        }
        assert!(
            crate::window::is_paintable(hwnd),
            "the window paints what it asks for"
        );
        let surface = app.surface().clone();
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
        let items = [0, 1].map(|i| {
            let frame = crate::geom::rect(100.0 + 600.0 * i as f32, 100.0, 480.0, 270.0);
            let item = view(20 + i as u32, frame, None);
            // SAFETY: a visual on the window's own composition device.
            let visual = unsafe { composition.device().CreateVisual() }.unwrap();
            item.state_mut().natives.push(Native {
                item: Rc::new(Composed(visual)) as Rc<dyn Hosted>,
                rect: crate::geom::rect(0.0, 0.0, 480.0, 270.0),
            });
            item
        });
        Scene {
            app,
            surface,
            composition,
            contents,
            items,
            size: (w, h),
        }
    }

    /// Change `step` of [`STEPS`]: an item goes in front of its panel,
    /// which then goes into a layer, or goes again.
    fn change(&self, step: usize) {
        match step {
            0 | 1 => self.items[step].insert_before(&self.surface.root, Some(&self.contents[step])),
            2 => self.items[1].unparent(),
            _ => self.items[0].unparent(),
        }
    }

    /// A frame as the window paints one it asked for (`WM_NSH_PAINT`): the
    /// `WM_PAINT` queued by what changed would only draw it again.
    fn paint(&self) {
        // SAFETY: a plain call on the benchmark's own window.
        let _ = unsafe { ValidateRect(Some(self.app.hwnd()), None) };
        self.surface.paint();
    }

    /// A frame of the whole window with nothing changed.
    fn again(&self) {
        self.surface.invalidate_damage();
        self.paint();
    }

    fn close(self) {
        self.app.stop();
        // SAFETY: the benchmark's own window.
        let _ = unsafe { DestroyWindow(self.app.hwnd()) };
        drop(self.composition);
    }
}

#[test]
#[ignore = "a benchmark: run it in release on a Windows desktop"]
fn layer_changes() {
    let Ok(gfx) = crate::gfx::get() else {
        println!("compose_bench: no graphics device");
        return;
    };
    let scene = Scene::new(false);
    let (width, height) = scene.surface.pixel_size();
    let mut memory = Memory::new(&gfx);
    scene.paint();
    settle();
    memory.sample();
    let at_start = memory.clone();
    let mut passes = Vec::new();
    for gap in [0, GAP] {
        let mut changes: Vec<Vec<(Duration, Duration, usize)>> = vec![Vec::new(); STEPS.len()];
        for round in 0..=ROUNDS {
            for (step, measured) in changes.iter_mut().enumerate() {
                scene.change(step);
                let started = Instant::now();
                scene.paint();
                let frame = started.elapsed();
                let (waited, asked) = settle_counting();
                memory.sample();
                if round > 0 {
                    measured.push((frame, frame + waited, asked));
                }
                for _ in 0..gap {
                    scene.again();
                    settle();
                }
            }
        }
        passes.push((gap, changes));
    }
    // A window whose layers stay as they are: one layer, painted again.
    scene.change(0);
    scene.paint();
    settle();
    let mut steady = Vec::with_capacity(ROUNDS);
    for _ in 0..ROUNDS {
        let started = Instant::now();
        scene.again();
        steady.push(started.elapsed());
        settle();
        memory.sample();
    }
    println!(
        "compose_bench: a window of {width} × {height} pixels, {ROUNDS} rounds (ms: p50 / p95 / max)"
    );
    for (gap, changes) in &passes {
        println!("  {gap} frames between changes:");
        for (name, measured) in STEPS.iter().zip(changes) {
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
    scene.close();
}

/// Where the benchmark looks on screen, in the window's points: over the
/// blue panel alone, over both, over the red one alone, and over the
/// background alone.
const LOOK_AT: [(f32, f32); 4] = [(0.15, 0.6), (0.5, 0.5), (0.6, 0.9), (0.9, 0.1)];

#[test]
#[ignore = "a benchmark: run it in release on a Windows desktop, off the pointer and other windows"]
fn layer_changes_on_screen() {
    on_screen(&[0, 1, 2, 3], &[0, GAP], ROUNDS + 1);
}

/// 0 → 1 and 1 → 0 layers alone, [`FIRST_AND_LAST_ROUNDS`] times each, one
/// frame let compose between them: where the window's own swap chain gives
/// part of its picture to the first layer, or takes it back from the last.
#[test]
#[ignore = "a benchmark: run it in release on a Windows desktop, off the pointer and other windows"]
fn first_and_last_layer_on_screen() {
    on_screen(&[0, 3], &[0], FIRST_AND_LAST_ROUNDS);
}

/// Records the screen while the window makes `steps` of [`STEPS`], in
/// order, `rounds` times with each count of frames of `gaps` between them,
/// and prints for each change and gap how many frames showed content
/// missing or shown twice.
fn on_screen(steps: &[usize], gaps: &[usize], rounds: usize) {
    if crate::gfx::get().is_err() {
        println!("compose_bench: no graphics device");
        return;
    }
    let scene = Scene::new(true);
    let hwnd = scene.app.hwnd();
    let (w, h) = scene.size;
    let scale = scene.surface.scale();
    let points: Vec<(i32, i32)> = LOOK_AT
        .iter()
        .map(|(x, y)| {
            let mut at = POINT {
                x: (x * w * scale) as i32,
                y: (y * h * scale) as i32,
            };
            // SAFETY: a plain call on the benchmark's own window.
            let _ = unsafe { ClientToScreen(hwnd, &mut at) };
            (at.x, at.y)
        })
        .collect();
    let mut client = RECT::default();
    // SAFETY: a plain call on the benchmark's own window.
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    scene.paint();
    // Shown whole: a window still fading in (where DWM animates it all the
    // same) shows the panels lighter than they are, and every frame after
    // it would count as content shown twice.
    std::thread::sleep(Duration::from_secs(1));
    pump();
    settle();
    settle();
    // As the screen shows it with no layers: the panels drawn once, over
    // the background.
    let Some(shown) = Screen::new(&points).and_then(|screen| screen.read()) else {
        println!("compose_bench: the screen cannot be read");
        scene.close();
        return;
    };
    let stop = Arc::new(AtomicBool::new(false));
    let recorder = {
        let (points, stop) = (points.clone(), stop.clone());
        std::thread::spawn(move || record(&points, &stop))
    };
    // Let the recorder start before the first change.
    settle();
    let mut marks: Vec<(usize, usize, i64)> = Vec::new();
    for &gap in gaps {
        for _ in 0..rounds {
            for &step in steps {
                marks.push((gap, step, ticks()));
                scene.change(step);
                scene.paint();
                settle();
                for _ in 0..gap {
                    scene.again();
                    settle();
                }
            }
        }
    }
    let end = ticks();
    stop.store(true, Ordering::Release);
    let recording = recorder.join().unwrap();
    println!(
        "compose_bench: on screen, a window of {} × {} pixels, {rounds} rounds; read by {}; at {:?} it showed {:?}",
        client.right - client.left,
        client.bottom - client.top,
        recording.how,
        points,
        shown
    );
    if let Some(err) = &recording.error {
        println!("  the recording stopped: {err}");
    }
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 12);
    let background = shown[3];
    let mut shown_wrong = 0;
    for &gap in gaps {
        println!("  {gap} frames between changes:");
        for &step in steps {
            let (mut frames, mut missing, mut twice, mut lost) = (0, 0, 0, 0);
            for (at, mark) in marks.iter().enumerate() {
                if (mark.0, mark.1) != (gap, step) {
                    continue;
                }
                let until = marks.get(at + 1).map_or(end, |next| next.2);
                for shot in recording
                    .shots
                    .iter()
                    .filter(|s| s.at >= mark.2 && s.at < until)
                {
                    frames += 1;
                    lost += shot.missed;
                    let panels = &shot.pixels[..3];
                    if panels.iter().any(|p| near(*p, background)) {
                        missing += 1;
                    } else if panels.iter().zip(&shown).any(|(p, s)| !near(*p, *s)) {
                        twice += 1;
                    }
                }
            }
            shown_wrong += missing;
            println!(
                "    {} layers: {frames} frames read, {missing} with content missing, {twice} with content shown twice, {lost} composed frames not read",
                STEPS[step]
            );
        }
    }
    println!("  frames with content missing in all: {shown_wrong}");
    scene.close();
}

/// What a frame on screen showed at the points read.
struct Shot {
    /// When it was composed (or read, without Desktop Duplication): the
    /// performance counter.
    at: i64,
    /// The colors at the points.
    pixels: Vec<[u8; 3]>,
    /// The frames composed since the one read before that were not read.
    missed: u32,
}

/// The frames read until stopped.
struct Recording {
    how: &'static str,
    shots: Vec<Shot>,
    error: Option<windows::core::Error>,
}

/// The performance counter now.
fn ticks() -> i64 {
    let mut now = 0;
    // SAFETY: a plain call into a local value.
    let _ = unsafe { QueryPerformanceCounter(&mut now) };
    now
}

/// Reads the screen at `points` frame by frame until `stop`: each frame the
/// desktop composes, with Desktop Duplication; else after each composition
/// (`DwmFlush`), with GDI, which may miss frames.
fn record(points: &[(i32, i32)], stop: &AtomicBool) -> Recording {
    let mut shots = Vec::new();
    let error = match Duplication::new(points) {
        Ok(duplication) => duplication.record(stop, &mut shots).err(),
        Err(err) => {
            println!(
                "compose_bench: no Desktop Duplication ({err}): reading the screen after each composition"
            );
            let Some(screen) = Screen::new(points) else {
                return Recording {
                    how: "nothing: the screen cannot be read",
                    shots,
                    error: None,
                };
            };
            while !stop.load(Ordering::Acquire) {
                // SAFETY: a plain call; it returns after DWM's next
                // composition.
                let _ = unsafe { DwmFlush() };
                // Timed once read: what it shows was composed by then, so a
                // change's frames are never put before the change.
                if let Some(pixels) = screen.read() {
                    shots.push(Shot {
                        at: ticks(),
                        pixels,
                        missed: 0,
                    });
                }
            }
            return Recording {
                how: "GDI after each composition",
                shots,
                error: None,
            };
        }
    };
    Recording {
        how: "Desktop Duplication",
        shots,
        error,
    }
}

/// The screen read with GDI: the smallest rectangle that holds the points,
/// copied at once into a bitmap of its own, so that all of them come from
/// the same frame.
struct Screen {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    selected: HGDIOBJ,
    /// The bitmap's rows: 32 bits a pixel, top down.
    bits: *const u8,
    area: RECT,
    /// The points, in the rectangle.
    points: Vec<(usize, usize)>,
}

impl Screen {
    fn new(points: &[(i32, i32)]) -> Option<Screen> {
        let left = points.iter().map(|p| p.0).min()?;
        let top = points.iter().map(|p| p.1).min()?;
        let right = points.iter().map(|p| p.0).max()? + 1;
        let bottom = points.iter().map(|p| p.1).max()? + 1;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: right - left,
                biHeight: -(bottom - top),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the screen's device context and objects made here, let go
        // of in `Drop` (or here, when one cannot be made).
        unsafe {
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            let mut bits = std::ptr::null_mut();
            let Ok(bitmap) =
                CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(memory);
                ReleaseDC(None, screen);
                return None;
            };
            let selected = SelectObject(memory, bitmap.into());
            Some(Screen {
                screen,
                memory,
                bitmap,
                selected,
                bits: bits as *const u8,
                area: RECT {
                    left,
                    top,
                    right,
                    bottom,
                },
                points: points
                    .iter()
                    .map(|&(x, y)| ((x - left) as usize, (y - top) as usize))
                    .collect(),
            })
        }
    }

    /// The colors at the points, as the screen shows them now.
    fn read(&self) -> Option<Vec<[u8; 3]>> {
        let width = (self.area.right - self.area.left) as usize;
        // SAFETY: one copy of the screen into the bitmap selected into
        // `memory`, finished (`GdiFlush`) before its rows are read, inside it.
        unsafe {
            BitBlt(
                self.memory,
                0,
                0,
                self.area.right - self.area.left,
                self.area.bottom - self.area.top,
                Some(self.screen),
                self.area.left,
                self.area.top,
                SRCCOPY,
            )
            .ok()?;
            let _ = GdiFlush();
            Some(
                self.points
                    .iter()
                    .map(|&(x, y)| {
                        let pixel = self.bits.add((y * width + x) * 4);
                        [*pixel.add(2), *pixel.add(1), *pixel]
                    })
                    .collect(),
            )
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: the objects made in `new`, the bitmap unselected first.
        unsafe {
            SelectObject(self.memory, self.selected);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.memory);
            ReleaseDC(None, self.screen);
        }
    }
}

/// Desktop Duplication of the monitor the points are on, and a texture of
/// one pixel per point to read them into.
struct Duplication {
    duplication: IDXGIOutputDuplication,
    context: ID3D11DeviceContext,
    read: ID3D11Texture2D,
    /// The points, on the monitor.
    points: Vec<(u32, u32)>,
}

impl Duplication {
    fn new(points: &[(i32, i32)]) -> windows::core::Result<Duplication> {
        // SAFETY: plain DXGI and Direct3D calls on objects made here, into
        // local values.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut adapter_index = 0;
            while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
                adapter_index += 1;
                // A software adapter (the Microsoft Basic Render Driver)
                // duplicates an output but gives no frames from it.
                if adapter.GetDesc1()?.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    continue;
                }
                let mut output_index = 0;
                while let Ok(output) = adapter.EnumOutputs(output_index) {
                    output_index += 1;
                    let area = output.GetDesc()?.DesktopCoordinates;
                    let on = |&(x, y): &(i32, i32)| {
                        x >= area.left && x < area.right && y >= area.top && y < area.bottom
                    };
                    if !points.iter().all(on) {
                        continue;
                    }
                    let (mut device, mut context) = (None, None);
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        Default::default(),
                        D3D11_CREATE_DEVICE_FLAG(0),
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )?;
                    let (Some(device), Some(context)) = (device, context) else {
                        continue;
                    };
                    let duplication = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
                    let desc = D3D11_TEXTURE2D_DESC {
                        Width: points.len() as u32,
                        Height: 1,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                    };
                    let mut read = None;
                    device.CreateTexture2D(&desc, None, Some(&mut read))?;
                    let Some(read) = read else {
                        continue;
                    };
                    return Ok(Duplication {
                        duplication,
                        context,
                        read,
                        points: points
                            .iter()
                            .map(|&(x, y)| ((x - area.left) as u32, (y - area.top) as u32))
                            .collect(),
                    });
                }
            }
        }
        Err(windows::core::Error::new(
            windows::Win32::Foundation::E_FAIL,
            "no hardware adapter's output shows the points",
        ))
    }

    /// Reads each frame the desktop composes until `stop`.
    fn record(&self, stop: &AtomicBool, shots: &mut Vec<Shot>) -> windows::core::Result<()> {
        while !stop.load(Ordering::Acquire) {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut desktop = None;
            // SAFETY: plain calls on the live duplication, into local
            // values; each frame taken is let go.
            match unsafe {
                self.duplication
                    .AcquireNextFrame(50, &mut info, &mut desktop)
            } {
                Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
                Err(err) => return Err(err),
                Ok(()) => {}
            }
            let read = match desktop {
                Some(desktop) if info.LastPresentTime != 0 => self.read(&desktop),
                _ => Ok(Vec::new()),
            };
            // SAFETY: lets go of the frame taken above.
            unsafe { self.duplication.ReleaseFrame()? };
            let pixels = read?;
            if !pixels.is_empty() {
                shots.push(Shot {
                    at: info.LastPresentTime,
                    pixels,
                    missed: info.AccumulatedFrames.saturating_sub(1),
                });
            }
        }
        Ok(())
    }

    /// The colors of `desktop` (a frame taken) at the points.
    fn read(
        &self,
        desktop: &windows::Win32::Graphics::Dxgi::IDXGIResource,
    ) -> windows::core::Result<Vec<[u8; 3]>> {
        let frame: ID3D11Texture2D = desktop.cast()?;
        // SAFETY: plain calls on live textures of this device: one pixel
        // each, inside the frame, into one of the texture read, mapped and
        // unmapped here.
        unsafe {
            for (i, &(x, y)) in self.points.iter().enumerate() {
                let pixel = D3D11_BOX {
                    left: x,
                    top: y,
                    front: 0,
                    right: x + 1,
                    bottom: y + 1,
                    back: 1,
                };
                self.context.CopySubresourceRegion(
                    &self.read,
                    0,
                    i as u32,
                    0,
                    0,
                    &frame,
                    0,
                    Some(&pixel),
                );
            }
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&self.read, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let bytes =
                std::slice::from_raw_parts(mapped.pData as *const u8, self.points.len() * 4);
            let pixels = bytes.chunks(4).map(|p| [p[2], p[1], p[0]]).collect();
            self.context.Unmap(&self.read, 0);
            Ok(pixels)
        }
    }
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
