//! UI Automation uses physical screen pixels. RichEdit's ranges, line
//! indices and hit tests all use its own client pixels and UTF-16 offsets.
//! Read them from the same live control, without moving its selection,
//! changing its scroll position or measuring a second layout.

use std::ops::Range;

use windows::Win32::{Foundation::RECT, UI::Accessibility::UiaPoint};

use super::{
    super::{Area, client_origin, intersect, placement, scale_in, window, window_of},
    Target, TextUnit_Character, is_start, next_start, prev_start,
};
use crate::{geom::Mat4, richedit::Editor, text_input};

struct Layout<'a> {
    editor: &'a Editor,
    text: &'a [u16],
    /// In RichEdit client pixels. Limits hit tests and the rows we visit.
    viewport: RECT,
    /// Client pixels to screen pixels, including ancestor transforms.
    screen: Mat4,
    /// Clip again after projecting the row's four corners.
    clip: Area,
}

fn with_layout<R>(t: &Target, text: &[u16], read: impl FnOnce(Layout<'_>) -> R) -> Option<R> {
    if text.is_empty() {
        return None;
    }
    let place = placement(&t.view)?;
    let visible = place.visible?;
    let id = window_of(&t.surface, &t.view);
    let (_, hwnd) = window(&t.surface, id)?;
    let scale = scale_in(&t.surface, id, hwnd);
    let (x, y) = client_origin(hwnd);
    let root = Mat4::new()
        .translate(x as f32, y as f32)
        .scale(scale, scale);
    let clip = root.bounds(visible.0, visible.1, visible.2, visible.3)?;
    text_input::with_accessible_layout(&t.view, |editor, content, (ox, oy), pixels| {
        if pixels <= 0. || !pixels.is_finite() {
            return None;
        }
        // During a projected drawing pass the layout and window can have
        // different scales. Use the last native layout's origin and scale
        // but the current view transform (a parent may have scrolled).
        let screen = place
            .to_root
            .translate(content.origin.x.0, content.origin.y.0)
            .scale(1. / pixels, 1. / pixels)
            .translate(-(ox as f32), -(oy as f32))
            .then(&root);
        let width = content.size.width.0 * pixels;
        let height = content.size.height.0 * pixels;
        let box_rect = screen.bounds(ox as f32, oy as f32, width, height)?;
        let clip = intersect(clip, box_rect);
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
        Some(read(Layout {
            editor,
            text,
            viewport,
            screen,
            clip,
        }))
    })?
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

impl Layout<'_> {
    fn hit(&self, x: i32, y: i32) -> Option<u32> {
        let v = self.viewport;
        let at = self
            .editor
            .character_at(x.clamp(v.left, v.right - 1), y.clamp(v.top, v.bottom - 1))?
            .min(self.text.len() as u32);
        // Never expose the extra paragraph mark or half a surrogate.
        Some(if is_start(TextUnit_Character, self.text, at as usize) {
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
        let left = self.hit(v.left, y)?.clamp(row.start, row.end);
        let right = self.hit(v.right - 1, y)?.clamp(row.start, row.end);
        let mut start = left.min(right);
        let mut end = left.max(right);
        let shows = |a, b| {
            self.editor.range_rect(a, b, false).is_some_and(|r| {
                r.right > r.left
                    && r.right > v.left
                    && r.left < v.right
                    && self.project(r).is_some()
            })
        };
        if start > row.start {
            let prev = prev_start(TextUnit_Character, self.text, start as usize) as u32;
            if shows(prev, start) {
                start = prev;
            }
        }
        if end < row.end {
            let next = next_start(TextUnit_Character, self.text, end as usize) as u32;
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

pub(super) fn at_point(t: &Target, text: &[u16], point: &UiaPoint) -> Option<u32> {
    with_layout(t, text, |layout| {
        let (x, y) = layout.screen.unproject(point.x as f32, point.y as f32)?;
        layout.hit(x.round() as i32, y.round() as i32)
    })?
}

pub(super) fn rectangles(t: &Target, text: &[u16], span: Range<u32>) -> Vec<f64> {
    let mut values = Vec::new();
    if !span.is_empty() {
        with_layout(t, text, |layout| {
            layout.rows(span, |_, bounds| {
                if let Some((x, y, w, h)) = layout.project(bounds) {
                    values.extend([x as f64, y as f64, w as f64, h as f64]);
                }
            });
        });
    }
    values
}

pub(super) fn visible(t: &Target, text: &[u16]) -> Vec<Range<u32>> {
    let mut spans: Vec<Range<u32>> = Vec::new();
    with_layout(t, text, |layout| {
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
