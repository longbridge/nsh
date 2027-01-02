//! `DataTable` custom cells (`renderCell`) reuse their mounted views while
//! scrolling vertically and horizontally, without leaking props, handlers or
//! reactive/widget state across rows (#8374).

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use nsh_core::{
    MountItem, Size,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, TouchAction, TouchPointer, compile_tsx};

fn start_tsx(source: &str, viewport: Size<Points>) -> Headless {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "nsh-dt-reuse-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("App.tsx");
    std::fs::write(&entry, source).unwrap();
    let ui_sets = vec![nsh_base::registry()];
    let bundle = compile_tsx(&entry, &ui_sets).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let mut config = EngineConfig {
        ui_sets,
        viewport,
        ..EngineConfig::new(bundle)
    };
    config.environment.window = viewport;
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app
}

#[test]
fn tsx_data_table_reuses_custom_cell_views_while_scrolling() {
    let source = r#"
import { mount, Text, View } from "nsh";
import { DataTable, type DataTableColumn } from "nsh/base";

const columns: DataTableColumn[] = Array.from({ length: 10 }, (_, c) => ({
  key: `c${c}`,
  title: `Col ${c}`,
  width: 120,
  ...(c === 1
    ? {
        renderCell: (cell) => (
          <View class="px-1">
            <Text>{`own:${cell.text}`}</Text>
          </View>
        ),
      }
    : {}),
}));

const data = Array.from({ length: 400 }, (_, r) => {
  const row: Record<string, string> = {};
  for (let c = 0; c < 10; c++) row[`c${c}`] = `r${r}:c${c}`;
  return row;
});

mount(() => (
  <DataTable
    testID="table"
    style={{ width: 600, height: 600 }}
    rowHeight={44}
    rowHeader={false}
    columns={columns}
    data={data}
    renderCell={(c) => {
      const s = c.text;
      return <Text>{s}</Text>;
    }}
  />
));
"#;

    let mut app = start_tsx(source, Size::new(px(720.0), px(720.0)));
    app.wait_for("text:r0:c0").unwrap();
    app.wait_for("text:own:r0:c1").unwrap();

    // Warm the vertical row slot pool through Render #2 (tracking arms on
    // Render #2 and recycling kicks in from Render #3 onward).
    app.scroll("id:table", px(2200.0)).unwrap();
    app.settle();

    let seen: Arc<Mutex<Vec<MountItem>>> = Arc::default();
    let into = seen.clone();
    app.observe(move |_, batch| into.lock().unwrap().extend(batch.items.iter().cloned()));

    // Scroll 9000 pt vertically (~205 rows crossed in 10 pt steps, matching #8374).
    app.scroll("id:table", px(9000.0)).unwrap();
    app.settle();

    let items = std::mem::take(&mut *seen.lock().unwrap());
    let creates: Vec<_> = items
        .iter()
        .filter(|i| matches!(i, MountItem::Create { .. }))
        .collect();
    let deletes: Vec<_> = items
        .iter()
        .filter(|i| matches!(i, MountItem::Delete { .. }))
        .collect();
    // A slot goes straight from the row that leaves to the one that comes in.
    assert!(
        creates.is_empty() && deletes.is_empty(),
        "steady TSX scroll creates={} ({:?}) deletes={} ({:?})",
        creates.len(),
        &creates[..creates.len().min(10)],
        deletes.len(),
        &deletes[..deletes.len().min(10)]
    );

    // Exact #8374 repro shape: 1200x600 viewport, default rowHeader, 10x120 cols,
    // 400 rows, inline `<Text>{c.text}</Text>`.
    let exact_source = r#"
import { Text, mount } from "nsh";
import { DataTable } from "nsh/base";

const columns = Array.from({ length: 10 }, (_, i) => ({ key: `c${i}`, title: `Col ${i}`, width: 120 }));
const data = Array.from({ length: 400 }, (_, r) => Object.fromEntries(columns.map((c, i) => [c.key, `r${r}c${i}`])));

mount(() => (
  <DataTable testID="table" style={{ height: 600 }} rowHeight={44} columns={columns} data={data} renderCell={(c) => <Text>{c.text}</Text>} />
));
"#;
    let mut exact = start_tsx(exact_source, Size::new(px(1200.0), px(600.0)));
    exact.wait_for("text:r0c0").unwrap();
    exact.scroll("id:table", px(2200.0)).unwrap();
    exact.settle();
    let exact_seen: Arc<Mutex<Vec<MountItem>>> = Arc::default();
    let exact_into = exact_seen.clone();
    exact.observe(move |_, batch| {
        exact_into
            .lock()
            .unwrap()
            .extend(batch.items.iter().cloned())
    });
    exact.scroll("id:table", px(9000.0)).unwrap();
    exact.settle();
    let exact_items = std::mem::take(&mut *exact_seen.lock().unwrap());
    let exact_creates = exact_items
        .iter()
        .filter(|i| matches!(i, MountItem::Create { .. }))
        .count();
    let exact_deletes = exact_items
        .iter()
        .filter(|i| matches!(i, MountItem::Delete { .. }))
        .count();
    assert!(
        exact_creates == 0,
        "exact #8374 repro created views: {exact_creates}"
    );
    assert!(
        exact_deletes == 0,
        "exact #8374 repro deleted views: {exact_deletes}"
    );
}

#[test]
fn tsx_data_table_recycled_cells_preserve_data_events_styles_selection_and_clean_state() {
    let source = r##"
import { cleanup, mount, signal, Text, View } from "nsh";
import { DataTable, Input, type DataTableSelection } from "nsh/base";

const rowCount = signal(100);
const mode = signal<"main" | "input">("main");
const pressed = signal("none");
const selected = signal<DataTableSelection | null>({ row: 2 });
let cleanups = 0;

const allRows = Array.from({ length: 100 }, (_, r) => ({
  name: `Item-${r}`,
  extra: `Tag-${r}`,
}));

mount(() => (
  <View style={{ flex: 1 }}>
    <View style={{ flexDirection: "row" }}>
      <View
        testID="btn-input"
        onPress={() => {
          mode.set("input");
        }}
      >
        <Text>UseInput</Text>
      </View>
      <View testID="btn-two" onPress={() => rowCount.set(2)}><Text>ShrinkTwo</Text></View>
      <View testID="btn-zero" onPress={() => rowCount.set(0)}><Text>ShrinkZero</Text></View>
    </View>
    <Text>{`Status pressed=${pressed()} sel=${selected()?.row ?? "none"}`}</Text>
    <DataTable
      testID="table"
      style={{ width: 360, height: 220 }}
      rowHeight={40}
      rowHeader={false}
      rowSelectable
      selection={selected()}
      onSelectionChange={(e) => selected.set(e.selection)}
      columns={[{ key: "name", title: "Name", width: 320 }]}
      data={allRows.slice(0, rowCount()).map((r, i) =>
        mode() === "input" ? { ...r, name: `In-${i}` } : r
      )}
      renderCell={
        mode() === "input"
          ? (c) => <Input testID={`in-${c.row}`} defaultValue={c.text} />
          : (c) => {
              const rows = allRows.slice(0, rowCount());
              const topText = c.text;
              const extra = rows[c.row]?.extra ?? "missing";
              const local = signal(0);
              cleanup(() => {
                cleanups += 1;
              });
              const even = c.row % 2 === 0;
              const highlighted = c.row % 3 === 0;
              return (
                <View
                  testID={`box-${c.row}`}
                  class={highlighted ? "p-1" : undefined}
                  style={highlighted ? { backgroundColor: "#ff0000" } : undefined}
                  onPress={
                    even
                      ? () => {
                          local.update((n) => n + 1);
                          pressed.set(`even:${c.row}:l=${local()}:c=${cleanups > 0}`);
                        }
                      : undefined
                  }
                >
                  <Text>{`${c.selected ? "SEL" : "ROW"}:${c.row}:${topText}:${extra}:L${local()}`}</Text>
                </View>
              );
            }
      }
    />
  </View>
));
"##;

    let mut app = start_tsx(source, Size::new(px(500.0), px(500.0)));
    app.wait_for("text:ROW:0:Item-0:Tag-0:L0").unwrap();
    app.wait_for("text:SEL:2:Item-2:Tag-2:L0").unwrap();

    // Mutate row 0's local signal via its press handler.
    app.press("id:box-0").unwrap();
    app.wait_for("text:ROW:0:Item-0:Tag-0:L1").unwrap();

    // Scroll far down (~30 rows) so every slot is recycled across multiple rows.
    for _ in 0..24 {
        app.wheel("id:table", point(px(0.0), px(50.0))).unwrap();
    }
    app.settle();
    app.wait_for("text:ROW:30:Item-30:Tag-30:L0").unwrap();
    app.wait_for("text:ROW:31:Item-31:Tag-31:L0").unwrap();

    // 1. No local signal state (`L1`) leaked into any recycled row, and
    //    `c.selected` is false while selected row 2 is off-screen.
    let texts = app.screen().texts();
    assert!(
        !texts
            .iter()
            .any(|t| t.ends_with(":L1") || t.starts_with("SEL:")),
        "leaked signal or selection state in recycled rows: {texts:?}"
    );

    // 2. Highlighted row 30 (`30 % 3 == 0`) has `#ff0000`, while recycled row 31
    //    (`31 % 3 != 0`) cleared any previous red background style.
    let bg_30 = app
        .screen()
        .view_style("id:box-30")
        .unwrap()
        .expect("box-30 visible")
        .background_color;
    let bg_31 = app
        .screen()
        .view_style("id:box-31")
        .unwrap()
        .expect("box-31 visible")
        .background_color;
    assert_eq!(bg_30, Some(0xff0000ff));
    assert_eq!(
        bg_31, None,
        "omitted style must reset to transparent: {bg_31:?}"
    );

    // 3. Pressing even row 30 fires the new row's `onPress` (and confirms
    //    cleanups ran when slots moved); pressing odd row 31 (whose `onPress`
    //    was omitted!) must NOT fire a stale handler and instead selects row 31.
    app.press("id:box-30").unwrap();
    app.wait_for("text:Status pressed=even:30:l=1:c=true sel=2")
        .unwrap();
    app.press("id:box-31").unwrap();
    app.wait_for("text:Status pressed=even:30:l=1:c=true sel=31")
        .unwrap();
    app.wait_for("text:SEL:31:Item-31:Tag-31:L0").unwrap();

    // 4. Scrolling back to the top shows row 0 fresh (`L0`, unselected) and
    //    row 2 unselected now that row 31 owns the selection.
    for _ in 0..24 {
        app.wheel("id:table", point(px(0.0), px(-50.0))).unwrap();
    }
    app.settle();
    app.wait_for("text:ROW:0:Item-0:Tag-0:L0").unwrap();
    app.wait_for("text:ROW:2:Item-2:Tag-2:L0").unwrap();

    // 5. Stateful `<Input>` children are not recycled across rows with stale
    //    typed text.
    app.press("id:btn-input").unwrap();
    app.wait_for("id:in-0").unwrap();
    app.type_text("id:in-0", "EDITED").unwrap();
    app.wait_for("text:In-0EDITED").unwrap();
    for _ in 0..16 {
        app.wheel("id:table", point(px(0.0), px(50.0))).unwrap();
    }
    app.settle();
    assert!(
        !app.screen().texts().iter().any(|t| t.contains("EDITED")),
        "typed input state must not leak into scrolled-in rows: {:?}",
        app.screen().texts()
    );

    // 6. Shrinking `data` (99 -> 2 -> 0) leaves no cell behind.
    app.press("id:btn-two").unwrap();
    app.settle();
    assert!(
        !app.screen().texts().iter().any(|t| t.contains("In-2")),
        "shrunk table must drop rows >= 2: {:?}",
        app.screen().texts()
    );
    app.press("id:btn-zero").unwrap();
    app.settle();
    assert!(
        !app.screen().texts().iter().any(|t| t.contains("In-0")),
        "empty table must drop all row cells: {:?}",
        app.screen().texts()
    );
}

#[test]
fn tsx_data_table_focusable_cell_does_not_leak_focus_across_scroll() {
    let source = r##"
import { mount, signal, Text, View } from "nsh";
import { DataTable } from "nsh/base";

const last = signal(-1);
const data = Array.from({ length: 60 }, (_, r) => ({ name: `Row-${r}` }));

mount(() => (
  <View style={{ flex: 1 }}>
    <Text>{`Last=${last()}`}</Text>
    <DataTable
      testID="table"
      style={{ width: 320, height: 160 }}
      rowHeight={40}
      rowHeader={false}
      columns={[{ key: "name", title: "Name", width: 300 }]}
      data={data}
      renderCell={(c) => (
        <View
          testID={`cell-${c.row}`}
          focusable
          onPress={() => last.set(c.row)}
        >
          <Text>{c.text}</Text>
        </View>
      )}
    />
  </View>
));
"##;

    let mut app = start_tsx(source, Size::new(px(400.0), px(400.0)));
    app.wait_for("text:Row-0").unwrap();
    // Tab until row 2 is focused.
    app.press_key("tab").unwrap();
    app.press_key("tab").unwrap();
    app.press_key("tab").unwrap();
    app.settle();

    // Scroll 300 pt down so row 2 leaves the viewport and its slot gets reused.
    for _ in 0..6 {
        app.wheel("id:table", point(px(0.0), px(50.0))).unwrap();
    }
    app.settle();
    app.press_key("return").unwrap();
    app.settle();

    let status = app
        .screen()
        .texts()
        .into_iter()
        .find(|t| t.starts_with("Last="))
        .expect("Last readout");
    let fired: i32 = status["Last=".len()..].parse().unwrap();
    assert!(
        fired == -1 || fired <= 2,
        "focused cell leaked onto scrolled-in row {fired}"
    );
}

#[test]
fn tsx_data_table_on_layout_and_image_cells_stay_fresh_across_scroll() {
    let source = r##"
import { Image, mount, signal, Text, View } from "nsh";
import { DataTable } from "nsh/base";

const pixel = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const data = Array.from({ length: 60 }, (_, r) => ({ name: `Row-${r}` }));

mount(() => (
  <DataTable
    testID="table"
    style={{ width: 320, height: 160 }}
    rowHeight={40}
    rowHeader={false}
    columns={[{ key: "name", title: "Name", width: 300 }]}
    data={data}
    renderCell={(c) => {
      const w = signal(0);
      return (
        <View onLayout={(e) => w.set(Math.round(e.bounds.size.width))}>
          <Image src={pixel} style={{ width: 8, height: 8 }} />
          <Text>{`${c.text}:w=${w()}`}</Text>
        </View>
      );
    }}
  />
));
"##;

    let mut app = start_tsx(source, Size::new(px(400.0), px(400.0)));
    app.wait_for("text:Row-0:w=300").unwrap();

    // Warm past Render #2.
    for _ in 0..16 {
        app.wheel("id:table", point(px(0.0), px(50.0))).unwrap();
    }
    app.settle();

    let seen: Arc<Mutex<Vec<MountItem>>> = Arc::default();
    let into = seen.clone();
    app.observe(move |_, batch| into.lock().unwrap().extend(batch.items.iter().cloned()));

    for _ in 0..8 {
        app.wheel("id:table", point(px(0.0), px(50.0))).unwrap();
    }
    app.settle();

    // Every visible row received its own onLayout width > 0.
    let texts = app.screen().texts();
    let row_texts: Vec<_> = texts.iter().filter(|t| t.starts_with("Row-")).collect();
    assert!(!row_texts.is_empty(), "expected visible rows: {texts:?}");
    for rt in &row_texts {
        assert!(
            !rt.ends_with(":w=0"),
            "recycled row missed onLayout: {rt} (all={row_texts:?})"
        );
    }

    // Image nodes must never be recycled across scroll passes.
    let items = seen.lock().unwrap();
    let img_creates = items
        .iter()
        .filter(|i| {
            matches!(
                i,
                MountItem::Create {
                    kind: nsh_core::ViewKind::Image,
                    ..
                }
            )
        })
        .count();
    assert!(
        img_creates > 0,
        "expected fresh Image nodes during scroll instead of recycling"
    );
}

#[test]
fn tsx_data_table_cached_elements_stay_intact_across_scroll() {
    let source = r##"
import { type JSX, mount, signal, Text, View } from "nsh";
import { DataTable, type DataTableSelection } from "nsh/base";

const cache = new Map<number, JSX.Element>();
const selected = signal<DataTableSelection | null>(null);
const data = Array.from({ length: 60 }, (_, r) => ({ name: `Cached-${r}` }));

mount(() => (
  <DataTable
    testID="table"
    style={{ width: 320, height: 160 }}
    rowHeight={40}
    rowHeader={false}
    rowSelectable
    selection={selected()}
    onSelectionChange={(e) => selected.set(e.selection)}
    columns={[{ key: "name", title: "Name", width: 300 }]}
    data={data}
    renderCell={(c) => {
      let el = cache.get(c.row);
      if (!el) {
        el = (
          <View>
            <Text>{c.text}</Text>
          </View>
        );
        cache.set(c.row, el);
      }
      return el;
    }}
  />
));
"##;

    let mut app = start_tsx(source, Size::new(px(400.0), px(400.0)));
    app.wait_for("text:Cached-0").unwrap();
    app.wait_for("text:Cached-2").unwrap();

    // Re-render via selection change: cached row 2 must keep its text visible.
    app.press("text:Cached-2").unwrap();
    app.settle();
    assert!(
        app.screen().texts().contains(&"Cached-2"),
        "cached element lost its content after selection re-render: {:?}",
        app.screen().texts()
    );

    // Scroll down and back up: cached elements must still show intact text.
    for _ in 0..16 {
        app.wheel("id:table", point(px(0.0), px(50.0))).unwrap();
    }
    app.settle();
    for _ in 0..16 {
        app.wheel("id:table", point(px(0.0), px(-50.0))).unwrap();
    }
    app.settle();
    for wanted in ["Cached-0", "Cached-1", "Cached-2"] {
        assert!(
            app.screen().texts().contains(&wanted),
            "cached row {wanted} blanked after scroll: {:?}",
            app.screen().texts()
        );
    }
}

/// An element the app keeps from a cell may be shown by another one later,
/// after the views of its cell showed other rows; what a signal changed in a
/// cell stays with its row.
#[test]
fn tsx_data_table_kept_parts_and_changed_cells_show_their_own_row() {
    let source = r##"
import { type JSX, mount, signal, Text, View } from "nsh";
import { DataTable } from "nsh/base";

const on = signal(false);
const kept = new Map<number, JSX.Element>();
const keep = (row: number) => {
  let el = kept.get(row);
  if (!el) kept.set(row, (el = <View class="p-1"><Text>{`kept-${row}`}</Text></View>));
  return el;
};
const named = (row: number) => ({ testID: `cell-${Math.floor(row / 20)}` });
const data = Array.from({ length: 60 }, (_, r) => ({ name: `row-${r}` }));

mount(() => (
  <View style={{ flex: 1 }}>
    <View testID="flip" onPress={() => on.update((o) => !o)}><Text>Flip</Text></View>
    <DataTable
      testID="table"
      style={{ width: 860, height: 280 }}
      rowHeight={40}
      rowHeader={false}
      columns={[
        { key: "a", title: "A", width: 140, renderCell: (c) => <View>{keep(c.row)}</View> },
        {
          key: "b",
          title: "B",
          width: 140,
          renderCell: (c) => (
            <View>
              {on() ? <Text>{`on-${c.row}`}</Text> : null}
              <Text>{`b-${c.row}`}</Text>
            </View>
          ),
        },
        {
          key: "c",
          title: "C",
          width: 140,
          renderCell: (c) => (
            <Text testID={`own-${c.row % 3}`} {...named(c.row)}>
              {() => `c-${c.row}-${on()}`}
            </Text>
          ),
        },
        {
          key: "d",
          title: "D",
          width: 140,
          renderCell: (c) => (c.row % 3 === 0 ? <Text>{`d-${c.row}`}</Text> : <View><Text>{`d-${c.row}`}</Text></View>),
        },
        {
          key: "f",
          title: "F",
          width: 140,
          renderCell: (c) => <Text style={{ opacity: on() && c.row % 3 === 0 ? 0.5 : 1 }}>{`f-${c.row}`}</Text>,
        },
        {
          key: "e",
          title: "E",
          width: 140,
          renderCell: (c) => (c.row % 2 === 0 ? <View>{keep(c.row)}</View> : <Text>none</Text>),
        },
      ]}
      data={data}
    />
  </View>
));
"##;
    let mut app = start_tsx(source, Size::new(px(900.0), px(400.0)));
    app.wait_for("text:kept-0").unwrap();
    let check = |app: &Headless, on: bool, after: &str| {
        let screen = app.screen();
        let texts = screen.texts();
        let of = |name: &str| {
            let rows: Vec<usize> = texts
                .iter()
                .filter_map(|t| t.strip_prefix(name)?.parse().ok())
                .collect();
            let mut once = rows.clone();
            once.sort_unstable();
            once.dedup();
            assert_eq!(once.len(), rows.len(), "{after}, {name} twice: {texts:?}");
            once
        };
        // (Of the first and the last row, what the table does not cut off.)
        let rows = of("kept-");
        let inner = &rows[1..rows.len() - 1];
        assert!(inner.len() > 1, "{after}: {texts:?}");
        for name in ["kept-", "b-", "d-", "on-"] {
            let shown = of(name);
            if name == "on-" && !on {
                assert!(shown.is_empty(), "{after}: {texts:?}");
                continue;
            }
            assert!(
                inner.iter().all(|r| shown.contains(r))
                    && shown.windows(2).all(|w| w[0] + 1 == w[1]),
                "{after}, {name}: {texts:?}"
            );
        }
        for row in inner {
            let text = format!("c-{row}-{on}");
            assert!(texts.contains(&text.as_str()), "{after}: {texts:?}");
            let cell = app.screen().view_style(&format!("text:f-{row}"));
            let opacity = cell.unwrap().expect("the cell").opacity;
            assert_eq!(
                opacity,
                if on && row % 3 == 0 { 0.5 } else { 1.0 },
                "{after}"
            );
        }
        // The last of two values of a prop counts.
        for id in ["id:own-0", "id:own-1", "id:own-2"] {
            assert!(matches!(screen.view_style(id), Ok(None)), "{after}: {id}");
        }
    };
    let mut on = false;
    check(&app, on, "at first");
    for (turn, steps) in [40, -35, 45, -30, 20, -40].into_iter().enumerate() {
        for _ in 0..i32::abs(steps) {
            let by = px(37.0 * steps.signum() as f32);
            app.wheel("id:table", point(px(0.0), by)).unwrap();
            app.settle();
            check(&app, on, &format!("turn {turn}"));
        }
        app.press("id:flip").unwrap();
        app.settle();
        on = !on;
        check(&app, on, &format!("flipped in turn {turn}"));
    }
}

#[test]
fn tsx_data_table_an_element_rendered_again_stays_where_it_is() {
    let source = r##"
import { type JSX, mount, signal, Text, View } from "nsh";
import { DataTable, type DataTableCell, Input } from "nsh/base";

const rev = signal(0);
const cache = new Map<string, JSX.Element>();
const cached = (key: string, make: () => JSX.Element) => {
  let el = cache.get(key);
  if (!el) cache.set(key, (el = make()));
  return el;
};
const renders = signal(0);
const column = (key: string, make: (row: number) => JSX.Element) => ({
  key,
  title: key,
  width: 100,
  renderCell: (c: DataTableCell) => {
    renders.update((n) => n + 1);
    return cached(`${key}${c.row}`, () => make(c.row));
  },
});
const columns = [
  column("plain", (r) => <View><Text>{`plain-${r}`}</Text></View>),
  column("press", (r) => <View onPress={() => {}}><Text>{`press-${r}`}</Text></View>),
  column("input", (r) => <Input testID={`input-${r}`} />),
  column("two", (r) => <><Text>{`a-${r}`}</Text><View onPress={() => {}} /></>),
  column("live", (r) => {
    const kept = <View onPress={() => {}} />;
    return <><Text>{`live-${r}`}</Text>{rev() >= 0 ? kept : null}</>;
  }),
];

mount(() => (
  <View style={{ flex: 1 }}>
    <View testID="flip" onPress={() => rev.update((n) => n + 1)}><Text>Flip</Text></View>
    <Text>{`renders:${renders()}`}</Text>
    <DataTable
      style={{ width: 520, height: 200 }}
      rowHeight={40}
      rowHeader={false}
      columns={columns}
      data={Array.from({ length: 3 }, (_, r) => ({ plain: `${r}`, hidden: rev() }))}
    />
  </View>
));
"##;
    let mut app = start_tsx(source, Size::new(px(500.0), px(400.0)));
    app.wait_for("text:plain-0").unwrap();
    app.wait_for("text:renders:15").unwrap();
    let seen: Arc<Mutex<Vec<MountItem>>> = Arc::default();
    let into = seen.clone();
    app.observe(move |_, batch| into.lock().unwrap().extend(batch.items.iter().cloned()));
    for renders in [30, 45, 60, 75] {
        app.press("id:flip").unwrap();
        app.wait_for(&format!("text:renders:{renders}")).unwrap();
        app.settle();
        let moved: Vec<_> = std::mem::take(&mut *seen.lock().unwrap())
            .into_iter()
            .filter(|i| matches!(i, MountItem::Insert { .. } | MountItem::Remove { .. }))
            .collect();
        assert!(moved.is_empty(), "after {renders} renders: {moved:?}");
    }
}

#[test]
fn tsx_data_table_error_boundary_catches_first_and_scrolled_render_throws() {
    let first_throw = r##"
import { ErrorBoundary, mount, Text } from "nsh";
import { DataTable } from "nsh/base";

const data = Array.from({ length: 20 }, (_, r) => ({ name: `Row-${r}` }));

mount(() => (
  <ErrorBoundary fallback={(err) => <Text>{`CaughtFirst:${String(err)}`}</Text>}>
    <DataTable
      testID="table"
      style={{ width: 320, height: 160 }}
      rowHeight={40}
      rowHeader={false}
      columns={[{ key: "name", title: "Name", width: 300 }]}
      data={data}
      renderCell={(c) => {
        if (c.row === 0) throw new Error("first-boom");
        return <Text>{c.text}</Text>;
      }}
    />
  </ErrorBoundary>
));
"##;
    let mut app1 = start_tsx(first_throw, Size::new(px(400.0), px(400.0)));
    app1.wait_for("text:CaughtFirst:Error: first-boom").unwrap();

    let scroll_throw = r##"
import { ErrorBoundary, mount, Text } from "nsh";
import { DataTable } from "nsh/base";

const data = Array.from({ length: 60 }, (_, r) => ({ name: `Row-${r}` }));

mount(() => (
  <ErrorBoundary fallback={(err) => <Text>{`CaughtScroll:${String(err)}`}</Text>}>
    <DataTable
      testID="table"
      style={{ width: 320, height: 160 }}
      rowHeight={40}
      rowHeader={false}
      columns={[{ key: "name", title: "Name", width: 300 }]}
      data={data}
      renderCell={(c) => {
        if (c.row === 30) throw new Error("scroll-boom");
        return <Text>{c.text}</Text>;
      }}
    />
  </ErrorBoundary>
));
"##;
    let mut app2 = start_tsx(scroll_throw, Size::new(px(400.0), px(400.0)));
    app2.wait_for("text:Row-0").unwrap();
    for _ in 0..24 {
        if app2.shows("CaughtScroll:Error: scroll-boom") {
            break;
        }
        app2.wheel("id:table", point(px(0.0), px(50.0))).unwrap();
    }
    app2.wait_for("text:CaughtScroll:Error: scroll-boom")
        .unwrap();
}

/// A cell whose function throws is empty until its next value, which shows
/// whatever the cell drew before the throw.
#[test]
fn tsx_data_table_a_cell_that_throws_shows_its_next_value() {
    let source = r##"
import { mount, signal, Text, View } from "nsh";
import { DataTable } from "nsh/base";

const turn = signal(0);

mount(() => (
  <View style={{ flex: 1 }}>
    <View testID="next" onPress={() => turn.update((n) => n + 1)}><Text>Next</Text></View>
    <DataTable
      style={{ width: 320, height: 200 }}
      rowHeight={40}
      rowHeader={false}
      columns={[{ key: "name", title: "Name", width: 300 }]}
      data={[0, 1, 2].map((r) => ({ name: `row-${r}-${turn()}` }))}
      renderCell={(c) => {
        if (c.row === 1 && c.text === "row-1-3") throw new Error("boom");
        return <View><Text>{c.text}</Text></View>;
      }}
    />
  </View>
));
"##;
    let mut app = start_tsx(source, Size::new(px(400.0), px(400.0)));
    for turn in 0..7 {
        let screen = app.screen();
        let rows: Vec<_> = screen
            .texts()
            .into_iter()
            .filter(|t| t.starts_with("row-"))
            .collect();
        let expected: Vec<_> = (0..3)
            .filter(|&row| (row, turn) != (1, 3))
            .map(|row| format!("row-{row}-{turn}"))
            .collect();
        assert_eq!(rows, expected, "in turn {turn}");
        // (The press reports what the app threw.)
        assert_eq!(app.press("id:next").is_err(), turn == 2);
        app.settle();
    }
}

#[test]
fn tsx_data_table_shrink_height_renderer_switch_and_accessibility() {
    let source = r##"
import { cleanup, mount, signal, Text, View } from "nsh";
import { DataTable } from "nsh/base";

const height = signal(600);
const useB = signal(true);
const seenLive = signal(0);
let live = 0;

const data = Array.from({ length: 100 }, (_, r) => ({ name: `Row-${r}` }));
const renderA = (c: { text: string }) => {
  live += 1;
  cleanup(() => { live -= 1; });
  return <Text>{`A:${c.text}`}</Text>;
};
const renderB = (c: { text: string }) => {
  live += 1;
  cleanup(() => { live -= 1; });
  return <Text>{`B:${c.text}`}</Text>;
};

mount(() => (
  <View style={{ flex: 1 }}>
    <View style={{ flexDirection: "row" }}>
      <View testID="shrink" onPress={() => height.set(100)}><Text>Shrink</Text></View>
      <View testID="grow" onPress={() => height.set(600)}><Text>Grow</Text></View>
      <View testID="switch" onPress={() => useB.set(false)}><Text>UseA</Text></View>
      <View testID="count" onPress={() => seenLive.set(live)}><Text>Count</Text></View>
    </View>
    <Text>{`Live=${seenLive()}`}</Text>
    <DataTable
      testID="table"
      style={{ width: 320, height: height() }}
      rowHeight={20}
      rowHeader={false}
      columns={[{ key: "name", title: "Name", width: 300 }]}
      data={data}
      renderCell={useB() ? renderB : renderA}
    />
  </View>
));
"##;

    let mut app = start_tsx(source, Size::new(px(400.0), px(720.0)));
    app.wait_for("text:B:Row-0").unwrap();
    app.press("id:count").unwrap();
    app.settle();
    let tall_text = app
        .screen()
        .texts()
        .into_iter()
        .find(|t| t.starts_with("Live="))
        .unwrap();
    let tall: usize = tall_text["Live=".len()..].parse().unwrap();
    assert!(tall >= 25, "expected >= 25 live cells when tall: {tall}");

    // Shrink 600 -> 100: the cells out of the window go at once.
    app.press("id:shrink").unwrap();
    app.settle();
    app.press("id:count").unwrap();
    app.settle();
    let short_text = app
        .screen()
        .texts()
        .into_iter()
        .find(|t| t.starts_with("Live="))
        .unwrap();
    let short: usize = short_text["Live=".len()..].parse().unwrap();
    assert!(
        short <= 10,
        "shrinking height kept too many cells alive: {short} (was {tall})"
    );

    // A row out of the window is not in the accessibility tree.
    let tree = app
        .screen()
        .accessibility(Some("id:table"))
        .unwrap()
        .expect("table accessibility node");
    let dumped = format!("{tree:?}");
    assert!(
        dumped.contains("B:Row-0"),
        "expected Row-0 in accessibility tree: {dumped}"
    );
    assert!(
        !dumped.contains("B:Row-25"),
        "off-window row leaked into accessibility tree: {dumped}"
    );

    // Switch renderCell B -> A while small, then grow tall: newly filled rows
    // 26..28 must draw with A.
    app.press("id:switch").unwrap();
    app.settle();
    app.press("id:grow").unwrap();
    app.settle();
    for row in 26..=28 {
        app.wait_for(&format!("text:A:Row-{row}")).unwrap();
    }
    assert!(
        !app.screen()
            .texts()
            .iter()
            .any(|t| matches!(*t, "B:Row-26" | "B:Row-27" | "B:Row-28")),
        "stale B renderer survived switch to A for rows 26..28: {:?}",
        app.screen().texts()
    );

    // The same for a row that was drawn before: scroll Row-0 out of
    // view, switch renderCell B -> A, and scroll back up so Row-0 uses A.
    let mut scrolled = start_tsx(source, Size::new(px(400.0), px(720.0)));
    scrolled.wait_for("text:B:Row-0").unwrap();
    scrolled.press("id:shrink").unwrap();
    scrolled.settle();
    for _ in 0..16 {
        scrolled
            .wheel("id:table", point(px(0.0), px(10.0)))
            .unwrap();
        scrolled.settle();
    }
    assert!(!scrolled.shows("B:Row-0"));
    scrolled.press("id:switch").unwrap();
    scrolled.settle();
    for _ in 0..16 {
        scrolled
            .wheel("id:table", point(px(0.0), px(-10.0)))
            .unwrap();
        scrolled.settle();
    }
    scrolled.wait_for("text:A:Row-0").unwrap();
    assert!(!scrolled.shows("B:Row-0"));
}

#[test]
fn tsx_data_table_transitioning_cells_do_not_recycle_across_rows() {
    let source = r##"
import { mount, Text, View } from "nsh";
import { DataTable } from "nsh/base";

const data = Array.from({ length: 60 }, (_, r) => ({ name: `Row-${r}` }));

mount(() => (
  <DataTable
    testID="table"
    style={{ width: 320, height: 160 }}
    rowHeight={40}
    rowHeader={false}
    columns={[{ key: "name", title: "Name", width: 300 }]}
    data={data}
    renderCell={(c) => (
      <View class={c.row % 2 === 0 ? "bg-green-500" : "transition-colors duration-1000 bg-red-500"}>
        <Text>{c.text}</Text>
      </View>
    )}
  />
));
"##;

    let mut app = start_tsx(source, Size::new(px(400.0), px(400.0)));
    app.wait_for("text:Row-0").unwrap();

    // Warm past Render #2 so plain cells are already tracked.
    for _ in 0..16 {
        app.wheel("id:table", point(px(0.0), px(50.0))).unwrap();
    }
    app.settle();

    let seen: Arc<Mutex<Vec<MountItem>>> = Arc::default();
    let into = seen.clone();
    app.observe(move |_, batch| into.lock().unwrap().extend(batch.items.iter().cloned()));

    for _ in 0..8 {
        app.wheel("id:table", point(px(0.0), px(50.0))).unwrap();
    }
    app.settle();

    let items = seen.lock().unwrap();
    let view_creates = items
        .iter()
        .filter(|i| {
            matches!(
                i,
                MountItem::Create {
                    kind: nsh_core::ViewKind::View,
                    ..
                }
            )
        })
        .count();
    assert!(
        view_creates > 0,
        "transitioning cells must allocate fresh views instead of transitioning across rows"
    );
}

#[test]
fn tsx_pagination_render_item_reuses_plain_views_and_catches_errors() {
    let source = r##"
import { cleanup, ErrorBoundary, mount, signal, Text, View } from "nsh";
import { Pagination } from "nsh/base";

const page = signal(1);
let cleanups = 0;

mount(() => (
  <View>
    <View style={{ flexDirection: "row" }}>
      <View testID="prev" onPress={() => page.update((p) => p - 1)}>
        <Text>Prev</Text>
      </View>
      <View testID="next" onPress={() => page.update((p) => p + 1)}>
        <Text>Step</Text>
      </View>
    </View>
    <ErrorBoundary fallback={(err) => <Text>{`PagerErr:${String(err)}`}</Text>}>
      <Pagination
        page={page()}
        totalPages={10}
        onChange={({ page: next }) => page.set(next)}
        renderItem={(item) => {
          cleanup(() => { cleanups += 1; });
          if (item.kind === "page" && item.page === 5 && item.current) {
            throw new Error("pager-boom");
          }
          return (
            <View class="px-1">
              <Text>{`${item.kind}:${item.page}:c=${cleanups > 0 ? 1 : 0}`}</Text>
            </View>
          );
        }}
      />
    </ErrorBoundary>
  </View>
));
"##;

    let mut app = start_tsx(source, Size::new(px(500.0), px(200.0)));
    app.wait_for("text:page:1:c=0").unwrap();

    // Warm `previous`, `next`, `page-0`, `page-1`, and `page-2` through
    // Render #2 (page 1 -> 2 -> 3 -> 2 -> 3).
    app.press("id:next").unwrap();
    app.settle();
    app.press("id:next").unwrap();
    app.settle();
    app.press("id:prev").unwrap();
    app.settle();
    app.press("id:next").unwrap();
    app.settle();

    // Now stepping 3 -> 2 -> 3 hits Render #3+ for every updated slot.
    let seen: Arc<Mutex<Vec<MountItem>>> = Arc::default();
    let into = seen.clone();
    app.observe(move |_, batch| into.lock().unwrap().extend(batch.items.iter().cloned()));
    app.press("id:prev").unwrap();
    app.settle();
    app.press("id:next").unwrap();
    app.settle();
    let items = seen.lock().unwrap();
    assert!(
        !items.iter().any(|i| matches!(i, MountItem::Create { .. })),
        "Pagination renderItem should reuse plain views on Render #3+: {:?}",
        items.iter().take(10).collect::<Vec<_>>()
    );
    assert!(
        !items.iter().any(|i| matches!(i, MountItem::Delete { .. })),
        "Pagination renderItem should not delete views on Render #3+: {:?}",
        items.iter().take(10).collect::<Vec<_>>()
    );
    assert!(
        app.screen().texts().iter().any(|t| t.contains(":c=1")),
        "cleanup must have run during Pagination updates: {:?}",
        app.screen().texts()
    );
    drop(items);

    // Step 3 -> 4 -> 5: throw inside renderItem is caught by ErrorBoundary.
    app.press("id:next").unwrap();
    app.settle();
    app.press("id:next").unwrap();
    app.wait_for("text:PagerErr:Error: pager-boom").unwrap();
}

#[test]
fn tsx_data_table_responder_terminates_on_recycled_cell_update() {
    for nested in [false, true] {
        let source = format!(
            r##"
import {{ mount, signal, Text, View }} from "nsh";
import {{ DataTable }} from "nsh/base";

const rev = signal(0);
const log = signal("");
const push = (s: string) => log.update((prev) => (prev ? `${{prev}}|${{s}}` : s));

mount(() => (
  <View style={{{{ flex: 1 }}}}>
    <View testID="bump" onPress={{() => rev.update((n) => n + 1)}}>
      <Text>Bump</Text>
    </View>
    <Text>{{`Log=${{log()}}`}}</Text>
    <DataTable
      testID="table"
      style={{{{ width: 320, height: 120 }}}}
      rowHeight={{40}}
      rowHeader={{false}}
      columns={{[{{ key: "name", title: "Name", width: 300 }}]}}
      data={{[{{ name: `Row-${{rev()}}` }}]}}
      renderCell={{(c) => {{
        const inner = (
          <View
            testID="resp"
            onStartShouldSetResponder={{() => true}}
            onResponderGrant={{() => push(`grant:${{c.text}}`)}}
            onResponderRelease={{() => push(`release:${{c.text}}`)}}
            onResponderTerminate={{() => push(`terminate:${{c.text}}`)}}
          >
            <Text>{{c.text}}</Text>
          </View>
        );
        return {nested} ? <View class="px-1">{{inner}}</View> : inner;
      }}}}
    />
  </View>
));
"##
        );

        let mut app = start_tsx(&source, Size::new(px(400.0), px(300.0)));
        app.wait_for("text:Row-0").unwrap();

        // Warm slot past Render #2 so Render #3+ enters `begin_recycle`.
        app.press("id:bump").unwrap();
        app.wait_for("text:Row-1").unwrap();
        app.press("id:bump").unwrap();
        app.wait_for("text:Row-2").unwrap();

        // Press and hold the responder cell.
        app.touch(&[TouchPointer::new(
            1,
            vec![TouchAction::Down {
                target: "id:resp".into(),
                position: None,
            }],
        )])
        .unwrap();
        app.wait_for("text:Log=grant:Row-2").unwrap();

        // Mutate the cell's text while the finger is still down: `begin_recycle`
        // must fall back to `clear_children` so `onResponderTerminate` runs.
        app.press("id:bump").unwrap();
        app.wait_for("text:Row-3").unwrap();
        app.wait_for("text:Log=grant:Row-2|terminate:Row-2")
            .unwrap();

        // Lifting the finger afterwards must not leave a half-open gesture.
        app.touch(&[TouchPointer::new(1, vec![TouchAction::Up])])
            .unwrap();
        app.settle();
        assert!(
            app.shows("Log=grant:Row-2|terminate:Row-2"),
            "nested={nested}: unexpected responder log: {:?}",
            app.screen().texts()
        );
    }
}

#[test]
fn tsx_data_table_accessibility_props_toggle_with_important_for_accessibility() {
    let source = r##"
import { mount, signal, Text, View } from "nsh";
import { DataTable } from "nsh/base";

const step = signal(0);

mount(() => (
  <View style={{ flex: 1 }}>
    <View testID="step" onPress={() => step.update((n) => n + 1)}>
      <Text>Step</Text>
    </View>
    <DataTable
      testID="table"
      style={{ width: 320, height: 120 }}
      rowHeight={40}
      rowHeader={false}
      columns={[{ key: "name", title: "Name", width: 300 }]}
      data={[{ name: `Secret-${step()}` }]}
      renderCell={(c) =>
        step() % 2 === 0 ? (
          <View accessible accessibilityElementsHidden>
            <Text>{c.text}</Text>
          </View>
        ) : (
          <View accessible importantForAccessibility="no-hide-descendants">
            <Text>{c.text}</Text>
          </View>
        )
      }
    />
  </View>
));
"##;

    let mut app = start_tsx(source, Size::new(px(400.0), px(300.0)));
    for s in 0..=6 {
        if s > 0 {
            app.press("id:step").unwrap();
        }
        let secret = format!("Secret-{s}");
        app.wait_for(&format!("text:{secret}")).unwrap();
        let tree = app
            .screen()
            .accessibility(Some("id:table"))
            .unwrap()
            .expect("table accessibility node");
        let dumped = format!("{tree:?}");
        assert!(
            !dumped.contains(&secret),
            "step={s}: hidden cell text `{secret}` leaked into accessibility tree: {dumped}"
        );
    }
}

#[test]
fn tsx_data_table_throwing_responder_terminate_routes_to_error_boundary_on_render_2_and_3() {
    for (warm_bumps, nested) in [(0usize, false), (0, true), (2, false), (2, true)] {
        // 1. Throwing `onResponderTerminate` on Render #2 (`warm_bumps = 0`)
        //    and Render #3+ (`warm_bumps = 2`) must be caught by `<ErrorBoundary>`
        //    and render its fallback instead of leaving the cell blank.
        let throw_source = format!(
            r##"
import {{ ErrorBoundary, mount, signal, Text, View }} from "nsh";
import {{ DataTable }} from "nsh/base";

const rev = signal(0);

mount(() => (
  <View style={{{{ flex: 1 }}}}>
    <View testID="bump" onPress={{() => rev.update((n) => n + 1)}}>
      <Text>Bump</Text>
    </View>
    <ErrorBoundary fallback={{(err) => <Text>{{`TermCaught:${{String(err)}}`}}</Text>}}>
      <DataTable
        testID="table"
        style={{{{ width: 320, height: 120 }}}}
        rowHeight={{40}}
        rowHeader={{false}}
        columns={{[{{ key: "name", title: "Name", width: 300 }}]}}
        data={{[{{ name: `Row-${{rev()}}` }}]}}
        renderCell={{(c) => {{
          const inner = (
            <View
              testID="resp"
              onStartShouldSetResponder={{() => true}}
              onResponderTerminate={{() => {{
                throw new Error(`term-boom:${{c.text}}`);
              }}}}
            >
              <Text>{{c.text}}</Text>
            </View>
          );
          return {nested} ? <View class="px-1">{{inner}}</View> : inner;
        }}}}
      />
    </ErrorBoundary>
  </View>
));
"##
        );

        let mut app = start_tsx(&throw_source, Size::new(px(400.0), px(300.0)));
        app.wait_for("text:Row-0").unwrap();
        for step in 1..=warm_bumps {
            app.press("id:bump").unwrap();
            app.wait_for(&format!("text:Row-{step}")).unwrap();
        }
        let held_row = format!("Row-{warm_bumps}");
        app.touch(&[TouchPointer::new(
            1,
            vec![TouchAction::Down {
                target: "id:resp".into(),
                position: None,
            }],
        )])
        .unwrap();
        app.settle();

        app.press("id:bump").unwrap();
        app.wait_for(&format!("text:TermCaught:Error: term-boom:{held_row}"))
            .unwrap();
        app.touch(&[TouchPointer::new(1, vec![TouchAction::Up])])
            .unwrap();
        app.settle();
    }

    // 2. Non-throwing `onResponderTerminate` runs AFTER the replacement cell
    //    content has been rendered and mounted (`#8754`), on both Render #2 and Render #3.
    let order_source = r##"
import { mount, signal, Text, View } from "nsh";
import { DataTable } from "nsh/base";

const rev = signal(0);
const log = signal("");
let latestRendered = "";

mount(() => (
  <View style={{ flex: 1 }}>
    <View testID="bump" onPress={() => rev.update((n) => n + 1)}>
      <Text>Bump</Text>
    </View>
    <Text>{`Order=${log()}`}</Text>
    <DataTable
      testID="table"
      style={{ width: 320, height: 120 }}
      rowHeight={40}
      rowHeader={false}
      columns={[{ key: "name", title: "Name", width: 300 }]}
      data={[{ name: `Row-${rev()}` }]}
      renderCell={(c) => {
        latestRendered = c.text;
        return (
          <View
            testID="resp"
            onStartShouldSetResponder={() => true}
            onResponderGrant={() => log.set(`grant:${c.text}`)}
            onResponderTerminate={() =>
              log.update((prev) => `${prev}|term:${c.text}:after=${latestRendered}`)
            }
          >
            <Text>{c.text}</Text>
          </View>
        );
      }}
    />
  </View>
));
"##;

    let mut app = start_tsx(order_source, Size::new(px(400.0), px(300.0)));
    app.wait_for("text:Row-0").unwrap();
    // Hold on Render #1 (`Row-0`) and bump to Render #2 (`Row-1`).
    app.touch(&[TouchPointer::new(
        1,
        vec![TouchAction::Down {
            target: "id:resp".into(),
            position: None,
        }],
    )])
    .unwrap();
    app.wait_for("text:Order=grant:Row-0").unwrap();
    app.press("id:bump").unwrap();
    app.wait_for("text:Order=grant:Row-0|term:Row-0:after=Row-1")
        .unwrap();
    app.touch(&[TouchPointer::new(1, vec![TouchAction::Up])])
        .unwrap();
    app.settle();

    // Hold on Render #2 (`Row-1`) and bump to Render #3 (`Row-2`).
    app.touch(&[TouchPointer::new(
        2,
        vec![TouchAction::Down {
            target: "id:resp".into(),
            position: None,
        }],
    )])
    .unwrap();
    app.wait_for("text:Order=grant:Row-1").unwrap();
    app.press("id:bump").unwrap();
    app.wait_for("text:Order=grant:Row-1|term:Row-1:after=Row-2")
        .unwrap();
    app.touch(&[TouchPointer::new(2, vec![TouchAction::Up])])
        .unwrap();
    app.settle();
}

#[test]
fn tsx_data_table_forty_one_plain_views_recycle_while_mixed_and_oversized_cells_stay_clean() {
    // 1. 41 plain views + `<Text>` (43 <= 64 nodes) recycles in place while it scrolls.
    let plain41 = r##"
import { mount, Text, View } from "nsh";
import { DataTable } from "nsh/base";

const chips = Array.from({ length: 40 }, (_, i) => i);
const data = Array.from({ length: 120 }, (_, r) => ({ name: `P41-${r}` }));

mount(() => (
  <DataTable
    testID="table"
    style={{ width: 320, height: 180 }}
    rowHeight={40}
    rowHeader={false}
    columns={[{ key: "name", title: "Name", width: 300 }]}
    data={data}
    renderCell={(c) => (
      <View class="flex-row items-center">
        {chips.map(() => <View class="w-1 h-1" />)}
        <Text>{c.text}</Text>
      </View>
    )}
  />
));
"##;
    let mut app41 = start_tsx(plain41, Size::new(px(400.0), px(300.0)));
    app41.wait_for("text:P41-0").unwrap();
    app41.scroll("id:table", px(1200.0)).unwrap();
    app41.settle();
    let seen: Arc<Mutex<Vec<MountItem>>> = Arc::default();
    let into = seen.clone();
    app41.observe(move |_, batch| into.lock().unwrap().extend(batch.items.iter().cloned()));
    app41.scroll("id:table", px(1200.0)).unwrap();
    app41.settle();
    let items = seen.lock().unwrap();
    let creates = items
        .iter()
        .filter(|i| matches!(i, MountItem::Create { .. }))
        .count();
    let deletes = items
        .iter()
        .filter(|i| matches!(i, MountItem::Delete { .. }))
        .count();
    assert_eq!((creates, deletes), (0, 0), "a cell of 43 plain nodes");
    drop(items);

    // 2. Mixed cell (40 views, every other with `onPress`) and oversized plain
    //    cell (80 views > 64) disarm onto the untracked path and update cleanly.
    let mixed_and_oversized = r##"
import { mount, signal, Text, View } from "nsh";
import { DataTable } from "nsh/base";

const rev = signal(false);
const hit = signal("none");
const forty = Array.from({ length: 40 }, (_, i) => i);
const eighty = Array.from({ length: 80 }, (_, i) => i);
const baseRows = Array.from({ length: 40 }, (_, r) => ({
  mixed: `Mix-${r}`,
  big: `Big-${r}`,
}));

mount(() => (
  <View style={{ flex: 1 }}>
    <View testID="flip" onPress={() => rev.update((b) => !b)}>
      <Text>Flip</Text>
    </View>
    <Text>{`Hit=${hit()}`}</Text>
    <DataTable
      testID="table"
      style={{ width: 640, height: 180 }}
      rowHeight={40}
      rowHeader={false}
      columns={[
        {
          key: "mixed",
          title: "Mixed",
          width: 300,
          renderCell: (c) => (
            <View class="flex-row items-center">
              {forty.map((i) =>
                i % 2 === 0 ? (
                  <View
                    testID={i === 0 ? `m-${c.text}` : undefined}
                    class="w-2 h-2"
                    onPress={() => hit.set(`${c.text}:${i}`)}
                  />
                ) : (
                  <View class="w-1 h-1" />
                )
              )}
              <Text>{c.text}</Text>
            </View>
          ),
        },
        {
          key: "big",
          title: "Big",
          width: 300,
          renderCell: (c) => (
            <View class="flex-row items-center">
              <Text>{c.text}</Text>
              {eighty.map(() => <View class="w-1 h-1" />)}
            </View>
          ),
        },
      ]}
      data={rev() ? [...baseRows].reverse() : baseRows}
    />
  </View>
));
"##;
    let mut app_mo = start_tsx(mixed_and_oversized, Size::new(px(700.0), px(300.0)));
    app_mo.wait_for("text:Mix-0").unwrap();
    app_mo.wait_for("text:Big-0").unwrap();
    for expected_first in [39, 0, 39] {
        app_mo.press("id:flip").unwrap();
        app_mo
            .wait_for(&format!("text:Mix-{expected_first}"))
            .unwrap();
        app_mo
            .wait_for(&format!("text:Big-{expected_first}"))
            .unwrap();
    }
    app_mo.press("id:m-Mix-39").unwrap();
    app_mo.wait_for("text:Hit=Mix-39:0").unwrap();
}

/// The app may hold an element a `ref` was given, which is that of its own row
/// for good: no other row shows in its views.
#[test]
fn tsx_data_table_cells_with_a_ref_do_not_recycle_across_rows() {
    for cell in [
        "<View ref={(v) => held.push(v)}><Text>{c.text}</Text></View>",
        "<View><Text ref={(v) => held.push(v)}>{c.text}</Text></View>",
        "(() => { let v: any; const cell = <View><Text ref={v}>{c.text}</Text></View>; held.push(v); return cell; })()",
        "(() => { const v = signal<any>(null); held.push(v); return <View><Text ref={v}>{c.text}</Text></View>; })()",
    ] {
        let source = r#"
import { mount, signal, Text, View } from "nsh";
import { DataTable } from "nsh/base";

const held: any[] = [];
const data = Array.from({ length: 120 }, (_, r) => ({ name: `Ref-${r}` }));

mount(() => (
  <DataTable
    testID="table"
    style={{ width: 320, height: 180 }}
    rowHeight={40}
    rowHeader={false}
    columns={[{ key: "name", title: "Name", width: 300 }]}
    data={data}
    renderCell={(c) => CELL}
  />
));
"#
        .replace("CELL", cell);
        let mut app = start_tsx(&source, Size::new(px(400.0), px(300.0)));
        app.wait_for("text:Ref-0").unwrap();
        app.scroll("id:table", px(1200.0)).unwrap();
        app.settle();
        let seen: Arc<Mutex<Vec<MountItem>>> = Arc::default();
        let into = seen.clone();
        app.observe(move |_, batch| into.lock().unwrap().extend(batch.items.iter().cloned()));
        app.scroll("id:table", px(1200.0)).unwrap();
        app.settle();
        let items = seen.lock().unwrap();
        let creates = items
            .iter()
            .filter(|i| matches!(i, MountItem::Create { .. }))
            .count();
        // (30 rows come in sight, of a view and a text at least.)
        assert!(creates >= 30, "{creates} views made for {cell}");
    }
}

#[derive(Clone, Copy, PartialEq, Props)]
struct InlineProbeProps {
    value: Prop<SharedString>,
    render_item: Prop<Option<Renderer<SharedString>>>,
}

#[component]
fn InlineProbe(props: InlineProbeProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    text("").child(dynamic(move || {
        props
            .render_item
            .get()
            .map(|r| r.__render_inline("slot", props.value.get()))
    }))
}

#[test]
fn tsx_data_table_lone_text_updates_in_place_and_transitions_cleanly() {
    let source = r##"
import { ErrorBoundary, Text, View, mount, signal } from "nsh";
import { DataTable } from "nsh/base";
import { InlineProbe } from "app/probe";

const rev = signal(false);
const mode = signal<"str" | "num" | "jsx" | "empty" | "boom">("str");
let cellCalls = 0;
const baseRows = Array.from({ length: 120 }, (_, r) => ({
  a: `Str-${r}`,
  b: `ColB-${r}`,
}));

function switchMode(next: "str" | "num" | "jsx" | "empty" | "boom") {
  mode.set(next);
  rev.update((x) => !x);
}

mount(() => (
  <View style={{ flex: 1 }}>
    <View testID="flip" onPress={() => rev.update((x) => !x)}>
      <Text>Flip</Text>
    </View>
    <View testID="to-num" onPress={() => switchMode("num")}>
      <Text>ToNum</Text>
    </View>
    <View testID="to-jsx" onPress={() => switchMode("jsx")}>
      <Text>ToJsx</Text>
    </View>
    <View testID="to-empty" onPress={() => switchMode("empty")}>
      <Text>ToEmpty</Text>
    </View>
    <View testID="to-str" onPress={() => switchMode("str")}>
      <Text>ToStr</Text>
    </View>
    <View testID="to-boom" onPress={() => switchMode("boom")}>
      <Text>ToBoom</Text>
    </View>
    <ErrorBoundary fallback={(err) => <Text>{`Caught:${(err as Error).message}`}</Text>}>
      <InlineProbe
        value={`${mode()}:${(rev() ? baseRows[119] : baseRows[0]).a}`}
        renderItem={(v) => {
          const [m, label] = v.split(":");
          if (m === "str") return `Inline:${label}`;
          if (m === "num") return 42;
          if (m === "jsx") return <Text>{`InlineJsx:${label}`}</Text>;
          if (m === "empty") return null;
          throw new Error("lone-text-boom");
        }}
      />
      <DataTable
        testID="table"
        style={{ width: 420, height: 180 }}
        rowHeight={40}
        rowHeader={false}
        columns={[
          { key: "a", title: "A", width: 200 },
          { key: "b", title: "B", width: 200 },
        ]}
        data={(rev() ? [...baseRows].reverse() : baseRows).map((r) => ({
          ...r,
          m: mode(),
        }))}
        renderCell={(c) => {
          cellCalls += 1;
          const m = mode();
          if (m === "str") return c.text;
          if (m === "num") return c.row * 10 + c.column;
          if (m === "jsx") {
            return (
              <View class="px-1">
                <Text>{`jsx:${c.text}:${cellCalls > 20}`}</Text>
              </View>
            );
          }
          if (m === "empty") return null;
          throw new Error("lone-text-boom");
        }}
      />
    </ErrorBoundary>
  </View>
));
"##;

    static NEXT_PROBE: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "nsh-dt-lone-text-{}-{}",
        std::process::id(),
        NEXT_PROBE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("App.tsx");
    std::fs::write(&entry, source).unwrap();
    let mut probe_reg = nsh_core::element::Registry::ui_set("app/probe");
    probe_reg.register::<InlineProbe>();
    let ui_sets = vec![nsh_base::registry(), probe_reg];
    let bundle = compile_tsx(&entry, &ui_sets).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let viewport = Size::new(px(500.0), px(400.0));
    let mut config = EngineConfig {
        ui_sets,
        viewport,
        ..EngineConfig::new(bundle)
    };
    config.environment.window = viewport;
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();

    app.wait_for("text:Inline:Str-0").unwrap();

    let seen: Arc<Mutex<Vec<MountItem>>> = Arc::default();
    let into = seen.clone();
    app.observe(move |_, batch| into.lock().unwrap().extend(batch.items.iter().cloned()));

    // Render #2 (first update!) and Render #3+ must update lone text nodes in
    // place with zero Create / Delete / Insert / Remove items.
    for expected in [119, 0, 119] {
        app.press("id:flip").unwrap();
        app.wait_for(&format!("text:Inline:Str-{expected}"))
            .unwrap();
    }
    app.press("id:to-num").unwrap();
    app.wait_for("text:42").unwrap();
    app.press("id:to-str").unwrap();
    app.wait_for("text:Inline:Str-119").unwrap();

    let items = std::mem::take(&mut *seen.lock().unwrap());
    let structural: Vec<_> = items
        .iter()
        .filter(|i| {
            matches!(
                i,
                MountItem::Create { .. }
                    | MountItem::Delete { .. }
                    | MountItem::Insert { .. }
                    | MountItem::Remove { .. }
            )
        })
        .collect();
    assert!(
        structural.is_empty(),
        "in-place lone text updates emitted structural items: {:?}",
        &structural[..structural.len().min(10)]
    );

    // Transition lone text -> JSX -> null -> lone text -> throw inside ErrorBoundary.
    // (`switchMode` flips `rev`, so `rev` goes true -> false -> true -> false -> true.)
    app.press("id:to-jsx").unwrap();
    app.wait_for("text:InlineJsx:Str-0").unwrap();
    app.wait_for("text:jsx:Str-0:true").unwrap();
    app.press("id:flip").unwrap();
    app.wait_for("text:InlineJsx:Str-119").unwrap();
    app.wait_for("text:jsx:Str-119:true").unwrap();

    app.press("id:to-empty").unwrap();
    app.settle();
    assert!(!app.screen().shows("text:InlineJsx:Str-119"));
    assert!(!app.screen().shows("text:jsx:Str-119:true"));

    app.press("id:to-str").unwrap();
    app.wait_for("text:Inline:Str-119").unwrap();
    app.press("id:flip").unwrap();
    app.wait_for("text:Inline:Str-0").unwrap();

    app.press("id:to-boom").unwrap();
    app.wait_for("text:Caught:lone-text-boom").unwrap();
    assert!(!app.screen().shows("text:Inline:Str-0"));
}
