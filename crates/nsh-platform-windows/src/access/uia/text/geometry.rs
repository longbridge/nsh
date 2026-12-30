//! UI Automation uses physical screen pixels. RichEdit's ranges, line
//! indices and hit tests all use its own client pixels and UTF-16 offsets.
//! Read them from the same live control, without moving its selection,
//! changing its scroll position or measuring a second layout.

use std::ops::Range;

use windows::Win32::{
    Foundation::{POINT, RECT},
    UI::Accessibility::UiaPoint,
};

use super::{
    super::{Area, client_origin, intersect, placement, scale_in, window, window_of},
    AccessibleText, Resolved, scalar_start,
};
use crate::{geom::Mat4, richedit::Editor, text_input};

struct Layout<'a> {
    editor: &'a Editor,
    text: &'a AccessibleText,
    /// In RichEdit client pixels. Limits hit tests and the rows we visit.
    viewport: RECT,
    /// Client pixels to screen pixels, including ancestor transforms.
    screen: Mat4,
    /// Clip again after projecting the row's four corners.
    clip: Area,
}

struct Viewport {
    /// In RichEdit client pixels. Limits hit tests and the rows we visit.
    rect: RECT,
    /// Client pixels to screen pixels, including ancestor transforms.
    screen: Mat4,
    /// Clip again after projecting the row's four corners.
    clip: Area,
}

fn compute_viewport(
    editor: &Editor,
    content: nsh_core::Bounds<nsh_core::Points>,
    (ox, oy): (i32, i32),
    pixels: f32,
    place_to_root: Mat4,
    root: Mat4,
    root_clip: Option<Area>,
) -> Option<Viewport> {
    if pixels <= 0. || !pixels.is_finite() {
        return None;
    }
    // During a projected drawing pass the layout and window can have
    // different scales. Use the last native layout's origin and scale
    // but the current view transform (a parent may have scrolled).
    let screen = place_to_root
        .translate(content.origin.x.0, content.origin.y.0)
        .scale(1. / pixels, 1. / pixels)
        .translate(-(ox as f32), -(oy as f32))
        .then(&root);
    let width = content.size.width.0 * pixels;
    let height = content.size.height.0 * pixels;
    let box_rect = screen.bounds(ox as f32, oy as f32, width, height)?;
    let clip = match root_clip {
        Some(c) => intersect(c, box_rect),
        None => box_rect,
    };
    let mut viewport = inverse_bounds(&screen, clip)?;
    // A single-line field centers the native line on the content box.
    // Its client top can be above or below the box's top.
    let client = editor.props().client;
    viewport.left = viewport.left.max(ox).max(client.left);
    viewport.top = viewport.top.max(oy).max(client.top);
    viewport.right = viewport
        .right
        .min(ox.saturating_add(width.round() as i32))
        .min(client.right);
    viewport.bottom = viewport
        .bottom
        .min(oy.saturating_add(height.round() as i32))
        .min(client.bottom);
    if viewport.right <= viewport.left || viewport.bottom <= viewport.top {
        return None;
    }
    Some(Viewport {
        rect: viewport,
        screen,
        clip,
    })
}

fn with_layout<R>(
    field: &Resolved,
    text: &AccessibleText,
    read: impl FnOnce(Layout<'_>) -> R,
) -> Option<R> {
    if text.is_empty() {
        return None;
    }
    let (surface, id, hwnd, to_root, visible) = match field {
        Resolved::View(t) => {
            let place = placement(&t.view)?;
            let id = window_of(&t.surface, &t.view);
            let (_, hwnd) = window(&t.surface, id)?;
            (&t.surface, id, hwnd, place.to_root, place.visible?)
        }
        Resolved::Dialog(surface, d) => {
            // A drawn alert is already in its own window's root coordinates.
            let (root, hwnd) = window(surface, d.window)?;
            let size = root.try_state()?.frame.size;
            (
                surface,
                d.window,
                hwnd,
                d.card_transform(),
                (0., 0., size.width.0, size.height.0),
            )
        }
    };
    let scale = scale_in(surface, id, hwnd);
    let (x, y) = client_origin(hwnd);
    let root = Mat4::new()
        .translate(x as f32, y as f32)
        .scale(scale, scale);
    let clip = root.bounds(visible.0, visible.1, visible.2, visible.3)?;
    let inspect = |editor: &Editor, content, origin, pixels| {
        let vp = compute_viewport(editor, content, origin, pixels, to_root, root, Some(clip))?;
        Some(read(Layout {
            editor,
            text,
            viewport: vp.rect,
            screen: vp.screen,
            clip: vp.clip,
        }))
    };
    match field {
        Resolved::View(t) => text_input::with_accessible_layout(&t.view, inspect)?,
        Resolved::Dialog(_, d) => {
            crate::system::with_dialog_input_layout(surface, d.serial, inspect)?
        }
    }
}

/// Enclose the visible part in the field's coordinates. Rotation and
/// perspective can turn an axis-aligned ancestor clip into a quadrilateral.
fn inverse_bounds(screen: &Mat4, (x, y, w, h): Area) -> Option<RECT> {
    if w <= 0. || h <= 0. {
        return None;
    }
    let mut out = RECT {
        left: i32::MAX,
        top: i32::MAX,
        right: i32::MIN,
        bottom: i32::MIN,
    };
    for (x, y) in [(x, y), (x + w, y), (x, y + h), (x + w, y + h)] {
        let (x, y) = screen.unproject(x, y)?;
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        out.left = out.left.min(x.floor() as i32);
        out.top = out.top.min(y.floor() as i32);
        out.right = out.right.max(x.ceil() as i32);
        out.bottom = out.bottom.max(y.ceil() as i32);
    }
    Some(out)
}

// RichEdit measures scalars on the current row. A selection endpoint or
// a clipping edge can fall within a user-perceived character.
fn previous_scalar(text: &[u16], at: u32) -> u32 {
    (0..at)
        .rev()
        .find(|&i| scalar_start(text, i as usize))
        .unwrap_or(0)
}

fn direction_runs<'a>(editor: &Editor, text: &'a AccessibleText) -> &'a [Range<u32>] {
    use windows::Win32::UI::Controls::RichEdit::TXTBIT_MULTILINE;
    let props = editor.props();
    if props.bits & TXTBIT_MULTILINE != 0 {
        return &[];
    }
    // SAFETY: both text hosts initialize the paragraph effects (PFE_RTLPARA).
    let rtl = unsafe { props.para_format.Base.Anonymous.wEffects } & 1 != 0;
    text.direction_runs(rtl)
}

// An insertion point shared by opposite directions cannot give both
// character edges. Measure the first and last glyph of each run instead.
fn run_bounds(editor: &Editor, text: &[u16], part: &Range<u32>) -> Option<RECT> {
    let first = editor.character_rect(part.start)?;
    let last = previous_scalar(text, part.end);
    if last <= part.start {
        return Some(first);
    }
    let last = editor.character_rect(last)?;
    Some(RECT {
        left: first.left.min(last.left),
        right: first.right.max(last.right),
        top: first.top.min(last.top),
        bottom: first.bottom.max(last.bottom),
    })
}

fn run_parts<'a>(
    editor: &'a Editor,
    text: &'a AccessibleText,
    runs: &'a [Range<u32>],
    span: Range<u32>,
) -> impl Iterator<Item = (Range<u32>, RECT)> + 'a {
    runs[runs.partition_point(|r| r.end <= span.start)..]
        .iter()
        .take_while(move |r| r.start < span.end)
        .filter_map(move |r| {
            let part = r.start.max(span.start)..r.end.min(span.end);
            Some((part.clone(), run_bounds(editor, text, &part)?))
        })
}

impl Layout<'_> {
    fn hit(&self, x: i32, y: i32) -> Option<u32> {
        let v = self.viewport;
        let at = self
            .editor
            .character_at(x.clamp(v.left, v.right - 1), y.clamp(v.top, v.bottom - 1))?
            .min(self.text.len() as u32);
        // Never expose the extra paragraph mark or half a surrogate.
        Some(if scalar_start(self.text, at as usize) {
            at
        } else {
            at - 1
        })
    }

    fn project(&self, row: RECT) -> Option<Area> {
        let area = self.screen.bounds(
            row.left as f32,
            row.top as f32,
            row.right as f32 - row.left as f32,
            row.bottom as f32 - row.top as f32,
        )?;
        let clipped = intersect(area, self.clip);
        (clipped.2 > 0. && clipped.3 > 0.).then_some(clipped)
    }

    /// Visit only rows touching both the viewport and the requested span.
    /// Looking up the first and last row by point avoids scanning a long
    /// document from the beginning after scrolling.
    fn rows(&self, span: Range<u32>, mut visit: impl FnMut(Range<u32>, RECT)) {
        let v = self.viewport;
        let runs = direction_runs(self.editor, self.text);
        if !runs.is_empty() {
            for (part, bounds) in run_parts(self.editor, self.text, runs, span) {
                if self.project(bounds).is_some() {
                    visit(part, bounds);
                }
            }
            return;
        }
        let line = |x, y| self.editor.line_at(self.hit(x, y)?);
        let Some(first) = line(v.left, v.top) else {
            return;
        };
        let Some(last) = line(v.left, v.bottom - 1) else {
            return;
        };
        let Some(mut start) = self.editor.line_start(first) else {
            return;
        };
        for number in first..=last {
            if start >= span.end {
                break;
            }
            let end = self
                .editor
                .line_start(number + 1)
                .unwrap_or(self.text.len() as u32);
            let part = start.max(span.start)..end.min(span.end);
            if !part.is_empty()
                && let Some(bounds) = self.editor.range_rect(
                    part.start,
                    part.end,
                    part.start == start && part.end == end,
                )
                && bounds.top < v.bottom
                && bounds.bottom > v.top
            {
                visit(part, bounds);
            }
            if end <= start {
                break;
            }
            start = end;
        }
    }

    /// Hit testing finds insertion points. At a horizontal clip, the
    /// closest stop can be just inside the viewport even though part of
    /// the preceding or following character is still on screen.
    fn visible_part(&self, row: Range<u32>, bounds: RECT) -> Option<Range<u32>> {
        let v = self.viewport;
        // For a complete line the visual extremes need not be its logical
        // ends (e.g. Hebrew text followed by digits). A horizontally scrolled
        // line can have a clipped GetRect even though its start is offscreen.
        if bounds.left >= v.left
            && bounds.right < v.right
            && self.editor.position(row.start).x >= v.left
        {
            return Some(row);
        }
        let y = bounds
            .top
            .max(v.top)
            .midpoint(bounds.bottom.min(v.bottom) - 1);
        let bidi = !direction_runs(self.editor, self.text).is_empty();
        let rtl = bidi && self.editor.position(row.start).x > bounds.left;
        let left = if bidi && bounds.left >= v.left {
            if rtl { row.end } else { row.start }
        } else {
            self.hit(v.left, y)?.clamp(row.start, row.end)
        };
        let right = if bidi && bounds.right <= v.right {
            if rtl { row.start } else { row.end }
        } else {
            self.hit(v.right - 1, y)?.clamp(row.start, row.end)
        };
        let mut start = left.min(right);
        let mut end = left.max(right);
        let shows = |a, b| {
            let rect = if bidi {
                run_bounds(self.editor, self.text, &(a..b))
            } else {
                self.editor.range_rect(a, b, false)
            };
            rect.is_some_and(|r| {
                r.right > r.left
                    && r.right > v.left
                    && r.left < v.right
                    && self.project(r).is_some()
            })
        };
        if start > row.start {
            let prev = previous_scalar(self.text, start);
            if shows(prev, start) {
                start = prev;
            }
        }
        if end < row.end {
            let next = (end + 1..=row.end)
                .find(|&i| scalar_start(self.text, i as usize))
                .unwrap_or(row.end);
            if shows(end, next) {
                end = next;
            }
        }
        // A paragraph break has no ink but connects adjacent visible rows.
        if end + 1 == row.end
            && matches!(self.text[end as usize], 10 | 13)
            && bounds.right >= v.left
            && bounds.right < v.right
        {
            end += 1;
        }
        (start < end).then_some(start..end)
    }
}

pub(super) fn at_point(field: &Resolved, text: &AccessibleText, point: &UiaPoint) -> Option<u32> {
    with_layout(field, text, |layout| {
        let (x, y) = layout.screen.unproject(point.x as f32, point.y as f32)?;
        layout.hit(x.round() as i32, y.round() as i32)
    })?
}

pub(super) fn rectangles(field: &Resolved, text: &AccessibleText, span: Range<u32>) -> Vec<f64> {
    let mut values = Vec::new();
    if !span.is_empty() {
        with_layout(field, text, |layout| {
            if !direction_runs(layout.editor, text).is_empty() {
                // Adjacent visual intervals form one rectangle. A logical
                // substring can also cover two separated parts of a line.
                let mut pieces = Vec::new();
                layout.rows(span, |_, bounds| pieces.push(bounds));
                pieces.sort_unstable_by_key(|r| r.left);
                let mut rest = pieces.into_iter().peekable();
                while let Some(mut rect) = rest.next() {
                    while let Some(next) = rest.next_if(|r| r.left <= rect.right.saturating_add(1))
                    {
                        rect.right = rect.right.max(next.right);
                        rect.top = rect.top.min(next.top);
                        rect.bottom = rect.bottom.max(next.bottom);
                    }
                    if let Some((x, y, w, h)) = layout.project(rect) {
                        values.extend([x as f64, y as f64, w as f64, h as f64]);
                    }
                }
                return;
            }
            layout.rows(span, |_, bounds| {
                if let Some((x, y, w, h)) = layout.project(bounds) {
                    values.extend([x as f64, y as f64, w as f64, h as f64]);
                }
            });
        });
    }
    values
}

pub(super) fn visible(field: &Resolved, text: &AccessibleText) -> Vec<Range<u32>> {
    let mut spans: Vec<Range<u32>> = Vec::new();
    with_layout(field, text, |layout| {
        layout.rows(0..text.len() as u32, |row, bounds| {
            let Some(part) = layout.visible_part(row, bounds) else {
                return;
            };
            if let Some(last) = spans.last_mut()
                && last.end == part.start
            {
                last.end = part.end;
            } else {
                spans.push(part);
            }
        });
    });
    spans
}

fn line_vertical_bounds(editor: &Editor, text: &[u16], line: u32) -> Option<(i32, i32)> {
    let start = editor.line_start(line)?;
    let end = editor.line_start(line + 1).unwrap_or(text.len() as u32);
    let rect = editor.range_rect(start, end.max(start), true);
    let client = editor.props().client;
    if let Some(r) = rect
        && r.bottom > r.top
        && r.top > client.top
        && r.bottom < client.bottom
    {
        return Some((r.top, r.bottom));
    }
    if let Some(bounds) = editor.character_rect(start) {
        return Some((bounds.top, bounds.bottom));
    }
    let top = editor.position(start).y;
    if let Some(next_start) = editor.line_start(line + 1) {
        let next_top = editor.position(next_start).y;
        if next_top > top {
            return Some((top, next_top));
        }
    }
    if line > 0
        && let Some(prev_start) = editor.line_start(line - 1)
    {
        let prev_top = editor.position(prev_start).y;
        if top > prev_top {
            return Some((top, top.saturating_add(top - prev_top)));
        }
    }
    rect.filter(|r| r.bottom > r.top).map(|r| (r.top, r.bottom))
}

pub(super) fn scroll_into_view(
    field: &Resolved,
    text: &AccessibleText,
    span: Range<u32>,
    align_to_top: bool,
) {
    if text.is_empty() {
        return;
    }
    let t = match field {
        Resolved::Dialog(surface, d) => {
            with_layout(field, text, |layout| {
                let editor = layout.editor;
                editor.ensure_layout();
                let initial = editor.scroll_pos();
                if scroll_horizontal(editor, text, layout.viewport, span, align_to_top, initial)
                    != initial
                {
                    editor.mark_visual_dirty();
                    if let Some((root, _)) = window(surface, d.window) {
                        root.changed();
                    }
                }
            });
            return;
        }
        Resolved::View(t) => t,
    };
    let Some(place) = placement(&t.view) else {
        return;
    };
    let id = window_of(&t.surface, &t.view);
    let Some((_, hwnd)) = window(&t.surface, id) else {
        return;
    };
    let scale = scale_in(&t.surface, id, hwnd);
    let (x, y) = client_origin(hwnd);
    let root = Mat4::new()
        .translate(x as f32, y as f32)
        .scale(scale, scale);
    let root_clip = place.visible.and_then(|v| root.bounds(v.0, v.1, v.2, v.3));
    text_input::scroll_accessible(&t.view, |editor, content, origin, pixels, multiline| {
        let Some(vp) = compute_viewport(
            editor,
            content,
            origin,
            pixels,
            place.to_root,
            root,
            root_clip,
        )
        .or_else(|| compute_viewport(editor, content, origin, pixels, place.to_root, root, None)) else {
            return false;
        };
        let viewport = vp.rect;
        editor.ensure_layout();
        let initial = editor.scroll_pos();
        let mut current = initial;
        if multiline {
            let target_offset = if span.start < span.end && !align_to_top {
                previous_scalar(text, span.end)
            } else {
                span.start
            };
            let Some(line) = editor.line_at(target_offset) else {
                return false;
            };
            let limit = editor.scroll_limit();
            for _ in 0..2 {
                let Some((top, bottom)) = line_vertical_bounds(editor, text, line) else {
                    break;
                };
                let delta = if align_to_top {
                    top.saturating_sub(viewport.top)
                } else {
                    bottom.saturating_sub(viewport.bottom)
                };
                let target_y = current.y.saturating_add(delta).clamp(0, limit);
                if target_y == current.y {
                    break;
                }
                let next = editor.set_scroll_pos(POINT {
                    x: current.x,
                    y: target_y,
                });
                if next.y == current.y {
                    break;
                }
                current = next;
            }
        } else {
            current = scroll_horizontal(editor, text, viewport, span, align_to_top, current);
        }
        current != initial
    });
}

fn scroll_horizontal(
    editor: &Editor,
    text: &AccessibleText,
    viewport: RECT,
    span: Range<u32>,
    align_to_top: bool,
    current: POINT,
) -> POINT {
    let runs = direction_runs(editor, text);
    let (left, right) = if span.is_empty() || runs.is_empty() {
        let a = editor.position(span.start).x;
        let b = editor.position(span.end).x;
        (a.min(b), a.max(b))
    } else {
        let Some(bounds) = run_parts(editor, text, runs, span)
            .map(|(_, r)| (r.left, r.right))
            .reduce(|(l, r), (a, b)| (l.min(a), r.max(b)))
        else {
            return current;
        };
        bounds
    };
    let delta = if right.saturating_sub(left) > viewport.right.saturating_sub(viewport.left) {
        if align_to_top {
            left.saturating_sub(viewport.left)
        } else {
            right.saturating_sub(viewport.right)
        }
    } else if left < viewport.left {
        left.saturating_sub(viewport.left)
    } else if right > viewport.right {
        right.saturating_sub(viewport.right)
    } else {
        0
    };
    let target_x = current.x.saturating_add(delta).max(0);
    if target_x == current.x {
        current
    } else {
        editor.set_scroll_pos(POINT {
            x: target_x,
            y: current.y,
        })
    }
}
