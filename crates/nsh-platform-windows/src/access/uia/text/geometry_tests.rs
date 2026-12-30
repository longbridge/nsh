//! Exercise the COM providers against a windowless RichEdit. Except for
//! AppView tests, the surface has no HWND and client (0, 0) is screen (0, 0).

use std::rc::Rc;

use nsh_core::{InputConfig, Points};
use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetUBound};

use super::*;
use crate::{geom::rect, surface::Surface, text_input, view::NshView};

struct Field {
    surface: Rc<Surface>,
    view: NshView,
    provider: ITextProvider2,
}

impl Field {
    fn new(text: &str, width: f32, height: f32, multiline: bool) -> Self {
        let (surface, id) = tests::mounted_input("");
        surface.resized((800, 600), 1.0);
        let view = surface.view(id).unwrap();
        let mut config = InputConfig {
            multiline,
            ..Default::default()
        };
        config.style.font_size = Points(16.0);
        config.style.line_height = Points(22.0);
        text_input::config(&surface, &view, &config);
        let provider = Text {
            key: surface.key(),
            source: Source::View(id),
        }
        .into();
        let field = Self {
            surface,
            view,
            provider,
        };
        field.resize(width, height);
        text_input::value(&field.view, text, 0);
        field
    }

    fn resize(&self, width: f32, height: f32) {
        self.view.state_mut().frame = rect(16., 24., width + 8., height + 12.);
        text_input::content(&self.view, rect(4., 6., width, height));
    }

    fn span(&self, start: u32, end: u32) -> ITextRangeProvider {
        range(self.surface.key(), Source::View(self.view.id()), start, end)
    }

    fn document(&self) -> ITextRangeProvider {
        // SAFETY: the input is mounted on this thread.
        unsafe { self.provider.DocumentRange().unwrap() }
    }

    fn at(&self, x: f64, y: f64) -> ITextRangeProvider {
        // SAFETY: the input is mounted on this thread.
        unsafe { self.provider.RangeFromPoint(UiaPoint { x, y }).unwrap() }
    }

    fn visible(&self) -> Vec<String> {
        visible(&self.provider)
    }
}

fn visible(provider: &ITextProvider2) -> Vec<String> {
    // SAFETY: the provider returns an owned VT_UNKNOWN array of text
    // ranges. GetElement gives us one reference to release per element.
    unsafe {
        let array = provider.GetVisibleRanges().unwrap();
        let mut result = Vec::new();
        for i in 0..=SafeArrayGetUBound(array, 1).unwrap() {
            let mut item: Option<ITextRangeProvider> = None;
            SafeArrayGetElement(array, &i, (&raw mut item).cast()).unwrap();
            result.push(item.unwrap().GetText(-1).unwrap().to_string());
        }
        SafeArrayDestroy(array).unwrap();
        result
    }
}

fn rectangles(span: &ITextRangeProvider) -> Vec<[f64; 4]> {
    // SAFETY: an owned VT_R8 array with one x, y, width, height per row.
    unsafe {
        let array = span.GetBoundingRectangles().unwrap();
        let n = SafeArrayGetUBound(array, 1).unwrap() + 1;
        assert_eq!(n % 4, 0);
        let mut rows = vec![[0.0; 4]; n as usize / 4];
        for (i, value) in rows.iter_mut().flatten().enumerate() {
            SafeArrayGetElement(array, &(i as i32), (value as *mut f64).cast()).unwrap();
        }
        SafeArrayDestroy(array).unwrap();
        rows
    }
}

fn alert_input(
    surface: &Rc<Surface>,
    window: nsh_core::NodeId,
    value: &str,
) -> (u64, ITextProvider2) {
    show_alert_input(surface, window, value, true)
}

fn show_alert_input(
    surface: &Rc<Surface>,
    window: nsh_core::NodeId,
    value: &str,
    reduce_motion: bool,
) -> (u64, ITextProvider2) {
    use nsh_core::{AlertDialogRequest, DialogButton, DialogButtonStyle, DialogInput};
    let mut env = surface.environment.get();
    env.reduce_motion = reduce_motion;
    surface.environment.set(env);
    crate::system::show_dialog(
        surface,
        window,
        &AlertDialogRequest {
            id: 9,
            title: Some("Rename item".into()),
            message: Some("Enter a new name.".into()),
            buttons: vec![DialogButton {
                text: "Rename".into(),
                style: DialogButtonStyle::Default,
            }],
            cancelable: true,
            sheet: false,
            input: Some(DialogInput::new(value)),
        },
    );
    let serial = crate::system::active_dialog(surface, window)
        .unwrap()
        .serial;
    let field = dialog_input_provider(surface.key(), serial);
    // SAFETY: the active dialog owns this field on the test thread.
    let provider = unsafe {
        field
            .GetPatternProvider(UIA_TextPattern2Id)
            .unwrap()
            .cast()
            .unwrap()
    };
    (serial, provider)
}

#[test]
fn alert_input_geometry_follows_the_text_and_not_the_selection() {
    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    let surface = app.surface();
    surface.resized((640, 480), 1.);
    surface.root.state_mut().frame = rect(0., 0., 640., 480.);
    let (serial, provider) = alert_input(surface, nsh_core::ROOT_ID, "Quarterly Report");
    let span = |a, b| range(surface.key(), Source::DialogInput(serial), a, b);
    let first = span(0, 9);
    let last = span(10, 16);
    let [x, y, w, h] = rectangles(&last)[0];
    let [left, _, width, _] = rectangles(&first)[0];
    assert!(left + width <= x + 1., "{left} + {width} > {x}");
    assert!(rectangles(&span(4, 4)).is_empty());
    // SAFETY: all ranges belong to the live dialog on this thread.
    unsafe {
        first.Select().unwrap();
        let hit = provider
            .RangeFromPoint(UiaPoint {
                x: x + w * 0.5,
                y: y + h * 0.5,
            })
            .unwrap();
        let at = hit
            .CompareEndpoints(
                TextPatternRangeEndpoint_Start,
                &last,
                TextPatternRangeEndpoint_Start,
            )
            .unwrap();
        assert!((1..6).contains(&at), "{at}");
        assert_eq!(visible(&provider), ["Quarterly Report"]);
        let input = crate::system::dialog_access(surface, serial)
            .unwrap()
            .input
            .unwrap();
        assert_eq!(input.selection, (0, 9));
        crate::system::clear(surface);
        assert_eq!(
            last.GetBoundingRectangles().unwrap_err().code(),
            not_available().code()
        );
    }
}

#[test]
fn alert_input_tracks_the_opening_card() {
    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    let surface = app.surface();
    surface.resized((640, 480), 1.);
    surface.root.state_mut().frame = rect(0., 0., 640., 480.);
    let (serial, provider) =
        show_alert_input(surface, nsh_core::ROOT_ID, "Quarterly Report", false);
    surface.step_frame_clients_at(1.);
    surface.step_frame_clients_at(1.025);
    let first = range(surface.key(), Source::DialogInput(serial), 0, 9);
    let [x, y, w, h] = rectangles(&first)[0];
    // SAFETY: the opening alert is still mounted on this thread.
    unsafe {
        let hit = provider
            .RangeFromPoint(UiaPoint { x, y: y + h / 2. })
            .unwrap();
        assert!(
            hit.Compare(&range(surface.key(), Source::DialogInput(serial), 0, 0))
                .unwrap()
                .as_bool()
        );
    }
    surface.step_frame_clients_at(2.);
    let settled = rectangles(&first)[0];
    assert!(x < settled[0] && w > settled[2], "{x}, {w} vs {settled:?}");
    crate::system::clear(surface);
}

#[test]
fn alert_input_geometry_tracks_edits_and_preserves_utf16_offsets() {
    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    let surface = app.surface();
    surface.resized((960, 720), 1.5);
    surface.root.state_mut().frame = rect(0., 0., 640., 480.);
    let (serial, provider) = alert_input(surface, nsh_core::ROOT_ID, "");
    // SAFETY: a retained provider for the active field on this thread.
    unsafe {
        assert!(rectangles(&provider.DocumentRange().unwrap()).is_empty());
        assert_eq!(visible(&provider), [""]);
        assert!(crate::system::set_dialog_input_value(
            surface,
            serial,
            "ab😀xyz"
        ));
        let span = |a, b| range(surface.key(), Source::DialogInput(serial), a, b);
        let tail = span(4, 7);
        let [x, y, _, h] = rectangles(&tail)[0];
        let hit = provider
            .RangeFromPoint(UiaPoint { x, y: y + h / 2. })
            .unwrap();
        assert!(hit.Compare(&span(4, 4)).unwrap().as_bool());
        assert_eq!(visible(&provider), ["ab😀xyz"]);
        assert!(crate::system::set_dialog_input_value(surface, serial, "ab"));
        assert!(rectangles(&tail).is_empty());
    }
    crate::system::clear(surface);
}

#[test]
fn alert_input_geometry_tracks_horizontal_scroll_in_a_secondary_window() {
    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    let surface = app.surface();
    let hwnd = crate::app_window::tests::open_test_window(surface, 7, None);
    surface.view(7).unwrap().state_mut().frame = rect(0., 0., 640., 480.);
    let text = "0123456789".repeat(20);
    let (serial, provider) = alert_input(surface, 7, &text);
    let span = |a, b| range(surface.key(), Source::DialogInput(serial), a, b);
    let head = span(0, 5);
    let tail = span(195, 200);
    let before = crate::system::dialog_access(surface, serial).unwrap();
    scroll_range(&head, true);
    assert!(rectangles(&tail).is_empty());
    let shown = visible(&provider).concat();
    assert!(
        shown.starts_with("01234") && shown.len() < text.len(),
        "{shown}"
    );
    let [x, y, _, h] = rectangles(&head)[0];
    let (ox, oy) = super::super::client_origin(hwnd);
    let scale = f64::from(crate::window::dpi(hwnd)) / 96.;
    let bounds = before.input.as_ref().unwrap().rect.unwrap();
    assert!(x > ox + f64::from(bounds.origin.x.0) * scale);
    assert!(y >= oy + f64::from(bounds.origin.y.0) * scale);
    // SAFETY: the provider and ranges belong to the same live secondary window.
    unsafe {
        let hit = provider
            .RangeFromPoint(UiaPoint { x, y: y + h / 2. })
            .unwrap();
        assert!(hit.Compare(&span(0, 0)).unwrap().as_bool());
    }
    scroll_range(&tail, false);
    assert!(rectangles(&head).is_empty());
    assert!(!rectangles(&tail).is_empty());
    assert!(visible(&provider).concat().ends_with("56789"));
    let after = crate::system::dialog_access(surface, serial).unwrap();
    assert_eq!(
        after.input.unwrap().selection,
        before.input.unwrap().selection
    );
    assert_eq!(after.focus, before.focus);
    crate::system::clear(surface);
    crate::app_window::close_all(surface);
}

#[test]
fn single_line_bounds_follow_the_focused_field_and_its_text_direction() {
    let field = Field::new("Quarterly Report", 270., 40., false);
    field.view.state_mut().frame = rect(190., 90., 278., 52.);
    text_input::focus(&field.view);
    let [x, y, _, h] = rectangles(&field.span(10, 16))[0];
    // SAFETY: these providers address the same mounted field.
    unsafe {
        assert!(
            field
                .at(x, y + h / 2.)
                .Compare(&field.span(10, 10))
                .unwrap()
                .as_bool()
        );
    }
    for text in ["שלום", "سلام", "abc שלום", "שלום 123", "A😀B"] {
        text_input::value(&field.view, text, 0);
        assert_eq!(field.visible(), [text], "{text}");
        let rows = rectangles(&field.document());
        assert_eq!(rows.len(), 1, "{text}");
        assert!(rows[0][0] >= 194. && rows[0][2] > 0., "{text}: {rows:?}");
    }
}

fn check_bidi(provider: &ITextProvider2, span: impl Fn(u32, u32) -> ITextRangeProvider) {
    let mut boxes = Vec::new();
    for i in [0, 1, 3, 2, 4, 5] {
        let rows = rectangles(&span(i, i + 1));
        assert_eq!(rows.len(), 1, "{i}");
        let [x, y, w, h] = rows[0];
        // SAFETY: read insertion points in this thread's active field.
        unsafe {
            let hit = provider
                .RangeFromPoint(UiaPoint {
                    x: x + w * 0.5,
                    y: y + h * 0.5,
                })
                .unwrap();
            let at = hit
                .CompareEndpoints(
                    TextPatternRangeEndpoint_Start,
                    &span(0, 0),
                    TextPatternRangeEndpoint_Start,
                )
                .unwrap();
            boxes.push((i, x, w, at));
        }
    }
    for &(i, _, _, at) in &boxes {
        assert!((i as i32..=i as i32 + 1).contains(&at), "{boxes:?}");
    }
    assert!(
        boxes
            .windows(2)
            .all(|pair| (pair[0].1 + pair[0].2 - pair[1].1).abs() <= 1.),
        "{boxes:?}"
    );
    assert_eq!(rectangles(&span(1, 3)).len(), 2);
    assert_eq!(visible(provider), ["abאבcd"]);
}

#[test]
fn bidi_edges_in_alert() {
    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    let surface = app.surface();
    surface.resized((640, 480), 1.);
    surface.root.state_mut().frame = rect(0., 0., 640., 480.);
    let (serial, provider) = alert_input(surface, nsh_core::ROOT_ID, "abאבcd");
    check_bidi(&provider, |a, b| {
        range(surface.key(), Source::DialogInput(serial), a, b)
    });
    crate::system::clear(surface);
}

#[test]
fn bidi_edges_in_input() {
    let field = Field::new("abאבcd", 270., 40., false);
    text_input::focus(&field.view);
    check_bidi(&field.provider, |a, b| field.span(a, b));
}

#[test]
fn arabic_digits_with_a_neutral_separator_keep_their_own_bounds() {
    let text = "١٢ ٣٤";
    let check = |provider: &ITextProvider2, span: &dyn Fn(u32, u32) -> ITextRangeProvider| {
        assert_eq!(visible(provider), [text]);
        let first = rectangles(&span(0, 2))[0];
        let last = rectangles(&span(3, 5))[0];
        assert!(first[0] + first[2] <= last[0] || last[0] + last[2] <= first[0]);
    };
    let field = Field::new(text, 120., 40., false);
    check(&field.provider, &|a, b| field.span(a, b));
    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    let surface = app.surface();
    surface.resized((640, 480), 1.);
    surface.root.state_mut().frame = rect(0., 0., 640., 480.);
    let (serial, provider) = alert_input(surface, nsh_core::ROOT_ID, text);
    check(&provider, &|a, b| {
        range(surface.key(), Source::DialogInput(serial), a, b)
    });
    crate::system::clear(surface);
}

#[test]
fn clipped_bidi_text_exposes_disjoint_logical_ranges() {
    // In visual order the left edge is abג and the right edge is אcd.
    let text = format!("abא{}גcd", "ב".repeat(80));
    let check = |provider: &ITextProvider2, span: &dyn Fn(u32, u32) -> ITextRangeProvider| {
        scroll_range(&span(0, 2), true);
        let left = visible(provider);
        assert_eq!(left.len(), 2, "{left:?}");
        assert_eq!(left[0], "ab");
        assert!(left[1].ends_with('ג') && !left[1].contains('א'), "{left:?}");
        assert!(rectangles(&span(2, 3)).is_empty());
        scroll_range(&span(2, 3), false);
        assert!(!rectangles(&span(2, 3)).is_empty());
        assert!(visible(provider).concat().contains('א'));
        scroll_range(&span(84, 86), false);
        let right = visible(provider);
        assert_eq!(right.len(), 2, "{right:?}");
        assert!(
            right[0].starts_with('א') && !right[0].contains('ג'),
            "{right:?}"
        );
        assert_eq!(right[1], "cd");
        assert!(rectangles(&span(83, 84)).is_empty());
    };
    let field = Field::new(&text, 120., 40., false);
    check(&field.provider, &|a, b| field.span(a, b));
    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    let surface = app.surface();
    surface.resized((640, 480), 1.);
    surface.root.state_mut().frame = rect(0., 0., 640., 480.);
    let (serial, provider) = alert_input(surface, nsh_core::ROOT_ID, &text);
    check(&provider, &|a, b| {
        range(surface.key(), Source::DialogInput(serial), a, b)
    });
    crate::system::clear(surface);
}

#[test]
fn screen_point_picks_text_independently_of_selection() {
    let field = Field::new("abcdef\nghijk", 200., 85., true);
    text_input::set_selection(&field.view, 2, 4);
    let before = text_input::accessible_utf16(&field.view).unwrap().1;
    // SAFETY: all ranges belong to the same mounted field.
    unsafe {
        assert!(
            field
                .at(20., 60.)
                .Compare(&field.span(7, 7))
                .unwrap()
                .as_bool()
        );
        assert!(
            field
                .at(180., 37.)
                .Compare(&field.span(6, 6))
                .unwrap()
                .as_bool()
        );
    }
    assert_eq!(text_input::accessible_utf16(&field.view).unwrap().1, before);
}

#[test]
fn bounds_split_at_lines_and_stop_at_the_range_end() {
    let field = Field::new("abcdef\nghijk", 200., 85., true);
    let whole = rectangles(&field.document());
    assert_eq!(whole.len(), 2, "{whole:?}");
    let part = rectangles(&field.span(2, 9));
    assert_eq!(part.len(), 2);
    assert_eq!(whole[0][0], 20.);
    assert_eq!(whole[0][1], 30.);
    assert!(part[0][0] > whole[0][0]);
    assert!(part[1][1] > part[0][1]);
    assert!(part[1][2] < whole[1][2]);
    assert_eq!(rectangles(&field.span(0, 7)), whole[..1]);
    assert!(rectangles(&field.span(3, 3)).is_empty());
}

#[test]
fn scrolling_changes_the_visible_range_and_hides_old_lines() {
    let field = Field::new("first\nsecond\nthird\nfourth\nfifth\nlast", 180., 40., true);
    let before = field.visible().concat();
    assert!(
        before.starts_with("first") && !before.contains("third"),
        "{before:?}"
    );
    let limit = text_input::with_accessible_layout(&field.view, |editor, _, _, scale| {
        Points(editor.scroll_limit() as f32 / scale)
    })
    .unwrap();
    text_input::scroll_to(&field.view, limit);
    let after = field.visible().concat();
    assert!(
        after.ends_with("last") && !after.contains("first"),
        "{after:?}"
    );
    assert!(rectangles(&field.span(0, 5)).is_empty());
    assert!(!rectangles(&field.document()).is_empty());
}

#[test]
fn clip_can_split_the_visible_text_into_disjoint_spans() {
    let field = Field::new("abcdefghijklm\nABCDEFGHIJKLM", 250., 80., true);
    let parent = NshView::new(3, nsh_core::ViewKind::View);
    parent.state_mut().style.overflow_hidden = true;
    parent.state_mut().frame = rect(8., 11., 54., 65.);
    parent.insert_before(&field.surface.root, None);
    field.view.insert_before(&parent, None);

    let shown = field.visible();
    assert_eq!(shown.len(), 2, "{shown:?}");
    for (line, text) in shown.iter().zip(["abcdefghijklm", "ABCDEFGHIJKLM"]) {
        assert!(!line.is_empty() && line.len() < text.len() && text.starts_with(line));
    }
    let rows = rectangles(&field.document());
    assert_eq!(rows.len(), 2);
    for [x, y, width, height] in rows {
        assert_eq!(x, 28.);
        assert!(x + width <= 62. && y + height <= 76.);
    }
    assert!(rectangles(&field.span(10, 13)).is_empty());

    parent.state_mut().frame = rect(8., 11., 54., 20.);
    assert_eq!(field.visible(), [""]);
    assert!(rectangles(&field.document()).is_empty());
}

#[test]
fn zoom_and_dpi_apply_to_both_rectangles_and_points() {
    let field = Field::new("one\ntwo", 160., 100., true);
    let doc = field.document();
    let before = rectangles(&doc);
    assert_eq!(before.len(), 2);
    let scroll = NshView::new(3, nsh_core::ViewKind::Scroll);
    {
        let mut state = scroll.state_mut();
        state.frame = rect(12., 16., 400., 300.);
        let size = state.frame.size;
        let zoom = state.scroll.as_mut().unwrap();
        zoom.content = size;
        zoom.behavior.max_zoom = 4.;
        zoom.zoom = 2.;
    }
    scroll.insert_before(&field.surface.root, None);
    field.view.insert_before(&scroll, None);
    // The displayed transform can change before RichEdit lays out again.
    field.surface.resized((1200, 900), 1.5);
    let rows = rectangles(&doc);
    assert_eq!(rows.len(), 2);
    for ([x, y, w, h], [left, top, width, height]) in rows.iter().copied().zip(before) {
        assert_eq!(x, 18. + left * 3.);
        assert_eq!(y, 24. + top * 3.);
        assert_eq!(w, width * 3.);
        assert_eq!(h, height * 3.);
    }
    let [x, y, _, h] = rows[1];
    // SAFETY: both ranges belong to this thread's field.
    unsafe {
        assert!(
            field
                .at(x, y + h / 2.)
                .Compare(&field.span(4, 4))
                .unwrap()
                .as_bool()
        );
    }
}

#[test]
fn hits_and_clipping_do_not_split_utf16_pairs() {
    let field = Field::new("a😀b", 190., 60., true);
    let [x, y, width, height] = rectangles(&field.span(1, 3))[0];
    assert!(width > 0.);
    let start = field.span(1, 1);
    let end = field.span(3, 3);
    for dx in 0..width as i32 {
        let hit = field.at(x + f64::from(dx), y + height / 2.);
        // SAFETY: all ranges belong to this thread's field.
        unsafe {
            assert!(hit.Compare(&start).unwrap().as_bool() || hit.Compare(&end).unwrap().as_bool());
        }
    }
    field.surface.resized(((x + width / 2.) as u32, 200), 1.);
    assert_eq!(field.visible(), ["a😀"]);
}

#[test]
fn offscreen_rows_do_not_leak_into_the_last_visible_row() {
    let field = Field::new("one\ntwo\nthree", 160., 60., true);
    let doc = field.document();
    let initial = rectangles(&doc);
    assert_eq!(initial.len(), 3);
    assert!(initial[2][3] < initial[1][3]);
    field.view.state_mut().frame.origin.y = Points(-32.);
    assert!(rectangles(&field.span(0, 3)).is_empty());
    let shown = field.visible().concat();
    assert!(
        shown.starts_with("two") && shown.ends_with("three"),
        "{shown:?}"
    );
    field.view.state_mut().frame.origin.y = Points(700.);
    assert!(rectangles(&doc).is_empty());
    assert_eq!(field.visible(), [""]);
}

#[test]
fn a_secondary_window_uses_its_own_screen_origin() {
    use nsh_core::{MountItem, ViewKind};

    use crate::app_window;

    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    let surface = app.surface();
    let hwnd = app_window::tests::open_test_window(surface, 7, None);
    let id = 70;
    for item in [
        MountItem::Create {
            id,
            kind: ViewKind::Input,
        },
        MountItem::Insert {
            parent: 7,
            child: id,
            before: None,
        },
    ] {
        surface.mounter.borrow_mut().apply(surface, &item);
    }
    surface.view(7).unwrap().state_mut().frame = rect(0., 0., 400., 300.);
    let view = surface.view(id).unwrap();
    let config = InputConfig {
        multiline: true,
        ..Default::default()
    };
    text_input::config(surface, &view, &config);
    let field = Field {
        surface: surface.clone(),
        view,
        provider: Text {
            key: surface.key(),
            source: Source::View(id),
        }
        .into(),
    };
    field.resize(200., 100.);
    text_input::value(&field.view, "first\nsecond", 0);
    let (ox, oy) = super::super::client_origin(hwnd);
    let scale = f64::from(crate::window::dpi(hwnd)) / 96.;
    let rows = rectangles(&field.document());
    assert_eq!(rows.len(), 2);
    assert!((rows[0][0] - (ox + scale * 20.)).abs() <= 1.);
    assert!((rows[0][1] - (oy + scale * 30.)).abs() <= 1.);
    let [x, y, _, h] = rows[1];
    // SAFETY: both ranges are live in the secondary window.
    unsafe {
        assert!(
            field
                .at(x, y + h / 2.)
                .Compare(&field.span(6, 6))
                .unwrap()
                .as_bool()
        );
    }
    app_window::close_all(surface);
}

#[test]
fn line_units_follow_the_rows_under_the_pointer_and_reflow() {
    let text = "alpha bravo charlie delta echo foxtrot golf hotel";
    let field = Field::new(text, 110., 300., true);
    let doc = field.document();
    let rows = rectangles(&doc);
    assert!(rows.len() >= 3);
    let line = field.span(0, 0);
    // SAFETY: all ranges belong to this thread's live field.
    unsafe {
        line.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
        let mut read = String::new();
        for (i, &[x, y, width, height]) in rows.iter().enumerate() {
            if i > 0 {
                assert_eq!(line.Move(TextUnit_Line, 1).unwrap(), 1);
            }
            let hit = field.at(x + width / 2., y + height / 2.);
            hit.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
            assert!(line.Compare(&hit).unwrap().as_bool());
            let bounds = rectangles(&line);
            assert_eq!(bounds.len(), 1);
            assert_eq!(bounds[0][1], y);
            read.push_str(&line.GetText(-1).unwrap().to_string());
        }
        assert_eq!(read, text);
        let last = line.Clone().unwrap();
        assert_eq!(line.Move(TextUnit_Line, 1).unwrap(), 0);
        assert!(line.Compare(&last).unwrap().as_bool());
        line.ExpandToEnclosingUnit(TextUnit_Paragraph).unwrap();
        assert!(line.Compare(&doc).unwrap().as_bool());

        field.resize(680., 80.);
        last.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
        assert!(last.Compare(&doc).unwrap().as_bool());
    }
}

#[test]
fn a_collapsed_input_does_not_keep_its_previous_wraps() {
    let text = "one two three four five six\nnext";
    let field = Field::new(text, 64., 140., true);
    let span = field.span(0, 0);
    // SAFETY: the field remains mounted throughout the resizes.
    unsafe {
        span.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
        assert!(span.GetText(-1).unwrap().len() < text.find('\n').unwrap());
        for (width, height) in [(400., 0.), (0., 80.)] {
            field.resize(width, height);
            span.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
            assert_eq!(
                span.GetText(-1).unwrap().to_string(),
                "one two three four five six\n"
            );
        }
        field.resize(64., 140.);
        span.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
        assert!(span.GetText(-1).unwrap().len() < text.find('\n').unwrap());
    }
}

#[test]
fn a_line_endpoint_stops_at_a_wrap_in_either_direction() {
    let text = "alpha bravo charlie delta echo foxtrot golf hotel";
    let field = Field::new(text, 110., 300., true);
    let rows = rectangles(&field.document());
    assert!(rows.len() >= 3);
    let first = field.span(0, 0);
    let start = TextPatternRangeEndpoint_Start;
    let end = TextPatternRangeEndpoint_End;
    // SAFETY: all ranges belong to this thread's live field.
    unsafe {
        assert_eq!(first.MoveEndpointByUnit(end, TextUnit_Line, 1).unwrap(), 1);
        let wrap = first.GetText(-1).unwrap().len() as u32;
        assert!(wrap > 1 && wrap < text.len() as u32);
        let boundary = field.span(wrap, wrap);
        let caret = field.span(wrap + 1, wrap + 1);
        assert_eq!(caret.Move(TextUnit_Line, -1).unwrap(), -1);
        assert!(caret.Compare(&boundary).unwrap().as_bool());
        assert_eq!(caret.Move(TextUnit_Line, -1).unwrap(), -1);
        assert!(caret.Compare(&field.span(0, 0)).unwrap().as_bool());
        assert_eq!(caret.Move(TextUnit_Line, 1).unwrap(), 1);
        assert!(caret.Compare(&boundary).unwrap().as_bool());

        // A partial selection moves from the start of its containing row.
        let partial = field.span(wrap + 1, wrap + 2);
        assert_eq!(partial.Move(TextUnit_Line, -1).unwrap(), -1);
        assert!(partial.Compare(&first).unwrap().as_bool());
        let clipped = field.span(1, 2);
        assert_eq!(clipped.Move(TextUnit_Line, -1).unwrap(), 0);
        assert!(clipped.Compare(&field.span(1, 2)).unwrap().as_bool());

        // Moving an endpoint across the other collapses the range there.
        let span = field.span(1, 2);
        assert_eq!(span.MoveEndpointByUnit(start, TextUnit_Line, 1).unwrap(), 1);
        assert!(span.Compare(&boundary).unwrap().as_bool());
        assert_eq!(span.MoveEndpointByUnit(end, TextUnit_Line, -1).unwrap(), -1);
        assert!(span.Compare(&field.span(0, 0)).unwrap().as_bool());
    }
}

#[test]
fn line_navigation_reaches_clipped_rows_without_scrolling_or_selecting() {
    let text = "one two three four five six seven eight nine ten eleven twelve";
    let field = Field::new(text, 94., 38., true);
    let before = field.visible();
    let selection = text_input::accessible_utf16(&field.view).unwrap().1;
    let doc = field.document();
    let caret = field.span(0, 0);
    let end = text.encode_utf16().count() as u32;
    // SAFETY: all ranges belong to this thread's live field.
    unsafe {
        let steps = doc.Move(TextUnit_Line, i32::MAX).unwrap();
        assert!(steps >= 2);
        let last = doc.GetText(-1).unwrap().to_string();
        assert!(!last.is_empty() && text.ends_with(&last));
        assert!(rectangles(&doc).is_empty());
        assert_eq!(caret.Move(TextUnit_Line, i32::MAX).unwrap(), steps + 1);
        assert!(caret.Compare(&field.span(end, end)).unwrap().as_bool());
        assert_eq!(caret.Move(TextUnit_Line, 1).unwrap(), 0);
        caret.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
        assert!(caret.Compare(&doc).unwrap().as_bool());
        assert_eq!(caret.Move(TextUnit_Line, i32::MIN).unwrap(), -steps);
        let first = field.span(0, 0);
        first.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
        assert!(caret.Compare(&first).unwrap().as_bool());
        assert_eq!(
            doc.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Line, i32::MIN)
                .unwrap(),
            -steps - 1
        );
        assert!(doc.Compare(&field.span(0, 0)).unwrap().as_bool());
    }
    assert_eq!(field.visible(), before);
    assert_eq!(
        text_input::accessible_utf16(&field.view).unwrap().1,
        selection
    );
}

#[test]
fn display_lines_preserve_breaks_and_utf16_offsets() {
    let text = "A😀 alpha bravo charlie\n\nשלום עולם another line\n";
    let field = Field::new(text, 88., 300., true);
    let line = field.span(0, 0);
    let mut parts = Vec::new();
    // SAFETY: the provider and its ranges are live on this thread.
    unsafe {
        line.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
        loop {
            let part = line.GetText(-1).unwrap();
            assert!(!part.is_empty());
            parts.push(String::from_utf16(&part).unwrap());
            if line.Move(TextUnit_Line, 1).unwrap() == 0 {
                break;
            }
            assert!(parts.len() <= text.len());
        }
        assert!(parts.len() > 3, "{parts:?}");
        assert!(parts.iter().any(|s| s == "\n"));
        assert_eq!(parts.concat(), text);
        let paragraph = field.span(3, 3);
        paragraph.ExpandToEnclosingUnit(TextUnit_Paragraph).unwrap();
        assert_eq!(
            paragraph.GetText(-1).unwrap().to_string(),
            "A😀 alpha bravo charlie\n"
        );
    }
}

#[test]
fn a_wrapped_line_after_64k_can_be_read_and_brought_into_view() {
    let prefix = "0123456789 abcdefghijklmnop\n".repeat(2400);
    let tail = "alpha bravo charlie delta echo foxtrot golf hotel";
    let field = Field::new(&format!("{prefix}{tail}"), 130., 60., true);
    let start = prefix.len() as u32;
    assert!(start > u16::MAX as u32);
    let line = field.span(start, start);
    // SAFETY: the field owns the editor for the duration of these calls.
    unsafe {
        line.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
        let first = line.GetText(-1).unwrap().to_string();
        assert!(tail.starts_with(&first) && !first.is_empty() && first.len() < tail.len());
        assert_eq!(line.Move(TextUnit_Line, 1).unwrap(), 1);
        assert!(rectangles(&line).is_empty());
        scroll_range(&line, true);
        assert_eq!(rectangles(&line).len(), 1);
        let second = line.GetText(-1).unwrap().to_string();
        assert!(!second.is_empty() && tail[first.len()..].starts_with(&second));
        assert_eq!(line.Move(TextUnit_Line, -1).unwrap(), -1);
        assert_eq!(line.GetText(-1).unwrap().to_string(), first);
    }
}

#[test]
fn wrapping_uses_the_current_display_lines() {
    let text = "alpha bravo charlie delta echo foxtrot golf hotel";
    let field = Field::new(text, 110., 300., true);
    let doc = field.document();
    let rows = rectangles(&doc);
    assert!(rows.len() >= 3, "{rows:?}");
    assert_eq!(field.visible(), [text]);
    for pair in rows.windows(2) {
        assert!(pair[0][1] < pair[1][1]);
    }
    for [left, top, width, height] in rows {
        assert!(width > 0. && width <= 110.);
        let at = field.at(left, top + height / 2.);
        // SAFETY: the range returned by this field is live on this thread.
        unsafe { at.ExpandToEnclosingUnit(TextUnit_Character).unwrap() };
        let line = rectangles(&at);
        assert_eq!(line.len(), 1);
        assert_eq!(line[0][1], top);
    }
    field.resize(680., 80.);
    assert_eq!(rectangles(&doc).len(), 1);
    assert_eq!(field.visible(), [text]);
}

#[test]
fn single_line_input_does_not_report_the_hidden_tail() {
    let text = "0123456789".repeat(20);
    let field = Field::new(&text, 80., 35., false);
    let shown = field.visible().concat();
    assert!(!shown.is_empty() && shown.len() < text.len(), "{shown:?}");
    assert!(text.starts_with(&shown));
    let rows = rectangles(&field.document());
    assert_eq!(rows.len(), 1, "{rows:?}");
    let [x, y, w, h] = rows[0];
    assert!(x >= 20. && y >= 30. && w > 0. && x + w <= 100. && y + h <= 65.);
    assert!(rectangles(&field.span(190, 200)).is_empty());
}

#[test]
fn empty_and_secure_fields_expose_no_text_positions() {
    let field = Field::new("", 180., 50., false);
    assert_eq!(field.visible(), [""]);
    assert!(rectangles(&field.document()).is_empty());
    text_input::value(&field.view, "private", 0);
    let old = field.document();
    assert!(!rectangles(&old).is_empty());
    let config = InputConfig {
        secure: true,
        ..Default::default()
    };
    text_input::config(&field.surface, &field.view, &config);
    assert_eq!(field.visible(), [""]);
    assert!(rectangles(&old).is_empty());
    // SAFETY: both ranges refer to the same secure field.
    unsafe {
        assert!(
            field
                .at(100., 42.)
                .Compare(&field.span(0, 0))
                .unwrap()
                .as_bool()
        );
    }
}

#[test]
fn visible_rows_include_paragraph_breaks_and_rtl_text() {
    for text in [
        "abc\n\nxyz\n",
        "שלום",
        "مرحبا العالم",
        "ABC שלום",
        "שלום 123",
        "A😀B",
        "Simple",
        "Hello שלום!",
        "a שלום a",
        "א",
        "שלום abc",
    ] {
        let field = Field::new(text, 360., 140., true);
        assert_eq!(field.visible(), [text], "{text}");
        assert!(!rectangles(&field.document()).is_empty(), "{text}");
    }
}

#[test]
fn horizontal_scroll_skips_the_hidden_prefix() {
    let text = "abcdefghijklmnopqrstuvwx".repeat(5);
    let field = Field::new(&text, 100., 40., false);
    text_input::with_accessible_layout(&field.view, |editor, _, _, _| {
        editor.scroll_to_left_edge(36);
    })
    .unwrap();
    let shown = field.visible().concat();
    assert!(!shown.is_empty() && !shown.starts_with("abc"), "{shown:?}");
    assert!(rectangles(&field.span(0, 5)).is_empty());
    assert!(!rectangles(&field.span(37, 40)).is_empty());
}

#[test]
fn a_saved_range_tracks_edits_and_never_selects_text() {
    let field = Field::new("old value", 180., 60., true);
    let old = field.span(4, 9);
    assert!(!rectangles(&old).is_empty());
    text_input::value(&field.view, "new", 0);
    text_input::set_selection(&field.view, 1, 2);
    assert!(rectangles(&old).is_empty());
    assert_eq!(field.visible(), ["new"]);
    assert_eq!(text_input::accessible_utf16(&field.view).unwrap().1, (1, 2));
}

#[test]
fn editor_document_never_uses_the_keyboard_sinks_geometry() {
    let field = Field::new("keyboard context", 180., 50., false);
    field.view.state_mut().props.accessibility.value = Some(nsh_core::AccessibilityValue {
        text: Some(Arc::from("the editor document")),
        text_selection: Some((4, 4)),
        ..Default::default()
    });
    assert_eq!(field.visible(), ["the editor document"]);
    assert!(rectangles(&field.document()).is_empty());
    // SAFETY: both ranges refer to this mounted editor.
    unsafe {
        assert!(
            field
                .at(21., 35.)
                .Compare(&field.span(4, 4))
                .unwrap()
                .as_bool()
        );
    }
}

#[test]
fn line_navigation_ignores_the_editor_sinks_unrelated_wraps() {
    let field = Field::new("one two three four five six seven", 48., 80., true);
    assert!(rectangles(&field.document()).len() > 1);
    field.view.state_mut().props.accessibility.value = Some(nsh_core::AccessibilityValue {
        text: Some(Arc::from("the editor document\nnext")),
        text_selection: Some((4, 4)),
        ..Default::default()
    });
    let line = field.span(4, 4);
    // SAFETY: this range belongs to the live editor on the test thread.
    unsafe {
        line.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
        assert_eq!(
            line.GetText(-1).unwrap().to_string(),
            "the editor document\n"
        );
        assert_eq!(line.Move(TextUnit_Line, 1).unwrap(), 1);
        assert_eq!(line.GetText(-1).unwrap().to_string(), "next");
    }
}

fn span_of(field: &Field, text: &str, needle: &str) -> ITextRangeProvider {
    let start = text.find(needle).expect("needle in text");
    let u16_start = text[..start].encode_utf16().count() as u32;
    let u16_len = needle.encode_utf16().count() as u32;
    field.span(u16_start, u16_start + u16_len)
}

fn selection_ranges(field: &Field) -> Vec<ITextRangeProvider> {
    // SAFETY: the provider returns an owned VT_UNKNOWN array of text ranges.
    unsafe {
        let array = field.provider.GetSelection().unwrap();
        let mut result = Vec::new();
        for i in 0..=SafeArrayGetUBound(array, 1).unwrap() {
            let mut item: Option<ITextRangeProvider> = None;
            SafeArrayGetElement(array, &i, (&raw mut item).cast()).unwrap();
            result.push(item.unwrap());
        }
        SafeArrayDestroy(array).unwrap();
        result
    }
}

#[test]
fn caret_follows_the_moving_end_without_changing_the_selection() {
    let field = Field::new("a😀bc", 180., 50., false);
    let element = simple(field.surface.key(), Some(&field.view));
    // SAFETY: the field is mounted and all COM calls run on its thread.
    unsafe {
        let provider: ITextProvider2 = element
            .GetPatternProvider(UIA_TextPattern2Id)
            .unwrap()
            .cast()
            .unwrap();
        let original: ITextProvider = element
            .GetPatternProvider(UIA_TextPatternId)
            .unwrap()
            .cast()
            .unwrap();
        assert_eq!(
            original
                .DocumentRange()
                .unwrap()
                .GetText(-1)
                .unwrap()
                .to_string(),
            "a😀bc"
        );
        let check = |at, expected_active: bool| {
            let mut active = BOOL::from(!expected_active);
            let caret = provider.GetCaretRange(&mut active).unwrap();
            assert_eq!(active.as_bool(), expected_active);
            assert!(caret.Compare(&field.span(at, at)).unwrap().as_bool());
            caret
        };
        text_input::set_selection(&field.view, 3, 3);
        check(3, false);
        text_input::focus(&field.view);
        check(3, true);
        for (backward, at, character) in [(false, 4, "c"), (true, 1, "😀")] {
            assert_eq!(
                text_input::with_accessible_layout(&field.view, |editor, _, _, _| editor
                    .set_selection_towards(1, 4, Some(backward))),
                Some(true)
            );
            let caret = check(at, true);
            caret.ExpandToEnclosingUnit(TextUnit_Character).unwrap();
            assert_eq!(caret.GetText(-1).unwrap().to_string(), character);
            assert!(
                selection_ranges(&field)[0]
                    .Compare(&field.span(1, 4))
                    .unwrap()
                    .as_bool()
            );
            check(at, true);
        }
        text_input::window_focus(&field.surface, false);
        check(1, false);
        text_input::window_focus(&field.surface, true);
        check(1, true);
        text_input::set_selection(&field.view, 5, 5);
        text_input::window_focus(&field.surface, false);
        check(5, false);
        text_input::window_focus(&field.surface, true);
        check(5, true);
        text_input::blur(&field.view);
        check(5, false);
        assert_eq!(
            provider
                .GetCaretRange(std::ptr::null_mut())
                .unwrap_err()
                .code(),
            E_POINTER
        );
        assert_eq!(
            provider.RangeFromAnnotation(&element).unwrap_err().code(),
            not_supported().code()
        );
    }
    text_input::stopped(&field.surface);
}

#[test]
fn a_retained_text_provider_cannot_read_a_password_or_keyboard_context_caret() {
    let field = Field::new("", 180., 50., false);
    let element = simple(field.surface.key(), Some(&field.view));
    // SAFETY: live providers of the same input before and after reconfiguration.
    unsafe {
        let provider: ITextProvider2 = element
            .GetPatternProvider(UIA_TextPattern2Id)
            .unwrap()
            .cast()
            .unwrap();
        let mut active = BOOL::default();
        let caret = provider.GetCaretRange(&mut active).unwrap();
        assert!(caret.Compare(&field.span(0, 0)).unwrap().as_bool());
        let mut unavailable = || {
            assert!(element.GetPatternProvider(UIA_TextPattern2Id).is_err());
            assert!(element.GetPatternProvider(UIA_TextPatternId).is_ok());
            assert_eq!(
                provider.GetCaretRange(&mut active).unwrap_err().code(),
                not_supported().code()
            );
        };
        text_input::value(&field.view, "private", 0);
        text_input::set_selection(&field.view, 2, 4);
        text_input::config(
            &field.surface,
            &field.view,
            &InputConfig {
                secure: true,
                ..Default::default()
            },
        );
        unavailable();
        text_input::config(&field.surface, &field.view, &InputConfig::default());
        field.view.state_mut().props.accessibility.value = Some(nsh_core::AccessibilityValue {
            text: Some(Arc::from("document")),
            text_selection: Some((1, 5)),
            ..Default::default()
        });
        unavailable();
    }
}

fn scroll_range(span: &ITextRangeProvider, align_to_top: bool) {
    // SAFETY: the range belongs to a live mounted input on this thread.
    unsafe { span.ScrollIntoView(align_to_top).unwrap() };
}

#[test]
fn scroll_into_view_aligns_offscreen_multiline_ranges_to_top_and_bottom() {
    let text = "first\nsecond\nthird\nfourth\nfifth\nlast";
    let field = Field::new(text, 180., 40., true);
    let first = span_of(&field, text, "first");
    let second = span_of(&field, text, "second");
    let fourth = span_of(&field, text, "fourth");
    let last = span_of(&field, text, "last");

    let initial_first = rectangles(&first);
    assert_eq!(initial_first.len(), 1, "{initial_first:?}");
    let full_h = initial_first[0][3];
    let initial_second = rectangles(&second);
    assert_eq!(initial_second.len(), 1, "{initial_second:?}");
    assert!(
        initial_second[0][3] < full_h,
        "expected second row clipped initially: {initial_second:?} vs {full_h}"
    );
    assert!(rectangles(&fourth).is_empty());

    // Off-screen line aligned to top.
    scroll_range(&fourth, true);
    let shown = field.visible().concat();
    assert!(
        shown.starts_with("fourth")
            && !shown.contains("first")
            && !shown.contains("second")
            && !shown.contains("third"),
        "{shown:?}"
    );
    let rows = rectangles(&fourth);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] - 30.).abs() <= 1., "{rows:?}");
    assert!((rows[0][3] - full_h).abs() <= 1., "{rows:?} vs {full_h}");
    assert!(rectangles(&first).is_empty());

    // Same line aligned to bottom.
    scroll_range(&fourth, false);
    let shown = field.visible().concat();
    assert!(
        shown.contains("fourth") && !shown.contains("fifth") && !shown.contains("last"),
        "{shown:?}"
    );
    let rows = rectangles(&fourth);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] + rows[0][3] - 70.).abs() <= 1., "{rows:?}");
    assert!((rows[0][3] - full_h).abs() <= 1., "{rows:?} vs {full_h}");

    // Last line aligned to bottom and clamped when asked to align to top.
    scroll_range(&last, false);
    let shown = field.visible().concat();
    assert!(
        shown.ends_with("last") && !shown.contains("first"),
        "{shown:?}"
    );
    let rows = rectangles(&last);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] + rows[0][3] - 70.).abs() <= 1., "{rows:?}");
    assert!((rows[0][3] - full_h).abs() <= 1., "{rows:?} vs {full_h}");

    scroll_range(&last, true);
    let shown = field.visible().concat();
    assert!(
        shown.ends_with("last") && !shown.contains("first"),
        "{shown:?}"
    );
    let rows = rectangles(&last);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] + rows[0][3] - 70.).abs() <= 1., "{rows:?}");
    assert!((rows[0][3] - full_h).abs() <= 1., "{rows:?} vs {full_h}");

    // Scroll back up to first line (clamped at 0).
    scroll_range(&first, true);
    let shown = field.visible().concat();
    assert!(
        shown.starts_with("first") && !shown.contains("last"),
        "{shown:?}"
    );
    let rows = rectangles(&first);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] - 30.).abs() <= 1., "{rows:?}");
    assert!((rows[0][3] - full_h).abs() <= 1., "{rows:?} vs {full_h}");

    scroll_range(&first, false);
    let rows = rectangles(&first);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] - 30.).abs() <= 1., "{rows:?}");

    // Partially clipped bottom line scrolls fully into view flush with bottom.
    scroll_range(&second, false);
    let rows = rectangles(&second);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] + rows[0][3] - 70.).abs() <= 1., "{rows:?}");
    assert!((rows[0][3] - full_h).abs() <= 1., "{rows:?} vs {full_h}");

    // Partially clipped top line scrolls fully into view flush with top.
    scroll_range(&first, true);
    let rows = rectangles(&first);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] - 30.).abs() <= 1., "{rows:?}");
    assert!((rows[0][3] - full_h).abs() <= 1., "{rows:?} vs {full_h}");
}

#[test]
fn scroll_into_view_preserves_focus_and_selection() {
    use nsh_core::{MountItem, ROOT_ID, ViewKind};

    let text = "first\nsecond\nthird\nfourth\nfifth\nlast";
    let field = Field::new(text, 180., 40., true);
    let fifth = span_of(&field, text, "fifth");
    let last = span_of(&field, text, "last");
    let first = span_of(&field, text, "first");
    let fourth = span_of(&field, text, "fourth");

    let assert_selection = |expected: (u32, u32)| {
        assert_eq!(
            text_input::accessible_utf16(&field.view).unwrap().1,
            expected
        );
        let sel = selection_ranges(&field);
        assert_eq!(sel.len(), 1);
        // SAFETY: both ranges belong to the same live mounted input.
        unsafe {
            assert!(
                sel[0]
                    .Compare(&field.span(expected.0, expected.1))
                    .unwrap()
                    .as_bool()
            );
        }
    };

    // Unfocused field keeps focus None and its selection unchanged.
    text_input::set_selection(&field.view, 1, 4);
    assert!(text_input::focused(&field.surface).is_none());
    scroll_range(&fifth, true);
    assert!(text_input::focused(&field.surface).is_none());
    assert_selection((1, 4));
    scroll_range(&fifth, false);
    assert!(text_input::focused(&field.surface).is_none());
    assert_selection((1, 4));

    // Another focused input keeps focus while this field scrolls.
    let other_id = 3;
    for item in [
        MountItem::Create {
            id: other_id,
            kind: ViewKind::Input,
        },
        MountItem::Insert {
            parent: ROOT_ID,
            child: other_id,
            before: None,
        },
    ] {
        field
            .surface
            .mounter
            .borrow_mut()
            .apply(&field.surface, &item);
    }
    let other = field.surface.view(other_id).unwrap();
    text_input::value(&other, "other", 0);
    text_input::focus(&other);
    assert_eq!(text_input::focused(&field.surface).as_ref(), Some(&other));
    scroll_range(&last, false);
    scroll_range(&first, true);
    assert_eq!(text_input::focused(&field.surface).as_ref(), Some(&other));
    assert_selection((1, 4));

    // Focusing this field itself preserves both focus and selection.
    text_input::focus(&field.view);
    text_input::set_selection(&field.view, 2, 5);
    assert_eq!(
        text_input::focused(&field.surface).as_ref(),
        Some(&field.view)
    );
    scroll_range(&last, false);
    assert_eq!(
        text_input::focused(&field.surface).as_ref(),
        Some(&field.view)
    );
    assert_selection((2, 5));
    scroll_range(&fourth, true);
    assert_eq!(
        text_input::focused(&field.surface).as_ref(),
        Some(&field.view)
    );
    assert_selection((2, 5));
}

#[test]
fn scroll_into_view_handles_multiline_spans_wrapped_lines_and_carets() {
    let text = "first\nsecond\nthird\nfourth\nfifth\nlast";
    let field = Field::new(text, 180., 40., true);
    let third = span_of(&field, text, "third");
    let fifth = span_of(&field, text, "fifth");
    let multi = span_of(&field, text, "third\nfourth\nfifth");

    // Multi-line span aligns its start row to top and end row to bottom.
    scroll_range(&multi, true);
    let rows = rectangles(&third);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] - 30.).abs() <= 1., "{rows:?}");

    scroll_range(&multi, false);
    let rows = rectangles(&fifth);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] + rows[0][3] - 70.).abs() <= 1., "{rows:?}");

    // Expanded line ending after its trailing break aligns that line, not the next.
    let fourth = span_of(&field, text, "fourth");
    // SAFETY: range belongs to this thread's live mounted input.
    let expanded = unsafe { fourth.Clone().unwrap() };
    unsafe { expanded.ExpandToEnclosingUnit(TextUnit_Line).unwrap() };
    let expanded_text = unsafe { expanded.GetText(-1).unwrap().to_string() };
    assert!(
        expanded_text.ends_with('\r') || expanded_text.ends_with('\n'),
        "{expanded_text:?}"
    );
    scroll_range(&expanded, false);
    let rows = rectangles(&fourth);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] + rows[0][3] - 70.).abs() <= 1., "{rows:?}");
    assert!(
        !field.visible().concat().contains("fifth"),
        "{:?}",
        field.visible()
    );

    // Degenerate caret range at start of "fourth".
    let fourth_start = text.find("fourth").unwrap() as u32;
    let caret = field.span(fourth_start, fourth_start);
    scroll_range(&caret, true);
    let rows = rectangles(&fourth);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] - 30.).abs() <= 1., "{rows:?}");

    scroll_range(&caret, false);
    let rows = rectangles(&fourth);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] + rows[0][3] - 70.).abs() <= 1., "{rows:?}");

    // Soft-wrapped multiline paragraph without explicit breaks.
    let wrapped = "alpha bravo charlie delta echo foxtrot golf hotel india juliet";
    let wrapped_field = Field::new(wrapped, 110., 40., true);
    let head = span_of(&wrapped_field, wrapped, "alpha");
    let tail = span_of(&wrapped_field, wrapped, "juliet");
    assert!(rectangles(&tail).is_empty());

    scroll_range(&tail, false);
    let rows = rectangles(&tail);
    assert!(!rows.is_empty(), "{rows:?}");
    assert!((rows[0][1] + rows[0][3] - 70.).abs() <= 1., "{rows:?}");
    assert!(
        wrapped_field.visible().concat().ends_with("juliet"),
        "{:?}",
        wrapped_field.visible()
    );

    scroll_range(&head, true);
    let rows = rectangles(&head);
    assert!(!rows.is_empty(), "{rows:?}");
    assert!((rows[0][1] - 30.).abs() <= 1., "{rows:?}");
    assert!(
        wrapped_field.visible().concat().starts_with("alpha"),
        "{:?}",
        wrapped_field.visible()
    );
}

#[test]
fn scroll_into_view_handles_single_line_clipped_and_special_fields() {
    use nsh_core::{MountItem, ViewKind};

    // Single-line horizontal overflow.
    let text = "0123456789".repeat(20);
    let single = Field::new(&text, 80., 35., false);
    text_input::set_selection(&single.view, 10, 15);
    let tail = single.span(190, 200);
    let head = single.span(0, 5);
    assert!(rectangles(&tail).is_empty());

    scroll_range(&tail, false);
    assert!(!rectangles(&tail).is_empty());
    assert!(rectangles(&head).is_empty());
    assert!(
        single.visible().concat().ends_with("6789"),
        "{:?}",
        single.visible()
    );
    assert_eq!(
        text_input::accessible_utf16(&single.view).unwrap().1,
        (10, 15)
    );

    scroll_range(&head, true);
    assert!(!rectangles(&head).is_empty());
    assert!(rectangles(&tail).is_empty());
    assert!(
        single.visible().concat().starts_with("01234"),
        "{:?}",
        single.visible()
    );
    assert_eq!(
        text_input::accessible_utf16(&single.view).unwrap().1,
        (10, 15)
    );

    // Ancestor-clipped multiline input aligns to the clipped visible bottom.
    let lines = "first\nsecond\nthird\nfourth\nfifth\nsixth\nseventh\neighth\nninth\ntenth";
    let clipped = Field::new(lines, 180., 120., true);
    let parent = NshView::new(3, ViewKind::View);
    parent.state_mut().style.overflow_hidden = true;
    parent.state_mut().frame = rect(0., 0., 220., 70.);
    parent.insert_before(&clipped.surface.root, None);
    clipped.view.insert_before(&parent, None);
    let fourth = span_of(&clipped, lines, "fourth");
    scroll_range(&fourth, false);
    assert!(
        clipped.visible().concat().contains("fourth"),
        "{:?}",
        clipped.visible()
    );
    let rows = rectangles(&fourth);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!((rows[0][1] + rows[0][3] - 70.).abs() <= 1., "{rows:?}");

    // Empty field, secure field, and editor sink return Ok without changes.
    let empty = Field::new("", 180., 50., true);
    scroll_range(&empty.document(), true);
    scroll_range(&empty.document(), false);

    let secure = Field::new("private", 180., 50., true);
    text_input::set_selection(&secure.view, 1, 3);
    text_input::config(
        &secure.surface,
        &secure.view,
        &InputConfig {
            multiline: true,
            secure: true,
            ..Default::default()
        },
    );
    scroll_range(&secure.document(), true);
    scroll_range(&secure.document(), false);
    assert_eq!(
        text_input::accessible_utf16(&secure.view).unwrap().1,
        (0, 0)
    );

    let sink = Field::new("keyboard context", 180., 50., true);
    sink.view.state_mut().props.accessibility.value = Some(nsh_core::AccessibilityValue {
        text: Some(Arc::from("the editor document")),
        text_selection: Some((4, 8)),
        ..Default::default()
    });
    scroll_range(&sink.document(), true);
    scroll_range(&sink.document(), false);
    assert_eq!(text_input::accessible_utf16(&sink.view).unwrap().1, (4, 8));

    // Removed input returns UIA_E_ELEMENTNOTAVAILABLE.
    let removed = Field::new("gone", 180., 50., true);
    let span = removed.document();
    let id = removed.view.id();
    removed
        .surface
        .mounter
        .borrow_mut()
        .apply(&removed.surface, &MountItem::Remove { id });
    // SAFETY: live COM range whose backing view was removed.
    let err = unsafe { span.ScrollIntoView(true).unwrap_err() };
    assert_eq!(
        err.code(),
        windows::core::HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32)
    );
}
