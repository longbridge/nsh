//! UIA line units include soft wraps. Query row numbers directly so moving
//! by many lines needs neither a scan nor a list of every line start.

use windows::Win32::UI::Accessibility::{TextUnit, TextUnit_Line};

use super::Resolved;
use crate::{richedit::Editor, text_input};

/// Borrow the current layout for only this operation: wrapping can change
/// between two calls on the same range. Unlike a bounding rectangle, a line
/// boundary is meaningful even when it is outside the visible viewport.
/// Without a matching layout the caller uses the text's hard breaks.
pub(super) fn with_rows<R>(
    unit: TextUnit,
    source: &Resolved,
    text: &[u16],
    read: impl FnOnce(Rows<'_>) -> Option<R>,
) -> Option<R> {
    if unit != TextUnit_Line || text.is_empty() {
        return None;
    }
    let Resolved::View(t) = source else {
        return None;
    };
    if !text_input::multiline(&t.view) {
        return None;
    }
    text_input::with_accessible_layout(&t.view, |editor, content, _, _| {
        // An empty content box leaves RichEdit at its previous size.
        if content.size.width.0 <= 0.0 || content.size.height.0 <= 0.0 {
            return None;
        }
        editor.ensure_layout();
        // RichEdit has a final paragraph mark outside the text exposed to
        // UIA. A trailing newline belongs to the last non-empty range.
        let len = text.len();
        let last = editor.line_at((len - 1) as u32)?;
        read(Rows { editor, len, last })
    })?
}

pub(super) struct Rows<'a> {
    editor: &'a Editor,
    len: usize,
    last: u32,
}

impl Rows<'_> {
    fn row(&self, at: usize) -> Option<u32> {
        if at >= self.len {
            Some(self.last)
        } else {
            self.editor
                .line_at(at as u32)
                .filter(|&row| row <= self.last)
        }
    }

    fn boundary(&self, row: u32) -> Option<usize> {
        if row > self.last {
            return Some(self.len);
        }
        let at = self.editor.line_start(row)? as usize;
        (at < self.len).then_some(at)
    }

    fn span(&self, row: u32) -> Option<(usize, usize)> {
        let start = self.boundary(row)?;
        let end = self.boundary(row + 1)?;
        (start < end).then_some((start, end))
    }

    pub(super) fn enclosing(&self, at: usize) -> Option<(usize, usize)> {
        self.span(self.row(at)?)
    }

    /// A non-degenerate range moves from the start of its row and can
    /// land only on another row, never on the end-of-text boundary.
    pub(super) fn move_range(&self, at: usize, count: i32) -> Option<(usize, usize, i32)> {
        let from = self.row(at)?;
        let to = from.saturating_add_signed(count).min(self.last);
        let (start, end) = self.span(to)?;
        Some((start, end, (i64::from(to) - i64::from(from)) as i32))
    }

    /// From inside a row, one step back lands on its start. At an exact
    /// boundary, look at the preceding character to reach the previous row.
    pub(super) fn move_endpoint(&self, at: usize, count: i32) -> Option<(usize, i32)> {
        if count == 0 || (count < 0 && at == 0) || (count > 0 && at == self.len) {
            return Some((at, 0));
        }
        let from = if count < 0 {
            self.row(at - 1)? + 1
        } else {
            self.row(at)?
        };
        let to = from.saturating_add_signed(count).min(self.last + 1);
        Some((self.boundary(to)?, (i64::from(to) - i64::from(from)) as i32))
    }
}
