//! `nsh/base`'s resizable groups (`ResizablePanelGroup` / `ResizablePanel`
//! and `DockArea`'s splits built on them) mount, update props, and add or
//! remove panels without writing a signal in a component body or an effect:
//! debug builds warn of each such write.

use nsh_core::{EventKind, EventPayload, MountItem, platform::Os};
use nsh_engine::Environment;

use crate::{
    components::{shows, start_with, until},
    logs,
};

const APP: &str = r#"import { mount, signal, Text, View } from "nsh";
import { Button, DockArea, ResizablePanel, ResizablePanelGroup, type DockAreaLayout } from "nsh/base";
import { Window } from "nsh/desktop";

console.log("resizable app starts");

const axis = signal<"horizontal" | "vertical">("horizontal");
const leftSize = signal(220);
const showExtra = signal(false);
const dockLayout = signal<DockAreaLayout>({
  center: {
    type: "split" as const,
    axis: "vertical" as const,
    sizes: [300, 300],
    children: [
      {
        type: "split" as const,
        axis: "horizontal" as const,
        sizes: [400, 400],
        children: [
          { type: "tabs" as const, panels: ["top-left"], activeIndex: 0 },
          { type: "tabs" as const, panels: ["top-right"], activeIndex: 0 },
        ],
      },
      { type: "tabs" as const, panels: ["bottom"], activeIndex: 0 },
    ],
  },
});

mount(() => (
  <Window id="main">
    <View style={{ flex: 1 }}>
      <Button onPress={() => {
        axis.set("vertical");
        leftSize.set(260);
        showExtra.set(true);
      }}>
        <Text>Update</Text>
      </Button>
      <Button onPress={() => {
        showExtra.set(false);
      }}>
        <Text>Remove</Text>
      </Button>
      <ResizablePanelGroup axis={axis()} style={{ height: 200 }}>
        <ResizablePanel size={leftSize()} minSize={100}>
          <Text>Left</Text>
        </ResizablePanel>
        <ResizablePanel minSize={100}>
          <Text>Right</Text>
        </ResizablePanel>
        <If when={showExtra()}>
          <ResizablePanel minSize={80}>
            <Text>Extra</Text>
          </ResizablePanel>
        </If>
      </ResizablePanelGroup>
      <DockArea
        layout={dockLayout()}
        compact={false}
        style={{ flex: 1 }}
        renderPanel={(panel) => <Text>{panel.id}</Text>}
        renderTab={(tab) => <Text>{tab.panel}</Text>}
      />
      <Text>{showExtra() ? "Resizable updated" : "Resizable ready"}</Text>
    </View>
  </Window>
));
"#;

fn find_button_by_label(batches: &[nsh_core::MountBatch], label: &str) -> Option<u32> {
    let text_id = batches
        .iter()
        .flat_map(|b| &b.items)
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == label => Some(*id),
            _ => None,
        })?;
    batches
        .iter()
        .flat_map(|b| &b.items)
        .find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == text_id => Some(*parent),
            _ => None,
        })
}

#[test]
fn resizable_and_dock_mount_and_update_without_signal_write_warnings() {
    logs::capture();
    let (engine, rx) = start_with(
        APP,
        Environment {
            os: Os::MacOs,
            ..Environment::default()
        },
        None,
        None,
    );
    let batches = until(&rx, |b| shows(b, "Resizable ready"));
    assert!(
        batches.iter().any(|b| shows(b, "Resizable ready")),
        "the app mounted"
    );

    let update_btn = find_button_by_label(&batches, "Update").expect("Update button");
    engine
        .control()
        .dispatch_event(update_btn, EventKind::Press, EventPayload::None);
    let updated = until(&rx, |b| shows(b, "Resizable updated"));
    assert!(
        updated.iter().any(|b| shows(b, "Resizable updated")),
        "props updated and extra panel mounted"
    );

    let remove_btn = find_button_by_label(&batches, "Remove").expect("Remove button");
    engine
        .control()
        .dispatch_event(remove_btn, EventKind::Press, EventPayload::None);
    let removed = until(&rx, |b| shows(b, "Resizable ready"));
    assert!(
        removed.iter().any(|b| shows(b, "Resizable ready")),
        "extra panel unmounted"
    );

    // Only this engine's lines: the capture is shared by the whole binary.
    let warned =
        logs::lines_containing_on_thread_of("resizable app starts", "a signal was written in");
    assert!(warned.is_empty(), "{warned:?}");
}

fn find_divider(
    batches: &[nsh_core::MountBatch],
    axis: nsh_core::geometry::Axis,
) -> (u32, nsh_core::Bounds<nsh_core::Points>, Vec<u32>) {
    let mut frames = std::collections::HashMap::<u32, nsh_core::Bounds<nsh_core::Points>>::new();
    let mut parents = std::collections::HashMap::<u32, u32>::new();
    let mut handles = std::collections::HashSet::<u32>::new();
    for item in batches.iter().flat_map(|b| &b.items) {
        match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.role == nsh_core::AccessibilityRole::Splitter =>
            {
                handles.insert(*id);
            }
            MountItem::Frame { id, frame } => {
                frames.insert(*id, *frame);
            }
            MountItem::Insert { parent, child, .. } => {
                parents.insert(*child, *parent);
            }
            _ => {}
        }
    }
    let mut list: Vec<_> = handles
        .into_iter()
        .filter_map(|id| frames.get(&id).copied().map(|f| (id, f)))
        .collect();
    list.sort_by(|a, b| match axis {
        nsh_core::geometry::Axis::Horizontal => a.1.origin.x.0.total_cmp(&b.1.origin.x.0),
        nsh_core::geometry::Axis::Vertical => a.1.origin.y.0.total_cmp(&b.1.origin.y.0),
    });
    let (id, frame) = list
        .iter()
        .copied()
        .find(|(_, f)| match axis {
            nsh_core::geometry::Axis::Horizontal => {
                f.size.width.0 < 30.0 && f.size.height.0 > 100.0
            }
            nsh_core::geometry::Axis::Vertical => f.size.height.0 < 30.0 && f.size.width.0 > 100.0,
        })
        .unwrap_or_else(|| panic!("no {axis:?} divider found in {list:?}"));
    let mut path = vec![id];
    let mut cur = id;
    while let Some(&p) = parents.get(&cur) {
        path.push(p);
        if p == nsh_core::ROOT_ID {
            break;
        }
        cur = p;
    }
    (id, frame, path)
}

fn touch_on(
    path: &[u32],
    phase: nsh_core::TouchPhase,
    x: f32,
    y: f32,
    timestamp: f64,
) -> EventPayload {
    use nsh_core::{
        TouchEvent, TouchPhase, TouchPoint,
        geometry::{point, px},
    };
    EventPayload::Touch(Box::new(TouchEvent {
        phase,
        timestamp,
        modifiers: Default::default(),
        activated: None,
        points: vec![TouchPoint {
            id: 1,
            target: path[0],
            path: if phase == TouchPhase::Start {
                path.to_vec()
            } else {
                Vec::new()
            },
            page: point(px(x), px(y)),
            location: point(px(4.0), px(y)),
            changed: true,
            pointer_type: nsh_core::PointerType::Mouse,
            pressure: if phase == TouchPhase::End { 0.0 } else { 1.0 },
            tilt_x: 0.0,
            tilt_y: 0.0,
            coalesced: Vec::new(),
            eraser: false,
            barrel: false,
        }],
    }))
}

#[derive(Default, Debug)]
struct DragStats {
    batches: usize,
    mount_items: usize,
    text_items: usize,
    frame_items: usize,
}

fn collect_stats(batches: &[nsh_core::MountBatch]) -> DragStats {
    let mut stats = DragStats {
        batches: batches.len(),
        ..Default::default()
    };
    for item in batches.iter().flat_map(|b| &b.items) {
        stats.mount_items += 1;
        match item {
            MountItem::Text { .. } => stats.text_items += 1,
            MountItem::Frame { .. } => stats.frame_items += 1,
            _ => {}
        }
    }
    stats
}

fn drag_bench_resizable_app(para_count: usize) -> String {
    r#"import { mount, Scroll, Text, View } from "nsh";
import { ResizablePanel, ResizablePanelGroup, TitleBar } from "nsh/base";
import { Window } from "nsh/desktop";

const PARAS = Array.from(
  { length: __PARAS__ },
  (_, i) => `Paragraph ${i + 1}: Wrapping long text inside a scrolled split pane to measure relayout and offscreen text updates during a live resize drag.`,
);

function Pane(props: { label: string }) {
  return (
    <View style={{ flex: 1, overflow: "hidden" }}>
      <TitleBar style={{ height: 32 }}>
        <Text>{props.label}</Text>
      </TitleBar>
      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: 8, gap: 6 }}>
          {PARAS.map((p) => (
            <Text style={{ fontSize: 12 }}>{p}</Text>
          ))}
        </View>
      </Scroll>
    </View>
  );
}

mount(() => (
  <View style={{ width: 1200, height: 800 }}>
    <ResizablePanelGroup axis="horizontal" style={{ flex: 1 }}>
      <ResizablePanel size={240} minSize={140} fixed>
        <Pane label="Sidebar" />
      </ResizablePanel>
      <ResizablePanel minSize={240}>
        <ResizablePanelGroup axis="vertical" style={{ flex: 1 }}>
          <ResizablePanel minSize={100}>
            <ResizablePanelGroup axis="horizontal" style={{ flex: 1 }}>
              <ResizablePanel minSize={80}><Pane label="A" /></ResizablePanel>
              <ResizablePanel minSize={80}><Pane label="B" /></ResizablePanel>
              <ResizablePanel minSize={80}><Pane label="C" /></ResizablePanel>
            </ResizablePanelGroup>
          </ResizablePanel>
          <ResizablePanel minSize={100}>
            <ResizablePanelGroup axis="horizontal" style={{ flex: 1 }}>
              <ResizablePanel minSize={80}><Pane label="D" /></ResizablePanel>
              <ResizablePanel minSize={80}><Pane label="E" /></ResizablePanel>
              <ResizablePanel minSize={80}><Pane label="F" /></ResizablePanel>
            </ResizablePanelGroup>
          </ResizablePanel>
          <ResizablePanel minSize={100}>
            <ResizablePanelGroup axis="horizontal" style={{ flex: 1 }}>
              <ResizablePanel minSize={80}><Pane label="G" /></ResizablePanel>
              <ResizablePanel minSize={80}><Pane label="H" /></ResizablePanel>
              <ResizablePanel minSize={80}><Pane label="I" /></ResizablePanel>
            </ResizablePanelGroup>
          </ResizablePanel>
        </ResizablePanelGroup>
      </ResizablePanel>
      <ResizablePanel size={280} minSize={160} fixed>
        <Pane label="Inspector" />
      </ResizablePanel>
    </ResizablePanelGroup>
  </View>
));
"#
    .replace("__PARAS__", &para_count.to_string())
}

fn drag_bench_dock_app(para_count: usize) -> String {
    r#"import { mount, Scroll, signal, Text, View } from "nsh";
import { DockArea, type DockAreaLayout } from "nsh/base";
import { Window } from "nsh/desktop";

const PARAS = Array.from(
  { length: __PARAS__ },
  (_, i) => `Paragraph ${i + 1}: Wrapping long text inside a scrolled dock pane to measure relayout and offscreen text updates during a live resize drag.`,
);

const initial: DockAreaLayout = {
  left: { layout: { type: "tabs", panels: ["nav"] }, size: 220, open: true },
  center: {
    type: "split",
    axis: "horizontal",
    children: [
      { type: "tabs", panels: ["a"] },
      {
        type: "split",
        axis: "vertical",
        children: [
          { type: "tabs", panels: ["b"] },
          { type: "tabs", panels: ["c"] },
        ],
      },
    ],
  },
  right: { layout: { type: "tabs", panels: ["inspector"] }, size: 280, open: true },
};

mount(() => {
  const layout = signal<DockAreaLayout>(initial);
  return (
    <View style={{ width: 1200, height: 800 }}>
      <DockArea
        style={{ flex: 1 }}
        layout={layout()}
        compact={false}
        onLayoutChange={({ layout: next }) => layout.set(next)}
        renderTab={(tab) => <Text>{tab.panel}</Text>}
        renderPanel={(panel) => (
          <Scroll style={{ flex: 1 }}>
            <View style={{ padding: 8, gap: 6 }}>
              <Text>{panel.id}</Text>
              {PARAS.map((p) => (
                <Text style={{ fontSize: 12 }}>{p}</Text>
              ))}
            </View>
          </Scroll>
        )}
      />
    </View>
  );
});
"#
    .replace("__PARAS__", &para_count.to_string())
}

fn run_drag_bench(app: &str, label: &str, marker: &str, axis: nsh_core::geometry::Axis) {
    use nsh_core::{TouchPhase, geometry::Axis};
    let (engine, rx) = start_with(
        app,
        Environment {
            os: Os::MacOs,
            window: nsh_core::Size::new(
                nsh_core::geometry::px(1200.0),
                nsh_core::geometry::px(800.0),
            ),
            ..Environment::default()
        },
        None,
        None,
    );
    engine.control().resize(nsh_core::Size::new(
        nsh_core::geometry::px(1200.0),
        nsh_core::geometry::px(800.0),
    ));
    let mut initial = until(&rx, |b| shows(b, marker));
    initial.extend(crate::components::settle(&rx));
    let (handle, frame, path) = find_divider(&initial, axis);
    let (start_x, start_y) = match axis {
        Axis::Horizontal => (frame.origin.x.0 + 4.0, frame.origin.y.0 + 100.0),
        Axis::Vertical => (frame.origin.x.0 + 100.0, frame.origin.y.0 + 4.0),
    };
    let at = |d: f32| match axis {
        Axis::Horizontal => (start_x + d, start_y),
        Axis::Vertical => (start_x, start_y + d),
    };

    let steps = 20usize;
    let started = std::time::Instant::now();
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path, TouchPhase::Start, start_x, start_y, 0.0),
    );
    let mut drag_batches = Vec::new();
    for step in 1..=steps {
        let d = step as f32 * 4.0;
        // Send a burst of 4 sub-step moves per turn, matching queued drag events under load.
        for sub in 0..4 {
            let (x, y) = at(d + sub as f32 * 0.5);
            engine.control().dispatch_event(
                nsh_core::ROOT_ID,
                EventKind::Touch,
                touch_on(&path, TouchPhase::Move, x, y, (step * 16 + sub * 2) as f64),
            );
        }
        if let Ok(batch) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
            drag_batches.push(batch);
            while let Ok(more) = rx.try_recv() {
                drag_batches.push(more);
            }
        }
    }
    let active_elapsed = started.elapsed();
    drag_batches.extend(crate::components::settle(&rx));

    let end_started = std::time::Instant::now();
    let (end_x, end_y) = at(80.0);
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path, TouchPhase::End, end_x, end_y, 400.0),
    );
    let mut end_batches = Vec::new();
    if let Ok(first) = rx.recv_timeout(std::time::Duration::from_millis(2000)) {
        end_batches.push(first);
    }
    let end_first_elapsed = end_started.elapsed();
    end_batches.extend(crate::components::settle(&rx));

    let drag_stats = collect_stats(&drag_batches);
    let end_stats = collect_stats(&end_batches);
    let per_step_ms = active_elapsed.as_secs_f64() * 1000.0 / steps as f64;
    eprintln!(
        "[{label}] handle={handle} frame={frame:?} | drag active: {:?} (avg={per_step_ms:.3}ms/step), batches={}, mount_items={}, text_items={}, frame_items={} | end first: {:?}, batches={}, text_items={}",
        active_elapsed,
        drag_stats.batches,
        drag_stats.mount_items,
        drag_stats.text_items,
        drag_stats.frame_items,
        end_first_elapsed,
        end_stats.batches,
        end_stats.text_items
    );
    assert!(
        drag_stats.frame_items > 0,
        "[{label}] drag moved no frames: {drag_stats:?}"
    );
}

#[test]
fn live_drag_coalesces_moves_and_defers_offscreen_scroll_text() {
    use nsh_core::{TouchPhase, geometry::Axis};
    let check = |app: &str, label: &str, marker: &str, axis: Axis, expect_end_text: bool| {
        let (engine, rx) = start_with(
            app,
            Environment {
                os: Os::MacOs,
                window: nsh_core::Size::new(
                    nsh_core::geometry::px(1200.0),
                    nsh_core::geometry::px(800.0),
                ),
                ..Environment::default()
            },
            None,
            None,
        );
        engine.control().resize(nsh_core::Size::new(
            nsh_core::geometry::px(1200.0),
            nsh_core::geometry::px(800.0),
        ));
        let mut initial = until(&rx, |b| shows(b, marker));
        initial.extend(crate::components::settle(&rx));
        let (_handle, frame, path) = find_divider(&initial, axis);
        let (start_x, start_y) = match axis {
            Axis::Horizontal => (frame.origin.x.0 + 4.0, frame.origin.y.0 + 100.0),
            Axis::Vertical => (frame.origin.x.0 + 100.0, frame.origin.y.0 + 4.0),
        };
        let at = |d: f32| match axis {
            Axis::Horizontal => (start_x + d, start_y),
            Axis::Vertical => (start_x, start_y + d),
        };

        engine.control().dispatch_event(
            nsh_core::ROOT_ID,
            EventKind::Touch,
            touch_on(&path, TouchPhase::Start, start_x, start_y, 0.0),
        );
        // Enqueue a burst of move events back-to-back before the engine turn runs.
        for i in 1..=8 {
            let (x, y) = at(i as f32 * 5.0);
            engine.control().dispatch_event(
                nsh_core::ROOT_ID,
                EventKind::Touch,
                touch_on(&path, TouchPhase::Move, x, y, i as f64 * 2.0),
            );
        }
        let drag_batches = crate::components::settle(&rx);
        let drag_stats = collect_stats(&drag_batches);
        assert!(
            drag_stats.frame_items > 0,
            "[{label}] drag burst moved no frames: {drag_stats:?}"
        );
        assert!(
            drag_stats.batches < 8,
            "[{label}] expected queued TouchPhase::Move events to coalesce, got {drag_stats:?}"
        );
        assert_eq!(
            drag_stats.text_items, 0,
            "[{label}] expected zero text items during live drag, got {drag_stats:?}"
        );

        let (end_x, end_y) = at(40.0);
        engine.control().dispatch_event(
            nsh_core::ROOT_ID,
            EventKind::Touch,
            touch_on(&path, TouchPhase::End, end_x, end_y, 100.0),
        );
        let end_batches = crate::components::settle(&rx);
        let end_stats = collect_stats(&end_batches);
        if expect_end_text {
            assert!(
                end_stats.text_items > 0,
                "[{label}] expected deferred text to settle on TouchPhase::End: drag={drag_stats:?}, end={end_stats:?}"
            );
        }
    };

    check(
        &drag_bench_resizable_app(30),
        "resizable-x",
        "Inspector",
        Axis::Horizontal,
        true,
    );
    check(
        &drag_bench_resizable_app(30),
        "resizable-y",
        "Inspector",
        Axis::Vertical,
        false,
    );
    check(
        &drag_bench_dock_app(30),
        "dock-x",
        "inspector",
        Axis::Horizontal,
        true,
    );
    check(
        &drag_bench_dock_app(30),
        "dock-y",
        "inspector",
        Axis::Vertical,
        false,
    );
}

#[test]
#[ignore]
fn bench_resizable_and_dock_live_drag() {
    use nsh_core::geometry::Axis;
    run_drag_bench(
        &drag_bench_resizable_app(30),
        "resizable-x-30",
        "Inspector",
        Axis::Horizontal,
    );
    run_drag_bench(
        &drag_bench_resizable_app(200),
        "resizable-x-200",
        "Inspector",
        Axis::Horizontal,
    );
    run_drag_bench(
        &drag_bench_resizable_app(30),
        "resizable-y-30",
        "Inspector",
        Axis::Vertical,
    );
    run_drag_bench(
        &drag_bench_resizable_app(200),
        "resizable-y-200",
        "Inspector",
        Axis::Vertical,
    );
    run_drag_bench(
        &drag_bench_dock_app(30),
        "dock-x-30",
        "inspector",
        Axis::Horizontal,
    );
    run_drag_bench(
        &drag_bench_dock_app(200),
        "dock-x-200",
        "inspector",
        Axis::Horizontal,
    );
    run_drag_bench(
        &drag_bench_dock_app(30),
        "dock-y-30",
        "inspector",
        Axis::Vertical,
    );
    run_drag_bench(
        &drag_bench_dock_app(200),
        "dock-y-200",
        "inspector",
        Axis::Vertical,
    );
}

fn has_text_containing(batches: &[nsh_core::MountBatch], needle: &str) -> bool {
    batches
        .iter()
        .flat_map(|b| &b.items)
        .any(|item| match item {
            MountItem::Text { text, .. } => text.text.contains(needle),
            _ => false,
        })
}

fn find_panel_frame_near_text(
    batches: &[nsh_core::MountBatch],
    label: &str,
) -> Option<nsh_core::Bounds<nsh_core::Points>> {
    let mut frames = std::collections::HashMap::<u32, nsh_core::Bounds<nsh_core::Points>>::new();
    let mut parents = std::collections::HashMap::<u32, u32>::new();
    let mut target = None;
    for item in batches.iter().flat_map(|b| &b.items) {
        match item {
            MountItem::Text { id, text, .. } if text.text == label => target = Some(*id),
            MountItem::Frame { id, frame } => {
                frames.insert(*id, *frame);
            }
            MountItem::Insert { parent, child, .. } => {
                parents.insert(*child, *parent);
            }
            _ => {}
        }
    }
    let mut cur = target?;
    while let Some(&p) = parents.get(&cur) {
        if let Some(&f) = frames.get(&p)
            && f.size.height.0 > 0.0
        {
            return Some(f);
        }
        cur = p;
    }
    None
}

#[test]
fn nested_vertical_group_recovers_draggability_after_cramping() {
    use nsh_core::{TouchPhase, geometry::Axis};
    let app = r#"import { mount, signal, Text, View } from "nsh";
import { Button, ResizablePanel, ResizablePanelGroup } from "nsh/base";

const outerHeight = signal(226);
const topHeight = signal(0);
const bottomHeight = signal(0);
const resizedCount = signal(0);

mount(() => (
  <View style={{ width: 600, height: 600 }}>
    <Button onPress={() => outerHeight.set(400)}>
      <Text>Grow</Text>
    </Button>
    <View style={{ width: 400, height: outerHeight(), overflow: "hidden" }}>
      <ResizablePanelGroup
        axis="vertical"
        style={{ flex: 1, gap: 6 }}
        onResize={({ sizes }) => {
          resizedCount.update((n) => n + 1);
          topHeight.set(Math.round(sizes[0]));
          bottomHeight.set(Math.round(sizes[1]));
        }}
      >
        <ResizablePanel minSize={120}>
          <Text>Top</Text>
        </ResizablePanel>
        <ResizablePanel minSize={120}>
          <Text>Bottom</Text>
        </ResizablePanel>
      </ResizablePanelGroup>
    </View>
    <Text>{`Sizes ${topHeight()} ${bottomHeight()} count=${resizedCount()}`}</Text>
  </View>
));
"#;
    let (engine, rx) = start_with(
        app,
        Environment {
            os: Os::MacOs,
            window: nsh_core::Size::new(
                nsh_core::geometry::px(600.0),
                nsh_core::geometry::px(600.0),
            ),
            ..Environment::default()
        },
        None,
        None,
    );
    let mut batches = until(&rx, |b| shows(b, "Sizes 0 0 count=0"));
    batches.extend(crate::components::settle(&rx));

    // At 226px with 6px gap (220px available) and two minSize=120 panels,
    // min_scale pins both panels at exactly 110px with 0px slack.
    let (_handle, cramped_frame, path) = find_divider(&batches, Axis::Vertical);
    let start_x = cramped_frame.origin.x.0 + 100.0;
    let start_y = cramped_frame.origin.y.0 + 4.0;
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path, TouchPhase::Start, start_x, start_y, 0.0),
    );
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path, TouchPhase::Move, start_x, start_y + 40.0, 16.0),
    );
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path, TouchPhase::End, start_x, start_y + 40.0, 32.0),
    );
    let cramped_drag = crate::components::settle(&rx);
    assert!(
        !has_text_containing(&cramped_drag, "count=1"),
        "cramped group should have zero slack to resize"
    );

    // Growing the container back above sum(minSize) + gap restores draggability.
    let grow_btn = find_button_by_label(&batches, "Grow").expect("Grow button");
    engine
        .control()
        .dispatch_event(grow_btn, EventKind::Press, EventPayload::None);
    let grown = crate::components::settle(&rx);
    batches.extend(grown);
    let (_handle, grown_frame, path) = find_divider(&batches, Axis::Vertical);
    let start_x = grown_frame.origin.x.0 + 100.0;
    let start_y = grown_frame.origin.y.0 + 4.0;
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path, TouchPhase::Start, start_x, start_y, 100.0),
    );
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path, TouchPhase::Move, start_x, start_y + 50.0, 116.0),
    );
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path, TouchPhase::End, start_x, start_y + 50.0, 132.0),
    );
    let drag_after_grow = crate::components::settle(&rx);
    assert!(
        has_text_containing(&drag_after_grow, "count=1"),
        "inner handle should resize again after container grows past minSize sum: {:?}",
        collect_stats(&drag_after_grow)
    );
    let all: Vec<_> = batches.into_iter().chain(drag_after_grow).collect();
    let top_frame = find_panel_frame_near_text(&all, "Top").expect("Top panel frame");
    assert!(
        top_frame.size.height.0 > 200.0,
        "expected Top panel to grow past half height after +50 drag, got {top_frame:?}"
    );
}

#[test]
fn external_container_resize_releases_live_resize_freeze() {
    use nsh_core::{TouchPhase, geometry::Axis};
    let app = r#"import { mount, Scroll, Text, View } from "nsh";
import { ResizablePanel, ResizablePanelGroup } from "nsh/base";

const PARAS = Array.from(
  { length: 30 },
  (_, i) => `Paragraph ${i + 1}: Wrapping long text inside a scrolled pane to verify live resize cleanup on external container resize.`,
);

mount(() => (
  <View class="w-full h-[700px] overflow-hidden">
    <ResizablePanelGroup axis="horizontal" class="size-full">
      <ResizablePanel size={300} minSize={120}>
        <Scroll style={{ flex: 1 }}>
          <View style={{ padding: 8, gap: 6 }}>
            <Text>LeftPane</Text>
            {PARAS.map((p) => (
              <Text style={{ fontSize: 12 }}>{p}</Text>
            ))}
          </View>
        </Scroll>
      </ResizablePanel>
      <ResizablePanel minSize={120}>
        <Scroll style={{ flex: 1 }}>
          <View style={{ padding: 8, gap: 6 }}>
            <Text>RightPane</Text>
            {PARAS.map((p) => (
              <Text style={{ fontSize: 12 }}>{p}</Text>
            ))}
          </View>
        </Scroll>
      </ResizablePanel>
    </ResizablePanelGroup>
  </View>
));
"#;
    let mut config = crate::components::app_config(
        app,
        Environment {
            os: Os::Ios,
            window: nsh_core::Size::new(
                nsh_core::geometry::px(1000.0),
                nsh_core::geometry::px(700.0),
            ),
            ..Environment::default()
        },
        None,
        None,
    );
    config.viewport = nsh_core::Size::new(
        nsh_core::geometry::px(1000.0),
        nsh_core::geometry::px(700.0),
    );
    let (tx, rx) = crossbeam_channel::unbounded();
    let engine = nsh_engine::Engine::start(
        config,
        || nsh_core::ApproxTextEngine,
        crate::ChannelSink(tx),
    )
    .unwrap();
    let mut initial = until(&rx, |b| shows(b, "RightPane"));
    initial.extend(crate::components::settle(&rx));
    let (_handle, frame, path) = find_divider(&initial, Axis::Horizontal);
    let start_x = frame.origin.x.0 + 4.0;
    let start_y = frame.origin.y.0 + 100.0;

    // Begin a drag and move so live_resize becomes active and scroll children freeze.
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path, TouchPhase::Start, start_x, start_y, 0.0),
    );
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path, TouchPhase::Move, start_x + 40.0, start_y, 16.0),
    );
    let drag_batches = crate::components::settle(&rx);
    let drag_stats = collect_stats(&drag_batches);
    assert!(drag_stats.frame_items > 0, "drag moved frames");
    assert_eq!(
        drag_stats.text_items, 0,
        "scroll text should stay frozen during active drag: {drag_stats:?}"
    );

    // Interrupt the drag externally via a window/container main-axis resize before TouchPhase::End.
    engine.control().resize(nsh_core::Size::new(
        nsh_core::geometry::px(820.0),
        nsh_core::geometry::px(700.0),
    ));
    let interrupted_batches = crate::components::settle(&rx);
    let interrupted_stats = collect_stats(&interrupted_batches);
    assert!(
        interrupted_stats.text_items > 0,
        "expected external container resize to release live_resize and settle scroll text: {interrupted_stats:?}"
    );

    // A subsequent TouchPhase::End after external interruption must be a safe no-op.
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path, TouchPhase::End, start_x + 40.0, start_y, 64.0),
    );
    let _ = crate::components::settle(&rx);

    // A fresh drag after interruption should still freeze and settle cleanly.
    let mut all = initial;
    all.extend(drag_batches);
    all.extend(interrupted_batches);
    let (_handle, frame2, path2) = find_divider(&all, Axis::Horizontal);
    let x2 = frame2.origin.x.0 + 4.0;
    let y2 = frame2.origin.y.0 + 100.0;
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path2, TouchPhase::Start, x2, y2, 100.0),
    );
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path2, TouchPhase::Move, x2 + 30.0, y2, 116.0),
    );
    let drag2_batches = crate::components::settle(&rx);
    let drag2_stats = collect_stats(&drag2_batches);
    assert!(drag2_stats.frame_items > 0, "second drag moved frames");
    assert_eq!(
        drag2_stats.text_items, 0,
        "second drag should still freeze scroll text: {drag2_stats:?}"
    );
    engine.control().dispatch_event(
        nsh_core::ROOT_ID,
        EventKind::Touch,
        touch_on(&path2, TouchPhase::End, x2 + 30.0, y2, 132.0),
    );
    let end2_batches = crate::components::settle(&rx);
    assert!(
        collect_stats(&end2_batches).text_items > 0,
        "second drag should settle scroll text on TouchPhase::End"
    );
}
