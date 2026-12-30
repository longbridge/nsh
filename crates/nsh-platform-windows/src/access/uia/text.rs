//! The Text pattern of an input (`ITextProvider`): ranges over the field's
//! text in UTF-16 units, as RichEdit counts them, so that screen readers
//! read the character, word and line at the caret and the selection.
//!
//! Line navigation and geometry follow RichEdit's displayed rows, including
//! soft wraps. Paragraphs follow hard breaks. A secure field exposes no text.

use std::{cell::Cell, sync::Arc};

use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, E_OUTOFMEMORY, E_POINTER},
        System::{
            Com::SAFEARRAY,
            Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement},
            Variant::{VARENUM, VARIANT, VT_R8, VT_UNKNOWN},
        },
        UI::Accessibility::*,
    },
    core::{BOOL, BSTR, Error, Interface, Ref, Result, implement},
};

use super::{
    Target, Var, bounds_to_uia_rect, dialog_input_provider, none, not_available, not_supported,
    simple, surface_of, target,
};
use crate::text_input::{AccessibleText, AccessibleUtf16};

mod geometry;
mod lines;
mod search;

/// What backs a UIA Text pattern: a mounted `Input` view or an active drawn
/// alert dialog's text field.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    View(nsh_core::NodeId),
    DialogInput(u64),
}

enum Resolved {
    View(Target),
    Dialog(
        std::rc::Rc<crate::surface::Surface>,
        Box<crate::system::DialogAccess>,
    ),
}

fn resolve(key: u64, source: Source) -> Result<Resolved> {
    match source {
        Source::View(id) => Ok(Resolved::View(target(key, id)?)),
        Source::DialogInput(serial) => {
            let surface = surface_of(key)?;
            let dialog =
                crate::system::dialog_access(&surface, serial).ok_or_else(not_available)?;
            if dialog.input.is_none() {
                return Err(not_available());
            }
            Ok(Resolved::Dialog(surface, Box::new(dialog)))
        }
    }
}

/// The field's cached text (UTF-16) and clamped selection.
fn content(resolved: &Resolved) -> AccessibleUtf16 {
    match resolved {
        Resolved::View(t) => crate::text_input::accessible_utf16(&t.view).unwrap_or_default(),
        Resolved::Dialog(_, d) => d
            .input
            .as_ref()
            .map(|i| (Arc::new(AccessibleText::new(i.utf16.clone())), i.selection))
            .unwrap_or_default(),
    }
}

/// Text extraction and native hit tests use UTF-16 scalar boundaries,
/// even when the caller requests part of a grapheme cluster.
fn scalar_start(w: &[u16], i: usize) -> bool {
    i == 0 || i >= w.len() || !(0xDC00..0xE000).contains(&w[i])
}

/// Whether offset `i` starts a `unit` in `w` (0 and the end always do).
fn is_start(unit: TextUnit, w: &AccessibleText, i: usize) -> bool {
    if i == 0 || i >= w.len() {
        return true;
    }
    let brk = |c: u16| c == u16::from(b'\n') || c == u16::from(b'\r');
    let space = |c: u16| char::from_u32(c.into()).is_some_and(char::is_whitespace);
    match unit {
        TextUnit_Character => w.starts_character(i),
        TextUnit_Word => brk(w[i - 1]) || (!space(w[i]) && space(w[i - 1])),
        TextUnit_Line | TextUnit_Paragraph => {
            // `\r\n` is one break.
            brk(w[i - 1]) && !(w[i - 1] == u16::from(b'\r') && w[i] == u16::from(b'\n'))
        }
        _ => false,
    }
}

// A field has one page. Jump straight to its edges for document-sized
// units, even when the caret is in the middle of a long input.
fn whole(unit: TextUnit) -> bool {
    !matches!(
        unit,
        TextUnit_Character | TextUnit_Word | TextUnit_Line | TextUnit_Paragraph
    )
}

fn next_start(unit: TextUnit, w: &AccessibleText, i: usize) -> usize {
    if whole(unit) {
        return w.len();
    }
    (i + 1..=w.len())
        .find(|&j| is_start(unit, w, j))
        .unwrap_or(w.len())
}

fn prev_start(unit: TextUnit, w: &AccessibleText, i: usize) -> usize {
    if whole(unit) {
        return 0;
    }
    (0..i.min(w.len()))
        .rev()
        .find(|&j| is_start(unit, w, j))
        .unwrap_or(0)
}

/// The unit around offset `i`.
fn enclosing(unit: TextUnit, w: &AccessibleText, i: usize) -> (usize, usize) {
    let i = i.min(w.len());
    let start = if is_start(unit, w, i) && i < w.len() {
        i
    } else {
        prev_start(unit, w, i)
    };
    (start, next_start(unit, w, start))
}

/// Moves an endpoint at `i` by `count` unit boundaries; the boundary
/// reached and how many it moved.
fn move_by(unit: TextUnit, w: &AccessibleText, mut i: usize, count: i32) -> (usize, i32) {
    let mut moved = 0;
    if count > 0 {
        while moved < count && i < w.len() {
            i = next_start(unit, w, i);
            moved += 1;
        }
    } else {
        while moved > count && i > 0 {
            i = prev_start(unit, w, i);
            moved -= 1;
        }
    }
    (i, moved)
}

/// The Text pattern of an input view or drawn alert dialog text field.
#[implement(ITextProvider2)]
pub(super) struct Text {
    pub(super) key: u64,
    pub(super) source: Source,
}

/// A range of an input's text.
#[implement(ITextRangeProvider)]
struct Range {
    key: u64,
    source: Source,
    start: Cell<u32>,
    end: Cell<u32>,
}

fn range(key: u64, source: Source, start: u32, end: u32) -> ITextRangeProvider {
    Range {
        key,
        source,
        start: Cell::new(start),
        end: Cell::new(end.max(start)),
    }
    .into()
}

/// A SAFEARRAY of `ranges`, which UIA frees.
fn ranges(ranges: &[ITextRangeProvider]) -> Result<*mut SAFEARRAY> {
    array(VT_UNKNOWN, ranges.len(), |array| {
        for (i, r) in ranges.iter().enumerate() {
            // SAFETY: live interface pointers, AddRef'd by the VT_UNKNOWN array.
            unsafe { SafeArrayPutElement(array, &(i as i32), r.as_raw())? };
        }
        Ok(())
    })
}

/// Transfer ownership to UIA only once every element was copied.
fn array(
    vt: VARENUM,
    count: usize,
    fill: impl FnOnce(*mut SAFEARRAY) -> Result<()>,
) -> Result<*mut SAFEARRAY> {
    let count = i32::try_from(count).map_err(|_| Error::from_hresult(E_OUTOFMEMORY))?;
    // SAFETY: one dimension, indexed from zero.
    let array = unsafe { SafeArrayCreateVector(vt, 0, count as u32) };
    if array.is_null() {
        return Err(Error::from_hresult(E_OUTOFMEMORY));
    }
    if let Err(err) = fill(array) {
        // SAFETY: the array and any references already stored still belong to us.
        let _ = unsafe { SafeArrayDestroy(array) };
        return Err(err);
    }
    Ok(array)
}

impl ITextProvider_Impl for Text_Impl {
    fn GetSelection(&self) -> Result<*mut SAFEARRAY> {
        let r = resolve(self.key, self.source)?;
        let (_, (a, b)) = content(&r);
        ranges(&[range(self.key, self.source, a.min(b), a.max(b))])
    }

    fn GetVisibleRanges(&self) -> Result<*mut SAFEARRAY> {
        let r = resolve(self.key, self.source)?;
        match &r {
            Resolved::View(t) => {
                // The keyboard sink's own text does not represent the editor's rows.
                if crate::access::is_editor_sink(&t.view.state()) {
                    return ranges(&[self.DocumentRange()?]);
                }
                let (w, _) = content(&r);
                let visible = geometry::visible(t, &w);
                if visible.is_empty() {
                    return ranges(&[range(self.key, self.source, 0, 0)]);
                }
                let providers: Vec<_> = visible
                    .into_iter()
                    .map(|span| range(self.key, self.source, span.start, span.end))
                    .collect();
                ranges(&providers)
            }
            Resolved::Dialog(_, _) => ranges(&[self.DocumentRange()?]),
        }
    }

    fn RangeFromChild(&self, _child: Ref<IRawElementProviderSimple>) -> Result<ITextRangeProvider> {
        Err(not_supported())
    }

    fn RangeFromPoint(&self, point: &UiaPoint) -> Result<ITextRangeProvider> {
        if !point.x.is_finite() || !point.y.is_finite() {
            return Err(E_INVALIDARG.into());
        }
        let r = resolve(self.key, self.source)?;
        let (w, (caret, _)) = content(&r);
        let at = match &r {
            Resolved::View(t) => geometry::at_point(t, &w, point).unwrap_or(caret),
            Resolved::Dialog(_, _) => caret,
        };
        Ok(range(self.key, self.source, at, at))
    }

    fn DocumentRange(&self) -> Result<ITextRangeProvider> {
        let r = resolve(self.key, self.source)?;
        let (w, _) = content(&r);
        Ok(range(self.key, self.source, 0, w.len() as u32))
    }

    fn SupportedTextSelection(&self) -> Result<SupportedTextSelection> {
        Ok(SupportedTextSelection_Single)
    }
}

impl ITextProvider2_Impl for Text_Impl {
    fn RangeFromAnnotation(
        &self,
        _annotation: Ref<IRawElementProviderSimple>,
    ) -> Result<ITextRangeProvider> {
        // Inputs do not expose annotation elements.
        Err(not_supported())
    }

    fn GetCaretRange(&self, is_active: *mut BOOL) -> Result<ITextRangeProvider> {
        if is_active.is_null() {
            return Err(E_POINTER.into());
        }
        let (at, active) = match self.source {
            Source::View(id) => {
                let t = target(self.key, id)?;
                // Recheck the field: a client can keep this provider across
                // a change to secure input or an editor keyboard sink.
                crate::text_input::accessible_caret(&t.view).ok_or_else(not_supported)?
            }
            Source::DialogInput(serial) => {
                let surface = surface_of(self.key)?;
                crate::system::dialog_input_caret(&surface, serial).ok_or_else(not_available)?
            }
        };
        // SAFETY: UIA supplies a writable BOOL, checked for null above.
        unsafe { is_active.write(active.into()) };
        Ok(range(self.key, self.source, at, at))
    }
}

fn endpoint(e: TextPatternRangeEndpoint, (s, end): (u32, u32)) -> u32 {
    if e == TextPatternRangeEndpoint_Start {
        s
    } else {
        end
    }
}

impl Range_Impl {
    /// Offsets are local to one input. Node ids can repeat on another surface.
    fn same_input(&self, other: Ref<ITextRangeProvider>) -> Result<Option<(u32, u32)>> {
        let r = other.ok()?.cast_object_ref::<Range>()?;
        Ok((r.key == self.key && r.source == self.source).then(|| (r.start.get(), r.end.get())))
    }

    fn text(&self) -> Result<(Resolved, Arc<AccessibleText>)> {
        let r = resolve(self.key, self.source)?;
        let (w, _) = content(&r);
        // The text may have changed under the range.
        let len = w.len() as u32;
        self.start.set(self.start.get().min(len));
        self.end.set(self.end.get().clamp(self.start.get(), len));
        Ok((r, w))
    }

    fn set(&self, start: usize, end: usize) {
        self.start.set(start as u32);
        self.end.set(end.max(start) as u32);
    }
}

impl ITextRangeProvider_Impl for Range_Impl {
    fn Clone(&self) -> Result<ITextRangeProvider> {
        Ok(range(
            self.key,
            self.source,
            self.start.get(),
            self.end.get(),
        ))
    }

    fn Compare(&self, other: Ref<ITextRangeProvider>) -> Result<BOOL> {
        Ok((self.same_input(other)? == Some((self.start.get(), self.end.get()))).into())
    }

    fn CompareEndpoints(
        &self,
        e: TextPatternRangeEndpoint,
        other: Ref<ITextRangeProvider>,
        oe: TextPatternRangeEndpoint,
    ) -> Result<i32> {
        let a = endpoint(e, (self.start.get(), self.end.get())) as i64;
        let b = endpoint(oe, self.same_input(other)?.ok_or(E_INVALIDARG)?) as i64;
        Ok((a - b).clamp(i32::MIN as i64, i32::MAX as i64) as i32)
    }

    fn ExpandToEnclosingUnit(&self, unit: TextUnit) -> Result<()> {
        let (r, w) = self.text()?;
        let at = self.start.get() as usize;
        let (s, e) = lines::with_rows(unit, &r, &w, |rows| rows.enclosing(at))
            .unwrap_or_else(|| enclosing(unit, &w, at));
        self.set(s, e);
        Ok(())
    }

    fn FindAttribute(
        &self,
        _id: UIA_TEXTATTRIBUTE_ID,
        _val: &VARIANT,
        _backward: BOOL,
    ) -> Result<ITextRangeProvider> {
        none()
    }

    fn FindText(
        &self,
        text: &BSTR,
        backward: BOOL,
        ignore_case: BOOL,
    ) -> Result<ITextRangeProvider> {
        let (_, w) = self.text()?;
        let (s, e) = (self.start.get() as usize, self.end.get() as usize);
        match search::find(&w[s..e], text, backward.as_bool(), ignore_case.as_bool()) {
            Some(found) => Ok(range(
                self.key,
                self.source,
                (s + found.start) as u32,
                (s + found.end) as u32,
            )),
            None => none(),
        }
    }

    fn GetAttributeValue(&self, id: UIA_TEXTATTRIBUTE_ID) -> Result<VARIANT> {
        let r = resolve(self.key, self.source)?;
        let var = if id == UIA_IsReadOnlyAttributeId {
            let read_only = match &r {
                Resolved::View(t) => crate::text_input::accessible_flags(&t.view)
                    .is_some_and(|(read_only, _)| read_only),
                Resolved::Dialog(_, _) => false,
            };
            Var::bool(read_only)
        } else {
            // SAFETY: plain call.
            let unknown = unsafe { UiaGetReservedNotSupportedValue()? };
            Var::unknown(&unknown)
        };
        Ok(var.into_raw())
    }

    fn GetBoundingRectangles(&self) -> Result<*mut SAFEARRAY> {
        let (r, w) = self.text()?;
        let values = match &r {
            Resolved::View(t) => geometry::rectangles(t, &w, self.start.get()..self.end.get()),
            Resolved::Dialog(surface, d) => d
                .input
                .as_ref()
                .and_then(|i| i.rect)
                .map(|rect| {
                    let uia = bounds_to_uia_rect(surface, d.window, rect);
                    vec![uia.left, uia.top, uia.width, uia.height]
                })
                .unwrap_or_default(),
        };
        array(VT_R8, values.len(), |array| {
            for (i, value) in values.iter().enumerate() {
                // SAFETY: one f64 per VT_R8 element, copied by SafeArrayPutElement.
                unsafe { SafeArrayPutElement(array, &(i as i32), (value as *const f64).cast())? };
            }
            Ok(())
        })
    }

    fn GetEnclosingElement(&self) -> Result<IRawElementProviderSimple> {
        let r = resolve(self.key, self.source)?;
        match r {
            Resolved::View(t) => Ok(simple(self.key, Some(&t.view))),
            Resolved::Dialog(_, d) => Ok(dialog_input_provider(self.key, d.serial)),
        }
    }

    fn GetText(&self, max: i32) -> Result<BSTR> {
        let (_, w) = self.text()?;
        let (mut s, mut e) = (self.start.get() as usize, self.end.get() as usize);
        if max >= 0 {
            e = e.min(s.saturating_add(max as usize));
        }
        // The limit can split a surrogate pair, and an edit can leave either
        // endpoint inside one. Trim only the returned slice, never the range.
        if s < e && !scalar_start(&w, s) {
            s += 1;
        }
        if s < e && !scalar_start(&w, e) {
            e -= 1;
        }
        Ok(BSTR::from_wide(&w[s..e]))
    }

    fn Move(&self, unit: TextUnit, count: i32) -> Result<i32> {
        let (r, w) = self.text()?;
        if count == 0 {
            return Ok(0);
        }
        let degenerate = self.start.get() == self.end.get();
        let start = self.start.get() as usize;
        if let Some((s, e, moved)) = lines::with_rows(unit, &r, &w, |rows| {
            if degenerate {
                let (to, moved) = rows.move_endpoint(start, count)?;
                Some((to, to, moved))
            } else {
                rows.move_range(start, count)
            }
        }) {
            if moved != 0 {
                self.set(s, e);
            }
            return Ok(moved);
        }
        let from = if !degenerate && count < 0 {
            enclosing(unit, &w, start).0
        } else {
            start
        };
        let (at, moved) = if !degenerate && count > 0 {
            // A non-degenerate range moves only onto units that exist: never
            // onto the end of the text.
            let (mut at, mut moved) = (from, 0);
            while moved < count {
                let next = next_start(unit, &w, at);
                if next >= w.len() {
                    break;
                }
                at = next;
                moved += 1;
            }
            (at, moved)
        } else {
            move_by(unit, &w, from, count)
        };
        // A failed Move must leave even a partial unit unchanged.
        if moved == 0 {
            return Ok(0);
        }
        if degenerate {
            self.set(at, at);
        } else {
            let (s, e) = enclosing(unit, &w, at);
            self.set(s, e);
        }
        Ok(moved)
    }

    fn MoveEndpointByUnit(
        &self,
        e: TextPatternRangeEndpoint,
        unit: TextUnit,
        count: i32,
    ) -> Result<i32> {
        let (r, w) = self.text()?;
        let at = endpoint(e, (self.start.get(), self.end.get())) as usize;
        let (to, moved) = lines::with_rows(unit, &r, &w, |rows| rows.move_endpoint(at, count))
            .unwrap_or_else(|| move_by(unit, &w, at, count));
        self.place(e, to as u32);
        Ok(moved)
    }

    fn MoveEndpointByRange(
        &self,
        e: TextPatternRangeEndpoint,
        other: Ref<ITextRangeProvider>,
        oe: TextPatternRangeEndpoint,
    ) -> Result<()> {
        let to = endpoint(oe, self.same_input(other)?.ok_or(E_INVALIDARG)?);
        self.place(e, to);
        Ok(())
    }

    fn Select(&self) -> Result<()> {
        let r = resolve(self.key, self.source)?;
        match r {
            Resolved::View(t) => {
                crate::text_input::set_selection(&t.view, self.start.get(), self.end.get());
            }
            Resolved::Dialog(surface, d) => {
                let _ = crate::system::set_dialog_input_selection(
                    &surface,
                    d.serial,
                    self.start.get(),
                    self.end.get(),
                );
            }
        }
        Ok(())
    }

    fn AddToSelection(&self) -> Result<()> {
        Err(not_supported())
    }

    fn RemoveFromSelection(&self) -> Result<()> {
        Err(not_supported())
    }

    fn ScrollIntoView(&self, top: BOOL) -> Result<()> {
        let (r, w) = self.text()?;
        if let Resolved::View(t) = &r {
            geometry::scroll_into_view(t, &w, self.start.get()..self.end.get(), top.as_bool());
        }
        Ok(())
    }

    fn GetChildren(&self) -> Result<*mut SAFEARRAY> {
        ranges(&[])
    }
}

impl Range_Impl {
    /// Puts endpoint `e` at `to`, moving the other one along when they
    /// would cross.
    fn place(&self, e: TextPatternRangeEndpoint, to: u32) {
        if e == TextPatternRangeEndpoint_Start {
            self.start.set(to);
            if self.end.get() < to {
                self.end.set(to);
            }
        } else {
            self.end.set(to);
            if self.start.get() > to {
                self.start.set(to);
            }
        }
    }
}

#[cfg(test)]
mod geometry_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn range_endpoints_belong_to_one_input() {
        let start = TextPatternRangeEndpoint_Start;
        let end = TextPatternRangeEndpoint_End;
        let selection = range(1, Source::View(2), 1, 4);
        // SAFETY: all the ranges are live COM objects on this thread.
        unsafe {
            let original = selection.Clone().unwrap();
            for other in [
                range(1, Source::View(3), 1, 4),
                range(2, Source::View(2), 1, 4),
            ] {
                assert!(!selection.Compare(&other).unwrap().as_bool());
                assert_eq!(
                    selection
                        .CompareEndpoints(start, &other, end)
                        .unwrap_err()
                        .code(),
                    E_INVALIDARG
                );
                assert_eq!(
                    selection
                        .MoveEndpointByRange(start, &other, end)
                        .unwrap_err()
                        .code(),
                    E_INVALIDARG
                );
                assert!(selection.Compare(&original).unwrap().as_bool());
            }
            assert!(selection.CompareEndpoints(start, &original, end).unwrap() < 0);
            selection
                .MoveEndpointByRange(start, &original, end)
                .unwrap();
            assert!(
                selection
                    .Compare(&range(1, Source::View(2), 4, 4))
                    .unwrap()
                    .as_bool()
            );
        }
    }

    pub(super) fn mounted_input(
        text: &str,
    ) -> (std::rc::Rc<crate::surface::Surface>, nsh_core::NodeId) {
        use nsh_core::{MountItem, ROOT_ID, ViewKind};

        use crate::surface::Surface;

        let surface = Surface::new(Default::default());
        let id = 2;
        for item in [
            MountItem::Create {
                id,
                kind: ViewKind::Input,
            },
            MountItem::Insert {
                parent: ROOT_ID,
                child: id,
                before: None,
            },
        ] {
            surface.mounter.borrow_mut().apply(&surface, &item);
        }
        crate::text_input::value(&surface.view(id).unwrap(), text, 0);
        (surface, id)
    }

    #[test]
    fn find_text_matches_unicode_and_returns_original_utf16_ranges() {
        let text = "😀 ΟΣ 𐐀ab  ος  𐐨AB";
        let (surface, id) = mounted_input(text);
        let span = |s, e| range(surface.key(), Source::View(id), s, e);
        let document = span(0, w(text).len() as u32);
        // SAFETY: all ranges belong to this mounted field on the calling thread.
        unsafe {
            for (query, first, last) in [("ος", 3, 12), ("𐐨ab", 6, 16)] {
                for (backward, start) in [(false, first), (true, last)] {
                    let end = start + w(query).len() as u32;
                    let found = document
                        .FindText(&BSTR::from(query), backward, true)
                        .unwrap();
                    assert!(found.Compare(&span(start, end)).unwrap().as_bool());
                    assert_eq!(
                        &found.GetText(-1).unwrap()[..],
                        &w(text)[start as usize..end as usize]
                    );
                }
            }
            let exact = document.FindText(&BSTR::from("ος"), false, false).unwrap();
            assert!(exact.Compare(&span(12, 14)).unwrap().as_bool());
            assert_eq!(document.GetText(-1).unwrap().to_string(), text);
        }
    }

    #[test]
    fn find_text_respects_subranges_overlaps_and_edits() {
        let (surface, id) = mounted_input("XaaAaX");
        let span = |s, e| range(surface.key(), Source::View(id), s, e);
        let saved = span(1, 5);
        // SAFETY: the field stays mounted across the edit.
        unsafe {
            let query = BSTR::from("aaa");
            for (backward, start) in [(false, 1), (true, 2)] {
                let found = saved.FindText(&query, backward, true).unwrap();
                assert!(found.Compare(&span(start, start + 3)).unwrap().as_bool());
            }
            for query in ["", "x", "aaaaa"] {
                assert!(saved.FindText(&BSTR::from(query), false, true).is_err());
            }
            crate::text_input::value(&surface.view(id).unwrap(), "X𐐀", 0);
            let found = saved.FindText(&BSTR::from("𐐨"), true, true).unwrap();
            assert!(found.Compare(&span(1, 3)).unwrap().as_bool());
            for unit in [0xd801, 0xdc00] {
                assert!(
                    saved
                        .FindText(&BSTR::from_wide(&[unit]), false, true)
                        .is_err()
                );
            }
        }
    }

    #[test]
    fn character_navigation_keeps_clusters_whole_in_both_directions() {
        let parts = ["e\u{301}", "👩🏽‍💻", "🇨🇳", "🇯🇵", "ｶﾞ", "x"];
        let (surface, id) = mounted_input(&parts.concat());
        let span = |s, e| range(surface.key(), Source::View(id), s, e);
        let unit = TextUnit_Character;
        let end = TextPatternRangeEndpoint_End;
        let start = TextPatternRangeEndpoint_Start;
        let mut offsets = vec![0];
        for part in parts {
            offsets.push(offsets.last().unwrap() + part.encode_utf16().count() as u32);
        }
        let len = offsets[parts.len()];
        // SAFETY: all ranges belong to this live field on the calling thread.
        unsafe {
            let selection = span(0, 0);
            selection.ExpandToEnclosingUnit(unit).unwrap();
            for (i, part) in parts.iter().enumerate() {
                assert_eq!(selection.GetText(-1).unwrap().to_string(), *part);
                assert_eq!(
                    selection.Move(unit, 1).unwrap(),
                    i32::from(i + 1 < parts.len())
                );
            }
            for part in parts.iter().rev().skip(1) {
                assert_eq!(selection.Move(unit, -1).unwrap(), -1);
                assert_eq!(selection.GetText(-1).unwrap().to_string(), *part);
            }
            let caret = span(0, 0);
            assert_eq!(caret.Move(unit, i32::MAX).unwrap(), parts.len() as i32);
            assert!(caret.Compare(&span(len, len)).unwrap().as_bool());
            assert_eq!(caret.Move(unit, i32::MIN).unwrap(), -(parts.len() as i32));
            assert!(caret.Compare(&span(0, 0)).unwrap().as_bool());
            for pair in offsets.windows(2) {
                assert_eq!(caret.MoveEndpointByUnit(end, unit, 1).unwrap(), 1);
                assert!(caret.Compare(&span(pair[0], pair[1])).unwrap().as_bool());
                assert_eq!(caret.MoveEndpointByUnit(start, unit, 1).unwrap(), 1);
            }
            assert_eq!(caret.MoveEndpointByUnit(end, unit, -2).unwrap(), -2);
            let at = offsets[parts.len() - 2];
            assert!(caret.Compare(&span(at, at)).unwrap().as_bool());
        }
    }

    #[test]
    fn character_expansion_rechecks_the_document_after_edits() {
        let (surface, id) = mounted_input("xe\u{301}");
        let view = surface.view(id).unwrap();
        let span = |s, e| range(surface.key(), Source::View(id), s, e);
        let unit = TextUnit_Character;
        // SAFETY: the mounted input outlives its ranges.
        unsafe {
            let saved = span(2, 2);
            let expanded = saved.Clone().unwrap();
            expanded.ExpandToEnclosingUnit(unit).unwrap();
            assert!(expanded.Compare(&span(1, 3)).unwrap().as_bool());
            // GetText limits are still UTF-16 units, not navigation steps.
            assert_eq!(expanded.GetText(1).unwrap().to_string(), "e");
            assert_eq!(saved.Move(unit, -1).unwrap(), -1);
            assert!(saved.Compare(&span(1, 1)).unwrap().as_bool());
            crate::text_input::value(&view, "xyz", 0);
            saved.ExpandToEnclosingUnit(unit).unwrap();
            assert_eq!(saved.GetText(-1).unwrap().to_string(), "y");

            // The editor sink's keyboard context is unrelated to the document.
            view.state_mut().props.accessibility.value = Some(nsh_core::AccessibilityValue {
                text: Some(Arc::from("x👩🏽‍💻")),
                text_selection: Some((0, 0)),
                ..Default::default()
            });
            for at in 1..=8 {
                let inside = span(at, at);
                inside.ExpandToEnclosingUnit(unit).unwrap();
                assert_eq!(inside.GetText(-1).unwrap().to_string(), "👩🏽‍💻");
            }
        }
    }

    #[test]
    fn get_text_keeps_surrogate_pairs_intact() {
        let (surface, id) = mounted_input("xa😀b");
        let span = range(surface.key(), Source::View(id), 1, 5);
        let emoji = range(surface.key(), Source::View(id), 2, 4);
        // SAFETY: calls on live ranges of this thread's mounted input.
        unsafe {
            for (limit, expected) in [(0, ""), (1, "a"), (2, "a"), (3, "a😀"), (-1, "a😀b")] {
                assert_eq!(&span.GetText(limit).unwrap()[..], w(expected));
            }
            assert!(emoji.GetText(1).unwrap().is_empty());
            assert_eq!(&emoji.GetText(2).unwrap()[..], w("😀"));

            // An edit can leave both old endpoints inside surrogate pairs.
            crate::text_input::value(&surface.view(id).unwrap(), "x😀😀b", 0);
            assert!(emoji.GetText(-1).unwrap().is_empty());
        }
    }

    #[test]
    fn move_at_document_boundaries() {
        let (surface, id) = mounted_input("first last");
        let selection = range(surface.key(), Source::View(id), 1, 3);
        let caret = range(surface.key(), Source::View(id), 3, 3);
        // SAFETY: calls on live ranges of this thread's mounted input.
        unsafe {
            assert_eq!(selection.Move(TextUnit_Word, -1).unwrap(), 0);
            assert_eq!(selection.GetText(-1).unwrap().to_string(), "ir");
            assert_eq!(selection.Move(TextUnit_Word, 4).unwrap(), 1);
            assert_eq!(selection.GetText(-1).unwrap().to_string(), "last");
            assert_eq!(selection.Move(TextUnit_Document, -1).unwrap(), 0);
            assert_eq!(selection.GetText(-1).unwrap().to_string(), "last");
            let partial = range(surface.key(), Source::View(id), 7, 9);
            assert_eq!(partial.Move(TextUnit_Word, -1).unwrap(), -1);
            assert_eq!(partial.GetText(-1).unwrap().to_string(), "first ");

            let end = range(surface.key(), Source::View(id), 10, 10);
            assert_eq!(caret.Move(TextUnit_Document, 1).unwrap(), 1);
            assert!(caret.Compare(&end).unwrap().as_bool());
            assert_eq!(caret.Move(TextUnit_Document, 1).unwrap(), 0);
            assert_eq!(caret.Move(TextUnit_Page, -2).unwrap(), -1);
            let start = range(surface.key(), Source::View(id), 0, 0);
            assert!(caret.Compare(&start).unwrap().as_bool());
            caret.ExpandToEnclosingUnit(TextUnit_Document).unwrap();
            assert_eq!(caret.GetText(-1).unwrap().to_string(), "first last");
            let moved = caret
                .MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Document, -1)
                .unwrap();
            assert_eq!(moved, -1);
            assert!(caret.Compare(&start).unwrap().as_bool());
        }
    }

    #[test]
    fn units() {
        let t = AccessibleText::new(w("ab cd\nef"));
        assert_eq!(enclosing(TextUnit_Word, &t, 1), (0, 3));
        assert_eq!(enclosing(TextUnit_Word, &t, 4), (3, 6));
        assert_eq!(enclosing(TextUnit_Line, &t, 2), (0, 6));
        assert_eq!(enclosing(TextUnit_Line, &t, 7), (6, 8));
        assert_eq!(enclosing(TextUnit_Line, &t, 8), (6, 8));
        assert_eq!(enclosing(TextUnit_Character, &t, 8), (7, 8));
        assert_eq!(move_by(TextUnit_Character, &t, 0, 3), (3, 3));
        assert_eq!(move_by(TextUnit_Word, &t, 8, -2), (3, -2));
        assert_eq!(move_by(TextUnit_Line, &t, 0, 5), (8, 2));
        let crlf = AccessibleText::new(w("a\r\nb"));
        assert!(!is_start(TextUnit_Line, &crlf, 2));
        assert!(is_start(TextUnit_Line, &crlf, 3));
    }
}
