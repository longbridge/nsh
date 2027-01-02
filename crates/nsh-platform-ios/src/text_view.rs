use std::{cell::RefCell, sync::Arc};

use nsh_core::{
    AttributedText, Bounds, Points, TextLayout, TextLink,
    transition::{Recolor, TextColor},
};
use nsh_platform_apple::{
    core_text::{
        RunUnderline, decoration_key, flush_factor, is_attachment_run, line_underlines,
        paragraph_is_rtl, run_visual_span, strikethrough_key, stroke_decoration, stroke_underline,
        underline_key,
    },
    text_shadow::{glyph_clip, in_text_space, shadowed_box},
};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject, Sel},
    sel,
};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFIndex, CFNumber, CFRange, CFRetained, CFString, CFType,
    CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{CGColor, CGContext};
use objc2_core_text::{CTFont, CTRun, kCTBaselineOffsetAttributeName, kCTFontAttributeName};
use objc2_foundation::{
    NSArray, NSAttributedStringKey, NSComparisonResult, NSDictionary, NSInteger, NSObject,
    NSObjectProtocol, NSRange, NSSet, NSString,
};
use objc2_quartz_core::{CALayer, CALayerDelegate};
use objc2_ui_kit::{
    NSWritingDirection, UIAccessibilityTraitStaticText, UIAccessibilityTraits, UIColor, UIEvent,
    UIGraphicsGetCurrentContext, UIKeyInput, UIResponder, UITextInput, UITextInputDelegate,
    UITextInputTokenizer, UITextInputTraits, UITextLayoutDirection, UITextPosition, UITextRange,
    UITextSelectionRect, UITextStorageDirection, UITouch, UIView, UIViewContentMode,
};

use crate::{
    native_view::NshView,
    text::{CoreTextLayout, LaidLine},
    text_selection::{self, Selection},
};

/// A run's decoration lines, which [`draw_decorations`] draws once it has
/// the line's all.
struct DecorationPiece {
    /// The run's decoration attributes (style, thickness and offset), and
    /// its strikethrough's and its underline's color: the runs of a span's
    /// text in several fonts have the same, and side by side they make one
    /// line.
    decoration: Option<CFRetained<CFType>>,
    /// Where its strikethrough and its underline go (y-up), if drawn.
    strike: Option<(CFRetained<CGColor>, CGFloat)>,
    /// With the line's underline (`line_underlines`), whose style,
    /// thickness and length it draws.
    under: Option<(CFRetained<CGColor>, CGFloat, RunUnderline)>,
    x: CGFloat,
    width: CGFloat,
    style: i32,
    thickness: CGFloat,
}

/// Draws the decoration lines: strikethroughs and underlines (y-up text
/// space).
fn draw_decorations(cx: &CGContext, line: &LaidLine) {
    let mut pieces = Vec::new();
    let mut positions = Vec::new();
    let whole = CFRange {
        location: 0,
        length: 0,
    };
    // SAFETY: the line's own run array (of CTRuns) and their attribute
    // dictionaries, whose values have the types set by the text engine.
    unsafe {
        let underlines = line_underlines(&line.line);
        let runs = line.line.glyph_runs();
        for i in 0..runs.count() {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            if is_attachment_run(run) {
                continue;
            }
            let attributes = run.attributes();
            let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
            let strike = attributes
                .get(strikethrough_key())
                .and_then(|c| c.downcast::<CGColor>().ok());
            let under = attributes
                .get(underline_key())
                .and_then(|c| c.downcast::<CGColor>().ok());
            if strike.is_none() && under.is_none() {
                continue;
            }
            let Some(font) = attributes
                .get(kCTFontAttributeName)
                .and_then(|f| f.downcast::<CTFont>().ok())
            else {
                continue;
            };
            // The strikethrough's style and thickness; an underline's
            // come with it.
            let (mut style, mut thickness) = (0, 0.0);
            let decoration = attributes.get(decoration_key());
            if let Some(d) = decoration
                .clone()
                .and_then(|d| d.downcast::<CFArray>().ok())
            {
                let n = |i: CFIndex| {
                    (*d.value_at_index(i).cast::<CFNumber>())
                        .as_cgfloat()
                        .unwrap_or(0.0)
                };
                style = n(0) as i32;
                thickness = n(1);
            }
            if thickness <= 0.0 {
                thickness = font.underline_thickness().max(1.0);
            }
            // The lines of a shifted run go with its glyphs.
            let shift = attributes
                .get(kCTBaselineOffsetAttributeName)
                .and_then(|n| n.downcast::<CFNumber>().ok())
                .and_then(|n| n.as_cgfloat())
                .unwrap_or(0.0);
            let Some((left, width)) = run_visual_span(run, whole, &mut positions) else {
                continue;
            };
            let mut piece = DecorationPiece {
                decoration,
                strike: None,
                under: None,
                x: line.origin.x + left,
                width,
                style,
                thickness,
            };
            if let Some(color) = strike {
                piece.strike = Some((color, line.origin.y + shift + font.x_height() / 2.0));
            }
            // Below the baseline: the browser's position, or the offset
            // (`line_underlines`).
            if let Some((color, u)) = under.zip(underlines.get(i as usize).copied().flatten()) {
                piece.under = Some((color, line.origin.y + u.shift - u.below, u));
            }
            pieces.push(piece);
        }
    }
    nsh_core::decoration_strokes(
        &pieces,
        |p| {
            let colors = (
                p.strike.as_ref().map(|s| &*s.0),
                p.under.as_ref().map(|u| &*u.0),
            );
            let extend = p.under.as_ref().map_or(0.0, |u| u.2.extend);
            let (left, right) = (p.x as f32, (p.x + p.width + extend) as f32);
            (
                (p.decoration.as_deref(), colors),
                Points(left),
                Points(right),
            )
        },
        |run, left, right| {
            let extent = (CGFloat::from(left.0), CGFloat::from((right - left).0));
            // The strikethrough's line ends with the text: the underline's
            // `extend` is not its.
            let strike_right = run
                .iter()
                .map(|p| p.x + p.width)
                .fold(CGFloat::MIN, CGFloat::max);
            let strike_extent = (extent.0, strike_right - extent.0);
            for p in run {
                if let Some((color, y)) = &p.strike {
                    let (w, t) = (p.width, p.thickness);
                    stroke_decoration(cx, color, p.style, p.x, *y, w, t, strike_extent);
                }
                if let Some((color, y, u)) = &p.under {
                    let width = p.width + u.extend;
                    let at = (p.x, *y, width, u.thickness);
                    stroke_underline(cx, color, u.style, at, extent, &line.line, line.origin);
                }
            }
        },
    );
}

/// Clips `cx` to all but the hidden runs of `line` (y-up text space), if
/// it has some, saving the state first; returns whether it did. CoreText
/// draws a color emoji in its own colors whatever its run's color, so a
/// hidden run's glyphs are clipped out, with their shadow and decorations.
fn clip_hidden(cx: &CGContext, line: &LaidLine, text: &AttributedText) -> bool {
    let mut hidden: Vec<(CGFloat, CGFloat)> = Vec::new();
    let mut positions = Vec::new();
    let whole = CFRange {
        location: 0,
        length: 0,
    };
    // SAFETY: the line's own run array (of CTRuns) holds valid `CTRun`s.
    unsafe {
        let runs = line.line.glyph_runs();
        for i in 0..runs.count() {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            let range = run.string_range();
            if range.length <= 0 || !text.hidden_at(range.location as u32) {
                continue;
            }
            let Some((left, width)) = run_visual_span(run, whole, &mut positions) else {
                continue;
            };
            let x = line.origin.x + left;
            hidden.push((x, x + width));
        }
    }
    if hidden.is_empty() {
        return false;
    }
    hidden.sort_by(|a, b| a.0.total_cmp(&b.0));
    let c = Some(cx);
    CGContext::save_g_state(c);
    // Far past the line's own extent: only the hidden runs' edges clip.
    let (bottom, height) = (line.origin.y - 1.0e4, 2.0e4);
    let mut from = line.origin.x - 1.0e4;
    for (left, right) in hidden.into_iter().chain([(line.origin.x + 1.0e5, 0.0)]) {
        if left > from {
            CGContext::add_rect(
                c,
                CGRect::new(CGPoint::new(from, bottom), CGSize::new(left - from, height)),
            );
        }
        from = from.max(right);
    }
    CGContext::clip(c);
    true
}

#[derive(Default)]
pub(crate) struct TextViewIvars {
    pub(crate) layout: RefCell<Option<(TextLayout, Bounds<Points>)>>,
    /// The content, for accessibility and the block's shadow.
    pub(crate) text: RefCell<Option<Arc<AttributedText>>>,
    /// `selectable`: the range selection (`text_selection.rs`).
    pub(crate) selection: Selection,
    /// An animated `color` (`0xRRGGBBAA`): the whole text is drawn in it.
    color: std::cell::Cell<Option<u32>>,
    /// A transition of the text's color (`transition-colors`): while it
    /// runs, the whole text is drawn in its color (under an animated one).
    transition: RefCell<TextColor>,
    /// The part a selectable view selected (UTF-16 offsets) and its
    /// highlight (`selectable_view.rs`).
    area_highlight: std::cell::Cell<Option<((usize, usize), nsh_core::Color)>>,
    /// `backgroundClip: "text"`: the view's background color and gradients
    /// (top first), painted inside the glyphs instead of the box.
    clipped_background: RefCell<Option<(nsh_core::Color, Vec<nsh_core::Gradient>)>>,
    /// The parts VoiceOver reads one by one, made when it asks
    /// (`text_access.rs`).
    pub(crate) access: RefCell<Option<std::rc::Rc<crate::text_access::Snapshot>>>,
    /// The layer a `whitespace-nowrap` line laid out past the box draws in,
    /// wider than the view (its own backing store stops at its bounds), or
    /// only what reaches under it, and its delegate. `overflow` is visible;
    /// `overflow-hidden` clips the view's sublayers.
    overflow: RefCell<Option<(Retained<CALayer>, Retained<OverflowDrawer>)>>,
    /// The size of the layer the text draws in, or would without its
    /// shadow: nothing but the shadow shows past it.
    plain: std::cell::Cell<CGSize>,
    /// Whether the view clipped when its text's shadow was last given room.
    clipped: std::cell::Cell<bool>,
}

define_class!(
    /// Draws a text view's text into its overflow layer.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = objc2::rc::Weak<TextView>]
    #[name = "NshTextOverflowDrawer"]
    struct OverflowDrawer;

    unsafe impl NSObjectProtocol for OverflowDrawer {}

    unsafe impl CALayerDelegate for OverflowDrawer {
        #[unsafe(method(drawLayer:inContext:))]
        fn draw_layer(&self, _layer: &CALayer, cx: &CGContext) {
            if let Some(view) = self.ivars().load() {
                view.paint(cx);
            }
        }

        /// `NSNull`: no implicit animation. The layer is no view's own, so
        /// Core Animation would stretch and fade each new text over 0.25 s.
        #[unsafe(method_id(actionForLayer:forKey:))]
        fn action_for_layer(
            &self,
            _layer: &CALayer,
            _key: &NSString,
        ) -> Option<Retained<AnyObject>> {
            // SAFETY: `+[NSNull null]` returns the shared instance.
            unsafe { msg_send![objc2::class!(NSNull), null] }
        }
    }
);

impl OverflowDrawer {
    fn new(view: &TextView, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(objc2::rc::Weak::from_retained(&view.retain()));
        // SAFETY: NSObject's initializer.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// Draws a `CTFrame` laid out on the engine thread. No text layout
    /// happens on the main thread.
    #[unsafe(super(NshView, UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TextViewIvars]
    pub(crate) struct TextView;

    impl TextView {
        #[unsafe(method(isAccessibilityElement))]
        fn is_accessibility_element(&self) -> bool {
            // SAFETY: calling the superclass implementation.
            let explicit: bool = unsafe { msg_send![super(self), isAccessibilityElement] };
            // Text with links or inline views is their container instead.
            explicit
                || (!self.hidden_from_accessibility()
                    && self.has_visible_text()
                    && !self.reads_in_parts())
        }

        #[unsafe(method_id(accessibilityElements))]
        fn accessibility_elements(&self) -> Option<Retained<NSArray>> {
            self.access_elements().or_else(|| {
                // SAFETY: calling the superclass implementation.
                unsafe { msg_send![super(self), accessibilityElements] }
            })
        }

        #[unsafe(method_id(accessibilityLabel))]
        fn accessibility_label(&self) -> Option<Retained<NSString>> {
            // SAFETY: calling the superclass implementation (the explicit label).
            let explicit: Option<Retained<NSString>> = unsafe { msg_send![super(self), accessibilityLabel] };
            explicit.or_else(|| {
                // Hidden runs are not read.
                self.ivars().text.borrow().as_ref().map(|t| NSString::from_str(&t.visible_text()))
            })
        }

        #[unsafe(method(accessibilityTraits))]
        fn accessibility_traits(&self) -> UIAccessibilityTraits {
            // SAFETY: calling the superclass implementation; an immutable constant.
            let traits: UIAccessibilityTraits = unsafe { msg_send![super(self), accessibilityTraits] };
            traits | unsafe { UIAccessibilityTraitStaticText }
        }

        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            self.selectable()
        }

        #[unsafe(method(touchesBegan:withEvent:))]
        fn touches_began(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            self.prepare_selection_haptic();
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), touchesBegan: touches, withEvent: event] };
        }

        #[unsafe(method(didMoveToWindow))]
        fn did_move_to_window(&self) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), didMoveToWindow] };
            // Into or out of a selectable view, which selects instead.
            self.update_own_selection();
        }

        #[unsafe(method(canPerformAction:withSender:))]
        fn can_perform_action(&self, action: Sel, sender: Option<&AnyObject>) -> bool {
            // (No early returns: the method's result is converted to BOOL.)
            let editing = [
                sel!(cut:),
                sel!(paste:),
                sel!(delete:),
                sel!(toggleBoldface:),
                sel!(toggleItalics:),
                sel!(toggleUnderline:),
            ];
            if !self.selectable() || editing.contains(&action) {
                // Nothing edits the text.
                false
            } else if action == sel!(copy:) {
                self.has_selection()
            } else if action == sel!(selectAll:) {
                !self.all_selected() && self.text_length() > 0
            } else {
                // The system's own (Look Up, Translate, Share) where it offers them.
                // SAFETY: calling the superclass implementation.
                let can: bool =
                    unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] };
                can
            }
        }

        #[unsafe(method(copy:))]
        fn copy(&self, _sender: Option<&AnyObject>) {
            if let Some(text) = self.selected_string() {
                crate::system::set_clipboard(&text);
            }
        }

        #[unsafe(method(selectAll:))]
        fn select_all(&self, _sender: Option<&AnyObject>) {
            let len = self.text_length();
            if len > 0 {
                self.change_selection(Some((0, len)));
            }
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            // SAFETY: calling the superclass implementation.
            let became: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            if became {
                self.start_selection();
            }
            became
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            // SAFETY: calling the superclass implementation.
            let resigned: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if resigned {
                self.end_selection();
            }
            resigned
        }

        #[unsafe(method_id(inputView))]
        fn input_view(&self) -> Option<Retained<UIView>> {
            Some(self.sel_input_view())
        }

        /// `UITextInput`'s `isEditable`: the text is not editable. Defined
        /// on the class rather than in the protocol's block because the
        /// protocol declares it only from iOS 18 (objc2 checks a protocol
        /// block's selectors against the running OS's protocol).
        #[unsafe(method(isEditable))]
        fn is_editable(&self) -> bool {
            false
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            // A line past the box's side draws in its overflow layer instead.
            if self.overflow_draws_all() {
                return;
            }
            if let Some(cx) = UIGraphicsGetCurrentContext() {
                self.paint(&cx);
            }
        }

        #[unsafe(method(layoutSubviews))]
        fn layout_subviews(&self) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            // A box that changed size without a new layout: its line may
            // now fit, or reach past it.
            let had = self.overflow_draws_all();
            let plain = self.ivars().plain.get();
            self.sync_overflow();
            let has = self.overflow_draws_all();
            // A shadow's picture is cut to the box the text has without it.
            let recut = has && plain != self.ivars().plain.get() && self.has_shadow();
            if had != has || recut {
                self.setNeedsDisplay();
            }
        }

        #[unsafe(method(setNeedsDisplay))]
        fn set_needs_display(&self) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), setNeedsDisplay] };
            if let Some((layer, _)) = &*self.ivars().overflow.borrow() {
                layer.setNeedsDisplay();
            }
        }
    }

    unsafe impl NSObjectProtocol for TextView {}

    unsafe impl UITextInputTraits for TextView {}

    // Not editable: the input methods do nothing.
    unsafe impl UIKeyInput for TextView {
        #[unsafe(method(hasText))]
        fn key_has_text(&self) -> bool {
            self.has_text()
        }

        #[unsafe(method(insertText:))]
        fn insert_text(&self, _text: Option<&NSString>) {}

        #[unsafe(method(deleteBackward))]
        fn delete_backward(&self) {}
    }

    // UIKit declares every position and range these methods take nonnull,
    // yet passes nil at times (the edit menu of a secondary click on text
    // with nothing selected moves a nil position): each takes an `Option`
    // and answers nil with "nothing", as a message to nil would, rather
    // than messaging it.
    unsafe impl UITextInput for TextView {
        #[unsafe(method_id(textInRange:))]
        fn text_in_range(&self, range: Option<&UITextRange>) -> Option<Retained<NSString>> {
            range.and_then(|range| self.sel_text_in(range))
        }

        #[unsafe(method(replaceRange:withText:))]
        fn replace_range(&self, _range: Option<&UITextRange>, _text: Option<&NSString>) {}

        #[unsafe(method_id(selectedTextRange))]
        fn selected_text_range(&self) -> Option<Retained<UITextRange>> {
            self.sel_selected_range()
        }

        #[unsafe(method(setSelectedTextRange:))]
        fn set_selected_text_range(&self, range: Option<&UITextRange>) {
            self.sel_set_selected_range(range);
        }

        #[unsafe(method_id(markedTextRange))]
        fn marked_text_range(&self) -> Option<Retained<UITextRange>> {
            None
        }

        #[unsafe(method_id(markedTextStyle))]
        fn marked_text_style(&self) -> Option<Retained<NSDictionary<NSAttributedStringKey, AnyObject>>> {
            None
        }

        #[unsafe(method(setMarkedTextStyle:))]
        fn set_marked_text_style(&self, _style: Option<&NSDictionary<NSAttributedStringKey, AnyObject>>) {}

        #[unsafe(method(setMarkedText:selectedRange:))]
        fn set_marked_text(&self, _text: Option<&NSString>, _range: NSRange) {}

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {}

        #[unsafe(method_id(beginningOfDocument))]
        fn beginning_of_document(&self) -> Retained<UITextPosition> {
            self.sel_position(0)
        }

        #[unsafe(method_id(endOfDocument))]
        fn end_of_document(&self) -> Retained<UITextPosition> {
            self.sel_position(self.text_length())
        }

        #[unsafe(method_id(textRangeFromPosition:toPosition:))]
        fn text_range(
            &self,
            from: Option<&UITextPosition>,
            to: Option<&UITextPosition>,
        ) -> Option<Retained<UITextRange>> {
            from.zip(to).map(|(from, to)| self.sel_range(from, to))
        }

        #[unsafe(method_id(positionFromPosition:offset:))]
        fn position_offset(
            &self,
            position: Option<&UITextPosition>,
            offset: NSInteger,
        ) -> Option<Retained<UITextPosition>> {
            position.and_then(|position| self.sel_moved(position, offset))
        }

        #[unsafe(method_id(positionFromPosition:inDirection:offset:))]
        fn position_direction(
            &self,
            position: Option<&UITextPosition>,
            direction: UITextLayoutDirection,
            offset: NSInteger,
        ) -> Option<Retained<UITextPosition>> {
            position.and_then(|position| self.sel_moved_in(position, direction, offset))
        }

        #[unsafe(method(comparePosition:toPosition:))]
        fn compare_position(
            &self,
            position: Option<&UITextPosition>,
            other: Option<&UITextPosition>,
        ) -> NSComparisonResult {
            let (Some(position), Some(other)) = (position, other) else {
                return NSComparisonResult::Same;
            };
            match text_selection::offset(position).cmp(&text_selection::offset(other)) {
                std::cmp::Ordering::Less => NSComparisonResult::Ascending,
                std::cmp::Ordering::Equal => NSComparisonResult::Same,
                std::cmp::Ordering::Greater => NSComparisonResult::Descending,
            }
        }

        #[unsafe(method(offsetFromPosition:toPosition:))]
        fn offset_from(&self, from: Option<&UITextPosition>, to: Option<&UITextPosition>) -> NSInteger {
            let (Some(from), Some(to)) = (from, to) else {
                return 0;
            };
            text_selection::offset(to) as NSInteger - text_selection::offset(from) as NSInteger
        }

        #[unsafe(method_id(inputDelegate))]
        fn input_delegate(&self) -> Option<Retained<ProtocolObject<dyn UITextInputDelegate>>> {
            self.sel_delegate()
        }

        #[unsafe(method(setInputDelegate:))]
        fn set_input_delegate(&self, delegate: Option<&ProtocolObject<dyn UITextInputDelegate>>) {
            self.sel_set_delegate(delegate);
        }

        #[unsafe(method_id(tokenizer))]
        fn tokenizer(&self) -> Retained<ProtocolObject<dyn UITextInputTokenizer>> {
            self.sel_tokenizer()
        }

        #[unsafe(method_id(positionWithinRange:farthestInDirection:))]
        fn farthest(
            &self,
            range: Option<&UITextRange>,
            direction: UITextLayoutDirection,
        ) -> Option<Retained<UITextPosition>> {
            range.map(|range| self.sel_farthest(range, direction))
        }

        #[unsafe(method_id(characterRangeByExtendingPosition:inDirection:))]
        fn extending(
            &self,
            position: Option<&UITextPosition>,
            direction: UITextLayoutDirection,
        ) -> Option<Retained<UITextRange>> {
            position.map(|position| self.sel_extend(position, direction))
        }

        #[unsafe(method(baseWritingDirectionForPosition:inDirection:))]
        fn writing_direction(
            &self,
            _position: Option<&UITextPosition>,
            _direction: UITextStorageDirection,
        ) -> NSWritingDirection {
            self.sel_direction()
        }

        #[unsafe(method(setBaseWritingDirection:forRange:))]
        fn set_writing_direction(&self, _direction: NSWritingDirection, _range: Option<&UITextRange>) {}

        #[unsafe(method(firstRectForRange:))]
        fn first_rect(&self, range: Option<&UITextRange>) -> CGRect {
            range.map_or(CGRect::ZERO, |range| self.sel_first_rect(range))
        }

        #[unsafe(method(caretRectForPosition:))]
        fn caret_rect(&self, position: Option<&UITextPosition>) -> CGRect {
            position.map_or(CGRect::ZERO, |position| self.sel_caret(position))
        }

        #[unsafe(method_id(selectionRectsForRange:))]
        fn selection_rects(&self, range: Option<&UITextRange>) -> Retained<NSArray<UITextSelectionRect>> {
            range.map_or_else(NSArray::new, |range| self.sel_rects(range))
        }

        #[unsafe(method_id(closestPositionToPoint:))]
        fn closest(&self, point: CGPoint) -> Option<Retained<UITextPosition>> {
            self.sel_closest(point, None)
        }

        #[unsafe(method_id(closestPositionToPoint:withinRange:))]
        fn closest_within(&self, point: CGPoint, range: Option<&UITextRange>) -> Option<Retained<UITextPosition>> {
            self.sel_closest(point, range)
        }

        #[unsafe(method_id(characterRangeAtPoint:))]
        fn character_at(&self, point: CGPoint) -> Option<Retained<UITextRange>> {
            self.sel_character_at(point)
        }

        #[unsafe(method_id(textInputView))]
        fn text_input_view(&self) -> Retained<UIView> {
            self.retain().into_super().into_super()
        }
    }

);

impl TextView {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TextViewIvars::default());
        // SAFETY: NshView's `initWithFrame:` initializes its ivars, then UIView.
        let view: Retained<Self> = unsafe {
            msg_send![super(this), initWithFrame: CGRect::new(CGPoint::ZERO, CGSize::ZERO)]
        };
        view.setOpaque(false);
        // Text can arrive before the view's frame (a list cell laid out
        // before it is placed): draw again when the size changes.
        view.setContentMode(UIViewContentMode::Redraw);
        view
    }

    /// Keeps its picture in its own size from now on, at the side of its box
    /// its lines are flush with. For a layout animation about to resize the
    /// text: UIKit draws it once, at the size it ends with, and
    /// `UIViewContentMode::Redraw` would stretch that over the box, with the
    /// letters out of shape on the way.
    pub(crate) fn pin(&self) {
        let text = self.ivars().text.borrow();
        // The mounter comes back here when the batch brought the first one.
        let Some(text) = text.as_ref() else { return };
        let rtl = paragraph_is_rtl(text.writing_direction, &text.text, 0);
        self.setContentMode(match flush_factor(text.align, text.rtl, rtl) {
            0.0 => UIViewContentMode::TopLeft,
            1.0 => UIViewContentMode::TopRight,
            _ => UIViewContentMode::Top,
        });
        // Setting a content mode turns this off.
        self.layer().setNeedsDisplayOnBoundsChange(true);
    }

    /// Draws the whole text in `color` (an animated `color`), or in its
    /// own colors.
    pub(crate) fn set_color(&self, color: Option<nsh_core::Color>) {
        let color = color.map(|c| c.0);
        if self.ivars().color.replace(color) != color {
            self.setNeedsDisplay();
        }
    }

    /// Sets the background `backgroundClip: "text"` paints inside its
    /// glyphs (color and gradients, top first), or none.
    pub(crate) fn set_clipped_background(
        &self,
        background: Option<(nsh_core::Color, &[nsh_core::Gradient])>,
    ) {
        let mut current = self.ivars().clipped_background.borrow_mut();
        let same = match (&*current, background) {
            (None, None) => true,
            (Some((c, g)), Some((nc, ng))) => *c == nc && g[..] == *ng,
            _ => false,
        };
        if same {
            return;
        }
        *current = background.map(|(c, g)| (c, g.to_vec()));
        drop(current);
        self.setNeedsDisplay();
    }

    /// The content shown.
    pub(crate) fn text(&self) -> Option<Arc<AttributedText>> {
        self.ivars().text.borrow().clone()
    }

    /// Starts, keeps or stops the transition of the text's color, as
    /// `transition::recolor` found for its new content. True while it
    /// runs: something steps it ([`TextView::step_color`]).
    pub(crate) fn recolor(&self, recolor: Recolor) -> bool {
        let mut transition = self.ivars().transition.borrow_mut();
        let shown = transition.value();
        transition.recolor(recolor);
        if transition.value() != shown {
            self.setNeedsDisplay();
        }
        transition.running()
    }

    /// One display frame of the text's color transition at `now` (ms):
    /// draws the text again in its next color, from the lines already laid
    /// out. True while it runs.
    pub(crate) fn step_color(&self, now: f64) -> bool {
        let mut transition = self.ivars().transition.borrow_mut();
        if transition.step_frame(now) {
            self.setNeedsDisplay();
        }
        transition.running()
    }

    pub(crate) fn set_layout(
        &self,
        text: Arc<AttributedText>,
        layout: TextLayout,
        content: Bounds<Points>,
    ) {
        let (selectable, color) = (
            text.is_selectable() && !self.in_selectable_view(),
            text.selection_color,
        );
        let changed = self
            .ivars()
            .text
            .borrow()
            .as_ref()
            .is_none_or(|t| t.text != text.text);
        *self.ivars().layout.borrow_mut() = Some((layout, content));
        *self.ivars().text.borrow_mut() = Some(text);
        if selectable || self.ivars().selection.is_on() {
            self.set_selectable(selectable, color, changed);
        }
        self.sync_overflow();
        self.setNeedsDisplay();
    }

    /// Draws a `whitespace-nowrap` line the core laid out past the box
    /// (`content` wider than the view) in a layer as wide as it, so it shows
    /// past the box as `overflow` is visible; back in the view's own
    /// backing store once it fits.
    ///
    /// A wrapping text a selectable view highlights draws there too when
    /// its lines hang whitespace past the box, so the highlight of a space
    /// a line wrapped at shows (DiffView's soft-wrapped parts, #6110):
    /// unhighlighted, that whitespace draws nothing.
    fn sync_overflow(&self) {
        let reach = {
            let text = self.ivars().text.borrow();
            let layout = self.ivars().layout.borrow();
            let highlighted = self
                .ivars()
                .area_highlight
                .get()
                .is_some_and(|((a, b), _)| a < b);
            match (text.as_ref(), layout.as_ref()) {
                (Some(t), Some((_, content))) if t.no_wrap => Some((
                    (content.origin.x.0 + content.size.width.0) as CGFloat,
                    (content.origin.y.0 + content.size.height.0) as CGFloat,
                )),
                (Some(_), Some((layout, content))) if highlighted => {
                    layout.downcast::<CoreTextLayout>().map(|l| {
                        (
                            content.origin.x.0 as CGFloat + l.hanging_reach(),
                            (content.origin.y.0 + content.size.height.0) as CGFloat,
                        )
                    })
                }
                _ => None,
            }
        };
        let size = self.bounds().size;
        // Underlines and descenders can reach under a box sized to its text:
        // drawn there too, as a browser draws text and decorations outside
        // the box (`overflow-hidden` still clips them). The view's own
        // picture keeps the text, and the layer has only what is under it: a
        // layer's picture has 4 bytes a pixel, where the view's of a text in
        // one gray has 1.
        let scale = self.contentScaleFactor();
        // Where the ink ends decides whether there is a layer; where it is
        // rounded to is how far down the layer goes.
        let (ink, under) = {
            let layout = self.ivars().layout.borrow();
            layout
                .as_ref()
                .and_then(|(layout, content)| {
                    let layout = layout.downcast::<CoreTextLayout>()?;
                    let top = CGFloat::from(content.origin.y.0);
                    (layout.ink_bottom > 0.0)
                        .then(|| (top + layout.ink_bottom, layout.drawn_bottom(top, scale)))
                })
                .unwrap_or_default()
        };
        let tall = self.passes(ink, size.height);
        let drawn = match reach.filter(|&(w, _)| self.passes(w, size.width)) {
            Some((w, h)) => Some(CGRect::new(
                CGPoint::new(0.0, 0.0),
                CGSize::new(w.ceil(), size.height.max(h.max(under).ceil())),
            )),
            None if tall => Some(CGRect::new(
                CGPoint::new(0.0, size.height),
                CGSize::new(size.width, under - size.height),
            )),
            None => None,
        };
        // What the text draws in without its shadow.
        let plain = drawn.map_or(size, |drawn| {
            CGSize::new(drawn.size.width, drawn.origin.y + drawn.size.height)
        });
        self.ivars().plain.set(plain);
        // A shadow falls past the box on any side: one layer has all of it,
        // and the glyphs that cast it.
        let clipped = self.has_shadow() && self.clips();
        self.ivars().clipped.set(clipped);
        let shadowed = match (&*self.ivars().text.borrow(), &*self.ivars().layout.borrow()) {
            (Some(text), Some((_, content))) if !clipped => {
                let shadowed = shadowed_box(text, *content, None, under, plain);
                (shadowed != CGRect::new(CGPoint::new(0.0, 0.0), plain)).then_some(shadowed)
            }
            _ => None,
        };
        let Some(drawn) = shadowed.or(drawn) else {
            if let Some((layer, _)) = self.ivars().overflow.borrow_mut().take() {
                layer.removeFromSuperlayer();
            }
            return;
        };
        let mut overflow = self.ivars().overflow.borrow_mut();
        let (layer, _) = overflow.get_or_insert_with(|| {
            // SAFETY: a view is made and used on the main thread alone. Not
            // `self.mtm()`, which checks that in debug builds: a unit test
            // has a view of its own on another thread.
            let mtm = unsafe { MainThreadMarker::new_unchecked() };
            let drawer = OverflowDrawer::new(self, mtm);
            let layer = CALayer::new();
            layer.setAnchorPoint(CGPoint::new(0.0, 0.0));
            layer.setContentsScale(scale);
            layer.setBounds(drawn);
            layer.setPosition(drawn.origin);
            layer.setNeedsDisplay();
            // Where the view's own picture is: under its other sublayers.
            self.layer().insertSublayer_atIndex(&layer, 0);
            // Last: Core Animation asks it for an action at every change, and
            // a new layer has nothing to animate.
            layer.setDelegate(Some(ProtocolObject::from_ref(&*drawer)));
            (layer, drawer)
        });
        if layer.contentsScale() != scale {
            layer.setContentsScale(scale);
        }
        // Its bounds are the part of the view it shows, so that what draws the
        // view's text draws it in place.
        if layer.bounds() != drawn {
            layer.setBounds(drawn);
            layer.setPosition(drawn.origin);
            layer.setNeedsDisplay();
        }
    }

    fn has_shadow(&self) -> bool {
        let text = self.ivars().text.borrow();
        text.as_ref().is_some_and(|t| t.shadow.is_some())
    }

    /// Whether its layer clips what passes the box (`decor.rs`): to its
    /// bounds, or to a shape of corners that differ.
    fn clips(&self) -> bool {
        let layer = self.layer();
        layer.masksToBounds() || layer.mask().is_some()
    }

    /// Its decoration was applied, which may have started or stopped clipping
    /// it: its text's shadow is cut at the box, or shows past it.
    pub(crate) fn decorated(&self) {
        if self.has_shadow() && self.clips() != self.ivars().clipped.get() {
            self.sync_overflow();
            self.setNeedsDisplay();
        }
    }

    /// Whether the overflow layer draws the whole text, not only what is
    /// under the box: the view's own picture stays empty then.
    fn overflow_draws_all(&self) -> bool {
        let overflow = self.ivars().overflow.borrow();
        overflow
            .as_ref()
            .is_some_and(|(layer, _)| layer.bounds().origin.y <= 0.0)
    }

    /// Whether text that ends at `end` needs a pixel past a box of `size`.
    /// The core rounds a box up to whole pixels, not to whole points.
    fn passes(&self, end: CGFloat, size: CGFloat) -> bool {
        end > size && passes_pixels(end, size, self.contentScaleFactor())
    }

    fn selectable(&self) -> bool {
        self.ivars()
            .text
            .borrow()
            .as_ref()
            .is_some_and(|t| t.is_selectable())
            && !self.in_selectable_view()
    }

    /// Whether a view above is a selectable view: the area selects this
    /// text with the others, so the text has no selection of its own.
    pub(crate) fn in_selectable_view(&self) -> bool {
        let mut view = self.superview();
        while let Some(v) = view {
            if v.downcast_ref::<NshView>()
                .is_some_and(NshView::is_selectable_view)
            {
                return true;
            }
            view = v.superview();
        }
        false
    }

    /// Turns the text's own selection on or off after it moved into or
    /// out of a selectable view (or one appeared or went above it).
    pub(crate) fn update_own_selection(&self) {
        let Some((selectable, color)) = self
            .ivars()
            .text
            .borrow()
            .as_ref()
            .map(|t| (t.is_selectable(), t.selection_color))
        else {
            return;
        };
        if !selectable && !self.ivars().selection.is_on() {
            return;
        }
        let on = selectable && !self.in_selectable_view();
        if on != self.ivars().selection.is_on() {
            self.set_selectable(on, color, false);
        }
    }

    /// Highlights a UTF-16 range in a color (the text's part of a
    /// selectable view's selection), or nothing.
    pub(crate) fn set_area_highlight(&self, highlight: Option<((usize, usize), nsh_core::Color)>) {
        if self.ivars().area_highlight.replace(highlight) != highlight {
            self.sync_overflow();
            self.setNeedsDisplay();
        }
    }

    /// The text's content.
    pub(crate) fn attributed(&self) -> Option<Arc<AttributedText>> {
        self.ivars().text.borrow().clone()
    }

    /// Whether the text has pressable spans.
    pub(crate) fn has_links(&self) -> bool {
        self.ivars()
            .text
            .borrow()
            .as_ref()
            .is_some_and(|t| !t.links.is_empty())
    }

    /// Whether a pressable span listens to long presses.
    pub(crate) fn links_long_press(&self) -> bool {
        self.ivars().text.borrow().as_ref().is_some_and(|t| {
            t.links
                .iter()
                .any(|l| l.events.contains(nsh_core::EventKind::LongPress))
        })
    }

    /// The pressable span under `point` (view coordinates).
    pub(crate) fn link_at(&self, point: CGPoint) -> Option<TextLink> {
        let text = self.ivars().text.borrow();
        let text = text.as_ref().filter(|t| !t.links.is_empty())?;
        let layout = self.ivars().layout.borrow();
        let (layout, content) = layout.as_ref()?;
        let layout = layout.downcast::<CoreTextLayout>()?;
        let index = layout.char_at(CGPoint::new(
            point.x - content.origin.x.0 as CGFloat,
            point.y - content.origin.y.0 as CGFloat,
        ))?;
        text.link_at(u32::try_from(index).ok()?).copied()
    }

    /// The link with a menu (`EventKind::Menu`) under `point` (view
    /// coordinates), where it goes (`AttributedText::link_hrefs`), and the
    /// text it is of.
    pub(crate) fn menu_link_at(
        &self,
        point: CGPoint,
    ) -> Option<(TextLink, Arc<str>, Arc<AttributedText>)> {
        let text = self.ivars().text.borrow().clone()?;
        if text.link_hrefs.is_empty() {
            return None;
        }
        let layout = self.ivars().layout.borrow();
        let (layout, content) = layout.as_ref()?;
        let layout = layout.downcast::<CoreTextLayout>()?;
        let index = layout.char_at(CGPoint::new(
            point.x - content.origin.x.0 as CGFloat,
            point.y - content.origin.y.0 as CGFloat,
        ))?;
        let index = u32::try_from(index).ok()?;
        let (link, href) = text
            .link_hrefs
            .iter()
            .filter_map(|h| Some((*text.links.get(h.link as usize)?, h.href.clone())))
            .filter(|(l, _)| index >= l.start && index < l.end)
            .min_by_key(|(l, _)| l.end - l.start)
            .filter(|(l, _)| l.events.contains(nsh_core::EventKind::Menu))?;
        Some((link, href, text))
    }

    fn has_text(&self) -> bool {
        self.ivars()
            .text
            .borrow()
            .as_ref()
            .is_some_and(|t| !t.text.is_empty())
    }

    /// Whether some of the text is not hidden: what a screen reader reads.
    fn has_visible_text(&self) -> bool {
        self.ivars()
            .text
            .borrow()
            .as_ref()
            .is_some_and(|t| !t.visible_text().is_empty())
    }

    pub(crate) fn hidden_from_accessibility(&self) -> bool {
        // SAFETY: a plain getter.
        unsafe { msg_send![self, accessibilityElementsHidden] }
    }
}

impl TextView {
    /// Paints its text in `cx` (y down, in its own points): span
    /// backgrounds, a selectable view's highlight and the lines.
    fn paint(&self, cx: &CGContext) {
        let layout = self.ivars().layout.borrow();
        let Some((layout, content)) = layout.as_ref() else {
            return;
        };
        let Some(text) = layout.downcast::<CoreTextLayout>() else {
            return;
        };
        let c = Some(cx);
        CGContext::save_g_state(c);
        let shadow = self.ivars().text.borrow().as_ref().and_then(|t| t.shadow);
        let clip = shadow
            .filter(|_| self.ivars().overflow.borrow().is_some())
            .and_then(|_| {
                glyph_clip(
                    *content,
                    &text.lines,
                    |l| (&l.line, l.origin),
                    self.ivars().plain.get(),
                )
            });
        if let Some(clip) = clip {
            CGContext::save_g_state(c);
            CGContext::clip_to_rect(c, clip);
        }
        if let Some(t) = self
            .ivars()
            .text
            .borrow()
            .as_ref()
            .filter(|t| t.has_backgrounds())
        {
            crate::text::draw_backgrounds(cx, t, text, *content);
        }
        if let Some((background, gradients)) = &*self.ivars().clipped_background.borrow()
            && let Some(attributed) = &*self.ivars().text.borrow()
        {
            paint_clipped_background(
                cx,
                attributed,
                text,
                *content,
                *background,
                gradients,
                self.bounds().size,
            );
        }
        if let Some(((a, b), color)) = self.ivars().area_highlight.get() {
            CGContext::set_fill_color_with_color(c, crate::decor::cg_color(color).as_deref());
            for (rect, ..) in self.range_rects(a, b) {
                CGContext::fill_rect(c, rect);
            }
        }
        if clip.is_some() {
            CGContext::restore_g_state(c);
        }
        // CoreText draws in a y-up space with the origin at the bottom of
        // the box.
        CGContext::set_text_matrix(
            c,
            CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                tx: 0.0,
                ty: 0.0,
            },
        );
        CGContext::translate_ctm(
            c,
            content.origin.x.0 as CGFloat,
            (content.origin.y.0 + content.size.height.0) as CGFloat,
        );
        CGContext::scale_ctm(c, 1.0, -1.0);
        if let Some(shadow) = shadow {
            let (r, g, b, a) = shadow.color.to_f64();
            let color = UIColor::colorWithRed_green_blue_alpha(r, g, b, a);
            // UIKit's drawing contexts and a layer's take shadows in the
            // view's own space (points, y down), whatever the transform.
            CGContext::set_shadow_with_color(
                c,
                CGSize::new(shadow.offset_x.0 as CGFloat, shadow.offset_y.0 as CGFloat),
                shadow.radius.0 as CGFloat,
                // SAFETY: a plain getter.
                Some(&*unsafe { color.CGColor() }),
            );
        }
        // An animated color, or a transition of the text's color: the
        // text (decorations too) drawn as is into a layer, then painted
        // over in the color where it drew, so its antialiasing stays;
        // the layer casts the shadow. So does one around clipped glyphs,
        // which the clip inside it leaves whole.
        let color = self
            .ivars()
            .color
            .get()
            .or_else(|| Some(self.ivars().transition.borrow().value()?.0));
        let layered = color.is_some() || clip.is_some();
        if layered {
            // SAFETY: no auxiliary info.
            unsafe { CGContext::begin_transparency_layer(c, None) };
        }
        if let Some(clip) = clip {
            CGContext::save_g_state(c);
            CGContext::clip_to_rect(c, in_text_space(clip, *content));
        }
        let attributed = self.ivars().text.borrow();
        let hidden = attributed.as_ref().filter(|t| t.has_hidden());
        for line in &text.lines {
            // Nothing of a hidden run is drawn.
            let clipped = hidden.is_some_and(|t| clip_hidden(cx, line, t));
            CGContext::set_text_position(c, line.origin.x, line.origin.y);
            // SAFETY: a valid line and context.
            unsafe { line.line.draw(cx) };
            if text.strikethrough {
                draw_decorations(cx, line);
            }
            if clipped {
                CGContext::restore_g_state(c);
            }
        }
        if let Some(color) = color {
            CGContext::set_blend_mode(c, objc2_core_graphics::CGBlendMode::SourceIn);
            CGContext::set_fill_color_with_color(
                c,
                crate::decor::cg_color(nsh_core::Color(color)).as_deref(),
            );
            // Wherever the text drew (glyphs may reach past the box);
            // the clip bounds the rest.
            CGContext::fill_rect(c, CGContext::clip_bounding_box(c));
        }
        if clip.is_some() {
            CGContext::restore_g_state(c);
        }
        if layered {
            CGContext::end_transparency_layer(c);
        }
        CGContext::restore_g_state(c);
    }
}

/// Whether text ending at `end` reaches a pixel that a box of `size` does
/// not have, at `scale` pixels a point. Both come from `f32` layout, so a
/// hundredth of a pixel is none.
fn passes_pixels(end: CGFloat, size: CGFloat, scale: CGFloat) -> bool {
    (end * scale - 0.01).ceil() > (size * scale).round()
}

/// `backgroundClip: "text"`: paints the view's background (a box of
/// `size`) inside the glyphs of `text`, laid out in `content`, under them.
fn paint_clipped_background(
    cx: &CGContext,
    attributed: &AttributedText,
    text: &CoreTextLayout,
    content: Bounds<Points>,
    background: nsh_core::Color,
    gradients: &[nsh_core::Gradient],
    size: CGSize,
) {
    use nsh_platform_apple::background_clip;
    let space = background_clip::text_to_view(CGRect::new(
        CGPoint::new(content.origin.x.0 as CGFloat, content.origin.y.0 as CGFloat),
        CGSize::new(
            content.size.width.0 as CGFloat,
            content.size.height.0 as CGFloat,
        ),
    ));
    let glyphs = objc2_core_graphics::CGMutablePath::new();
    for line in &text.lines {
        background_clip::add_line_glyphs(&glyphs, attributed, &line.line, line.origin, space);
    }
    background_clip::paint(cx, &glyphs, background, gradients, size);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The box is the text's width rounded up to whole pixels: at 3 pixels a
    /// point, "le]" in its own box of 16 2/3 points overflows nothing.
    #[test]
    fn a_text_in_the_box_of_its_own_pixels_does_not_overflow() {
        for (width, scale) in [
            (16.4f32, 3.0f32),
            (53.41, 3.0),
            (30.1, 3.0),
            (20.3, 2.0),
            (33.0, 1.0),
        ] {
            let size = (width * scale).ceil() / scale;
            for end in [width, size] {
                assert!(
                    !passes_pixels(end as CGFloat, size as CGFloat, scale as CGFloat),
                    "{end} in {size} at {scale}"
                );
            }
        }
        assert!(passes_pixels(17.0, 50.0 / 3.0, 3.0), "one pixel more");
        assert!(passes_pixels(117.0, 60.0, 3.0));
    }

    /// Core Animation asks the overflow layer's delegate for the animation
    /// of each change, and `NSNull` is none; `nil` would leave it the default.
    #[test]
    fn the_overflow_layer_changes_at_once() {
        // SAFETY: the view and layer are made, used and dropped on this
        // thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view = TextView::new(mtm);
        let drawer = OverflowDrawer::new(&view, mtm);
        let layer = CALayer::new();
        for key in ["bounds", "contents", "position"] {
            let name = NSString::from_str(key);
            // SAFETY: the method's real signature. Asked directly: off the
            // main thread a layer has no action, whatever its delegate says.
            let action: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*drawer, actionForLayer: &*layer, forKey: &*name] };
            let action = action.expect("not the default animation");
            assert_eq!(action.class().name(), c"NSNull", "{key}");
        }
    }

    /// An underline that ends past the box's last whole point, but in its last
    /// pixel, has no layer: the box here is 73 pixels, 24 1/3 points.
    #[test]
    fn an_underline_in_the_last_pixel_of_the_box_has_no_layer() {
        use nsh_core::{ResolvedTextStyle, TextEngine as _};
        use nsh_platform_apple::core_text::DeviceScale;
        const SCALE: CGFloat = 3.0;
        const HEIGHT: CGFloat = 73.0 / SCALE;
        let engine = crate::text::CoreTextEngine::on_screen(DeviceScale::new(SCALE));
        let (text, layout, size) = (0..80)
            .find_map(|step| {
                let mut text = AttributedText::default();
                let style = ResolvedTextStyle {
                    line_height: Points(24.3),
                    ..ResolvedTextStyle::default()
                };
                text.push("Home", style);
                text.spans[0].style.decoration.underline = true;
                text.spans[0].style.underline_offset = Some(Points(step as f32 * 0.1));
                let prepared = engine.prepare(&text);
                let mut size = engine.measure(&prepared, None);
                size.height = Points(HEIGHT as f32);
                let layout = engine.layout(&prepared, size);
                let ink = layout.downcast::<CoreTextLayout>()?.ink_bottom;
                (ink > 24.0 && ink < HEIGHT).then_some((text, layout, size))
            })
            .expect("an underline that ends there");
        // SAFETY: the view is made, used and dropped on this thread alone, in
        // no window.
        let view = TextView::new(unsafe { MainThreadMarker::new_unchecked() });
        view.setContentScaleFactor(SCALE);
        let bounds = CGSize::new(size.width.0 as CGFloat, size.height.0 as CGFloat);
        view.setBounds(CGRect::new(CGPoint::ZERO, bounds));
        let content = Bounds {
            size,
            ..Bounds::default()
        };
        view.set_layout(Arc::new(text), layout, content);
        assert!(view.ivars().overflow.borrow().is_none());
    }

    /// Descenders under a tight `lineHeight` draw in a layer that has only
    /// them, and with a shadow in the one that has the whole text, which
    /// clips the glyphs no higher.
    #[test]
    fn descenders_and_a_shadow_share_a_layer() {
        use nsh_core::{ResolvedTextStyle, TextEngine as _};
        let engine = crate::text::CoreTextEngine::default();
        // Whether the layer draws all of the text, and how low it reaches
        // without the shadow.
        let drawn = |shadow: Option<nsh_core::TextShadow>| {
            let mut text = AttributedText {
                shadow,
                ..AttributedText::default()
            };
            let style = ResolvedTextStyle {
                font_size: Points(20.0),
                line_height: Points(14.0),
                ..ResolvedTextStyle::default()
            };
            text.push("gyp", style);
            let text = Arc::new(text);
            let prepared = engine.prepare(&text);
            let size = engine.measure(&prepared, None);
            let layout = engine.layout(&prepared, size);
            // SAFETY: the view is made, used and dropped on this thread alone,
            // in no window.
            let view = TextView::new(unsafe { MainThreadMarker::new_unchecked() });
            let bounds = CGSize::new(size.width.0 as CGFloat, size.height.0 as CGFloat);
            view.setBounds(CGRect::new(CGPoint::ZERO, bounds));
            let content = Bounds {
                size,
                ..Bounds::default()
            };
            view.set_layout(text, layout, content);
            assert!(view.ivars().overflow.borrow().is_some());
            let plain = view.ivars().plain.get();
            assert!(plain.height > bounds.height);
            (view.overflow_draws_all(), plain)
        };
        let (all, below) = drawn(None);
        assert!(!all);
        let (all, plain) = drawn(Some(nsh_core::TextShadow {
            color: nsh_core::Color(0x0000_00ff),
            offset_x: Points(0.0),
            offset_y: Points(4.0),
            radius: Points(2.0),
        }));
        assert!(all);
        assert_eq!(plain, below);
    }

    /// A text's shadow shows past a view as large as the text, as in a
    /// larger one, unless the view clips.
    #[test]
    fn a_shadow_shows_past_its_view() {
        use nsh_core::{Points as P, TextEngine as _};
        use nsh_platform_apple::canvas_image::bitmap_context;
        use objc2_core_graphics::CGBitmapContextGetData;

        const SIDE: usize = 160;
        const AT: f32 = 60.0;
        // SAFETY: the views are made, used and dropped on this thread alone,
        // in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = crate::text::CoreTextEngine::default();
        // The pixels of a text in a view at `origin` and of `size` (the
        // text's own without one), its box at `at` in it.
        let shown = |shadow: (f32, f32, f32), roomy: bool, clips: bool| {
            let mut text = AttributedText {
                shadow: Some(nsh_core::TextShadow {
                    color: nsh_core::Color(0x0000_ffff),
                    offset_x: P(shadow.0),
                    offset_y: P(shadow.1),
                    radius: P(shadow.2),
                }),
                ..AttributedText::default()
            };
            text.push(
                "MgM",
                nsh_core::ResolvedTextStyle {
                    font_size: P(15.0),
                    line_height: P(21.0),
                    color: nsh_core::Color(0xff00_00ff),
                    ..nsh_core::ResolvedTextStyle::default()
                },
            );
            let text = Arc::new(text);
            let prepared = engine.prepare(&text);
            let size = engine.measure(&prepared, None);
            let size = nsh_core::Size::new(P(size.width.0.ceil()), P(size.height.0.ceil()));
            let layout = engine.layout(&prepared, size);
            let (origin, view_size, at) = if roomy {
                (0.0, (SIDE as f32, SIDE as f32), AT)
            } else {
                (AT, (size.width.0, size.height.0), 0.0)
            };
            let view = TextView::new(mtm);
            view.setFrame(CGRect::new(
                CGPoint::new(origin as CGFloat, origin as CGFloat),
                CGSize::new(view_size.0 as CGFloat, view_size.1 as CGFloat),
            ));
            view.layer().setMasksToBounds(clips);
            let content = Bounds::new(nsh_core::Point::new(P(at), P(at)), size);
            view.set_layout(text, layout, content);
            let host = CALayer::new();
            host.setFrame(CGRect::new(
                CGPoint::ZERO,
                CGSize::new(SIDE as CGFloat, SIDE as CGFloat),
            ));
            host.addSublayer(&view.layer());
            view.layer().displayIfNeeded();
            if let Some((layer, _)) = &*view.ivars().overflow.borrow() {
                layer.setNeedsDisplay();
                layer.displayIfNeeded();
            }
            let cx = bitmap_context(SIDE, SIDE).unwrap();
            host.renderInContext(&cx);
            // SAFETY: the live bitmap has `SIDE` tightly packed rows of BGRA.
            let pixels = unsafe {
                std::slice::from_raw_parts(
                    CGBitmapContextGetData(Some(&cx)).cast::<u8>(),
                    SIDE * SIDE * 4,
                )
            };
            (pixels.to_vec(), size)
        };
        for shadow in [(0.0, 4.0, 8.0), (-20.0, -24.0, 0.0), (18.0, 26.0, 3.0)] {
            let (whole, size) = shown(shadow, true, false);
            let (tight, _) = shown(shadow, false, false);
            let far = tight
                .iter()
                .zip(&whole)
                .filter(|(a, b)| a.abs_diff(**b) > 2);
            assert_eq!(far.count(), 0, "{shadow:?}");
            let (clipped, _) = shown(shadow, false, true);
            let inside = |i: usize| {
                let (x, y) = ((i % SIDE) as f32, (SIDE - 1 - i / SIDE) as f32);
                (AT..AT + size.width.0).contains(&x) && (AT..AT + size.height.0).contains(&y)
            };
            let px = clipped.as_chunks::<4>().0;
            let outside = (0..px.len()).filter(|&i| !inside(i) && px[i][3] > 0);
            assert_eq!(outside.count(), 0, "{shadow:?} clipped");
        }
    }

    /// `textShadow` falls under the glyphs by its offset, drawn by the view
    /// and by the layer of a line past its box.
    #[test]
    fn a_shadow_falls_below_its_text() {
        use nsh_core::{Points as P, TextEngine as _};
        use nsh_platform_apple::canvas_image::bitmap_context;
        use objc2_core_graphics::CGBitmapContextGetData;

        const SIDE: usize = 100;
        let engine = crate::text::CoreTextEngine::default();
        for overflows in [false, true] {
            // Red glyphs in the middle of the view, a blue shadow 24 points
            // under them.
            let mut text = AttributedText {
                shadow: Some(nsh_core::TextShadow {
                    color: nsh_core::Color(0x0000_ffff),
                    offset_x: P(0.0),
                    offset_y: P(24.0),
                    radius: P(0.0),
                }),
                ..AttributedText::default()
            };
            text.push(
                "MMM",
                nsh_core::ResolvedTextStyle {
                    font_size: P(20.0),
                    line_height: P(28.0),
                    color: nsh_core::Color(0xff00_00ff),
                    ..nsh_core::ResolvedTextStyle::default()
                },
            );
            let text = Arc::new(text);
            let prepared = engine.prepare(&text);
            let size = engine.measure(&prepared, None);
            let layout = engine.layout(&prepared, size);
            // SAFETY: the view is made, used and dropped on this thread
            // alone, in no window.
            let mtm = unsafe { MainThreadMarker::new_unchecked() };
            let view = TextView::new(mtm);
            let frame = CGRect::new(CGPoint::ZERO, CGSize::new(SIDE as CGFloat, SIDE as CGFloat));
            view.setFrame(frame);
            // Room for it on the left, or the view makes that layer itself.
            let content = Bounds::new(nsh_core::Point::new(P(10.0), P(30.0)), size);
            view.set_layout(text, layout, content);
            // The view's own layer, or one as `sync_overflow` makes (which
            // asks for the main thread).
            let drawer = OverflowDrawer::new(&view, mtm);
            let layer = if overflows {
                let layer = CALayer::new();
                layer.setFrame(frame);
                layer.setDelegate(Some(ProtocolObject::from_ref(&*drawer)));
                layer.setNeedsDisplay();
                layer
            } else {
                view.layer()
            };
            layer.setContentsScale(2.0);
            // Into its backing store, as on screen.
            layer.displayIfNeeded();

            let cx = bitmap_context(SIDE, SIDE).unwrap();
            layer.renderInContext(&cx);
            // SAFETY: the live bitmap has `SIDE` tightly packed rows of BGRA.
            let pixels = unsafe {
                std::slice::from_raw_parts(
                    CGBitmapContextGetData(Some(&cx)).cast::<u8>(),
                    SIDE * SIDE * 4,
                )
            };
            // The mean y of a color (the bitmap's first row is the view's
            // bottom).
            let mean = |channel: usize| {
                let (mut sum, mut n) = (0.0, 0.0);
                for (i, px) in pixels.as_chunks::<4>().0.iter().enumerate() {
                    if px[channel] > 128 {
                        sum += (SIDE - 1 - i / SIDE) as f64;
                        n += 1.0;
                    }
                }
                assert!(n > 0.0, "nothing of channel {channel}");
                sum / n
            };
            let (glyphs, shadow) = (mean(2), mean(0));
            assert!((30.0..58.0).contains(&glyphs), "{glyphs}");
            assert!(
                (shadow - glyphs - 24.0).abs() < 1.0,
                "overflows {overflows}: glyphs at {glyphs}, shadow at {shadow}"
            );
        }
    }
}
