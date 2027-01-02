//! Text inputs: a `UITextField` (one line) or `UITextView` (`multiline`)
//! inside a container view that carries the decoration (background,
//! border, corners, shadow) like any other view. A field fills the
//! container and insets its text by the padding; a text view sits at the
//! content box, so its scrolled text is clipped there, and takes touches
//! on the padding too.

use std::{
    cell::{Cell, RefCell},
    ffi::CStr,
};

use nsh_core::{
    AutoCapitalize, AutoFill, Bounds, Color, EditAction, EventKind, EventPayload, InputConfig,
    KeyboardAppearance, KeyboardType, NodeId, PayloadValue, Points, ResolvedTextStyle,
    ReturnKeyType, SubmitBehavior, TextAlign,
    element::PropEnum,
    geometry::{point, px, size},
    platform::Os,
    text_edit::{clip_chars, next_cluster},
};
use nsh_engine::EngineControl;
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Allocated, Retained, Weak},
    runtime::{AnyClass, AnyObject, Bool, ProtocolObject, Sel},
    sel,
};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSComparisonResult, NSDictionary,
    NSMutableAttributedString, NSMutableDictionary, NSNumber, NSObject, NSRange, NSSet, NSString,
};
use objc2_ui_kit::{
    NSFontAttributeName, NSForegroundColorAttributeName, NSKernAttributeName,
    NSMutableParagraphStyle, NSObjectUIAccessibility, NSParagraphStyle,
    NSParagraphStyleAttributeName, NSTextAlignment, UIAccessibilityIdentification, UIColor,
    UIControl, UIControlEvents, UIEdgeInsets, UIEvent, UIFont, UIGestureRecognizer,
    UIGestureRecognizerState, UIKeyCommand, UIKeyboardAppearance, UIKeyboardType, UILabel, UIPress,
    UIPressesEvent, UIResponder, UIReturnKeyType, UITextAutocapitalizationType,
    UITextAutocorrectionType, UITextField, UITextInlinePredictionType, UITextInput, UITextRange,
    UITextSelectionRect, UITextSmartDashesType, UITextSmartInsertDeleteType, UITextSmartQuotesType,
    UITextSpellCheckingType, UITextView, UITouch, UIView, UIViewAutoresizing, UIWindow,
};

use crate::{target::EventTarget, text};

/// The bits of an input's count that count edits; the rest number the value it
/// took last (`EventPayload::Text`).
const EDITS: u32 = 0xff_ffff;

/// The text a value of the app's takes the place of ([`Input::apply_value`]),
/// with what is typed meanwhile. The keyboard keeps the keys that come faster
/// than it handles them, and UIKit has it finish them as a text is set: a
/// field puts them in the old text, a text view in the new one, where the old
/// caret was. Neither shows what the user meant, so the edits are made here.
struct UnderValue {
    text: String,
    /// Its selection (UTF-16); `None`: the view's own.
    selected: Option<(usize, usize)>,
    /// Of the input's last edit.
    count: u32,
    /// The view has still to make the edit, which is reported then.
    pending: bool,
    /// The input has to show the text again.
    typed: bool,
}

impl UnderValue {
    /// Makes the edit the keyboard makes in a view that has `view` selected:
    /// `units` in place of `range`. Returns the range in this text, as far
    /// from its selection, and of whole characters.
    fn edit(&mut self, range: NSRange, units: Vec<u16>, view: (usize, usize)) -> NSRange {
        let mut text: Vec<u16> = self.text.encode_utf16().collect();
        let selected = self.selected.unwrap_or(view);
        let at = |unit: usize| (unit + selected.1).saturating_sub(view.1).min(text.len());
        let (mut start, mut end) = (at(range.location), at(range.location + range.length));
        if range.length == 0 && range.location == view.1 {
            // Typed over the selection, which the view has no more.
            start = selected.0.min(end);
        }
        let low = |unit: usize| matches!(text.get(unit), Some(0xdc00..=0xdfff));
        start -= usize::from(start > 0 && low(start));
        if range.length > 0 {
            end += usize::from(low(end));
        }
        let caret = start + units.len();
        self.selected = Some((caret, caret));
        text.splice(start..end, units);
        self.text = String::from_utf16_lossy(&text);
        self.pending = true;
        NSRange::new(start, end - start)
    }

    /// The text and its caret, when the input has to show it again.
    fn take_typed(&mut self) -> Option<(String, u32)> {
        let typed = std::mem::take(&mut self.typed);
        typed.then(|| {
            (
                self.text.clone(),
                self.selected.map_or(0, |(_, end)| end as u32),
            )
        })
    }
}

/// Limits shared by both input classes, read synchronously by delegate
/// callbacks (which cannot wait for the mounter).
pub(crate) struct InputIvars {
    /// The input's padding and border around the content box: a field
    /// insets its text by them; a text area, at the content box, takes
    /// touches on them too.
    insets: Cell<UIEdgeInsets>,
    /// Maximum length in UTF-16 units.
    max_length: Cell<Option<u32>>,
    /// No caret is drawn (`caret={false}`).
    caret_hidden: Cell<bool>,
    /// The input is another view's sink ([`is_sink`]).
    sink: Cell<bool>,
    /// What return does (`InputConfig::submit`).
    submit: Cell<SubmitBehavior>,
    /// A line break typed with a modifier (Shift / Option+Return) is being
    /// inserted: it never submits.
    line_break: Cell<bool>,
    /// The caret as last reported (`onCaretMove`), in the input.
    caret: Cell<Bounds<Points>>,
    /// The app listens to pastes (`onPaste`).
    paste_listens: Cell<bool>,
    /// A paste inserts its text (`pasteBehavior`).
    paste_inserts: Cell<bool>,
    /// The largest pasted file read (`pasteMaxSize`; `None`: all).
    paste_max_size: Cell<Option<u64>>,
    /// The app listens to the keyboard's trackpad (`onFloatingCursor`).
    floating_listens: Cell<bool>,
    /// The keyboard's trackpad is being reported ([`floating_cursor`]):
    /// until its end, which UIKit reports to the input that has the focus
    /// then, so stale once this one lost it.
    floating: Cell<bool>,
    /// A bar of the app's follows the text area (its built-in bar, or one
    /// that watches it; `InputConfig::report_scroll`): its scrolling is
    /// reported.
    scroll_reports: Cell<bool>,
    /// The scrolling last reported (offset y, content width and height,
    /// viewport width and height): only changes are reported again.
    scroll_reported: Cell<Option<[CGFloat; 5]>>,
    /// The event target the input reports to, which is also its delegate.
    /// Kept here, not read back from `delegate`: a host may wrap the
    /// delegate (BlocksKit puts an `NSProxy` there that answers
    /// `isKindOfClass:` for the object it wraps), and a downcast of that
    /// proxy would read its memory as the target's.
    target: RefCell<Weak<EventTarget>>,
    /// The edit menu a component that draws its own selection opened on
    /// the input (`Command::OpenEditMenu`): what it offers and what it
    /// points at, in the input. While set, the edit actions are the
    /// component's.
    edit_menu: RefCell<Option<(Vec<EditAction>, CGRect)>>,
    /// `UIEditMenuInteraction` (iOS 16), made on first use.
    edit_interaction: RefCell<Option<Retained<AnyObject>>>,
    /// The whole text is selected when the input takes the focus
    /// (`selectTextOnFocus`).
    select_on_focus: Cell<bool>,
    /// The focus the input has selects its text (`began_editing`): `false`
    /// until it did, `None` without `selectTextOnFocus` and once a press
    /// passed on to the input came after it ([`Input::place_caret`]).
    focus_selected: Cell<Option<bool>>,
    /// `autoFocus` was asked for while the view had no window, where UIKit
    /// answers `false` to `becomeFirstResponder`: taken once it is in one.
    focus_when_shown: Cell<bool>,
    /// A value of the app's is being set.
    under_value: RefCell<Option<UnderValue>>,
    /// The input is `disabled` ([`refuses_focus`]).
    disabled: Cell<bool>,
    /// The core is giving the input the focus ([`take_asked_focus`]).
    focus_asked: Cell<bool>,
    /// The text area's focus as last reported ([`Area::set_focus`]).
    /// UIKit calls the delegate's did-begin / did-end-editing only for an
    /// editable text view, so a read-only one reports its own focus; with
    /// `readOnly` changing while it has the focus, both paths can report
    /// the same change, and only a change is reported.
    focus_reported: Cell<bool>,
    /// `readOnly` is being changed on the focused text area
    /// ([`Input::configure`]): UIKit may resign it and the area takes the
    /// focus back, a change of the area's own that is not reported.
    editable_changing: Cell<bool>,
    /// A change of the text area's width that its text is not laid out
    /// for yet ([`Area::will_resize`]).
    resize: Cell<Option<Resize>>,
    /// How deep the text area's `setFrame:` / `setBounds:` calls are nested:
    /// UIKit's `setFrame:` sets the bounds too.
    resizing: Cell<u32>,
    /// What a sink ([`is_sink`]) stands for to accessibility clients: its
    /// editor's text, selection and selection's rects ([`SinkText`]).
    sink_text: RefCell<Option<SinkText>>,
    /// Whether a touch makes the keyboard's correction in a sink
    /// (`InputConfig::correct_on_press`).
    correct_on_press: Cell<bool>,
    /// What VoiceOver's hint is made of when it is read ([`hint`]): the
    /// description, the hint and `invalid` alone.
    help: RefCell<nsh_core::Accessibility>,
}

/// A change of a text area's width that its text is not laid out for yet,
/// with what its viewport showed ([`Area::will_resize`]).
#[derive(Clone, Copy)]
struct Resize {
    /// What the viewport showed: `None` at the top of the text.
    anchor: Option<ScrollAnchor>,
    /// The text's length and its selection then: an edit or a selection
    /// since moves what the viewport shows (UIKit scrolls to the caret).
    text: (usize, Option<(u32, u32)>),
}

/// A character of a text area's text and where its line was in the
/// viewport, which a change of the area's width keeps
/// ([`Area::will_resize`]).
#[derive(Clone, Copy)]
struct ScrollAnchor {
    /// The character, in UTF-16 units from the start of the text.
    index: isize,
    /// How far below the viewport's top its line was.
    below_top: CGFloat,
    /// The character is at the caret, which stays in the viewport.
    caret: bool,
}

impl Default for InputIvars {
    fn default() -> Self {
        Self {
            insets: Cell::new(UIEdgeInsets {
                top: 0.0,
                left: 0.0,
                bottom: 0.0,
                right: 0.0,
            }),
            max_length: Cell::new(None),
            caret_hidden: Cell::new(false),
            sink: Cell::new(false),
            submit: Cell::new(SubmitBehavior::Newline),
            line_break: Cell::new(false),
            caret: Cell::new(Bounds::default()),
            paste_listens: Cell::new(false),
            paste_inserts: Cell::new(true),
            paste_max_size: Cell::new(None),
            floating_listens: Cell::new(false),
            floating: Cell::new(false),
            scroll_reports: Cell::new(false),
            scroll_reported: Cell::new(None),
            target: RefCell::default(),
            edit_menu: RefCell::new(None),
            edit_interaction: RefCell::new(None),
            select_on_focus: Cell::new(false),
            focus_selected: Cell::new(None),
            focus_when_shown: Cell::new(false),
            under_value: RefCell::new(None),
            disabled: Cell::new(false),
            focus_asked: Cell::new(false),
            focus_reported: Cell::new(false),
            editable_changing: Cell::new(false),
            resize: Cell::new(None),
            resizing: Cell::new(0),
            sink_text: RefCell::new(None),
            correct_on_press: Cell::new(true),
            help: RefCell::default(),
        }
    }
}

define_class!(
    /// A one-line field whose text sits inside the node's padding.
    #[unsafe(super(UITextField, UIControl, UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = InputIvars]
    pub(crate) struct Field;

    impl Field {
        #[unsafe(method(textRectForBounds:))]
        fn text_rect(&self, bounds: CGRect) -> CGRect {
            inset(bounds, self.ivars().insets.get())
        }

        #[unsafe(method(editingRectForBounds:))]
        fn editing_rect(&self, bounds: CGRect) -> CGRect {
            inset(bounds, self.ivars().insets.get())
        }

        #[unsafe(method(placeholderRectForBounds:))]
        fn placeholder_rect(&self, bounds: CGRect) -> CGRect {
            inset(bounds, self.ivars().insets.get())
        }

        #[unsafe(method(caretRectForPosition:))]
        fn caret_rect(&self, position: Option<&objc2::runtime::AnyObject>) -> CGRect {
            if self.ivars().caret_hidden.get() {
                return hidden_caret_rect(self.as_ref(), self.ivars());
            }
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), caretRectForPosition: position] }
        }

        /// Where the caret is, drawn or not (`caret()`).
        #[unsafe(method(nshCaretRectForPosition:))]
        fn shown_caret_rect(&self, position: Option<&objc2::runtime::AnyObject>) -> CGRect {
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), caretRectForPosition: position] }
        }

        /// What is read after the name and the value ([`hint`]).
        #[unsafe(method_id(accessibilityHint))]
        fn accessibility_hint(&self) -> Option<Retained<NSString>> {
            // SAFETY: calling the superclass implementation.
            hint(self.ivars()).or_else(|| unsafe { msg_send![super(self), accessibilityHint] })
        }

        /// A sink's value is its editor's text ([`SinkText`]).
        #[unsafe(method_id(accessibilityValue))]
        fn sink_accessibility_value(&self) -> Option<Retained<NSString>> {
            match &*self.ivars().sink_text.borrow() {
                Some(t) => Some(NSString::from_str(&t.value)),
                // SAFETY: calling the superclass implementation.
                None => unsafe { msg_send![super(self), accessibilityValue] },
            }
        }

        /// UIKit reads the attributed value first.
        #[unsafe(method_id(accessibilityAttributedValue))]
        fn sink_accessibility_attributed_value(&self) -> Option<Retained<NSAttributedString>> {
            match &*self.ivars().sink_text.borrow() {
                Some(t) => Some(NSAttributedString::from_nsstring(&NSString::from_str(&t.value))),
                // SAFETY: calling the superclass implementation.
                None => unsafe { msg_send![super(self), accessibilityAttributedValue] },
            }
        }

        /// A sink is as large as the text box it types into.
        #[unsafe(method(accessibilityFrame))]
        fn sink_accessibility_frame(&self) -> CGRect {
            if let Some(frame) = sink_frame(self.ivars()) {
                return frame;
            }
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), accessibilityFrame] }
        }

        /// Ranged reads (a range's text and bounds) go to the sink's
        /// [`SinkMirror`], never to the sink's own `UITextInput`, which the
        /// keyboard uses.
        #[unsafe(method_id(accessibilityTextInputResponder))]
        fn sink_text_input_responder(&self) -> Option<Retained<AnyObject>> {
            self.ivars()
                .sink_text
                .borrow()
                .as_ref()
                // SAFETY: every object is an `AnyObject`.
                .map(|t| unsafe { Retained::cast_unchecked::<AnyObject>(t.mirror.clone()) })
        }

        /// A sink ([`is_sink`]: an editor's, which holds the text itself)
        /// is often empty: it says it has text, as UIKit repeats a held
        /// Delete only while the input has text.
        #[unsafe(method(hasText))]
        fn has_text(&self) -> Bool {
            if self.ivars().sink.get() {
                return Bool::YES;
            }
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), hasText] }
        }

        /// A sink has no rect for its text ([`sink_text_rect`]).
        #[unsafe(method(firstRectForRange:))]
        fn first_rect(&self, range: &AnyObject) -> CGRect {
            if let Some(rect) = sink_text_rect(self.as_ref(), self.ivars()) {
                return rect;
            }
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), firstRectForRange: range] }
        }

        /// The keyboard's trackpad (the space bar held, two fingers on an
        /// iPad's keyboard) is the app's while it listens
        /// ([`floating_cursor`]): UIKit's floating cursor moves through the
        /// input's own text, and a sink holds only some of the text before
        /// the caret, laid out a point wide.
        #[unsafe(method(beginFloatingCursorAtPoint:))]
        fn begin_floating_cursor(&self, point: CGPoint) {
            if !floating_cursor(self.as_ref(), self.ivars(), "start", Some(point)) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), beginFloatingCursorAtPoint: point] };
            }
        }

        #[unsafe(method(updateFloatingCursorAtPoint:))]
        fn update_floating_cursor(&self, point: CGPoint) {
            if !floating_cursor(self.as_ref(), self.ivars(), "move", Some(point)) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), updateFloatingCursorAtPoint: point] };
            }
        }

        #[unsafe(method(endFloatingCursor))]
        fn end_floating_cursor(&self) {
            if !floating_cursor(self.as_ref(), self.ivars(), "end", None) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), endFloatingCursor] };
            }
        }

        /// While the app has the trackpad, every point is at the caret: the
        /// keyboard also selects the input's text at each point the
        /// trackpad moves to, which would walk the caret through it.
        #[unsafe(method_id(closestPositionToPoint:))]
        fn closest_position(&self, point: CGPoint) -> Option<Retained<AnyObject>> {
            let view: &UIView = self.as_ref();
            if self.ivars().floating.get() && view.isFirstResponder() {
                caret_position(view)
            } else {
                // SAFETY: calling the superclass implementation.
                unsafe { msg_send![super(self), closestPositionToPoint: point] }
            }
        }

        /// A paste (the edit menu, Command+V): reported, and its text
        /// inserted as `pasteBehavior` says, within `maxLength`.
        #[unsafe(method(paste:))]
        fn paste(&self, sender: Option<&AnyObject>) {
            let board = objc2_ui_kit::UIPasteboard::generalPasteboard();
            if pasting_from(self.as_ref(), self.ivars(), &board) {
                if pastes_own_text(self.ivars(), &board) {
                    paste_text(self.as_ref(), self.ivars(), &board);
                } else {
                    // SAFETY: calling the superclass implementation.
                    let _: () = unsafe { msg_send![super(self), paste: sender] };
                }
            }
        }

        /// Paste is offered for images and files too while the app listens;
        /// a component's edit menu offers what it asked for.
        #[unsafe(method(canPerformAction:withSender:))]
        fn can_perform(&self, action: Sel, sender: Option<&AnyObject>) -> Bool {
            if let Some(offers) = edit_menu_offers(self.ivars(), action) {
                return Bool::new(offers);
            }
            if action == sel!(paste:) && can_paste_more(self.as_ref(), self.ivars()) {
                return Bool::YES;
            }
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] }
        }

        #[unsafe(method(cut:))]
        fn cut(&self, sender: Option<&AnyObject>) {
            if !edit_menu_chose(self.as_ref(), self.ivars(), EditAction::Cut) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), cut: sender] };
            }
        }

        #[unsafe(method(copy:))]
        fn copy(&self, sender: Option<&AnyObject>) {
            if !edit_menu_chose(self.as_ref(), self.ivars(), EditAction::Copy) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), copy: sender] };
            }
        }

        #[unsafe(method(selectAll:))]
        fn select_all(&self, sender: Option<&AnyObject>) {
            if !edit_menu_chose(self.as_ref(), self.ivars(), EditAction::SelectAll) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), selectAll: sender] };
            }
        }

        /// `UIEditMenuInteractionDelegate`: the menu keeps clear of what
        /// the component selected.
        #[unsafe(method(editMenuInteraction:targetRectForConfiguration:))]
        fn edit_menu_target_rect(&self, _interaction: &AnyObject, _configuration: &AnyObject) -> CGRect {
            self.ivars()
                .edit_menu
                .borrow()
                .as_ref()
                .map_or(CGRect::ZERO, |(_, rect)| *rect)
        }

        #[unsafe(method(deleteBackward))]
        fn delete_backward(&self) {
            let empty = self.text().is_none_or(|t| t.length() == 0);
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), deleteBackward] };
            // Deleting in an empty field changes nothing, so no delegate
            // call reports it.
            if empty {
                backspace_on_empty(self.as_ref());
            }
        }

        /// A hardware keyboard's keys go to the app's shortcuts first
        /// (`nsh/keymap`): a key a binding takes never reaches the input.
        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if !crate::keymap::input_began(self.as_ref(), presses) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), pressesBegan: presses, withEvent: event] };
            }
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if !crate::keymap::input_ended(self.as_ref(), presses) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), pressesEnded: presses, withEvent: event] };
            }
        }

        #[unsafe(method(pressesCancelled:withEvent:))]
        fn presses_cancelled(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if !crate::keymap::input_ended(self.as_ref(), presses) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), pressesCancelled: presses, withEvent: event] };
            }
        }

        /// A tap on a disabled input moves no focus ([`refuses_focus`]).
        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            // SAFETY: calling the superclass implementation.
            let native: bool = unsafe { msg_send![super(self), canBecomeFirstResponder] };
            native && !refuses_focus(self.as_ref())
        }

        /// UIKit's focus engine passes over a disabled input and one inside
        /// a `disabled` view, as Tab does ([`refuses_focus`],
        /// [`crate::keyboard::in_disabled_subtree`]).
        #[unsafe(method(canBecomeFocused))]
        fn can_become_focused(&self) -> bool {
            // SAFETY: calling the superclass implementation.
            let native: bool = unsafe { msg_send![super(self), canBecomeFocused] };
            native
                && !refuses_focus(self.as_ref())
                && !crate::keyboard::in_disabled_subtree(self.as_ref())
        }

        #[unsafe(method(didMoveToWindow))]
        fn did_move_to_window(&self) {
            // SAFETY: UIView's `didMoveToWindow`, on the main thread.
            let _: () = unsafe { msg_send![super(self), didMoveToWindow] };
            take_owed_focus(self.as_ref());
        }
    }
);

impl Area {
    /// Reports that the area took or lost the focus, unless that is what
    /// was last reported: the delegate's did-begin / did-end-editing, the
    /// area's own responder changes while read-only, and a change of
    /// `readOnly` while it has the focus all go through here.
    pub(crate) fn set_focus(&self, focused: bool) {
        // Taken again once `readOnly` is applied, then reported if it
        // changed after all.
        if self.ivars().editable_changing.get() {
            return;
        }
        if self.ivars().focus_reported.replace(focused) == focused {
            return;
        }
        if let Some(target) = self.ivars().target.borrow().load() {
            target.input_focus_changed(self.as_ref(), focused);
        }
    }

    /// Reports the scrolling through the delegate, the event target, which
    /// holds the engine's control.
    fn scroll_changed(&self) {
        if !self.ivars().scroll_reports.get() {
            return;
        }
        if let Some(target) = self.ivars().target.borrow().load() {
            target.input_scrolled(self.as_ref());
        }
    }

    /// Before the view's frame or bounds change (`width_changes`: their
    /// width). A TextKit 2 text view (UIKit's default, which NSH keeps)
    /// scrolls back to its first line whenever its text container takes a
    /// new width, focused or not: a text area that narrows or widens as an
    /// app lays it out (a button showing beside it, the keyboard's layout
    /// animation, a rotation) would leave the user at the top of a long
    /// text. What the viewport shows is anchored first, and kept once the
    /// container has the new width ([`Area::did_resize`],
    /// [`Area::laid_out`]).
    fn will_resize(&self, width_changes: bool) {
        let ivars = self.ivars();
        // A sink holds only part of an editor's text, which the editor
        // scrolls itself.
        if width_changes
            && !ivars.sink.get()
            && ivars.resize.get().is_none_or(|r| self.moved_since(r))
        {
            ivars.resize.set(Some(self.anchored()));
        }
        ivars.resizing.set(ivars.resizing.get() + 1);
    }

    /// After the view's frame or bounds changed (`width_changed`: their
    /// width). The outermost call keeps what the viewport showed once the
    /// container has the new width: UIKit's `setFrame:` sets the bounds
    /// too, and the text view scrolls back once that inner call returned.
    ///
    /// When the change is part of a UIKit animation, the text view resizes
    /// its container only as a view animation completes, and either kind's
    /// completion scrolls to an offset of the text view's own, with no
    /// layout after it: these calls keep the anchor too while it is held
    /// ([`Area::laid_out`]). A scroll the user makes meanwhile, an edit or
    /// a new selection is what the viewport shows now, and anchored again;
    /// at the old width still while the container waits.
    fn did_resize(&self, width_changed: bool) {
        let ivars = self.ivars();
        if ivars.resizing.get() == 1
            && let Some(resize) = ivars.resize.get()
        {
            if self.text_fits_width() && (width_changed || !self.moved_since(resize)) {
                if let Some(anchor) = resize.anchor {
                    // Still nested: the scroll this makes sets the bounds
                    // again.
                    self.restore_scroll(anchor);
                }
                // A layout lets the anchor go, and none follows an
                // animation's completion on its own.
                self.setNeedsLayout();
            } else if !width_changed {
                ivars.resize.set(Some(self.anchored()));
            }
        }
        ivars.resizing.set(ivars.resizing.get() - 1);
    }

    /// After the view laid out: the anchor is kept once more, and let go
    /// unless an animation of the view's frame, whose completion scrolls
    /// once more, is still to end. A scroll of the user's, an edit or a new
    /// selection meanwhile is what the viewport shows now: the text view's
    /// own (UIKit scrolls to an edit's caret), and anchored again while that
    /// completion is to come.
    fn laid_out(&self) {
        let ivars = self.ivars();
        let Some(resize) = ivars.resize.get() else {
            return;
        };
        if ivars.resizing.get() > 0 || !self.text_fits_width() {
            return;
        }
        let animates = self.animates_frame();
        if self.moved_since(resize) {
            ivars.resize.set(animates.then(|| self.anchored()));
            return;
        }
        if let Some(anchor) = resize.anchor {
            self.restore_scroll(anchor);
        }
        if !animates {
            ivars.resize.set(None);
        }
    }

    /// What the viewport shows now, as a change of width keeps it.
    fn anchored(&self) -> Resize {
        Resize {
            anchor: self.scroll_anchor(),
            text: self.text_state(),
        }
    }

    /// Whether what the viewport shows moved since `resize` anchored it,
    /// other than by UIKit's layout: the user scrolls, or the text or its
    /// selection changed (an edit, which UIKit scrolls to; the app's value
    /// or selection).
    fn moved_since(&self, resize: Resize) -> bool {
        self.isTracking() || self.isDecelerating() || self.text_state() != resize.text
    }

    /// The text's length and the selection.
    fn text_state(&self) -> (usize, Option<(u32, u32)>) {
        (self.textStorage().length(), selection(self.as_ref()))
    }

    /// Whether a UIKit animation moves or resizes the view (its layer's
    /// geometry animations, which it keeps until their completion ran).
    fn animates_frame(&self) -> bool {
        self.layer().animationKeys().is_some_and(|keys| {
            keys.iter().any(|key| {
                let key = key.to_string();
                key.starts_with("bounds") || key.starts_with("position")
            })
        })
    }

    /// Whether the text container has the view's width, as it follows it
    /// (`widthTracksTextView`, which NSH keeps).
    fn text_fits_width(&self) -> bool {
        let inset = self.textContainerInset();
        let width = self.bounds().size.width - inset.left - inset.right;
        (self.textContainer().size().width - width).abs() < 0.5
    }

    /// What the viewport shows: the caret if its middle is in view (a caret
    /// UIKit scrolled to the bottom edge reaches below the text's end), else
    /// the first character of the top line; `None` at the top of the text,
    /// which a change of width keeps on its own.
    fn scroll_anchor(&self) -> Option<ScrollAnchor> {
        if self.text().length() == 0 {
            return None;
        }
        let inset = self.adjustedContentInset();
        let top = self.contentOffset().y + inset.top;
        if top <= 0.5 {
            return None;
        }
        let height = self.bounds().size.height - inset.top - inset.bottom;
        // SAFETY: UITextView adopts UITextInput; `nshCaretRectForPosition:`
        // is the caret's rect even when it is not drawn.
        unsafe {
            let begin: Retained<AnyObject> = msg_send![self, beginningOfDocument];
            let range: Option<Retained<AnyObject>> = msg_send![self, selectedTextRange];
            if let Some(range) = range {
                let end: Retained<AnyObject> = msg_send![&range, end];
                let caret: CGRect = msg_send![self, nshCaretRectForPosition: &*end];
                let middle = caret.origin.y + caret.size.height / 2.0;
                if middle >= top && middle <= top + height {
                    let index: isize =
                        msg_send![self, offsetFromPosition: &*begin, toPosition: &*end];
                    return Some(ScrollAnchor {
                        index,
                        below_top: caret.origin.y - top,
                        caret: true,
                    });
                }
            }
            let point = CGPoint::new(
                self.textContainerInset().left + self.textContainer().lineFragmentPadding(),
                top + 1.0,
            );
            let first: Option<Retained<AnyObject>> = msg_send![self, closestPositionToPoint: point];
            let first = first?;
            let rect: CGRect = msg_send![self, nshCaretRectForPosition: &*first];
            let index: isize = msg_send![self, offsetFromPosition: &*begin, toPosition: &*first];
            Some(ScrollAnchor {
                index,
                below_top: rect.origin.y - top,
                caret: false,
            })
        }
    }

    /// Scrolls `anchor`'s line back to where it was in the viewport, within
    /// what the text can scroll; the caret stays in view.
    ///
    /// After a change of width, TextKit 2 has laid out only the lines at the
    /// top, and the content's height covers only them: a line beyond is
    /// where TextKit 2 estimates it, and moves as the text before it is laid
    /// out, which a scroll does a viewport at a time. The text is laid out
    /// up to the anchor first, so its line stays where it is, and the
    /// viewport's layout sets the content's height from it.
    fn restore_scroll(&self, anchor: ScrollAnchor) {
        self.lay_out_text_to(anchor.index);
        self.lay_out_viewport();
        let Some(offset) = self.anchor_offset(anchor) else {
            return;
        };
        if (offset.y - self.contentOffset().y).abs() < 0.5 {
            return;
        }
        // Not animated by a UIKit animation the resize may be part of.
        let scroll = block2::RcBlock::new(|| self.setContentOffset_animated(offset, false));
        UIView::performWithoutAnimation(&scroll, self.mtm());
    }

    /// The offset that shows `anchor`'s line where it was in the viewport,
    /// within what the text can scroll; `None` once the text is shorter
    /// than the anchor's character.
    fn anchor_offset(&self, anchor: ScrollAnchor) -> Option<CGPoint> {
        // SAFETY: as in `scroll_anchor`.
        let rect: CGRect = unsafe {
            let begin: Retained<AnyObject> = msg_send![self, beginningOfDocument];
            let at: Option<Retained<AnyObject>> =
                msg_send![self, positionFromPosition: &*begin, offset: anchor.index];
            let at = at?;
            msg_send![self, nshCaretRectForPosition: &*at]
        };
        let inset = self.adjustedContentInset();
        let size = self.bounds().size;
        let below_top = match anchor.caret {
            true => {
                let height = size.height - inset.top - inset.bottom;
                anchor
                    .below_top
                    .clamp(0.0, (height - rect.size.height).max(0.0))
            }
            false => anchor.below_top,
        };
        let lowest = -inset.top;
        let highest = (self.contentSize().height + inset.bottom - size.height).max(lowest);
        Some(CGPoint::new(
            self.contentOffset().x,
            (rect.origin.y - below_top - inset.top).clamp(lowest, highest),
        ))
    }

    /// Lays TextKit 2's text out from its start to the character at
    /// `index`. A text view that went back to TextKit 1 lays its text out
    /// whole.
    fn lay_out_text_to(&self, index: isize) {
        // SAFETY: `textLayoutManager` is checked for first (iOS 16), and is
        // `nil` in TextKit 1; its content manager's
        // `locationFromLocation:withOffset:` is `nil` beyond the text, and
        // `NSTextRange`'s initializer `nil` for locations out of order.
        unsafe {
            let known: bool = msg_send![self, respondsToSelector: sel!(textLayoutManager)];
            if !known {
                return;
            }
            let manager: Option<Retained<AnyObject>> = msg_send![self, textLayoutManager];
            let Some(manager) = manager else {
                return;
            };
            let content: Option<Retained<AnyObject>> = msg_send![&manager, textContentManager];
            let Some(content) = content else {
                return;
            };
            let document: Retained<AnyObject> = msg_send![&manager, documentRange];
            let start: Retained<AnyObject> = msg_send![&document, location];
            let at: Option<Retained<AnyObject>> =
                msg_send![&content, locationFromLocation: &*start, withOffset: index];
            let Some(at) = at else {
                return;
            };
            let Some(class) = AnyClass::get(c"NSTextRange") else {
                return;
            };
            let range: Allocated<AnyObject> = msg_send![class, alloc];
            let range: Option<Retained<AnyObject>> =
                msg_send![range, initWithLocation: &*start, endLocation: &*at];
            let Some(range) = range else {
                return;
            };
            let _: () = msg_send![&manager, ensureLayoutForRange: &*range];
        }
    }

    /// Lays the text out in the viewport where it is now, as the text
    /// view's next layout would, which sets the content's height from it:
    /// TextKit 2 (iOS 16), whose `textLayoutManager` is `nil` in a text view
    /// that went back to TextKit 1, which lays its text out whole.
    fn lay_out_viewport(&self) {
        // SAFETY: `textLayoutManager` is checked for first (iOS 16), and is
        // `nil` in TextKit 1; `layoutViewport` calls back the text view,
        // its viewport layout controller's delegate, which places the
        // fragments and sets its content size.
        unsafe {
            let known: bool = msg_send![self, respondsToSelector: sel!(textLayoutManager)];
            if !known {
                return;
            }
            let manager: Option<Retained<AnyObject>> = msg_send![self, textLayoutManager];
            let Some(manager) = manager else {
                return;
            };
            let viewport: Retained<AnyObject> = msg_send![&manager, textViewportLayoutController];
            let _: () = msg_send![&viewport, layoutViewport];
        }
    }

    /// Adds the Tab commands ([`tab_commands`]) and, while return submits,
    /// the line break commands to `inherited`.
    fn with_key_commands(
        &self,
        inherited: Option<Retained<NSArray<AnyObject>>>,
    ) -> Option<Retained<NSArray<AnyObject>>> {
        let mut commands = inherited.map(|a| a.to_vec()).unwrap_or_default();
        // An input method composing may take Tab itself.
        if marked_text(self.as_ref()).is_none() {
            commands.extend(tab_commands());
        }
        if self.ivars().submit.get() != SubmitBehavior::Newline {
            commands.extend(line_break_commands());
        }
        (!commands.is_empty()).then(|| NSArray::from_retained_slice(&commands))
    }
}

/// `UIKeyCommand`s for Tab and Shift+Tab that call `nshTabKeyCommand:`
/// ([`crate::keyboard::area_tab_command`]): the focus moves on, instead of
/// `UITextView` typing a tab character. Option+Tab still types one.
fn tab_commands() -> Vec<Retained<AnyObject>> {
    // No modifier, UIKeyModifierShift.
    const MODIFIERS: [isize; 2] = [0, 1 << 17];
    let class = AnyClass::get(c"UIKeyCommand").expect("UIKeyCommand");
    let input = NSString::from_str("\t");
    MODIFIERS
        .iter()
        .map(|&modifiers| {
            // SAFETY: UIKeyCommand's documented factory and its iOS 15
            // `wantsPriorityOverSystemBehavior` (the deployment target).
            unsafe {
                let command: Retained<AnyObject> = msg_send![
                    class,
                    keyCommandWithInput: &*input,
                    modifierFlags: modifiers,
                    action: sel!(nshTabKeyCommand:)
                ];
                let _: () = msg_send![&command, setWantsPriorityOverSystemBehavior: true];
                command
            }
        })
        .collect()
}

/// `UIKeyCommand`s for Shift+Return and Option+Return that call
/// `nshInsertLineBreak:`, ahead of the text view's own handling of return.
fn line_break_commands() -> Vec<Retained<AnyObject>> {
    // UIKeyModifierShift, UIKeyModifierAlternate.
    const MODIFIERS: [isize; 2] = [1 << 17, 1 << 19];
    let class = AnyClass::get(c"UIKeyCommand").expect("UIKeyCommand");
    let input = NSString::from_str("\r");
    MODIFIERS
        .iter()
        .map(|&modifiers| {
            // SAFETY: UIKeyCommand's documented factory and its iOS 15
            // `wantsPriorityOverSystemBehavior` (the deployment target).
            unsafe {
                let command: Retained<AnyObject> = msg_send![
                    class,
                    keyCommandWithInput: &*input,
                    modifierFlags: modifiers,
                    action: sel!(nshInsertLineBreak:)
                ];
                let _: () = msg_send![&command, setWantsPriorityOverSystemBehavior: true];
                command
            }
        })
        .collect()
}

/// What return does in the text area behind a delegate callback, or
/// `None` when the line break comes from a modifier key (it never submits)
/// or ends an input method's composition.
pub(crate) fn area_submit(view: &UITextView) -> Option<SubmitBehavior> {
    let area = view.downcast_ref::<Area>()?;
    // SAFETY: UITextView adopts UITextInput.
    let marked: Option<Retained<AnyObject>> = unsafe { msg_send![view, markedTextRange] };
    (!area.ivars().line_break.get() && marked.is_none()).then(|| area.ivars().submit.get())
}

define_class!(
    /// A multi-line text area.
    #[unsafe(super(UITextView, UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = InputIvars]
    pub(crate) struct Area;

    impl Area {
        /// A touch on the input's padding, outside the text view at the
        /// content box, edits at the nearest point, as one on the text.
        #[unsafe(method(pointInside:withEvent:))]
        fn point_inside(&self, point: CGPoint, _event: Option<&AnyObject>) -> Bool {
            let pad = self.ivars().insets.get();
            let outset = UIEdgeInsets {
                top: -pad.top,
                left: -pad.left,
                bottom: -pad.bottom,
                right: -pad.right,
            };
            let r = inset(self.bounds(), outset);
            Bool::new(
                point.x >= r.origin.x
                    && point.y >= r.origin.y
                    && point.x < r.origin.x + r.size.width
                    && point.y < r.origin.y + r.size.height,
            )
        }

        #[unsafe(method(caretRectForPosition:))]
        fn caret_rect(&self, position: Option<&objc2::runtime::AnyObject>) -> CGRect {
            if self.ivars().caret_hidden.get() {
                return hidden_caret_rect(self.as_ref(), self.ivars());
            }
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), caretRectForPosition: position] }
        }

        /// Where the caret is, drawn or not (`caret()`).
        #[unsafe(method(nshCaretRectForPosition:))]
        fn shown_caret_rect(&self, position: Option<&objc2::runtime::AnyObject>) -> CGRect {
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), caretRectForPosition: position] }
        }

        /// What is read after the name and the value ([`hint`]).
        #[unsafe(method_id(accessibilityHint))]
        fn accessibility_hint(&self) -> Option<Retained<NSString>> {
            // SAFETY: calling the superclass implementation.
            hint(self.ivars()).or_else(|| unsafe { msg_send![super(self), accessibilityHint] })
        }

        /// A sink's value is its editor's text ([`SinkText`]).
        #[unsafe(method_id(accessibilityValue))]
        fn sink_accessibility_value(&self) -> Option<Retained<NSString>> {
            match &*self.ivars().sink_text.borrow() {
                Some(t) => Some(NSString::from_str(&t.value)),
                // SAFETY: calling the superclass implementation.
                None => unsafe { msg_send![super(self), accessibilityValue] },
            }
        }

        /// UIKit reads the attributed value first.
        #[unsafe(method_id(accessibilityAttributedValue))]
        fn sink_accessibility_attributed_value(&self) -> Option<Retained<NSAttributedString>> {
            match &*self.ivars().sink_text.borrow() {
                Some(t) => Some(NSAttributedString::from_nsstring(&NSString::from_str(&t.value))),
                // SAFETY: calling the superclass implementation.
                None => unsafe { msg_send![super(self), accessibilityAttributedValue] },
            }
        }

        /// A sink is as large as the text box it types into.
        #[unsafe(method(accessibilityFrame))]
        fn sink_accessibility_frame(&self) -> CGRect {
            if let Some(frame) = sink_frame(self.ivars()) {
                return frame;
            }
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), accessibilityFrame] }
        }

        /// Ranged reads (a range's text and bounds) go to the sink's
        /// [`SinkMirror`], never to the sink's own `UITextInput`, which the
        /// keyboard uses.
        #[unsafe(method_id(accessibilityTextInputResponder))]
        fn sink_text_input_responder(&self) -> Option<Retained<AnyObject>> {
            self.ivars()
                .sink_text
                .borrow()
                .as_ref()
                // SAFETY: every object is an `AnyObject`.
                .map(|t| unsafe { Retained::cast_unchecked::<AnyObject>(t.mirror.clone()) })
        }

        /// The selection clients read is the editor's. UIKit's
        /// accessibility reads it here (not through
        /// `accessibilityTextInputResponder`) from the view's own
        /// `selectedRange`, which UIKit's editing uses too and so has to
        /// stay the sink's: this one accessibility method answers instead.
        /// Private, so only answered for a sink with its editor's text;
        /// any other text view never reaches this override's own answer.
        #[unsafe(method(_accessibilitySelectedTextRange))]
        fn sink_accessibility_selected_range(&self) -> NSRange {
            if let Some(t) = &*self.ivars().sink_text.borrow() {
                let (a, b) = t.mirror.ivars().selection.get();
                return NSRange::new(a as usize, (b - a) as usize);
            }
            use objc2::ClassType;
            // UIKit's accessibility adds the method to UITextView when it
            // loads; until then (nothing calls it) the view's selection.
            if UITextView::class()
                .instance_method(sel!(_accessibilitySelectedTextRange))
                .is_none()
            {
                // SAFETY: UITextView's own getter.
                return unsafe { msg_send![self, selectedRange] };
            }
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), _accessibilitySelectedTextRange] }
        }

        /// A sink ([`is_sink`]: an editor's, which holds the text itself)
        /// is often empty: it says it has text, as UIKit repeats a held
        /// Delete only while the input has text.
        #[unsafe(method(hasText))]
        fn has_text(&self) -> Bool {
            if self.ivars().sink.get() {
                return Bool::YES;
            }
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), hasText] }
        }

        /// A sink has no rect for its text ([`sink_text_rect`]).
        #[unsafe(method(firstRectForRange:))]
        fn first_rect(&self, range: &AnyObject) -> CGRect {
            if let Some(rect) = sink_text_rect(self.as_ref(), self.ivars()) {
                return rect;
            }
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), firstRectForRange: range] }
        }

        /// The keyboard's trackpad (the space bar held, two fingers on an
        /// iPad's keyboard) is the app's while it listens
        /// ([`floating_cursor`]): UIKit's floating cursor moves through the
        /// input's own text, and a sink holds only some of the text before
        /// the caret, laid out a point wide.
        #[unsafe(method(beginFloatingCursorAtPoint:))]
        fn begin_floating_cursor(&self, point: CGPoint) {
            if !floating_cursor(self.as_ref(), self.ivars(), "start", Some(point)) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), beginFloatingCursorAtPoint: point] };
            }
        }

        #[unsafe(method(updateFloatingCursorAtPoint:))]
        fn update_floating_cursor(&self, point: CGPoint) {
            if !floating_cursor(self.as_ref(), self.ivars(), "move", Some(point)) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), updateFloatingCursorAtPoint: point] };
            }
        }

        #[unsafe(method(endFloatingCursor))]
        fn end_floating_cursor(&self) {
            if !floating_cursor(self.as_ref(), self.ivars(), "end", None) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), endFloatingCursor] };
            }
        }

        /// While the app has the trackpad, every point is at the caret: the
        /// keyboard also selects the input's text at each point the
        /// trackpad moves to, which would walk the caret through it.
        #[unsafe(method_id(closestPositionToPoint:))]
        fn closest_position(&self, point: CGPoint) -> Option<Retained<AnyObject>> {
            let view: &UIView = self.as_ref();
            if self.ivars().floating.get() && view.isFirstResponder() {
                caret_position(view)
            } else {
                // SAFETY: calling the superclass implementation.
                unsafe { msg_send![super(self), closestPositionToPoint: point] }
            }
        }

        /// A paste (the edit menu, Command+V): reported, and its text
        /// inserted as `pasteBehavior` says, within `maxLength`.
        #[unsafe(method(paste:))]
        fn paste(&self, sender: Option<&AnyObject>) {
            let board = objc2_ui_kit::UIPasteboard::generalPasteboard();
            if pasting_from(self.as_ref(), self.ivars(), &board) {
                if pastes_own_text(self.ivars(), &board) {
                    paste_text(self.as_ref(), self.ivars(), &board);
                } else {
                    // SAFETY: calling the superclass implementation.
                    let _: () = unsafe { msg_send![super(self), paste: sender] };
                }
            }
        }

        /// Paste is offered for images and files too while the app listens;
        /// a component's edit menu offers what it asked for.
        #[unsafe(method(canPerformAction:withSender:))]
        fn can_perform(&self, action: Sel, sender: Option<&AnyObject>) -> Bool {
            if let Some(offers) = edit_menu_offers(self.ivars(), action) {
                return Bool::new(offers);
            }
            if action == sel!(paste:) && can_paste_more(self.as_ref(), self.ivars()) {
                return Bool::YES;
            }
            // SAFETY: calling the superclass implementation.
            unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] }
        }

        #[unsafe(method(cut:))]
        fn cut(&self, sender: Option<&AnyObject>) {
            if !edit_menu_chose(self.as_ref(), self.ivars(), EditAction::Cut) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), cut: sender] };
            }
        }

        #[unsafe(method(copy:))]
        fn copy(&self, sender: Option<&AnyObject>) {
            if !edit_menu_chose(self.as_ref(), self.ivars(), EditAction::Copy) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), copy: sender] };
            }
        }

        #[unsafe(method(selectAll:))]
        fn select_all(&self, sender: Option<&AnyObject>) {
            if !edit_menu_chose(self.as_ref(), self.ivars(), EditAction::SelectAll) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), selectAll: sender] };
            }
        }

        /// `UIEditMenuInteractionDelegate`: the menu keeps clear of what
        /// the component selected.
        #[unsafe(method(editMenuInteraction:targetRectForConfiguration:))]
        fn edit_menu_target_rect(&self, _interaction: &AnyObject, _configuration: &AnyObject) -> CGRect {
            self.ivars()
                .edit_menu
                .borrow()
                .as_ref()
                .map_or(CGRect::ZERO, |(_, rect)| *rect)
        }

        /// The text's size changes after edits and layout without a
        /// scroll: a built-in bar's thumb follows it.
        #[unsafe(method(setContentSize:))]
        fn set_content_size(&self, size: CGSize) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), setContentSize: size] };
            self.scroll_changed();
        }

        /// The viewport's size changes in layout.
        #[unsafe(method(layoutSubviews))]
        fn layout_subviews(&self) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            self.laid_out();
            self.scroll_changed();
        }

        /// A change of width keeps what the viewport shows
        /// ([`Area::will_resize`]); the input's autoresizing sets the frame
        /// as its container resizes.
        #[unsafe(method(setFrame:))]
        fn set_frame(&self, frame: CGRect) {
            let changes = (frame.size.width - self.frame().size.width).abs() > 0.5;
            self.will_resize(changes);
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), setFrame: frame] };
            self.did_resize(changes);
        }

        /// Also called by every scroll: a comparison of widths only, unless
        /// a change of width waits for the text's layout.
        #[unsafe(method(setBounds:))]
        fn set_bounds(&self, bounds: CGRect) {
            let changes = (bounds.size.width - self.bounds().size.width).abs() > 0.5;
            self.will_resize(changes);
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), setBounds: bounds] };
            self.did_resize(changes);
        }

        #[unsafe(method(deleteBackward))]
        fn delete_backward(&self) {
            let empty = self.text().length() == 0;
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), deleteBackward] };
            if empty {
                backspace_on_empty(self.as_ref());
            }
        }

        /// On a hardware keyboard, Tab and Shift+Tab move the focus, and
        /// Shift+Return and Option+Return insert a line break in a text area
        /// whose return submits, as in chat apps on desktops.
        #[unsafe(method_id(keyCommands))]
        fn key_commands(&self) -> Option<Retained<NSArray<AnyObject>>> {
            // SAFETY: calling the superclass implementation.
            let inherited: Option<Retained<NSArray<AnyObject>>> =
                unsafe { msg_send![super(self), keyCommands] };
            self.with_key_commands(inherited)
        }

        #[unsafe(method(nshTabKeyCommand:))]
        fn tab_key_command(&self, command: &UIKeyCommand) {
            crate::keyboard::area_tab_command(self.as_ref(), command);
        }

        #[unsafe(method(nshInsertLineBreak:))]
        fn insert_line_break(&self, _sender: Option<&AnyObject>) {
            self.ivars().line_break.set(true);
            // SAFETY: UITextView adopts UIKeyInput.
            let _: () = unsafe { msg_send![self, insertText: &*NSString::from_str("\n")] };
            self.ivars().line_break.set(false);
        }

        /// A hardware keyboard's keys go to the app's shortcuts first
        /// (`nsh/keymap`): a key a binding takes never reaches the input.
        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if !crate::keymap::input_began(self.as_ref(), presses) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), pressesBegan: presses, withEvent: event] };
            }
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if !crate::keymap::input_ended(self.as_ref(), presses) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), pressesEnded: presses, withEvent: event] };
            }
        }

        #[unsafe(method(pressesCancelled:withEvent:))]
        fn presses_cancelled(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if !crate::keymap::input_ended(self.as_ref(), presses) {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), pressesCancelled: presses, withEvent: event] };
            }
        }

        /// A tap on a disabled input moves no focus ([`refuses_focus`]).
        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            // SAFETY: calling the superclass implementation.
            let native: bool = unsafe { msg_send![super(self), canBecomeFirstResponder] };
            native && !refuses_focus(self.as_ref())
        }

        /// UIKit's focus engine passes over a disabled input and one inside
        /// a `disabled` view, as Tab does ([`refuses_focus`],
        /// [`crate::keyboard::in_disabled_subtree`]).
        #[unsafe(method(canBecomeFocused))]
        fn can_become_focused(&self) -> bool {
            // SAFETY: calling the superclass implementation.
            let native: bool = unsafe { msg_send![super(self), canBecomeFocused] };
            native
                && !refuses_focus(self.as_ref())
                && !crate::keyboard::in_disabled_subtree(self.as_ref())
        }

        /// A read-only text area can take the focus (its text is still
        /// selected and copied, and a read-only `Editor`'s sink is one,
        /// nsh#5492), but UIKit begins no editing for it, so no delegate
        /// reports the focus: the area does.
        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            let had = self.isFirstResponder();
            // SAFETY: calling the superclass implementation.
            let took: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            if took && !had && !self.isEditable() && !self.ivars().editable_changing.get() {
                // `selectTextOnFocus`, as the delegate's did-begin-editing.
                began_editing(self.as_ref());
                self.set_focus(true);
            }
            took
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            let had = self.isFirstResponder();
            // SAFETY: calling the superclass implementation.
            let resigned: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if resigned && had {
                self.set_focus(false);
            }
            resigned
        }

        #[unsafe(method(didMoveToWindow))]
        fn did_move_to_window(&self) {
            // SAFETY: UIView's `didMoveToWindow`, on the main thread.
            let _: () = unsafe { msg_send![super(self), didMoveToWindow] };
            take_owed_focus(self.as_ref());
        }
    }
);

/// A paste into input `view` from `board`: reports what it holds
/// (`onPaste`) if the app listens; whether the input then inserts its text.
/// The pasteboard is read only here, on the user's paste.
fn pasting_from(view: &UIView, ivars: &InputIvars, board: &objc2_ui_kit::UIPasteboard) -> bool {
    if ivars.paste_listens.get() {
        let paste = crate::system::pasted(board, ivars.paste_max_size.get());
        report_paste(view, paste);
    }
    // SAFETY: a plain getter (no paste notice).
    ivars.paste_inserts.get() && unsafe { board.hasStrings() }
}

/// Whether a paste from `board` inserts its text itself ([`paste_text`])
/// rather than as the superclass's `paste:` does: within `maxLength`, and
/// while the app listens to pastes and `board` holds a text file, whose text
/// the superclass would insert though `onPaste` reported it as a file
/// ([`crate::system::pasted_text`]).
fn pastes_own_text(ivars: &InputIvars, board: &objc2_ui_kit::UIPasteboard) -> bool {
    ivars.max_length.get().is_some()
        || ivars.paste_listens.get() && crate::system::holds_text_files(board)
}

/// A test's paste (`nsh test --target ios`): `content` on a pasteboard of
/// its own (the device's clipboard stays as it was), pasted into the
/// focused input as the user's paste is: reported, then its text inserted
/// as `pasteBehavior` says.
#[cfg(feature = "dev")]
pub(crate) fn test_paste(
    window: &objc2_ui_kit::UIWindow,
    content: &nsh_core::PasteEvent,
) -> Result<(), String> {
    let responder = crate::synth::first_responder(window).ok_or("no input has the focus")?;
    let (view, ivars): (&UIView, &InputIvars) =
        if let Some(field) = responder.downcast_ref::<Field>() {
            (field.as_ref(), field.ivars())
        } else if let Some(area) = responder.downcast_ref::<Area>() {
            (area.as_ref(), area.ivars())
        } else {
            return Err("no input of the app has the focus".into());
        };
    let board = objc2_ui_kit::UIPasteboard::pasteboardWithUniqueName();
    if content
        .files
        .iter()
        .any(|file| image_type(&file.mime).is_none())
    {
        // Other files carry their names, as Files copies a document: as
        // item providers.
        set_providers(&board, content);
    } else {
        set_items(&board, content);
    }
    if pasting_from(view, ivars, &board) {
        paste_text(view, ivars, &board);
    }
    // SAFETY: a plain getter; the test's pasteboard is not used again.
    objc2_ui_kit::UIPasteboard::removePasteboardWithName(&*unsafe { board.name() });
    Ok(())
}

/// A test's input method (`nsh test --target ios`): composes `text` in the
/// focused input as one does, marked text at the caret in place of what it
/// composed (UITextInput's `setMarkedText:selectedRange:`), reported as the
/// keyboard's edits are; an empty `text` ends the composition with nothing
/// committed.
#[cfg(feature = "dev")]
pub(crate) fn test_compose(window: &objc2_ui_kit::UIWindow, text: &str) -> Result<(), String> {
    let responder = crate::synth::first_responder(window).ok_or("no input has the focus")?;
    let view: &UIView = if let Some(field) = responder.downcast_ref::<Field>() {
        field.as_ref()
    } else if let Some(area) = responder.downcast_ref::<Area>() {
        area.as_ref()
    } else {
        return Err("no input of the app has the focus".into());
    };
    let marked = NSString::from_str(text);
    // SAFETY: UITextField and UITextView adopt UITextInput, on the main
    // thread, with a selection inside the marked text.
    unsafe {
        let _: () = msg_send![
            view,
            setMarkedText: &*marked,
            selectedRange: NSRange::new(marked.length(), 0)
        ];
        if text.is_empty() {
            let _: () = msg_send![view, unmarkText];
        }
    }
    Ok(())
}

/// The input of the app that has the keyboard focus, if one has it
/// (`nsh test --target ios`): typing or a paste into it needs no tap, which
/// would move its caret or, on a word, select it.
#[cfg(feature = "dev")]
pub(crate) fn test_focused(window: &objc2_ui_kit::UIWindow) -> Option<NodeId> {
    let responder = crate::synth::first_responder(window)?;
    let view: &UIView = match responder.downcast_ref::<Field>() {
        Some(field) => field.as_ref(),
        None => responder.downcast_ref::<Area>()?.as_ref(),
    };
    Some(view.tag() as NodeId)
}

/// The pasteboard type of an image of MIME type `mime` that a test pastes.
#[cfg(feature = "dev")]
fn image_type(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("public.png"),
        "image/jpeg" => Some("public.jpeg"),
        "image/gif" => Some("com.compuserve.gif"),
        _ => None,
    }
}

/// A test's paste of `content` as pasteboard items (type to value).
#[cfg(feature = "dev")]
fn set_items(board: &objc2_ui_kit::UIPasteboard, content: &nsh_core::PasteEvent) {
    let mut items: Vec<Retained<NSDictionary<NSString, AnyObject>>> = Vec::new();
    let item = |kind: &str, value: &AnyObject| {
        NSDictionary::from_slices(&[&*NSString::from_str(kind)], &[value])
    };
    // Text and its HTML are one item, as a browser copies them.
    let mut kinds = Vec::new();
    let mut values: Vec<Retained<AnyObject>> = Vec::new();
    if !content.text.is_empty() {
        kinds.push(NSString::from_str("public.utf8-plain-text"));
        values.push(NSString::from_str(&content.text).into());
    }
    if !content.html.is_empty() {
        kinds.push(NSString::from_str("public.html"));
        values.push(NSString::from_str(&content.html).into());
    }
    if !kinds.is_empty() {
        let kinds: Vec<&NSString> = kinds.iter().map(|k| &**k).collect();
        let values: Vec<&AnyObject> = values.iter().map(|v| &**v).collect();
        items.push(NSDictionary::from_slices(&kinds, &values));
    }
    for file in &content.files {
        let kind = image_type(&file.mime).unwrap_or("public.data");
        items.push(item(
            kind,
            &objc2_foundation::NSData::with_bytes(&file.data),
        ));
    }
    for uri in &content.uris {
        if let Some(url) = objc2_foundation::NSURL::URLWithString(&NSString::from_str(uri)) {
            items.push(item("public.file-url", &url));
        }
    }
    // SAFETY: UIPasteboard's setter of items (type to value).
    let _: () = unsafe { msg_send![board, setItems: &*NSArray::from_retained_slice(&items)] };
}

/// A test's paste of `content` as item providers, one an item: its text,
/// its HTML, each file under the type of its name (else of its MIME type)
/// with its name suggested, and each `file:` URL.
#[cfg(feature = "dev")]
fn set_providers(board: &objc2_ui_kit::UIPasteboard, content: &nsh_core::PasteEvent) {
    let Some(class) = AnyClass::get(c"NSItemProvider") else {
        return;
    };
    let provider = |item: &AnyObject, kind: &str| -> Retained<AnyObject> {
        let kind = NSString::from_str(kind);
        // SAFETY: NSItemProvider's documented initializer (iOS 8); the item
        // (a string, data or URL) is secure coding.
        unsafe {
            let alloc: Allocated<AnyObject> = msg_send![class, alloc];
            msg_send![alloc, initWithItem: item, typeIdentifier: &*kind]
        }
    };
    let mut providers = Vec::new();
    if !content.text.is_empty() {
        providers.push(provider(
            &NSString::from_str(&content.text),
            "public.utf8-plain-text",
        ));
    }
    if !content.html.is_empty() {
        providers.push(provider(&NSString::from_str(&content.html), "public.html"));
    }
    for file in &content.files {
        let kind = image_type(&file.mime).map_or_else(
            || crate::file_drop::type_of_file(&file.name, &file.mime),
            str::to_owned,
        );
        let item = provider(&objc2_foundation::NSData::with_bytes(&file.data), &kind);
        let name = NSString::from_str(&file.name);
        // SAFETY: NSItemProvider's `suggestedName` setter (iOS 11).
        let _: () = unsafe { msg_send![&item, setSuggestedName: &*name] };
        providers.push(item);
    }
    for uri in &content.uris {
        if let Some(url) = objc2_foundation::NSURL::URLWithString(&NSString::from_str(uri)) {
            providers.push(provider(&url, "public.file-url"));
        }
    }
    // SAFETY: UIPasteboard's setter of item providers (iOS 11).
    let _: () =
        unsafe { msg_send![board, setItemProviders: &*NSArray::from_retained_slice(&providers)] };
}

/// Pastes `board`'s text into input `view` (while the app listens to
/// pastes, without its text files', which `onPaste` reported as files),
/// cut to what `maxLength` leaves room for between user-perceived
/// characters ([`clip_chars`]), as a browser's `maxlength`. Not UIKit's
/// `paste:`: a paste of it the delegate refuses leaves an undo step that
/// crashes the app.
fn paste_text(view: &UIView, ivars: &InputIvars, board: &objc2_ui_kit::UIPasteboard) {
    let text = if ivars.paste_listens.get() {
        crate::system::pasted_text(board)
    } else {
        // SAFETY: a plain getter, read on the user's paste.
        unsafe { board.string() }
    };
    let (Some(text), Some((start, end))) = (text, selection(view)) else {
        return;
    };
    let range = NSRange::new(start as usize, (end - start) as usize);
    let text = clipped_paste(view, range, text);
    if text.length() == 0 {
        return;
    }
    let Some(target) = target_of(view) else {
        return;
    };
    // `insertText:` skips the delegate, so it is asked first, as for any edit.
    // SAFETY: the event target implements both delegates' methods.
    let allows: Bool = unsafe {
        if view.downcast_ref::<Field>().is_some() {
            msg_send![&*target, textField: view, shouldChangeCharactersInRange: range, replacementString: &*text]
        } else {
            msg_send![&*target, textView: view, shouldChangeTextInRange: range, replacementText: &*text]
        }
    };
    if allows.as_bool() {
        // SAFETY: UIKeyInput's method, which both input classes implement.
        let _: () = unsafe { msg_send![view, insertText: &*text] };
    }
}

/// The part of a paste that fits after replacing the native UTF-16 selection.
fn clipped_paste(view: &UIView, range: NSRange, text: Retained<NSString>) -> Retained<NSString> {
    let current = view
        .downcast_ref::<Field>()
        .and_then(|f| f.text())
        .or_else(|| view.downcast_ref::<Area>().map(|a| a.text()))
        .unwrap_or_default();
    let room = max_length(view).map_or(usize::MAX, |max| {
        (max as usize).saturating_sub(kept_chars(&current, range))
    });
    // A text of no more UTF-16 units than there is room for characters
    // fits as it is.
    if room < text.length() {
        let units = utf16(&text, NSRange::new(0, text.length()));
        NSString::from_str(clip_chars(&String::from_utf16_lossy(&units), room))
    } else {
        text
    }
}

/// What VoiceOver reads after an input's name and value: that it is invalid
/// or required, its description and its hint. The value stays what the user
/// typed, so the states are said here, in the language the app's text shows
/// in by then.
fn hint(ivars: &InputIvars) -> Option<Retained<NSString>> {
    let help = ivars.help.borrow();
    let words = ivars
        .target
        .borrow()
        .load()
        .map_or(crate::state_words::DEFAULT, |target| target.state_words());
    let state = match (help.state.invalid, help.state.required) {
        (true, true) => Some(format!("{}, {}", words.invalid, words.required)),
        (true, false) => Some(words.invalid.to_owned()),
        (false, true) => Some(words.required.to_owned()),
        (false, false) => None,
    };
    help.help_text(state.as_deref())
        .as_deref()
        .map(NSString::from_str)
}

/// The ivars of input view `view` (a field or a text area).
fn ivars_of(view: &UIView) -> Option<&InputIvars> {
    view.downcast_ref::<Field>()
        .map(|f| f.ivars())
        .or_else(|| view.downcast_ref::<Area>().map(|a| a.ivars()))
}

/// Whether input view `view` refuses the focus a tap or a key would give it:
/// its input is disabled, or a view around it is. The core blurs one that
/// has the focus as it turns disabled, but UIKit would still give it to one
/// tapped later: the app would hear a focus and a blur, and an [`Area`]'s
/// caret would move.
fn refuses_focus(view: &UIView) -> bool {
    let Some(ivars) = ivars_of(view) else {
        return false;
    };
    if ivars.focus_asked.get() {
        return false;
    }
    let mut around = view.superview();
    while let Some(v) = around {
        if v.downcast_ref::<crate::native_view::NshView>()
            .is_some_and(|v| v.disabled())
        {
            return true;
        }
        around = v.superview();
    }
    ivars.disabled.get()
}

/// Gives `view` the focus the core asks for (`focus()`, `autoFocus`). The
/// core asks for none on an input that is disabled as the update ends; in
/// the middle of its batch the view around it may not be enabled yet
/// ([`refuses_focus`]).
pub(crate) fn take_asked_focus(view: &UIView) {
    let Some(ivars) = ivars_of(view) else { return };
    ivars.focus_asked.set(true);
    view.becomeFirstResponder();
    ivars.focus_asked.set(false);
}

/// Takes the focus `autoFocus` asks for, once the batch that made the input
/// is applied: UIKit scrolls to a field as it takes the focus, so it has to
/// lie where it will stay. UIKit answers `false` to `becomeFirstResponder`
/// for a view that has no window yet, and that answer used to be dropped (an
/// input in a page or dialog still to be presented got no keyboard at all):
/// what UIKit refuses is kept on the input and taken in `didMoveToWindow`.
pub(crate) fn auto_focus_now(view: &UIView) {
    let Some(ivars) = ivars_of(view) else { return };
    if view.window().is_some() {
        ivars.focus_when_shown.set(false);
        take_asked_focus(view);
    } else {
        ivars.focus_when_shown.set(true);
    }
}

/// The keyboard is about to put `replacement` in place of `range` in input
/// `view`. Returns the range of the text the app knows: another one when a
/// value is being set ([`UnderValue`]).
pub(crate) fn will_edit(view: &UIView, range: NSRange, replacement: &NSString) -> NSRange {
    if !sets_value(view) {
        return range;
    }
    let end = range.location + range.length;
    let selected = selection(view).map_or((end, end), |(a, b)| (a as usize, b as usize));
    let units = utf16(replacement, NSRange::new(0, replacement.length()));
    ivars_of(view)
        .and_then(|ivars| {
            let mut under = ivars.under_value.borrow_mut();
            Some(under.as_mut()?.edit(range, units, selected))
        })
        .unwrap_or(range)
}

/// The edit input `view` has made as a value was being set ([`UnderValue`]),
/// to report: the text, and the count of its edits.
pub(crate) fn edited_under_value(view: &UIView) -> Option<(String, u32)> {
    let mut under = ivars_of(view)?.under_value.borrow_mut();
    let under = under.as_mut()?;
    if !std::mem::take(&mut under.pending) {
        return None;
    }
    under.typed = true;
    under.count += 1;
    Some((under.text.clone(), under.count))
}

/// The text of input `view` that Return submits as a value is being set, when
/// keys came before it ([`UnderValue`]).
pub(crate) fn submitted_under_value(view: &UIView) -> Option<String> {
    let under = ivars_of(view)?.under_value.borrow();
    under.as_ref().filter(|u| u.typed).map(|u| u.text.clone())
}

/// Whether a value of the app's is being set in input `view`: what is typed
/// then is reported by [`edited_under_value`].
pub(crate) fn sets_value(view: &UIView) -> bool {
    ivars_of(view).is_some_and(|ivars| ivars.under_value.borrow().is_some())
}

/// Takes a focus UIKit refused while the input had no window, now that it has
/// one (`didMoveToWindow`).
fn take_owed_focus(view: &UIView) {
    let Some(ivars) = ivars_of(view) else { return };
    if ivars.focus_when_shown.get() && view.window().is_some() {
        ivars.focus_when_shown.set(false);
        take_asked_focus(view);
    }
}

/// What a component's edit menu offers of `action`, while it has one open
/// on the input: only what it asked for (Paste with something to paste),
/// so UIKit's other actions for the input's own text stay out.
fn edit_menu_offers(ivars: &InputIvars, action: Sel) -> Option<bool> {
    let menu = ivars.edit_menu.borrow();
    let (actions, _) = menu.as_ref()?;
    let offers = |a: EditAction| actions.contains(&a);
    let board = || objc2_ui_kit::UIPasteboard::generalPasteboard();
    Some(if action == sel!(cut:) {
        offers(EditAction::Cut)
    } else if action == sel!(copy:) {
        offers(EditAction::Copy)
    } else if action == sel!(paste:) {
        // SAFETY: plain getters, which show no paste notice.
        offers(EditAction::Paste)
            && unsafe { board().hasStrings() || board().hasImages() || board().hasURLs() }
    } else if action == sel!(selectAll:) {
        offers(EditAction::SelectAll)
    } else {
        false
    })
}

/// Reports `action` chosen from a component's edit menu (`onEditAction`),
/// if one is open on input `view`; whether it did.
fn edit_menu_chose(view: &UIView, ivars: &InputIvars, action: EditAction) -> bool {
    if ivars.edit_menu.borrow().is_none() {
        return false;
    }
    if let Some(target) = target_of(view) {
        target.dispatch(
            view.tag() as NodeId,
            EventKind::EditAction,
            EventPayload::Map(vec![("action", PayloadValue::Str(action.js_name().into()))]),
        );
    }
    true
}

/// Reports the keyboard's trackpad on input `view` (`onFloatingCursor`):
/// `phase` and the trackpad's `point` in the input, none at the end, while
/// the app listens ([`reports_trackpad`]); whether it did. A gesture whose
/// start was reported is reported to its end.
fn floating_cursor(
    view: &UIView,
    ivars: &InputIvars,
    phase: &'static str,
    point: Option<CGPoint>,
) -> bool {
    if phase == "start" {
        let selection_display = AnyClass::get(c"UITextSelectionDisplayInteraction").is_some();
        let reports = reports_trackpad(ivars.floating_listens.get(), selection_display);
        ivars.floating.set(reports);
    }
    if !ivars.floating.get() {
        return false;
    }
    if phase == "end" {
        ivars.floating.set(false);
    }
    if let Some(target) = target_of(view) {
        target.floating_cursor(view.tag() as NodeId, phase, point);
    }
    true
}

/// Whether the keyboard's trackpad is reported to an input
/// ([`floating_cursor`]): while the app listens, where UIKit has
/// `UITextSelectionDisplayInteraction` (iOS 17 and later). Before it,
/// UIKit's legacy selection view bounds the trackpad's point to the input
/// (`-[UITextSelectionView floatingCursorPositionForPoint:lineSnapping:]`),
/// a point by 16 for a sink, where it would hardly move: UIKit keeps the
/// gesture there.
fn reports_trackpad(listens: bool, selection_display: bool) -> bool {
    listens && selection_display
}

/// The position of the caret of input `view`: the end of its selection.
fn caret_position(view: &UIView) -> Option<Retained<AnyObject>> {
    // SAFETY: UITextField and UITextView adopt UITextInput.
    unsafe {
        let range: Option<Retained<AnyObject>> = msg_send![view, selectedTextRange];
        msg_send![&range?, end]
    }
}

/// Opens the system's edit menu on input `view` over `rect` (in the
/// input), offering `actions` (`Command::OpenEditMenu`).
// `UIMenuController` before iOS 16.
#[allow(deprecated)]
pub(crate) fn open_edit_menu(view: &UIView, rect: CGRect, actions: Vec<EditAction>) {
    let Some(ivars) = ivars_of(view) else { return };
    ivars.edit_menu.replace(Some((actions, rect)));
    if !view.isFirstResponder() && !view.becomeFirstResponder() {
        return;
    }
    let interaction = AnyClass::get(c"UIEditMenuInteraction").map(|class| {
        ivars
            .edit_interaction
            .borrow_mut()
            .get_or_insert_with(|| {
                // SAFETY: `initWithDelegate:` is the interaction's
                // initializer; the input implements the delegate method it
                // answers and outlives the interaction (its view).
                let interaction: Retained<AnyObject> = unsafe {
                    let alloc: Allocated<AnyObject> = msg_send![class, alloc];
                    msg_send![alloc, initWithDelegate: view]
                };
                // SAFETY: UIView's `addInteraction:` with a UIInteraction.
                let _: () = unsafe { msg_send![view, addInteraction: &*interaction] };
                interaction
            })
            .clone()
    });
    match (interaction, AnyClass::get(c"UIEditMenuConfiguration")) {
        (Some(menu), Some(configuration)) => {
            let source = CGPoint::new(rect.origin.x + rect.size.width / 2.0, rect.origin.y);
            // SAFETY: UIEditMenuConfiguration's factory (a nil identifier)
            // and the interaction's `presentEditMenuWithConfiguration:`.
            unsafe {
                let config: Retained<AnyObject> = msg_send![
                    configuration,
                    configurationWithIdentifier: Option::<&AnyObject>::None,
                    sourcePoint: source
                ];
                // Above the selection where it fits, as a text view's menu
                // (`UIEditMenuArrowDirectionDown`); the system picks
                // another side where it does not.
                let _: () = msg_send![&*config, setPreferredArrowDirection: 2isize];
                let _: () = msg_send![&*menu, presentEditMenuWithConfiguration: &*config];
            }
        }
        _ => {
            let mtm = MainThreadMarker::from(view);
            objc2_ui_kit::UIMenuController::sharedMenuController(mtm)
                .showMenuFromView_rect(view, rect);
        }
    }
}

/// Closes the edit menu [`open_edit_menu`] opened on input `view`; the
/// edit actions are the input's own again.
#[allow(deprecated)]
pub(crate) fn close_edit_menu(view: &UIView) {
    let Some(ivars) = ivars_of(view) else { return };
    if ivars.edit_menu.take().is_none() {
        return;
    }
    if let Some(menu) = ivars.edit_interaction.borrow().as_ref() {
        // SAFETY: UIEditMenuInteraction's `dismissMenu`.
        let _: () = unsafe { msg_send![&**menu, dismissMenu] };
    } else if AnyClass::get(c"UIEditMenuInteraction").is_none() {
        let mtm = MainThreadMarker::from(view);
        objc2_ui_kit::UIMenuController::sharedMenuController(mtm).hideMenuFromView(view);
    }
}

/// Whether input `view` offers Paste for what UIKit's own paste would not:
/// images and files, while the app listens to pastes.
fn can_paste_more(view: &UIView, ivars: &InputIvars) -> bool {
    let board = objc2_ui_kit::UIPasteboard::generalPasteboard();
    // SAFETY: plain getters, which show no paste notice.
    // An item that is no text, image or link is a file held as data
    // (a document copied in Files), which the paste reports.
    ivars.paste_listens.get()
        && view.isFirstResponder()
        && unsafe {
            board.hasImages()
                || board.hasURLs()
                || (board.numberOfItems() > 0 && !board.hasStrings())
        }
}

/// Reports `paste` to the app (`onPaste`), through the input's delegate,
/// the event target.
pub(crate) fn report_paste(view: &UIView, paste: nsh_core::PasteEvent) {
    if let Some(target) = target_of(view) {
        target.pasted(view.tag() as NodeId, paste);
    }
}

/// Reports how far text area `view` scrolled (`EngineControl::input_scroll`)
/// while a bar of the app's follows it, if the offset, the text's size or
/// the viewport changed since the last report.
pub(crate) fn report_scroll(view: &UIView, control: &EngineControl) {
    let Some(area) = view.downcast_ref::<Area>() else {
        return;
    };
    let ivars = area.ivars();
    if !ivars.scroll_reports.get() {
        return;
    }
    // Where the text rests is its start: the inset lifts it ([`AreaLines`]).
    let inset = area.contentInset().top;
    let offset = area.contentOffset().y + inset;
    let content = area.contentSize();
    let viewport = area.bounds().size;
    // A short text still fills the viewport, so the bar has no room to move.
    let height = (content.height + inset).max(viewport.height);
    let width = content.width.max(viewport.width);
    let now = [offset, width, height, viewport.width, viewport.height];
    if ivars.scroll_reported.replace(Some(now)) == Some(now) {
        return;
    }
    control.input_scroll(
        view.tag() as NodeId,
        point(Points::ZERO, px(offset as f32)),
        size(px(width as f32), px(height as f32)),
        size(px(viewport.width as f32), px(viewport.height as f32)),
    );
}

/// The paste settings of input view `view` (`onPaste` listened,
/// `pasteBehavior` inserts).
fn set_paste(view: &UIView, listens: bool, inserts: bool) {
    let ivars = view
        .downcast_ref::<Field>()
        .map(|f| f.ivars())
        .or_else(|| view.downcast_ref::<Area>().map(|a| a.ivars()));
    if let Some(ivars) = ivars {
        ivars.paste_listens.set(listens);
        ivars.paste_inserts.set(inserts);
    }
}

/// Reports `Backspace` for a delete in an empty input (to its delegate,
/// the event target).
fn backspace_on_empty(view: &UIView) {
    if let Some(target) = target_of(view) {
        target.key_press(view.tag() as NodeId, "Backspace".to_owned());
    }
}

/// What the hidden field of a custom view holds before the word typed last.
/// UIKit goes on deleting while Backspace is held only if there is something
/// to delete.
const PADDING: &str = "                ";

/// How the user's keyboard made `text` of `known`: the Backspaces that take
/// away what is gone, and what it typed then. A keyboard changes a word without
/// marking it, as it makes 한 of 하: that is a Backspace for each code point it
/// replaces. What is only deleted, the user deletes, to whom an emoji is one
/// character. It may be a word at once, when Backspace is held for long.
fn edit<'a>(known: &str, text: &'a str) -> (usize, &'a str) {
    let kept: usize = known
        .chars()
        .zip(text.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let (gone, typed) = (&known[kept..], &text[kept..]);
    if !typed.is_empty() {
        return (gone.chars().count(), typed);
    }
    let (mut at, mut characters) = (0, 0);
    while at < gone.len() {
        at = next_cluster(gone, at);
        characters += 1;
    }
    (characters, typed)
}

pub(crate) struct CustomImeIvars {
    /// The text being composed as the app knows it, empty while none is.
    composed: RefCell<String>,
    /// What the field holds that is no news to the app: [`PADDING`], and the
    /// word typed last, as the keyboard may change it.
    known: RefCell<String>,
    detaching: Cell<bool>,
}

define_class!(
    /// Invisible `UITextField` anchored at `(0, 0)` of a focused custom
    /// [`crate::native_view::NshView`] that listens with `onTextInput`.
    /// Unsubscribed views never create one, so UIKit never raises the
    /// software keyboard or opens an input method session for them.
    #[unsafe(super(UITextField, UIControl, UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = CustomImeIvars]
    pub(crate) struct CustomImeField;

    impl CustomImeField {
        #[unsafe(method(caretRectForPosition:))]
        fn caret_rect(&self, _position: Option<&objc2::runtime::AnyObject>) -> CGRect {
            CGRect::new(CGPoint::ZERO, CGSize::new(0.0, 1.0))
        }

        #[unsafe(method(firstRectForRange:))]
        fn first_rect(&self, _range: Option<&objc2::runtime::AnyObject>) -> CGRect {
            CGRect::new(CGPoint::ZERO, CGSize::new(0.0, 1.0))
        }

        /// `UIControlEventEditingChanged`: the user edited the field, which
        /// holds the word typed last and what the app has not heard yet. UIKit
        /// has several methods to edit a text field, which of them it calls
        /// depends on the keyboard, and some are private: so none is
        /// overridden, and the text they leave is read.
        #[unsafe(method(nshTextChanged))]
        fn text_changed(&self) {
            let text = self.text().map(|t| t.to_string()).unwrap_or_default();
            let known = self.ivars().known.take();
            let (gone, typed) = edit(&known, &text);
            let kept = &text[..text.len() - typed.len()];
            if let Some(owner) = self.owner() {
                for _ in 0..gone {
                    crate::keyboard::screen_key(&owner, crate::keyboard::BACKSPACE);
                }
            }
            // All that is typed is marked then. A part the user confirms, as a
            // word of a Japanese sentence, comes in an edit of its own first,
            // which leaves nothing marked.
            if marked_text(self).is_some() {
                self.ivars().known.replace(kept.to_owned());
                self.compose(typed.to_owned());
                return;
            }
            let was_composing = self.take_composition();
            if was_composing || kept.len() < PADDING.len() || typed.ends_with(char::is_whitespace) {
                self.start_word();
            } else {
                self.ivars().known.replace(text.clone());
            }
            // A Tab that finds no other stop is typed too, but is no text.
            self.commit(typed.replace(char::is_control, ""), was_composing);
        }

        /// None: what it holds is not the app's text, and a paste is not
        /// typed. The app hears Command-V as a key.
        #[unsafe(method(canPerformAction:withSender:))]
        fn can_perform(&self, _action: Sel, _sender: Option<&AnyObject>) -> bool {
            false
        }

        /// None: undoing would edit text that has left the field, which
        /// UIKit answers with an exception.
        #[unsafe(method_id(undoManager))]
        fn undo_manager(&self) -> Option<Retained<AnyObject>> {
            None
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            let was = self.isFirstResponder();
            // SAFETY: calling UIResponder's superclass implementation.
            let accepted: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            if accepted
                && !was
                && let Some(owner) = self.owner()
            {
                if let Some(target) = owner.keyboard_target() {
                    target.keyboard().set_field(self);
                }
                owner.ime_field_focused();
            }
            accepted
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            // Before `super`, which would commit the text.
            self.cancel_composition();
            let owner = self.owner();
            if let Some(owner) = &owner {
                owner.set_ime_leaving(true);
            }
            // SAFETY: calling UIResponder's superclass implementation.
            let resigned: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if let Some(owner) = &owner {
                owner.set_ime_leaving(false);
            }
            if resigned
                && !self.ivars().detaching.get()
                && let Some(owner) = owner
            {
                owner.focus_changed_from_ime(false);
            }
            resigned
        }

        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if self.is_composing_state() {
                // SAFETY: IME owns every hardware key while composing.
                let _: () =
                    unsafe { msg_send![super(self), pressesBegan: presses, withEvent: event] };
                return;
            }
            if !crate::keyboard::types_on(presses, self.mtm()) {
                self.end_word();
            }
            if let Some(owner) = self.owner()
                && crate::keyboard::custom_ime_began(&owner, presses)
            {
                return;
            }
            // SAFETY: calling superclass implementation for typing keys.
            let _: () = unsafe { msg_send![super(self), pressesBegan: presses, withEvent: event] };
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if self.is_composing_state() {
                // SAFETY: IME owns every hardware key while composing.
                let _: () =
                    unsafe { msg_send![super(self), pressesEnded: presses, withEvent: event] };
                return;
            }
            if let Some(owner) = self.owner()
                && crate::keyboard::reported_ended(&owner, presses)
            {
                return;
            }
            // SAFETY: calling superclass implementation.
            let _: () = unsafe { msg_send![super(self), pressesEnded: presses, withEvent: event] };
        }

        #[unsafe(method(pressesCancelled:withEvent:))]
        fn presses_cancelled(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if let Some(owner) = self.owner()
                && crate::keyboard::reported_cancelled(&owner, presses)
            {
                return;
            }
            // SAFETY: calling superclass implementation.
            let _: () =
                unsafe { msg_send![super(self), pressesCancelled: presses, withEvent: event] };
        }
    }
);

impl CustomImeField {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(CustomImeIvars {
            composed: RefCell::default(),
            known: RefCell::default(),
            detaching: Cell::new(false),
        });
        let frame = CGRect::new(CGPoint::ZERO, CGSize::new(1.0, 1.0));
        // SAFETY: UITextField designated initializer on the main thread.
        let field: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        // Transparent, so touches pass it. Not `userInteractionEnabled`: with
        // it off, a text field cannot become the first responder.
        field.setAlpha(0.0);
        field.setIsAccessibilityElement(false, mtm);
        field.setAccessibilityElementsHidden(true, mtm);
        field.start_word();
        // SAFETY: the field implements the action, and a control does not
        // retain its target.
        unsafe {
            field.addTarget_action_forControlEvents(
                Some(&field),
                sel!(nshTextChanged),
                UIControlEvents::EditingChanged,
            );
        }
        // SAFETY: UITextField adopts UITextInputTraits; each setter takes
        // the NSInteger-backed enum passed here.
        unsafe {
            send(
                &field,
                sel!(setAutocorrectionType:),
                UITextAutocorrectionType::No.0,
            );
            send(
                &field,
                sel!(setAutocapitalizationType:),
                UITextAutocapitalizationType::None.0,
            );
            send(
                &field,
                sel!(setSpellCheckingType:),
                UITextSpellCheckingType::No.0,
            );
            send(
                &field,
                sel!(setSmartQuotesType:),
                UITextSmartQuotesType::No.0,
            );
            send(
                &field,
                sel!(setSmartDashesType:),
                UITextSmartDashesType::No.0,
            );
        }
        field
    }

    pub(crate) fn is_composing_state(&self) -> bool {
        !self.ivars().composed.borrow().is_empty()
    }

    fn owner(&self) -> Option<Retained<crate::native_view::NshView>> {
        self.superview()
            .and_then(|v| v.downcast::<crate::native_view::NshView>().ok())
    }

    /// The keyboard starts a new word and changes the last no more: the app may
    /// have moved its caret, or changed its text.
    pub(crate) fn end_word(&self) {
        if !self.is_composing_state() && *self.ivars().known.borrow() != PADDING {
            self.start_word();
        }
    }

    fn start_word(&self) {
        self.setText(Some(&NSString::from_str(PADDING)));
        self.ivars().known.replace(PADDING.to_owned());
    }

    /// Keeps the caret at the end, where all is typed: arrow keys the app does
    /// not take and the on-screen keyboard's trackpad would move it. On the
    /// next main-queue turn: to delete a word, UIKit selects it first.
    pub(crate) fn keep_caret(&self) {
        let weak = dispatch2::MainThreadBound::new(Weak::from(self), self.mtm());
        dispatch2::DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue");
            let Some(field) = weak.into_inner(mtm).load() else {
                return;
            };
            if marked_text(&field).is_some() {
                return;
            }
            let end = field.endOfDocument();
            if let Some(caret) = field.selectedTextRange()
                && field.comparePosition_toPosition(&caret.start(), &end)
                    != NSComparisonResult::Same
            {
                let range = field.textRangeFromPosition_toPosition(&end, &end);
                field.setSelectedTextRange(range.as_deref());
            }
        });
    }

    /// `text` is being composed now: tells the app if it is new.
    fn compose(&self, text: String) {
        if self.ivars().composed.replace(text.clone()) != text
            && let Some(owner) = self.owner()
        {
            self.send_composition(&owner, true, text);
        }
    }

    /// Ends the composition in the state, if any, and returns whether there
    /// was one; what that means to the app is the caller's to report.
    fn take_composition(&self) -> bool {
        !self.ivars().composed.take().is_empty()
    }

    /// Reports `text` as `onTextInput`, then the end of the composition it
    /// came from, if any.
    fn commit(&self, text: String, was_composing: bool) {
        let Some(owner) = self.owner() else {
            return;
        };
        if !text.is_empty()
            && owner.events().contains(EventKind::TextInput)
            && let Some(target) = owner.keyboard_target()
        {
            target.dispatch(
                owner.id(),
                EventKind::TextInput,
                EventPayload::Map(vec![("text", nsh_core::PayloadValue::Str(text))]),
            );
        }
        if was_composing {
            self.send_composition(&owner, false, String::new());
        }
    }

    fn send_composition(&self, owner: &crate::native_view::NshView, composing: bool, text: String) {
        if owner.events().contains(EventKind::CompositionChange)
            && let Some(target) = owner.keyboard_target()
        {
            target.dispatch(
                owner.id(),
                EventKind::CompositionChange,
                EventPayload::Map(vec![
                    ("composing", nsh_core::PayloadValue::Bool(composing)),
                    ("text", nsh_core::PayloadValue::Str(text)),
                ]),
            );
        }
    }

    /// Cancels an active composition exactly once and clears UIKit's marked
    /// text session.
    pub(crate) fn cancel_composition(&self) {
        self.end_word();
        if self.take_composition() {
            // Before it is unmarked, which would commit it.
            self.start_word();
            // SAFETY: UITextField implements UITextInput on the main thread.
            let _: () = unsafe { msg_send![self, unmarkText] };
            if let Some(owner) = self.owner() {
                self.send_composition(&owner, false, String::new());
            }
        }
    }

    /// Detaches the proxy from its owner without firing a spurious blur on
    /// `resignFirstResponder`.
    pub(crate) fn detach(&self) {
        self.cancel_composition();
        self.ivars().detaching.set(true);
        if self.isFirstResponder() {
            let _ = self.resignFirstResponder();
        }
        self.removeFromSuperview();
        self.ivars().detaching.set(false);
    }
}

/// Whether an input method is composing in `view` (it adopts `UITextInput`
/// and has non-empty marked text).
pub(crate) fn is_composing(view: &UIView) -> bool {
    // SAFETY: `respondsToSelector:` on a UIView on the main thread.
    let adopts: bool = unsafe { msg_send![view, respondsToSelector: sel!(markedTextRange)] };
    adopts && marked_text(view).is_some()
}

/// The text of an input view.
fn text_of(view: &UIView) -> Option<Retained<NSString>> {
    // SAFETY: UITextField and UITextView both declare `text`.
    unsafe { msg_send![view, text] }
}

/// The text an input method is composing in an input view (its marked
/// text), or `None` while no composition is in progress.
pub(crate) fn marked_text(view: &UIView) -> Option<String> {
    // SAFETY: UITextField and UITextView adopt UITextInput.
    unsafe {
        let range: Option<Retained<AnyObject>> = msg_send![view, markedTextRange];
        let range = range?;
        let text: Option<Retained<NSString>> = msg_send![view, textInRange: &*range];
        // An empty marked range composes nothing: input methods unmark
        // with it.
        text.map(|t| t.to_string()).filter(|t| !t.is_empty())
    }
}

/// The selection of an input view, in UTF-16 units.
pub(crate) fn selection(view: &UIView) -> Option<(u32, u32)> {
    // SAFETY: UITextField and UITextView adopt UITextInput.
    unsafe {
        let range: Option<Retained<AnyObject>> = msg_send![view, selectedTextRange];
        let range = range?;
        let begin: Retained<AnyObject> = msg_send![view, beginningOfDocument];
        let start: Retained<AnyObject> = msg_send![&range, start];
        let end: Retained<AnyObject> = msg_send![&range, end];
        let a: isize = msg_send![view, offsetFromPosition: &*begin, toPosition: &*start];
        let b: isize = msg_send![view, offsetFromPosition: &*begin, toPosition: &*end];
        Some((a.max(0) as u32, b.max(0) as u32))
    }
}

/// Whether text of an input view is selected, rather than a caret in it.
pub(crate) fn selects_text(view: &UIView) -> bool {
    selection(view).is_none_or(|(start, end)| start != end)
}

/// Whether an input view's text is selected, all of it.
fn selects_all(view: &UIView) -> bool {
    // SAFETY: UITextField and UITextView adopt UITextInput.
    let length: isize = unsafe {
        let begin: Retained<AnyObject> = msg_send![view, beginningOfDocument];
        let end: Retained<AnyObject> = msg_send![view, endOfDocument];
        msg_send![view, offsetFromPosition: &*begin, toPosition: &*end]
    };
    length > 0 && selection(view) == Some((0, length as u32))
}

/// The caret at the end of the selection of an input view, in the view's own
/// coordinates: where it is in the text, however far that is scrolled.
pub(crate) fn caret_in_text(view: &UIView) -> Option<CGRect> {
    // SAFETY: UITextField and UITextView adopt UITextInput; both input
    // classes answer `nshCaretRectForPosition:`.
    unsafe {
        let range: Option<Retained<AnyObject>> = msg_send![view, selectedTextRange];
        let end: Retained<AnyObject> = msg_send![&range?, end];
        Some(msg_send![view, nshCaretRectForPosition: &*end])
    }
}

/// The caret at the end of the selection of an input view, in the input's
/// coordinates (its container), drawn or not.
pub(crate) fn caret(view: &UIView) -> Option<Bounds<Points>> {
    let rect = caret_in_text(view)?;
    let rect = match view.superview() {
        Some(container) => view.convertRect_toView(rect, Some(&container)),
        None => rect,
    };
    Some(Bounds {
        origin: nsh_core::geometry::point(px(rect.origin.x as f32), px(rect.origin.y as f32)),
        size: nsh_core::geometry::size(px(rect.size.width as f32), px(rect.size.height as f32)),
    })
}

/// Records `caret` as the one reported for input view `view`; false when
/// it was already.
pub(crate) fn caret_changed(view: &UIView, caret: Bounds<Points>) -> bool {
    let ivars = view
        .downcast_ref::<Field>()
        .map(|f| f.ivars())
        .or_else(|| view.downcast_ref::<Area>().map(|a| a.ivars()));
    ivars.is_none_or(|i| i.caret.replace(caret) != caret)
}

/// The event target of input view `view`, set when it was attached.
pub(crate) fn target_of(view: &UIView) -> Option<Retained<EventTarget>> {
    let ivars = view
        .downcast_ref::<Field>()
        .map(|f| f.ivars())
        .or_else(|| view.downcast_ref::<Area>().map(|a| a.ivars()))?;
    ivars.target.borrow().load()
}

/// Text view `view` began or ended editing (its delegate's callbacks): a
/// text area reports it through [`Area::set_focus`], which also reports
/// its focus while read-only.
pub(crate) fn text_view_focused(target: &EventTarget, view: &UITextView, focused: bool) {
    match view.downcast_ref::<Area>() {
        Some(area) => area.set_focus(focused),
        None => target.input_focus_changed(view.as_ref(), focused),
    }
}

/// Input `view` took the focus (its delegate's did-begin-editing): with
/// `selectTextOnFocus` its whole text is selected, however the focus came.
///
/// UIKit calls did-begin-editing from `becomeFirstResponder`, before the tap
/// that focused the input places its caret, so the text is selected on the
/// next main-queue turn. A selection the focusing gesture made by then (a
/// drag, a Shift-click) is the user's and stays.
pub(crate) fn began_editing(view: &UIView) {
    // Not when the focus is only taken back after a change of `readOnly`.
    let Some(ivars) = ivars_of(view) else { return };
    if ivars.editable_changing.get() {
        return;
    }
    ivars
        .focus_selected
        .set(ivars.select_on_focus.get().then_some(false));
    if !ivars.select_on_focus.get() {
        return;
    }
    let began = selection(view);
    let mtm = MainThreadMarker::from(view);
    let weak = dispatch2::MainThreadBound::new(Weak::from(view), mtm);
    dispatch2::DispatchQueue::main().exec_async(move || {
        let mtm = MainThreadMarker::new().expect("main queue");
        let Some(view) = weak.into_inner(mtm).load() else {
            return;
        };
        let Some(ivars) = ivars_of(&view) else { return };
        let asked = ivars.focus_selected.take();
        // Blurred meanwhile, or the prop was turned off.
        if !view.isFirstResponder() || !ivars.select_on_focus.get() {
            return;
        }
        let now = selection(&view);
        if now != began && now.is_some_and(|(start, end)| start != end) {
            return;
        }
        // Reported as any other selection change, by the delegate.
        set_selection(&view, 0, u32::MAX);
        ivars.focus_selected.set(asked.map(|_| true));
    });
}

/// Selects `start..end` (UTF-16 units, clamped to the text).
fn set_selection(view: &UIView, start: u32, end: u32) {
    // SAFETY: UITextField and UITextView adopt UITextInput.
    unsafe {
        let begin: Retained<AnyObject> = msg_send![view, beginningOfDocument];
        let end_doc: Retained<AnyObject> = msg_send![view, endOfDocument];
        let length: isize = msg_send![view, offsetFromPosition: &*begin, toPosition: &*end_doc];
        let (a, b) = (
            (start as isize).min(length),
            (end.max(start) as isize).min(length),
        );
        let from: Option<Retained<AnyObject>> =
            msg_send![view, positionFromPosition: &*begin, offset: a];
        let to: Option<Retained<AnyObject>> =
            msg_send![view, positionFromPosition: &*begin, offset: b];
        let (Some(from), Some(to)) = (from, to) else {
            return;
        };
        let range: Option<Retained<AnyObject>> =
            msg_send![view, textRangeFromPosition: &*from, toPosition: &*to];
        let _: () = msg_send![view, setSelectedTextRange: range.as_deref()];
    }
}

/// The key a change of the text reports (`onKeyPress`): `Backspace` for a
/// deletion, `Enter` for a line break, else the typed text.
pub(crate) fn key_of(range: NSRange, replacement: &NSString) -> Option<String> {
    let text = replacement.to_string();
    if text.is_empty() {
        (range.length > 0).then(|| "Backspace".to_owned())
    } else if text == "\n" {
        Some("Enter".to_owned())
    } else {
        Some(text)
    }
}

impl Field {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(InputIvars::default());
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

impl Area {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(InputIvars::default());
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

fn inset(r: CGRect, i: UIEdgeInsets) -> CGRect {
    CGRect::new(
        CGPoint::new(r.origin.x + i.left, r.origin.y + i.top),
        CGSize::new(
            (r.size.width - i.left - i.right).max(0.0),
            (r.size.height - i.top - i.bottom).max(0.0),
        ),
    )
}

/// True if replacing `range` of `current` with `replacement` keeps the
/// text within `max` characters (`maxLength`'s unit, Unicode scalar
/// values: an emoji is one, though UIKit's lengths count two UTF-16 units
/// for it).
pub(crate) fn fits(
    current: &NSString,
    range: NSRange,
    replacement: &NSString,
    max: Option<u32>,
) -> bool {
    let Some(max) = max else { return true };
    if replacement.length() == 0 {
        return true;
    }
    let len =
        kept_chars(current, range) + char_count(replacement, NSRange::new(0, replacement.length()));
    len <= max as usize
}

/// The characters of `string` outside `range`, which an edit of `range`
/// keeps.
fn kept_chars(string: &NSString, range: NSRange) -> usize {
    let all = string.length();
    let start = range.location.min(all);
    let end = range.location.saturating_add(range.length).min(all);
    char_count(string, NSRange::new(0, start)) + char_count(string, NSRange::new(end, all - end))
}

/// The characters (Unicode scalar values) in UTF-16 `range` of `string`;
/// an unpaired surrogate an input method left counts as one.
fn char_count(string: &NSString, range: NSRange) -> usize {
    char::decode_utf16(utf16(string, range)).count()
}

/// The UTF-16 units in `range` of `string`, which must be within it. Not
/// through UTF-8: NSString's conversion is null for a string with an
/// unpaired surrogate, which input methods can leave.
fn utf16(string: &NSString, range: NSRange) -> Vec<u16> {
    let mut units = vec![0_u16; range.length];
    // SAFETY: `range` is within the string, and the buffer has room for
    // each of its units; its pointer is non-null when empty too.
    unsafe {
        string.getCharacters_range(std::ptr::NonNull::new(units.as_mut_ptr()).unwrap(), range);
    }
    units
}

/// Reads the limits of the input behind a delegate callback.
pub(crate) fn max_length(view: &UIView) -> Option<u32> {
    if let Some(field) = view.downcast_ref::<Field>() {
        return field.ivars().max_length.get();
    }
    view.downcast_ref::<Area>()
        .and_then(|area| area.ivars().max_length.get())
}

enum Editor {
    Line(Retained<Field>),
    Area {
        view: Retained<Area>,
        /// UITextView has no placeholder of its own.
        placeholder: Retained<UILabel>,
    },
}

impl Editor {
    fn typing_attributes(
        &self,
    ) -> Option<Retained<NSDictionary<NSAttributedStringKey, AnyObject>>> {
        match self {
            Self::Line(field) => field.typingAttributes(),
            Self::Area { view, .. } => Some(view.typingAttributes()),
        }
    }

    fn set_typing_attributes(&self, attributes: &NSDictionary<NSAttributedStringKey, AnyObject>) {
        // SAFETY: callers provide UIKit attributes with valid value types.
        unsafe {
            match self {
                Self::Line(field) => field.setTypingAttributes(Some(attributes)),
                Self::Area { view, .. } => view.setTypingAttributes(attributes),
            }
        }
    }
}

/// The native side of an `<input>`.
pub(crate) struct Input {
    container: Retained<UIView>,
    editor: Editor,
    id: NodeId,
    /// Edits reported to the engine.
    pub(crate) count: u32,
    /// The text the engine knows the input has: the last one reported
    /// (`onChangeText`) or set from JS. A UIKit callback that sees another
    /// text comes before the one reporting it.
    pub(crate) known: String,
    /// The text an input method is composing, while a composition is in
    /// progress.
    composition: Option<String>,
    /// The value JS wrote (text, count) while a composition was in
    /// progress: setting it then would end the input method's session and
    /// commit what it composes, so it waits for the composition to end.
    pending: Option<(String, u32)>,
    /// Last locale, explicit kerning setting and text area lines applied to
    /// the active editor.
    applied_attributes: Option<(Option<nsh_core::platform::Locale>, bool, AreaLines)>,
    /// How the text area lays out its lines (a field: unused).
    lines: AreaLines,
    /// An attribute update arrived during an IME composition and waits until the
    /// composition ends before touching editor attributes or text storage.
    pending_attributes: bool,
    /// A feature-bearing font (or its reset) must not replace marked text.
    pending_font: bool,
    /// The focused input's keyboard traits changed during an IME
    /// composition: the keyboard shows them once it ends
    /// ([`Self::reload_keyboard`]).
    pending_reload: bool,
    config: Option<InputConfig>,
    content: Bounds<Points>,
    /// The app listens to pastes (`onPaste`).
    paste_listens: bool,
    /// The app listens to the keyboard's trackpad (`onFloatingCursor`).
    floating_listens: bool,
}

impl Input {
    pub(crate) fn new(mtm: MainThreadMarker, id: NodeId, target: &EventTarget) -> Self {
        let container = UIView::new(mtm);
        container.setTag(id as isize);
        let editor = Editor::Line(Field::new(mtm));
        let input = Self {
            container,
            editor,
            id,
            count: 0,
            known: String::new(),
            composition: None,
            pending: None,
            applied_attributes: None,
            lines: AreaLines::default(),
            pending_attributes: false,
            pending_font: false,
            pending_reload: false,
            config: None,
            content: Bounds::default(),
            paste_listens: false,
            floating_listens: false,
        };
        input.attach(target);
        input
    }

    pub(crate) fn view(&self) -> &UIView {
        &self.container
    }

    /// Applies an app-accepted paste through UITextInput's selected range.
    pub(crate) fn insert_text(&self, text: &str) {
        let view = self.editor_view();
        let Some(config) = &self.config else { return };
        if !config.editable || marked_text(view).is_some() {
            return;
        }
        let Some((start, end)) = selection(view) else {
            return;
        };
        let text = nsh_core::text_edit::pasted(text, config.multiline);
        let range = NSRange::new(start as usize, (end - start) as usize);
        let text = clipped_paste(view, range, NSString::from_str(&text));
        // UITextInput's replacement applies one edit without interpreting a
        // pasted newline as the Return key. Both editor classes adopt it.
        unsafe {
            let selected: Option<Retained<AnyObject>> = msg_send![view, selectedTextRange];
            if let Some(selected) = selected {
                let _: () = msg_send![view, replaceRange: &*selected, withText: &*text];
            }
        }
    }

    /// `commitComposition`: ends the input method's composition. A value
    /// JS wrote during it, based on every edit, is set now: setting the
    /// text ends the marked text and the keyboard's session, and the
    /// composition's end is returned to report. Otherwise the marked text
    /// stays as text (UITextInput's `unmarkText`): UIKit reports it with a
    /// change callback of its own after this turn, which ends the
    /// composition (`Mounter::input_edited`). A value set before that
    /// callback would be overwritten by the text UIKit puts back. A value
    /// not based on every edit (a keyboard edit came after it) stays held
    /// for that end, which decides on it as on any other.
    pub(crate) fn commit_composition(&mut self) -> Option<(bool, String)> {
        let marked = marked_text(self.editor_view()).is_some();
        if !marked && self.composition.is_none() {
            return None;
        }
        let (edits, current) = (self.count, self.text() == self.known);
        if let Some((text, count)) = self
            .pending
            .take_if(|(_, count)| current && *count & EDITS == edits & EDITS)
        {
            self.composition = None;
            self.count = count;
            self.set_text(&text);
            return Some((false, String::new()));
        }
        if marked {
            // SAFETY: UITextField and UITextView adopt UITextInput.
            let _: () = unsafe { msg_send![self.editor_view(), unmarkText] };
        }
        None
    }

    /// The view that edits (first responder).
    pub(crate) fn editor_view(&self) -> &UIView {
        match &self.editor {
            Editor::Line(f) => f,
            Editor::Area { view, .. } => view,
        }
    }

    pub(crate) fn text(&self) -> String {
        match &self.editor {
            Editor::Line(f) => f.text().map(|t| t.to_string()).unwrap_or_default(),
            Editor::Area { view, .. } => view.text().to_string(),
        }
    }

    fn attach(&self, target: &EventTarget) {
        let view = self.editor_view();
        view.setTag(self.id as isize);
        view.setFrame(self.container.bounds());
        view.setAutoresizingMask(
            UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight,
        );
        view.setBackgroundColor(None);
        match &self.editor {
            Editor::Line(field) => {
                *field.ivars().target.borrow_mut() = Weak::new(target);
                // SAFETY: the target implements the delegate protocol and
                // `handleEditingChanged:`, and outlives the field (both are
                // owned by the mounter).
                unsafe {
                    field.setDelegate(Some(ProtocolObject::from_ref(target)));
                    field.addTarget_action_forControlEvents(
                        Some(target),
                        sel!(handleEditingChanged:),
                        UIControlEvents::EditingChanged,
                    );
                }
            }
            Editor::Area { view, placeholder } => {
                *view.ivars().target.borrow_mut() = Weak::new(target);
                // SAFETY: as above.
                unsafe { view.setDelegate(Some(ProtocolObject::from_ref(target))) };
                view.textContainer().setLineFragmentPadding(0.0);
                view.addSubview(placeholder);
            }
        }
        self.container.addSubview(view);
    }

    /// Whether the app listens to pastes (`onPaste`): Paste is offered for
    /// images and files then, and what is pasted is read and reported.
    pub(crate) fn set_paste_listens(&mut self, listens: bool) {
        self.paste_listens = listens;
        let inserts = self
            .config
            .as_ref()
            .is_none_or(|c| c.paste_behavior == nsh_core::PasteBehavior::Insert);
        set_paste(self.editor_view(), listens, inserts);
    }

    /// Whether the app listens to the keyboard's trackpad
    /// (`onFloatingCursor`): its gestures are reported, and move nothing in
    /// the input.
    pub(crate) fn set_floating_listens(&mut self, listens: bool) {
        self.floating_listens = listens;
        if let Some(ivars) = ivars_of(self.editor_view()) {
            ivars.floating_listens.set(listens);
        }
    }

    /// Selects `start..end` of the text.
    pub(crate) fn select(&self, start: u32, end: u32) {
        // A queued replacement can race the start of composition. Moving the
        // caret would disturb the IME even though insert_text rejects the edit.
        let view = self.editor_view();
        if marked_text(view).is_none() {
            set_selection(view, start, end);
        }
    }

    /// Puts the caret where a tap at `at` (the input's coordinates) would
    /// (`Command::SetSelectionAt`, after the focus a press passed on to the
    /// input gave it): nothing while it is not edited, nor over the text
    /// that focus selects (`selectTextOnFocus`), as a tap's.
    pub(crate) fn place_caret(&self, at: nsh_core::geometry::Point<Points>) {
        let view = self.editor_view();
        if !view.isFirstResponder() {
            return;
        }
        // Selected on a later turn ([`began_editing`]), or already: taking
        // the focus can run that turn.
        match ivars_of(view).and_then(|i| i.focus_selected.take()) {
            Some(false) => return,
            Some(true) if selects_all(view) => return,
            _ => {}
        }
        let point = CGPoint::new(at.x.0.into(), at.y.0.into());
        let point = view.convertPoint_fromView(point, Some(&self.container));
        // SAFETY: UITextField and UITextView adopt UITextInput.
        unsafe {
            let position: Option<Retained<AnyObject>> =
                msg_send![view, closestPositionToPoint: point];
            let Some(position) = position else { return };
            let caret: Option<Retained<AnyObject>> =
                msg_send![view, textRangeFromPosition: &*position, toPosition: &*position];
            let _: () = msg_send![view, setSelectedTextRange: caret.as_deref()];
        }
    }

    /// Whether the input is `disabled` ([`refuses_focus`]).
    pub(crate) fn set_disabled(&self, disabled: bool) {
        if let Some(ivars) = ivars_of(self.editor_view()) {
            ivars.disabled.set(disabled);
        }
    }

    /// Applies a configuration; switching `multiline` swaps the editor.
    /// Returns whether the input is new and asks for the focus (`autoFocus`),
    /// which it takes once its batch is applied ([`auto_focus_now`]).
    pub(crate) fn configure(
        &mut self,
        config: InputConfig,
        target: &EventTarget,
        mtm: MainThreadMarker,
    ) -> bool {
        let reload = self
            .config
            .as_ref()
            .is_some_and(|old| keyboard_traits_changed(old, &config));
        let multiline = matches!(self.editor, Editor::Area { .. });
        if config.multiline != multiline {
            let text = self.text();
            let focused = self.editor_view().isFirstResponder();
            let label = self.editor_view().accessibilityLabel(mtm);
            let identifier = self.editor_view().accessibilityIdentifier();
            // What a sink stands for to accessibility clients, which can
            // arrive (with the view's props) before this configuration.
            let sink_text = ivars_of(self.editor_view()).and_then(|i| i.sink_text.take());
            let help = ivars_of(self.editor_view())
                .map(|i| i.help.take())
                .unwrap_or_default();
            let disabled = ivars_of(self.editor_view()).is_some_and(|i| i.disabled.get());
            self.editor_view().removeFromSuperview();
            self.editor = if config.multiline {
                Editor::Area {
                    view: Area::new(mtm),
                    placeholder: UILabel::new(mtm),
                }
            } else {
                Editor::Line(Field::new(mtm))
            };
            self.applied_attributes = None;
            self.pending_attributes = false;
            self.pending_font = false;
            self.attach(target);
            self.editor_view()
                .setAccessibilityLabel(label.as_deref(), mtm);
            self.editor_view()
                .setAccessibilityIdentifier(identifier.as_deref());
            if let Some(ivars) = ivars_of(self.editor_view()) {
                ivars.sink_text.replace(sink_text);
                ivars.help.replace(help);
                ivars.disabled.set(disabled);
            }
            self.set_text(&text);
            self.set_content(self.content);
            if focused {
                self.editor_view().becomeFirstResponder();
            }
        }
        let font = text::ui_font(&config.style);
        let lines = match &self.config {
            _ if !config.multiline => AreaLines::default(),
            Some(old) if old.multiline && old.style == config.style => self.lines,
            _ => AreaLines::new(&config.style, &font),
        };
        let has_settings = |s: &nsh_core::ResolvedTextStyle| {
            s.font_feature_settings != Default::default()
                || s.font_variation_settings != Default::default()
        };
        let feature_font = self.pending_font
            || has_settings(&config.style)
            || self
                .config
                .as_ref()
                .is_some_and(|old| has_settings(&old.style));
        self.pending_font = feature_font
            && (self.composition.is_some() || marked_text(self.editor_view()).is_some());
        let color = ui_color(config.style.color);
        let align = text_alignment(config.align);
        // UIKit tints the caret and the selection with one color. It also
        // draws an input method's marked range and a caret of its own in
        // the tint while composing, whatever `caretRectForPosition:` says:
        // on a sink they would show over the editor's own drawing.
        let tint = match is_sink(&config) {
            true => Some(UIColor::clearColor()),
            // The handles are drawn in it too: a selection color made
            // opaque, as the other phones' handles (`handle_color`).
            false => config
                .caret_color
                .or(config
                    .selection_color
                    .map(nsh_core::selection::handle_color))
                .map(ui_color),
        };
        match &self.editor {
            Editor::Line(field) => {
                if !self.pending_font {
                    field.setFont(Some(&font));
                }
                field.setTextColor(Some(&color));
                field.setTextAlignment(align);
                field.setEnabled(config.editable);
                // SAFETY: a plain setter; `None` restores the default.
                unsafe { field.setTintColor(tint.as_deref()) };
                field.setAttributedPlaceholder(Some(&placeholder_attributed(&config, &font, None)));
                traits(field.as_ref(), &config);
                field.ivars().max_length.set(config.max_length);
                field.ivars().caret_hidden.set(config.caret_hidden);
                field.ivars().sink.set(is_sink(&config));
            }
            Editor::Area { view, placeholder } => {
                if !self.pending_font {
                    view.setFont(Some(&font));
                }
                view.setTextColor(Some(&color));
                view.setTextAlignment(align);
                // UIKit resigns a focused text view whose `editable`
                // changes (nsh#5499: a focused read-only `Editor` turned
                // editable lost the focus): the area takes it back, with
                // the editing and the keyboard of its new state, and the
                // app sees no blur or focus for it. UIKit resigns it inside
                // `setEditable`, so the flag covers it.
                let focused = view.isFirstResponder();
                if view.isEditable() != config.editable {
                    view.ivars().editable_changing.set(true);
                    view.setEditable(config.editable);
                    if focused && !view.isFirstResponder() {
                        view.becomeFirstResponder();
                    }
                    view.ivars().editable_changing.set(false);
                }
                // Turning read-only ends UIKit's editing (and the
                // delegate's focus) while the area keeps the focus; only a
                // focus that could not be taken back is reported.
                if focused || view.isFirstResponder() {
                    view.set_focus(view.isFirstResponder());
                }
                // SAFETY: plain setters (`None` restores the default tint).
                unsafe {
                    view.setTintColor(tint.as_deref());
                    placeholder.setFont(Some(&font));
                    placeholder.setTextColor(Some(
                        &config
                            .placeholder_color
                            .map(ui_color)
                            .unwrap_or_else(UIColor::placeholderTextColor),
                    ));
                }
                placeholder.setNumberOfLines(0);
                // At the text's lines, as its words would be laid out (the
                // paragraph style carries the alignment).
                placeholder.setAttributedText(Some(&placeholder_attributed(
                    &config,
                    &font,
                    Some(&paragraph(lines, align)),
                )));
                traits(view.as_ref(), &config);
                view.ivars().max_length.set(config.max_length);
                view.ivars().caret_hidden.set(config.caret_hidden);
                view.ivars().sink.set(is_sink(&config));
                view.ivars().submit.set(config.submit());
                // A built-in bar of the app's takes the indicator's place;
                // the text still scrolls.
                view.setShowsVerticalScrollIndicator(config.scrollbar_visible);
                view.ivars().scroll_reports.set(config.report_scroll);
                // Reported again once the configuration is applied.
                view.ivars().scroll_reported.set(None);
            }
        }
        if let Some(ivars) = ivars_of(self.editor_view()) {
            ivars.correct_on_press.set(config.correct_on_press);
            ivars.select_on_focus.set(config.select_text_on_focus);
            ivars.paste_max_size.set(config.paste_max_size);
            ivars.floating_listens.set(self.floating_listens);
        }
        crate::mount::mirror(self.editor_view(), config.rtl);
        set_paste(
            self.editor_view(),
            self.paste_listens,
            config.paste_behavior == nsh_core::PasteBehavior::Insert,
        );
        let first = self.config.is_none();
        let auto_focus = config.auto_focus;
        let reports = config.report_scroll;
        self.config = Some(config);
        if lines != self.lines {
            self.lines = lines;
            // The text container's insets.
            self.set_content(self.content);
        }
        // Font setters may reset attributes even when the settings stayed
        // the same. Reapply them to opted-in inputs.
        self.sync_text_attributes(feature_font);
        self.layout_placeholder();
        self.update_placeholder();
        if reload {
            self.reload_keyboard();
        }
        if reports {
            target.input_scrolled(self.editor_view());
        }
        first && auto_focus
    }

    /// Scrolls a text area's text to `y` (`Command::ScrollTo`, a built-in
    /// bar's drags), clamped to what it can scroll.
    pub(crate) fn scroll_to(&self, y: Points, animated: bool) {
        let Editor::Area { view, .. } = &self.editor else {
            return;
        };
        let inset = view.adjustedContentInset();
        let max =
            (view.contentSize().height + inset.bottom - view.bounds().size.height).max(-inset.top);
        let offset = CGPoint::new(
            view.contentOffset().x,
            (y.0 as CGFloat - view.contentInset().top).clamp(-inset.top, max),
        );
        // A change of width the text is not laid out for yet keeps where
        // the app scrolls to; an animated scroll goes through offsets it
        // would take back.
        let resizing = view.ivars().resize.take().is_some();
        view.setContentOffset_animated(offset, animated);
        if resizing && !animated {
            view.ivars().resize.set(Some(view.anchored()));
        }
    }

    /// The input accessory view this input names, if mounted.
    pub(crate) fn accessory(&self) -> Option<NodeId> {
        self.config.as_ref().and_then(|c| c.accessory)
    }

    /// Shows `view` over the keyboard while this input has focus
    /// (`inputAccessoryViewID`); `reload` refreshes a shown keyboard (a new
    /// view or height).
    pub(crate) fn set_accessory(&self, view: Option<&UIView>, reload: bool) {
        let editor = self.editor_view();
        // SAFETY: UITextField and UITextView redeclare `inputAccessoryView`
        // read-write.
        let current: Option<Retained<UIView>> = unsafe { msg_send![editor, inputAccessoryView] };
        let same = match (&current, view) {
            (Some(a), Some(b)) => std::ptr::eq(&**a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            // SAFETY: as above.
            let _: () = unsafe { msg_send![editor, setInputAccessoryView: view] };
        }
        if (!same || reload) && editor.isFirstResponder() {
            editor.reloadInputViews();
        }
    }

    /// Sets the text from JS unless the user typed since JS saw `count`;
    /// during a composition the value waits for it to end. True when it is
    /// dropped as stale now: a selection JS set with it is stale too.
    pub(crate) fn set_value(&mut self, text: &str, count: u32) -> bool {
        // The marked text is read too: the callback reporting a composition
        // that just started may still be queued behind this batch.
        if self.composition.is_some() || marked_text(self.editor_view()).is_some() {
            self.pending = Some((text.to_owned(), count));
            return false;
        }
        self.pending = None;
        count & EDITS != self.count & EDITS || self.apply_value(text, count)
    }

    /// Takes the app's `text`, unless the user typed since JS saw `count`.
    /// Whether keys came as it was set: those edits were first, so the value
    /// is stale, as one that comes after an edit.
    fn apply_value(&mut self, text: &str, count: u32) -> bool {
        if count & EDITS != self.count & EDITS {
            return false;
        }
        let edits = std::mem::replace(&mut self.count, count);
        let old = self.text();
        if old == text {
            return false;
        }
        if let Some(ivars) = ivars_of(self.editor_view()) {
            ivars.under_value.replace(Some(UnderValue {
                text: old,
                selected: match &self.editor {
                    Editor::Line(_) => None,
                    Editor::Area { view, .. } => {
                        // Deprecated for `selectedRanges` (iOS 26), which older
                        // systems lack.
                        #[allow(deprecated)]
                        let NSRange { location, length } = view.selectedRange();
                        Some((location, location.saturating_add(length)))
                    }
                },
                count: edits,
                pending: false,
                typed: false,
            }));
        }
        self.set_text(text);
        self.show_typed_under()
    }

    /// A value is set: shows the text with the keys that came meanwhile, if
    /// any did ([`UnderValue`]). They are reported already.
    fn show_typed_under(&mut self) -> bool {
        let mut typed = false;
        // Another key may come as the text is set again.
        while let Some((text, caret)) = ivars_of(self.editor_view())
            .and_then(|ivars| ivars.under_value.borrow_mut().as_mut()?.take_typed())
        {
            typed = true;
            self.set_text(&text);
            self.select(caret, caret);
        }
        let under = ivars_of(self.editor_view()).and_then(|ivars| ivars.under_value.take());
        if typed && let Some(under) = under {
            self.count = under.count;
        }
        typed
    }

    /// Records the composition `marked` (the marked text, `None` once it
    /// ended); returns the change to report (`composing`, text), if it
    /// changed. The end applies the value JS wrote meanwhile, if JS saw
    /// every edit (a commit that changed the text was reported first).
    pub(crate) fn compose(&mut self, marked: Option<String>) -> Option<(bool, String)> {
        if self.composition == marked {
            if marked.is_none() {
                self.finish_attributes();
            }
            return None;
        }
        self.composition.clone_from(&marked);
        if let Some(text) = marked {
            return Some((true, text));
        }
        if let Some((text, count)) = self.pending.take()
            && self.text() == self.known
        {
            self.apply_value(&text, count);
        }
        self.finish_attributes();
        if self.pending_reload {
            self.reload_keyboard();
        }
        Some((false, String::new()))
    }

    /// Shows the keyboard traits the focused input was given since it
    /// became first responder, the only time UIKit reads them on its own (a
    /// RichEditor's sink stops correcting and capitalizing in a code
    /// block). An IME composition ends first, as for the value and the
    /// locale: the keyboard is not reconfigured under its marked text.
    fn reload_keyboard(&mut self) {
        let view = self.editor_view();
        let focused = view.isFirstResponder();
        let composing = self.composition.is_some() || marked_text(view).is_some();
        self.pending_reload = focused && composing;
        if focused && !composing {
            self.editor_view().reloadInputViews();
        }
    }

    /// Applies locale and explicit kerning to the active editor when changed (or when
    /// `force` is set after replacing text / ending composition). Defers
    /// without mutating attributes or storage while IME marked text is active.
    fn sync_text_attributes(&mut self, force: bool) {
        let Some(config) = self.config.as_ref() else {
            return;
        };
        let kern_off = input_kern_off(config);
        let attributes = (config.locale, kern_off, self.lines);
        if !force && !self.pending_font && self.applied_attributes == Some(attributes) {
            self.pending_attributes = false;
            return;
        }
        if self.composition.is_some() || marked_text(self.editor_view()).is_some() {
            self.pending_attributes = true;
            return;
        }
        if self.pending_font {
            let selected = selection(self.editor_view());
            let font = text::ui_font(&config.style);
            match &self.editor {
                Editor::Line(field) => field.setFont(Some(&font)),
                Editor::Area { view, .. } => view.setFont(Some(&font)),
            }
            self.pending_font = false;
            if let Some((start, end)) = selected
                && selection(self.editor_view()) != selected
            {
                self.select(start, end);
            }
        }
        let kern = (kern_off || self.applied_attributes.is_some_and(|(_, off, _)| off))
            .then_some(kern_off);
        match &self.editor {
            Editor::Line(field) => apply_field_attributes(field, config, kern),
            Editor::Area { view, .. } => apply_text_view_attributes(
                view,
                config.locale,
                kern,
                &paragraph(self.lines, text_alignment(config.align)),
            ),
        }
        self.applied_attributes = Some(attributes);
        self.pending_attributes = false;
    }

    /// Flushes deferred attributes or repairs explicit kerning in typing
    /// attributes, which UIKit can reset on selection changes.
    fn finish_attributes(&mut self) {
        if self.pending_attributes || self.pending_font {
            self.sync_text_attributes(true);
            return;
        }
        if !self.config.as_ref().is_some_and(input_kern_off)
            || self.composition.is_some()
            || marked_text(self.editor_view()).is_some()
        {
            return;
        }
        if let Some(typing) = self.editor.typing_attributes()
            && !typing_matches_kern(&typing, true)
        {
            let updated = NSMutableDictionary::dictionaryWithDictionary(&typing);
            set_kern_attribute(&updated, true);
            self.editor.set_typing_attributes(&updated);
        }
    }

    fn set_text(&mut self, text: &str) {
        self.known = text.to_owned();
        let text = NSString::from_str(text);
        match &self.editor {
            Editor::Line(field) => field.setText(Some(&text)),
            Editor::Area { view, .. } => view.setText(Some(&text)),
        }
        self.sync_text_attributes(true);
        self.update_placeholder();
    }

    /// Where the text goes, relative to the container.
    pub(crate) fn set_content(&mut self, content: Bounds<Points>) {
        self.content = content;
        let bounds = self.container.bounds().size;
        let insets = UIEdgeInsets {
            top: content.origin.y.0 as CGFloat,
            left: content.origin.x.0 as CGFloat,
            bottom: (bounds.height - (content.origin.y.0 + content.size.height.0) as CGFloat)
                .max(0.0),
            right: (bounds.width - (content.origin.x.0 + content.size.width.0) as CGFloat).max(0.0),
        };
        match &self.editor {
            Editor::Line(field) => {
                field.ivars().insets.set(insets);
                field.setNeedsLayout();
            }
            Editor::Area { view, .. } => {
                // At the content box, as every platform's editor is: the
                // scroll view clips its text there, so text scrolled past
                // it never shows in the padding or under the border. Its
                // autoresizing keeps the padding as the input resizes.
                view.ivars().insets.set(insets);
                view.setFrame(CGRect::new(
                    CGPoint::new(content.origin.x.0 as CGFloat, content.origin.y.0 as CGFloat),
                    CGSize::new(
                        content.size.width.0 as CGFloat,
                        content.size.height.0 as CGFloat,
                    ),
                ));
                // [`AreaLines`]' space above the first line and below the
                // last. A negative one is the scroll view's: UIKit counts
                // a text container's as none.
                view.setContentInset(UIEdgeInsets {
                    top: self.lines.top,
                    left: 0.0,
                    bottom: 0.0,
                    right: 0.0,
                });
                view.setTextContainerInset(UIEdgeInsets {
                    top: 0.0,
                    left: 0.0,
                    bottom: self.lines.bottom,
                    right: 0.0,
                });
            }
        }
        self.layout_placeholder();
    }

    /// Sizes the text area's placeholder to its words at the content box's
    /// width. The words come with the configuration and the width with the
    /// content box, in either order: a batch can lay an input out before it
    /// configures it, and a text area that takes a line's place gets the
    /// content box before its words.
    fn layout_placeholder(&self) {
        let Editor::Area { placeholder, .. } = &self.editor else {
            return;
        };
        let width = self.content.size.width.0 as CGFloat;
        placeholder.setFrame(CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(width, self.content.size.height.0 as CGFloat),
        ));
        placeholder.sizeToFit();
        let size = placeholder.frame().size;
        placeholder.setFrame(CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(width, size.height),
        ));
    }

    /// Shows the text area's placeholder while it is empty.
    pub(crate) fn update_placeholder(&self) {
        if let Editor::Area { view, placeholder } = &self.editor {
            placeholder.setHidden(view.text().length() > 0);
        }
    }

    /// Whether the input is another view's sink ([`is_sink`]).
    pub(crate) fn is_sink(&self) -> bool {
        self.config.as_ref().is_some_and(is_sink)
    }

    /// What return does (`submitBehavior`, resolved by the core).
    pub(crate) fn submit(&self) -> SubmitBehavior {
        self.config
            .as_ref()
            .map_or(SubmitBehavior::BlurAndSubmit, InputConfig::submit)
    }
}

/// Sends a one-argument setter without objc2's debug-build signature check:
/// UIKit implements the `UITextInputTraits` setters of text fields by
/// message forwarding, so the check cannot find them on the class.
///
/// # Safety
///
/// `view` must respond to `sel`, which takes one argument of type `A`.
unsafe fn send<A: Copy>(view: &AnyObject, sel: Sel, value: A) {
    // SAFETY: `objc_msgSend` called with the selector's real signature
    // (guaranteed by the caller).
    unsafe {
        let send: unsafe extern "C-unwind" fn(&AnyObject, Sel, A) =
            std::mem::transmute(objc2::ffi::objc_msgSend as unsafe extern "C-unwind" fn());
        send(view, sel, value);
    }
}

fn traits(view: &AnyObject, config: &InputConfig) {
    let keyboard = match config.keyboard {
        KeyboardType::Default if config.visible_password() => UIKeyboardType::ASCIICapable,
        KeyboardType::Default => UIKeyboardType::Default,
        KeyboardType::Number => UIKeyboardType::NumberPad,
        // React Native's `numeric`: digits and a decimal separator.
        KeyboardType::Decimal | KeyboardType::Numeric => UIKeyboardType::DecimalPad,
        KeyboardType::NumbersAndPunctuation => UIKeyboardType::NumbersAndPunctuation,
        KeyboardType::AsciiCapable => UIKeyboardType::ASCIICapable,
        KeyboardType::Email => UIKeyboardType::EmailAddress,
        KeyboardType::Phone => UIKeyboardType::PhonePad,
        KeyboardType::Url => UIKeyboardType::URL,
    };
    let return_key = match config.return_key {
        ReturnKeyType::Default => UIReturnKeyType::Default,
        ReturnKeyType::Done => UIReturnKeyType::Done,
        ReturnKeyType::Go => UIReturnKeyType::Go,
        ReturnKeyType::Next => UIReturnKeyType::Next,
        ReturnKeyType::Search => UIReturnKeyType::Search,
        ReturnKeyType::Send => UIReturnKeyType::Send,
    };
    // A visible password is typed as it is: never capitalized or corrected.
    let password = config.visible_password();
    let capitalize = match config.auto_capitalize {
        _ if password => UITextAutocapitalizationType::None,
        AutoCapitalize::None => UITextAutocapitalizationType::None,
        AutoCapitalize::Sentences => UITextAutocapitalizationType::Sentences,
        AutoCapitalize::Words => UITextAutocapitalizationType::Words,
        AutoCapitalize::Characters => UITextAutocapitalizationType::AllCharacters,
    };
    let appearance = match config.keyboard_appearance {
        KeyboardAppearance::Default => UIKeyboardAppearance::Default,
        KeyboardAppearance::Light => UIKeyboardAppearance::Light,
        KeyboardAppearance::Dark => UIKeyboardAppearance::Dark,
    };
    let correct = if config.auto_correct && !password {
        UITextAutocorrectionType::Default
    } else {
        UITextAutocorrectionType::No
    };
    // Smart quotes, dashes, and the spaces iOS adds or removes around a cut
    // or a paste are corrections too: off with `autoCorrect`.
    let (quotes, dashes, spaces) = if config.auto_correct && !password {
        (
            UITextSmartQuotesType::Default,
            UITextSmartDashesType::Default,
            UITextSmartInsertDeleteType::Default,
        )
    } else {
        (
            UITextSmartQuotesType::No,
            UITextSmartDashesType::No,
            UITextSmartInsertDeleteType::No,
        )
    };
    // A sink's text is drawn by its editor, not by the sink: spelling
    // underlines and inline predictions (iOS 17) would show at the sink
    // instead, on top of the editor's text.
    let sink = is_sink(config);
    let (spelling, predictions) = (
        spell_checking_type(config, sink),
        if sink {
            UITextInlinePredictionType::No
        } else {
            UITextInlinePredictionType::Default
        },
    );
    // SAFETY: UITextField and UITextView adopt UITextInputTraits; each
    // setter takes the NSInteger-backed enum (BOOL, or string) passed here;
    // `inlinePredictionType`, new in iOS 17, only where the view has it.
    unsafe {
        send(view, sel!(setSecureTextEntry:), Bool::new(config.secure));
        send(view, sel!(setKeyboardType:), keyboard.0);
        send(view, sel!(setKeyboardAppearance:), appearance.0);
        send(view, sel!(setReturnKeyType:), return_key.0);
        send(view, sel!(setAutocapitalizationType:), capitalize.0);
        send(view, sel!(setAutocorrectionType:), correct.0);
        send(view, sel!(setSmartQuotesType:), quotes.0);
        send(view, sel!(setSmartDashesType:), dashes.0);
        send(view, sel!(setSmartInsertDeleteType:), spaces.0);
        send(view, sel!(setSpellCheckingType:), spelling.0);
        let predicts: bool = msg_send![view, respondsToSelector: sel!(setInlinePredictionType:)];
        if predicts {
            send(view, sel!(setInlinePredictionType:), predictions.0);
        }
        let content_type =
            content_type(config.auto_fill).map_or(std::ptr::null(), |t| t as *const NSString);
        send(view, sel!(setTextContentType:), content_type);
    }
}

/// Unset leaves the choice to UIKit, which underlines nothing while
/// autocorrection is off (seen on iOS 26.5).
fn spell_checking_type(config: &InputConfig, sink: bool) -> UITextSpellCheckingType {
    if sink || !config.checks_spelling(Os::Ios) {
        UITextSpellCheckingType::No
    } else if config.spell_check.is_some() {
        UITextSpellCheckingType::Yes
    } else {
        UITextSpellCheckingType::Default
    }
}

/// The `textContentType` for `fill`.
fn content_type(fill: AutoFill) -> Option<&'static NSString> {
    use objc2_ui_kit::*;
    // SAFETY: immutable UIKit constants.
    unsafe {
        Some(match fill {
            // An empty type turns autofill off.
            AutoFill::Default => return None,
            AutoFill::Off => return Some(objc2_foundation::ns_string!("")),
            AutoFill::Username => UITextContentTypeUsername,
            AutoFill::Password => UITextContentTypePassword,
            AutoFill::NewPassword => UITextContentTypeNewPassword,
            AutoFill::OneTimeCode => UITextContentTypeOneTimeCode,
            AutoFill::Email => UITextContentTypeEmailAddress,
            AutoFill::Tel => UITextContentTypeTelephoneNumber,
            AutoFill::Name => UITextContentTypeName,
            AutoFill::GivenName => UITextContentTypeGivenName,
            AutoFill::FamilyName => UITextContentTypeFamilyName,
            AutoFill::MiddleName => UITextContentTypeMiddleName,
            AutoFill::Nickname => UITextContentTypeNickname,
            AutoFill::Organization => UITextContentTypeOrganizationName,
            AutoFill::StreetAddress => UITextContentTypeFullStreetAddress,
            AutoFill::AddressLine1 => UITextContentTypeStreetAddressLine1,
            AutoFill::AddressLine2 => UITextContentTypeStreetAddressLine2,
            AutoFill::City => UITextContentTypeAddressCity,
            AutoFill::Region => UITextContentTypeAddressState,
            AutoFill::PostalCode => UITextContentTypePostalCode,
            AutoFill::Country => UITextContentTypeCountryName,
            AutoFill::CreditCardNumber => UITextContentTypeCreditCardNumber,
            AutoFill::CreditCardExpiration => {
                ios17_content_type(c"UITextContentTypeCreditCardExpiration")?
            }
            AutoFill::CreditCardSecurityCode => {
                ios17_content_type(c"UITextContentTypeCreditCardSecurityCode")?
            }
            AutoFill::CreditCardName => ios17_content_type(c"UITextContentTypeCreditCardName")?,
            AutoFill::Url => UITextContentTypeURL,
            AutoFill::Birthdate => ios17_content_type(c"UITextContentTypeBirthdate")?,
        })
    }
}

/// The UIKit constant `name`, which exists from iOS 17 on; `None` before.
///
/// Looked up at run time: naming the `objc2_ui_kit` static is a strong import,
/// and dyld then refuses to start the app on iOS 15 and 16, whether or not an
/// input uses it. See `docs/dev/pitfalls.md`.
fn ios17_content_type(name: &CStr) -> Option<&'static NSString> {
    // SAFETY: the symbol, when present, is UIKit's immutable
    // `NSString *const`, set for the life of the process.
    unsafe {
        let symbol = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
        (symbol as *const *const NSString)
            .as_ref()
            .and_then(|constant| constant.as_ref())
    }
}

fn language_attr_key() -> Retained<NSAttributedStringKey> {
    // Toll-free bridged with CoreText's kCTLanguageAttributeName.
    NSString::from_str("NSLanguage")
}

// UIKit inputs do not currently apply letterSpacing. Preserve that behavior;
// only add the explicit disable-kerning attribute at zero spacing.
fn input_kern_off(config: &InputConfig) -> bool {
    config.style.letter_spacing == Points::ZERO
        && config.style.font_feature_settings.get(*b"kern") == Some(0)
}

/// Whether every character in `attr` already carries `NSLanguage` matching
/// `wanted` (`None` meaning absent).
fn attributed_matches_language(
    attr: &NSAttributedString,
    key: &NSAttributedStringKey,
    wanted: Option<&NSString>,
) -> bool {
    attributed_matches(attr, key, |current| match (current, wanted) {
        (None, None) => true,
        (Some(found), Some(expected)) => found.downcast_ref::<NSString>() == Some(expected),
        _ => false,
    })
}

fn attributed_matches(
    attr: &NSAttributedString,
    key: &NSAttributedStringKey,
    matches: impl Fn(Option<&AnyObject>) -> bool,
) -> bool {
    let len = attr.length();
    let mut index = 0;
    while index < len {
        let mut effective = NSRange::new(0, 0);
        // SAFETY: `index < len` and `effective` is a valid writable out-pointer.
        let current = unsafe { attr.attribute_atIndex_effectiveRange(key, index, &mut effective) };
        if !matches(current.as_deref()) {
            return false;
        }
        index = effective
            .location
            .saturating_add(effective.length)
            .max(index + 1);
    }
    true
}

fn attributed_matches_kern(attr: &NSAttributedString, off: bool) -> bool {
    // SAFETY: immutable UIKit attribute key.
    attributed_matches(attr, unsafe { NSKernAttributeName }, |current| {
        kern_matches(current, off)
    })
}

fn kern_matches(current: Option<&AnyObject>, off: bool) -> bool {
    if off {
        current
            .and_then(|v| v.downcast_ref::<NSNumber>())
            .is_some_and(|v| v.doubleValue() == 0.0)
    } else {
        current.is_none()
    }
}

/// Applies locale and explicit kerning to a single-line `UITextField`. Caller must ensure
/// no IME marked text is active (`setDefaultTextAttributes:` updates existing
/// text as well as subsequent typing).
fn apply_field_attributes(field: &UITextField, config: &InputConfig, kern: Option<bool>) {
    let key = language_attr_key();
    let wanted = config.locale.map(|l| NSString::from_str(l.as_str()));
    let sel = selection(field.as_ref());
    let defaults = NSMutableDictionary::dictionaryWithDictionary(&field.defaultTextAttributes());
    // SAFETY: `NSLanguage` is a valid CoreText/UIKit attribute key taking an `NSString`.
    unsafe {
        match &wanted {
            Some(value) => defaults.insert(&*key, &**value),
            None => defaults.removeObjectForKey(&*key),
        }
        if let Some(off) = kern {
            set_kern_attribute(&defaults, off);
        }
        field.setDefaultTextAttributes(&defaults);
    }
    if !config.secure
        && let Some(current) = field.attributedText()
        && current.length() > 0
        && (!attributed_matches_language(&current, &key, wanted.as_deref())
            || kern.is_some_and(|off| !attributed_matches_kern(&current, off)))
    {
        let mutable = NSMutableAttributedString::initWithAttributedString(
            NSMutableAttributedString::alloc(),
            &current,
        );
        let range = NSRange::new(0, mutable.length());
        // SAFETY: `range` covers `mutable`; `NSLanguage` takes an `NSString`.
        unsafe {
            match &wanted {
                Some(value) => mutable.addAttribute_value_range(&key, value, range),
                None => mutable.removeAttribute_range(&key, range),
            }
        }
        if let Some(off) = kern {
            set_storage_kern(&mutable, range, off);
        }
        field.setAttributedText(Some(&mutable));
    }
    if let Some((a, b)) = sel {
        set_selection(field.as_ref(), a, b);
    }
    // Restoring selection can reset typing attributes.
    if let Some(typing) = field.typingAttributes() {
        let updated = NSMutableDictionary::dictionaryWithDictionary(&typing);
        // SAFETY: same valid key/value types as above.
        unsafe {
            match &wanted {
                Some(value) => updated.insert(&*key, &**value),
                None => updated.removeObjectForKey(&*key),
            }
            if let Some(off) = kern {
                set_kern_attribute(&updated, off);
            }
            field.setTypingAttributes(Some(&updated));
        }
    }
}

/// How a text area lays out its lines: as tall as the core measures the
/// input (its first line, then each next one a pitch below), which sizes an
/// input as tall as its text. TextKit's own lines are the font's unrounded
/// line height (19.09 pt for the 16 pt system font, where CoreText's is 19)
/// and never take `lineHeight`: the text outgrew such a box by a point at
/// one line, so it scrolled and bounced under a swipe, and a taller
/// `lineHeight` left the text packed at the top of its box.
///
/// Each line is as tall as the core's first: a fragment of the paragraph's
/// minimum and maximum line height, and the font's leading that TextKit
/// adds below it, `font`'s also under text drawn in a fallback font. Without
/// a `lineHeight`, the core steps the lines after the first of a font with a
/// leading (Hiragino Sans) that much further apart; TextKit's lines stay that
/// much closer, as spacing between them would also go under an empty text
/// view's line and make it outgrow its box.
///
/// TextKit sets the glyphs on the bottom of their fragment, where the core
/// centers them in their line: `top` (negative) lifts them by half the
/// line's space over the font's, and `bottom` gives the last line that space
/// back, with what the core's first line has over its pitch. A `lineHeight`
/// below the font's clips the glyphs at the top, as AppKit's text view does,
/// where the core centers them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct AreaLines {
    /// A line fragment's height.
    fragment: CGFloat,
    /// The scroll view's inset above the first line.
    top: CGFloat,
    /// The text container's inset below the last line.
    bottom: CGFloat,
}

impl AreaLines {
    /// Lines of `style`, whose font is `font`.
    fn new(style: &ResolvedTextStyle, font: &UIFont) -> AreaLines {
        use nsh_core::{AttributedText, TextEngine as _};

        // Measured as the core measures the input, so that they agree for
        // any font: CoreText steps the lines of some (Helvetica: 20 pt at
        // 16 pt) further apart than their ascender and descender.
        let engine = text::CoreTextEngine::default();
        let height = |value: &str, style: ResolvedTextStyle| {
            let mut text = AttributedText::default();
            text.push(value, style);
            engine.measure(&engine.prepare(&text), None).height.0 as CGFloat
        };
        let first = height("A", *style);
        let pitch = height("A\nA", *style) - first;
        let natural = height(
            "A",
            ResolvedTextStyle {
                line_height: Points::ZERO,
                line_height_multiple: 0.0,
                ..*style
            },
        );
        let line = first.min(pitch);
        let lift = ((line - natural) / 2.0).max(0.0);
        // SAFETY: a plain getter of a valid font.
        let leading = unsafe { font.leading() };
        AreaLines {
            fragment: line - leading,
            top: -lift,
            // In whole points, as UIKit rounds the content size up to them: a
            // text as tall as its box would scroll by the rest.
            bottom: first - line + lift.floor(),
        }
    }
}

/// A text area's paragraph style: its alignment and [`AreaLines`].
fn paragraph(lines: AreaLines, align: NSTextAlignment) -> Retained<NSParagraphStyle> {
    let style = NSMutableParagraphStyle::new();
    style.setAlignment(align);
    style.setMinimumLineHeight(lines.fragment);
    style.setMaximumLineHeight(lines.fragment);
    Retained::into_super(style)
}

fn text_alignment(align: TextAlign) -> NSTextAlignment {
    match align {
        // Natural follows the editor's (mirrored) direction.
        TextAlign::Auto => NSTextAlignment::Natural,
        TextAlign::Left | TextAlign::Justify => NSTextAlignment::Left,
        TextAlign::Center => NSTextAlignment::Center,
        TextAlign::Right => NSTextAlignment::Right,
    }
}

/// Applies locale, explicit kerning and `paragraph` to a multiline
/// `UITextView`'s typing attributes and existing `textStorage`. Caller must
/// ensure no IME marked text is active.
fn apply_text_view_attributes(
    view: &UITextView,
    locale: Option<nsh_core::platform::Locale>,
    kern: Option<bool>,
    paragraph: &NSParagraphStyle,
) {
    let key = language_attr_key();
    let wanted = locale.map(|l| NSString::from_str(l.as_str()));
    let storage = view.textStorage();
    let len = storage.length();
    if len > 0 {
        let range = NSRange::new(0, len);
        let mut effective = NSRange::new(0, 0);
        // SAFETY: `range` is within storage bounds; the paragraph style
        // attribute takes an `NSParagraphStyle`.
        unsafe {
            let current = storage.attribute_atIndex_longestEffectiveRange_inRange(
                NSParagraphStyleAttributeName,
                0,
                &mut effective,
                range,
            );
            let same = current
                .as_deref()
                .and_then(|current| current.downcast_ref::<NSParagraphStyle>())
                .is_some_and(|current| current == paragraph);
            if effective != range || !same {
                storage.addAttribute_value_range(NSParagraphStyleAttributeName, paragraph, range);
            }
        }
    }
    if len > 0 && !attributed_matches_language(&storage, &key, wanted.as_deref()) {
        let range = NSRange::new(0, len);
        // SAFETY: `range` is within storage bounds; `key` is `NSLanguage`.
        unsafe {
            match &wanted {
                Some(value) => storage.addAttribute_value_range(&key, value, range),
                None => storage.removeAttribute_range(&key, range),
            }
        }
    }
    if let Some(off) = kern
        && len > 0
        && !attributed_matches_kern(&storage, off)
    {
        set_storage_kern(&storage, NSRange::new(0, len), off);
    }
    let typing = NSMutableDictionary::dictionaryWithDictionary(&view.typingAttributes());
    // SAFETY: `NSLanguage` is a valid CoreText/UIKit attribute key taking an `NSString`.
    unsafe {
        match &wanted {
            Some(value) => typing.insert(&*key, &**value),
            None => typing.removeObjectForKey(&*key),
        }
        if let Some(off) = kern {
            set_kern_attribute(&typing, off);
        }
        typing.insert(NSParagraphStyleAttributeName, paragraph);
        view.setTypingAttributes(&typing);
    }
}

fn typing_matches_kern(typing: &NSDictionary<NSAttributedStringKey, AnyObject>, off: bool) -> bool {
    // SAFETY: immutable UIKit attribute key.
    kern_matches(
        typing
            .objectForKey(unsafe { NSKernAttributeName })
            .as_deref(),
        off,
    )
}

fn set_kern_attribute(
    attributes: &NSMutableDictionary<NSAttributedStringKey, AnyObject>,
    off: bool,
) {
    // SAFETY: NSKernAttributeName takes an NSNumber.
    unsafe {
        if off {
            attributes.insert(NSKernAttributeName, &*NSNumber::new_f64(0.0));
        } else {
            attributes.removeObjectForKey(NSKernAttributeName);
        }
    }
}

fn set_storage_kern(storage: &NSMutableAttributedString, range: NSRange, off: bool) {
    // SAFETY: callers pass a range covering storage; NSKernAttributeName takes an NSNumber.
    unsafe {
        if off {
            storage.addAttribute_value_range(NSKernAttributeName, &NSNumber::new_f64(0.0), range);
        } else {
            storage.removeAttribute_range(NSKernAttributeName, range);
        }
    }
}

fn placeholder_attributed(
    config: &InputConfig,
    font: &objc2_ui_kit::UIFont,
    paragraph: Option<&NSParagraphStyle>,
) -> Retained<NSAttributedString> {
    let color = config
        .placeholder_color
        .map(ui_color)
        .unwrap_or_else(UIColor::placeholderTextColor);
    let attributes = NSMutableDictionary::<NSAttributedStringKey, AnyObject>::new();
    // SAFETY: immutable UIKit/CoreText attribute keys with values of their
    // documented types (UIFont, UIColor, NSString).
    unsafe {
        attributes.insert(NSFontAttributeName, font);
        attributes.insert(NSForegroundColorAttributeName, &color);
        if let Some(paragraph) = paragraph {
            attributes.insert(NSParagraphStyleAttributeName, paragraph);
        }
        if input_kern_off(config) {
            set_kern_attribute(&attributes, true);
        }
        if let Some(locale) = config.locale {
            let key = language_attr_key();
            let value = NSString::from_str(locale.as_str());
            attributes.insert(&*key, &*value);
        }
    }
    // SAFETY: a string and a dictionary of valid attributes.
    unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(&config.placeholder),
            Some(&attributes),
        )
    }
}

fn ui_color(color: Color) -> Retained<UIColor> {
    let (r, g, b, a) = color.to_f64();
    UIColor::colorWithRed_green_blue_alpha(r, g, b, a)
}

/// The text a sink ([`is_sink`]) stands for, as its editor gives it in the
/// input's accessibility value ([`nsh_core::AccessibilityValue::text_selection`],
/// nsh#5292): accessibility clients read the sink as the text box its
/// parent is, with the editor's text, selection and selection's rects. The
/// sink's own text and `UITextInput` stay the keyboard's.
pub(crate) struct SinkText {
    /// The editor's text.
    value: std::sync::Arc<str>,
    /// What answers clients' ranged reads ([`SinkMirror`]).
    mirror: Retained<SinkMirror>,
}

/// A text view that is never shown nor focused, holding a sink's editor
/// text and selection: the sink's `accessibilityTextInputResponder`, which
/// UIKit's accessibility reads a range's text and bounds through
/// (`_accessibilityBoundsForRange:` asks it for `selectionRectsForRange:`,
/// converted from its `textInputView`). The keyboard keeps the sink's own
/// `UITextInput`, whose text is only the context before the caret.
pub(crate) struct SinkMirrorIvars {
    /// The input's outer view: the selection's rects are relative to it.
    input: RefCell<Weak<UIView>>,
    /// The selection, UTF-16 offsets into the text.
    selection: Cell<(u32, u32)>,
    /// The selection's rects, in the input's coordinates.
    rects: RefCell<Vec<CGRect>>,
}

define_class!(
    /// See [`SinkMirrorIvars`].
    #[unsafe(super(UITextView, UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SinkMirrorIvars]
    pub(crate) struct SinkMirror;

    impl SinkMirror {
        /// Rects are given in the input's coordinates.
        #[unsafe(method_id(textInputView))]
        fn text_input_view(&self) -> Retained<UIView> {
            match self.ivars().input.borrow().load() {
                Some(input) => input,
                // SAFETY: calling the superclass implementation.
                None => unsafe { msg_send![super(self), textInputView] },
            }
        }

        #[unsafe(method_id(selectionRectsForRange:))]
        fn selection_rects(&self, range: &UITextRange) -> Retained<NSArray<UITextSelectionRect>> {
            // SAFETY: a main-thread-only class: UIKit calls it there.
            let mtm = unsafe { MainThreadMarker::new_unchecked() };
            let rects = self.rects_for(range);
            let last = rects.len().saturating_sub(1);
            let rects: Vec<_> = rects
                .into_iter()
                .enumerate()
                .map(|(i, r)| crate::text_selection::SelectionRect::line(mtm, r, i == 0, i == last))
                .collect();
            NSArray::from_retained_slice(&rects)
        }

        #[unsafe(method(firstRectForRange:))]
        fn first_rect(&self, range: &UITextRange) -> CGRect {
            self.rects_for(range).first().copied().unwrap_or(NULL_RECT)
        }
    }
);

impl SinkMirror {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SinkMirrorIvars {
            input: RefCell::default(),
            selection: Cell::new((0, 0)),
            rects: RefCell::default(),
        });
        // SAFETY: UITextView's designated initializer.
        unsafe {
            msg_send![super(this), initWithFrame: CGRect::ZERO, textContainer: Option::<&AnyObject>::None]
        }
    }

    /// The selection's rects for the selection itself or an empty range at
    /// either of its ends (what a client asks to draw by the caret), else
    /// none: the editor gives no rects for other text.
    fn rects_for(&self, range: &UITextRange) -> Vec<CGRect> {
        let start = self.beginningOfDocument();
        let from = self.offsetFromPosition_toPosition(&start, &range.start());
        let to = self.offsetFromPosition_toPosition(&start, &range.end());
        let (a, b) = self.ivars().selection.get();
        let (a, b) = (a as isize, b as isize);
        let at = (from == a && to == b) || (from == to && (from == a || from == b));
        if at {
            self.ivars().rects.borrow().clone()
        } else {
            Vec::new()
        }
    }
}

/// A sink's frame for accessibility clients: the text box it types into,
/// its outer view's parent, on screen.
fn sink_frame(ivars: &InputIvars) -> Option<CGRect> {
    let text = ivars.sink_text.borrow();
    let input = text.as_ref()?.mirror.ivars().input.borrow().load()?;
    let parent = input.superview()?;
    Some(objc2_ui_kit::UIAccessibilityConvertFrameToScreenCoordinates(parent.bounds(), &parent))
}

impl Input {
    /// What the input's hint is made of ([`hint`]), from its accessibility
    /// properties.
    pub(crate) fn set_accessibility_help(&self, from: &nsh_core::Accessibility) {
        if let Some(ivars) = ivars_of(self.editor_view()) {
            let mut help = nsh_core::Accessibility {
                description: from.description.clone(),
                hint: from.hint.clone(),
                ..Default::default()
            };
            help.state.invalid = from.state.invalid;
            help.state.required = from.state.required;
            ivars.help.replace(help);
        }
    }

    /// What the sink stands for to accessibility clients, from the input's
    /// accessibility value ([`SinkText`]); `None` for any other input.
    pub(crate) fn set_accessibility_value(
        &self,
        mtm: MainThreadMarker,
        value: Option<&nsh_core::AccessibilityValue>,
    ) {
        let Some(ivars) = ivars_of(self.editor_view()) else {
            return;
        };
        let given = value.and_then(|v| {
            Some((
                v.text.clone()?,
                v.text_selection?,
                v.text_selection_rects.clone(),
            ))
        });
        let Some((text, selection, rects)) = given else {
            ivars.sink_text.replace(None);
            return;
        };
        // Updated outside the borrow: UIKit's accessibility may read the
        // sink while the mirror changes.
        let current = ivars.sink_text.borrow_mut().take();
        let mirror = match current {
            Some(t) => t.mirror,
            None => SinkMirror::new(mtm),
        };
        mirror
            .ivars()
            .input
            .replace(Weak::from_retained(&self.container));
        if mirror.text().to_string() != *text {
            mirror.setText(Some(&NSString::from_str(&text)));
        }
        // Within the text: UIKit raises for a range past its end.
        let len = text.encode_utf16().count() as u32;
        let (a, b) = (
            selection.0.min(selection.1).min(len),
            selection.0.max(selection.1).min(len),
        );
        mirror.ivars().selection.set((a, b));
        // Deprecated for `selectedRanges` (iOS 26), which older systems lack.
        #[allow(deprecated)]
        mirror.setSelectedRange(NSRange::new(a as usize, (b - a) as usize));
        mirror.ivars().rects.replace(
            rects
                .iter()
                .map(|r| {
                    CGRect::new(
                        CGPoint::new(r.origin.x.0 as CGFloat, r.origin.y.0 as CGFloat),
                        CGSize::new(r.size.width.0 as CGFloat, r.size.height.0 as CGFloat),
                    )
                })
                .collect(),
        );
        ivars.sink_text.replace(Some(SinkText {
            value: text,
            mirror,
        }));
    }
}

/// Whether an input draws no caret and no text: another view's sink for
/// typed text and input methods (an editor's), which draws them itself.
fn is_sink(config: &InputConfig) -> bool {
    config.caret_hidden && config.style.color.is_transparent()
}

/// `CGRectNull`, which objc2-core-foundation leaves out.
const NULL_RECT: CGRect = CGRect::new(
    CGPoint::new(CGFloat::INFINITY, CGFloat::INFINITY),
    CGSize::ZERO,
);

/// The rect a sink ([`is_sink`]) gives for its text (`firstRectForRange:`):
/// none, as its editor draws the text elsewhere than the sink's own layout,
/// a point wide. UIKit anchors the keyboard's autocorrection prompt to it
/// (on iOS 26 a highlight over the word it will correct), which would show
/// lines above the editor's caret; the keyboard's bar still offers the
/// correction. While an input method composes it is the sink itself
/// ([`composing_sink_rect`]).
///
/// UIKit asks once it has a correction to show, a quarter of a second after
/// the last letter, which is how NSH knows of one ([`PendingCorrection`]).
fn sink_text_rect(view: &UIView, ivars: &InputIvars) -> Option<CGRect> {
    if hides_text_rect(ivars.sink.get(), marked_text(view).is_some()) {
        PendingCorrection::wait(view);
        return Some(NULL_RECT);
    }
    composing_sink_rect(view, ivars)
}

/// Where a sink's marked text and caret are to an input method, which puts
/// its candidates by them (above them, with a hardware keyboard on an
/// iPad): the whole sink, which the editor keeps at its own caret. In the
/// sink's own layout every letter is a line, and the text scrolls up by one
/// with each: the candidates would climb the screen as the word grows.
fn composing_sink_rect(view: &UIView, ivars: &InputIvars) -> Option<CGRect> {
    (ivars.sink.get() && marked_text(view).is_some()).then(|| view.bounds())
}

/// The caret of an input that hides it: without a size, so nothing draws, at
/// the corner of what the input shows. UIKit puts things by it (the badge of
/// the input language on an iPad), and the rect is in the scrolled content:
/// at zero it would lie above the input by as much as the text has scrolled.
/// Not where the caret would be: UIKit asks at every key, and finding that
/// place lays the text out. A composing sink's is the sink itself
/// ([`composing_sink_rect`]).
fn hidden_caret_rect(view: &UIView, ivars: &InputIvars) -> CGRect {
    composing_sink_rect(view, ivars)
        .unwrap_or_else(|| CGRect::new(view.bounds().origin, CGSize::ZERO))
}

/// A correction the keyboard has for the last word of a sink, as UIKit asked
/// where to show it ([`sink_text_rect`]).
struct PendingCorrectionIvars {
    sink: Weak<UIView>,
    /// The sink's text then.
    text: Option<Retained<NSString>>,
}

define_class!(
    /// Has the keyboard make its correction as the next touch in the sink's
    /// window ends, so that what was touched finds the corrected word: a Send
    /// button, a menu's item, a tab. In a field that shows its text UIKit does so
    /// itself, by the prompt over the word.
    ///
    /// It recognizes nothing and holds no touch back. The bar over the
    /// keyboard is in a window of its own: a press there leaves the word alone,
    /// in a field too.
    #[unsafe(super(UIGestureRecognizer, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PendingCorrectionIvars]
    struct PendingCorrection;

    impl PendingCorrection {
        #[unsafe(method(touchesEnded:withEvent:))]
        fn touches_ended(&self, _touches: &NSSet<UITouch>, _event: &UIEvent) {
            self.make();
            self.fail();
        }

        /// A held finger that opens a menu, say: the next touch makes it.
        #[unsafe(method(touchesCancelled:withEvent:))]
        fn touches_cancelled(&self, _touches: &NSSet<UITouch>, _event: &UIEvent) {
            self.fail();
        }

        #[unsafe(method(canBePreventedByGestureRecognizer:))]
        fn can_be_prevented(&self, _other: &UIGestureRecognizer) -> bool {
            false
        }
    }
);

impl PendingCorrection {
    /// Waits in the window of `sink`, in place of the last one there.
    fn wait(sink: &UIView) {
        let Some(window) = sink.window() else {
            return;
        };
        if let Some(last) = Self::of(&window) {
            window.removeGestureRecognizer(&last);
        }
        window.addGestureRecognizer(&Self::new(sink, sink.mtm()));
    }

    fn new(sink: &UIView, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PendingCorrectionIvars {
            sink: Weak::new(sink),
            text: text_of(sink),
        });
        // SAFETY: the designated initializer, without an action.
        let this: Retained<Self> = unsafe {
            msg_send![super(this), initWithTarget: Option::<&NSObject>::None, action: Option::<Sel>::None]
        };
        this.setDelaysTouchesEnded(false);
        this
    }

    /// The one that waits in `window`.
    fn of(window: &UIWindow) -> Option<Retained<Self>> {
        let recognizers = window.gestureRecognizers()?;
        recognizers.iter().find_map(|r| r.downcast().ok())
    }

    /// Has the keyboard make it: the keyboard finishes the word when it hears
    /// that the caret moves. It hears so only for a correction it still has: it
    /// takes milliseconds, and a Korean keyboard, which corrects nothing, would
    /// end the syllable being typed.
    ///
    /// A press while the sink's editor has a list open is the list's: the
    /// correction waits for the next one.
    fn make(&self) {
        let ivars = self.ivars();
        if let Some(sink) = ivars.sink.load() {
            if ivars_of(&sink).is_some_and(|sink| !sink.correct_on_press.get()) {
                return;
            }
            if still_corrects(&sink, ivars.text.as_deref()) {
                // SAFETY: UITextField and UITextView adopt UITextInput, whose
                // `inputDelegate` is the keyboard's (nil without the focus).
                unsafe {
                    let keyboard: Option<Retained<AnyObject>> = msg_send![&sink, inputDelegate];
                    if let Some(keyboard) = keyboard {
                        let _: () = msg_send![&keyboard, selectionWillChange: &*sink];
                        let _: () = msg_send![&keyboard, selectionDidChange: &*sink];
                    }
                }
            }
        }
        if let Some(window) = self.view() {
            window.removeGestureRecognizer(self);
        }
    }

    /// Is done with this touch, and ready for the next one.
    fn fail(&self) {
        // SAFETY: `setState:` is the subclass API of UIGestureRecognizer.
        let _: () = unsafe { msg_send![self, setState: UIGestureRecognizerState::Failed] };
    }
}

/// VoiceOver is about to press `view`, which sends no touch
/// ([`PendingCorrection`]).
pub(crate) fn correct_before_press(view: &UIView) {
    if let Some(correction) = view
        .window()
        .and_then(|window| PendingCorrection::of(&window))
    {
        correction.make();
    }
}

/// Whether the keyboard may still have the correction it had for `text` in
/// `sink`: the text is the same, and no input method composes in it (one may
/// convert a word that stands there).
fn still_corrects(sink: &UIView, text: Option<&NSString>) -> bool {
    marked_text(sink).is_none() && text_of(sink).as_deref() == text
}

/// Whether an input gives no rect for its text: a sink, unless an input
/// method composes in it ([`sink_text_rect`]).
fn hides_text_rect(sink: bool, composing: bool) -> bool {
    sink && !composing
}

/// Whether `new` changes what [`traits`] gives the keyboard. UIKit reads a
/// text view's traits when it becomes first responder: a focused input
/// shows new ones once its keyboard is reloaded. `secure` is left out: a
/// password shown or hidden as it is typed keeps the keyboard it is typed
/// on.
fn keyboard_traits_changed(old: &InputConfig, new: &InputConfig) -> bool {
    old.keyboard != new.keyboard
        || old.keyboard_appearance != new.keyboard_appearance
        || old.return_key != new.return_key
        || old.auto_capitalize != new.auto_capitalize
        || old.auto_correct != new.auto_correct
        || old.spell_check != new.spell_check
        || old.auto_fill != new.auto_fill
        || is_sink(old) != is_sink(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_typed_as_a_value_is_set_edit_the_text_before_it() {
        let under = |text: &str, selected| UnderValue {
            text: text.to_owned(),
            selected,
            count: 0,
            pending: false,
            typed: false,
        };
        // "a", "b" and Backspace, in a view with its caret at `shown`.
        let typed = |text: &str, selected, mut shown: usize| {
            let mut under = under(text, selected);
            for key in ["a", "b"] {
                let units = key.encode_utf16().collect();
                under.edit(NSRange::new(shown, 0), units, (shown, shown));
                shown += 1;
            }
            let range = under.edit(NSRange::new(shown - 1, 1), Vec::new(), (shown, shown));
            (under.text, range.location, under.selected)
        };
        // A field shows the old text meanwhile.
        let onea = ("onea".to_owned(), 4, Some((4, 4)));
        assert_eq!(typed("one", None, 3), onea);
        // A text view has the new one, with the old caret.
        assert_eq!(typed("one", Some((3, 3)), 3), onea);
        // Emptied: the caret went to its end.
        assert_eq!(typed("one", Some((3, 3)), 0), onea);
        // Shown again over a longer value.
        assert_eq!(
            typed("o😀e", Some((3, 3)), 9),
            ("o😀ae".to_owned(), 4, Some((4, 4)))
        );
        // Over a selection an emptied view has no more.
        assert_eq!(
            typed("hello", Some((1, 5)), 0),
            ("ha".to_owned(), 2, Some((2, 2)))
        );

        // Backspace by the new text takes a whole character of the old one.
        let mut emoji = under("hi😀", Some((4, 4)));
        emoji.edit(NSRange::new(3, 1), Vec::new(), (4, 4));
        assert_eq!(emoji.text, "hi");
        // A word before the caret, longer than what the old text has there.
        let mut word = under("hello", Some((4, 4)));
        word.edit(NSRange::new(3, 6), Vec::new(), (9, 9));
        assert_eq!(word.text, "o");
    }

    /// On iOS 17 and later, the kinds looked up at run time are UIKit's own
    /// constants, as if named directly.
    #[test]
    fn ios_17_content_types_resolve_to_uikits_constants() {
        use objc2_ui_kit::{
            UITextContentTypeBirthdate, UITextContentTypeCreditCardExpiration,
            UITextContentTypeCreditCardName, UITextContentTypeCreditCardSecurityCode,
        };

        // SAFETY: immutable UIKit constants.
        let expected = unsafe {
            [
                (
                    AutoFill::CreditCardExpiration,
                    UITextContentTypeCreditCardExpiration,
                ),
                (
                    AutoFill::CreditCardSecurityCode,
                    UITextContentTypeCreditCardSecurityCode,
                ),
                (AutoFill::CreditCardName, UITextContentTypeCreditCardName),
                (AutoFill::Birthdate, UITextContentTypeBirthdate),
            ]
        };
        for (fill, constant) in expected {
            let found = content_type(fill).unwrap_or_else(|| panic!("{fill:?} has no type"));
            assert!(std::ptr::eq(found, constant), "{fill:?}");
        }
    }

    /// A constant the running system does not have leaves the type unset.
    #[test]
    fn a_missing_content_type_is_none() {
        assert!(ios17_content_type(c"UITextContentTypeThatDoesNotExist").is_none());
    }

    #[test]
    fn a_keyboards_change_is_backspaces_and_text() {
        for (word, text, change) in [
            ("", "ㅎ", (0, "ㅎ")),
            ("ㅎ", "하", (1, "하")),
            ("안하", "안한", (1, "한")),
            ("한", "한ㄱ", (0, "ㄱ")),
            ("tieng", "tiếng", (3, "ếng")),
            ("ghar", "घर ", (4, "घर ")),
            ("ab", "a", (1, "")),
            // One emoji of two characters.
            ("a👍🏽", "a", (1, "")),
            // A word at once.
            ("a long", "a ", (4, "")),
        ] {
            assert_eq!(edit(word, text), change, "{word:?} to {text:?}");
        }
    }

    /// A sink gives no rect for its text, so the keyboard's autocorrection
    /// prompt is not drawn at its point-wide layout; an input method's
    /// candidates are still placed by its marked text.
    #[test]
    fn a_sink_gives_no_text_rect_unless_an_input_method_composes() {
        assert!(hides_text_rect(true, false));
        assert!(!hides_text_rect(true, true));
        assert!(!hides_text_rect(false, false));
    }

    /// UIKit puts the badge of the input language by the caret: a hidden one
    /// has no size, and lies in the part of the text that shows, not at the
    /// start of what scrolled (#9188).
    #[test]
    fn a_hidden_caret_lies_within_a_scrolled_input() {
        // SAFETY: the view is made, used and dropped on this thread alone,
        // outside any window, as in the tests above.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let area = Area::new(mtm);
        area.setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(120.0, 44.0)));
        area.setText(Some(&NSString::from_str(&"line\n".repeat(20))));
        area.setContentOffset(CGPoint::new(0.0, 100.0));
        // SAFETY: UITextView adopts UITextInput: its last position, and the
        // rect of the caret there as UIKit asks for it and as it is drawn.
        let end: Retained<AnyObject> = unsafe { msg_send![&area, endOfDocument] };
        let asked = || -> CGRect { unsafe { msg_send![&area, caretRectForPosition: &*end] } };
        let drawn: CGRect = unsafe { msg_send![&area, nshCaretRectForPosition: &*end] };
        assert_eq!(asked(), drawn);
        assert!(drawn.origin.y > 100.0);

        area.ivars().caret_hidden.set(true);
        let corner = CGRect::new(area.bounds().origin, CGSize::ZERO);
        assert_eq!(corner.origin.y, 100.0);
        assert_eq!(asked(), corner);
        area.ivars().sink.set(true);
        assert_eq!(asked(), corner);
    }

    /// Only an input without a caret and with transparent text is a sink:
    /// an app's `caret={false}` input keeps its selection's tint.
    #[test]
    // InputConfig is non-exhaustive outside nsh-core.
    #[allow(clippy::field_reassign_with_default)]
    fn only_an_input_without_caret_or_text_is_a_sink() {
        let mut c = InputConfig::default();
        c.caret_hidden = true;
        c.style.color = Color::TRANSPARENT;
        assert!(is_sink(&c));
        c.style.color = Color::BLACK;
        assert!(!is_sink(&c));
        c.style.color = Color::TRANSPARENT;
        c.caret_hidden = false;
        assert!(!is_sink(&c));
    }

    /// A touch makes only the correction of the text a sink still holds: a
    /// Korean syllable typed since, for which UIKit has none, is left to be
    /// typed on.
    #[test]
    fn a_touch_makes_only_the_correction_of_the_text_a_sink_holds() {
        // SAFETY: the views are made, used and dropped on this thread alone,
        // outside any window, as in the tests above.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let (field, area) = (Field::new(mtm), Area::new(mtm));
        let views: [&UIView; 2] = [&field, &area];
        for view in views {
            let corrects = |text: &str| {
                // SAFETY: UITextField and UITextView declare `text`.
                let _: () = unsafe { msg_send![view, setText: &*NSString::from_str(text)] };
                still_corrects(view, Some(&NSString::from_str("recieve")))
            };
            assert!(corrects("recieve"));
            assert!(!corrects("receive 하"));
        }
    }

    /// A press while the sink's editor has a list open makes no correction and
    /// leaves it to the next one.
    #[test]
    fn a_correction_waits_for_an_open_list() {
        // SAFETY: as in the test above.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let (sink, window) = (Area::new(mtm), UIView::new(mtm));
        let correction = PendingCorrection::new(&sink, mtm);
        window.addGestureRecognizer(&correction);
        for (list, waits) in [(true, true), (true, true), (false, false)] {
            sink.ivars().correct_on_press.set(!list);
            correction.make();
            assert_eq!(correction.view().is_some(), waits, "a list is open: {list}");
        }
    }

    #[test]
    fn spell_checking_type_follows_config_and_sink() {
        let mut config = InputConfig::default();
        assert_eq!(
            spell_checking_type(&config, false),
            UITextSpellCheckingType::Default
        );
        assert_eq!(
            spell_checking_type(&config, true),
            UITextSpellCheckingType::No,
            "a sink's spelling belongs to its editor"
        );
        config.auto_correct = false;
        assert_eq!(
            spell_checking_type(&config, false),
            UITextSpellCheckingType::Default,
            "unset keeps iOS's default spelling even with autoCorrect off"
        );
        config.spell_check = Some(true);
        assert_eq!(
            spell_checking_type(&config, false),
            UITextSpellCheckingType::Yes
        );
        config.spell_check = Some(false);
        assert_eq!(
            spell_checking_type(&config, false),
            UITextSpellCheckingType::No
        );
        config.spell_check = Some(true);
        config.secure = true;
        assert_eq!(
            spell_checking_type(&config, false),
            UITextSpellCheckingType::No
        );
        config.secure = false;
        config.auto_fill = AutoFill::Password;
        assert_eq!(
            spell_checking_type(&config, false),
            UITextSpellCheckingType::No
        );
    }

    /// A focused input's keyboard is reloaded for what it shows (a
    /// RichEditor's sink entering a code block turns its corrections and
    /// capitals off), not for every new configuration.
    #[test]
    fn only_a_change_the_keyboard_shows_reloads_it() {
        let old = InputConfig::default();
        let changes: [fn(&mut InputConfig); 8] = [
            |c| c.keyboard = KeyboardType::Email,
            |c| c.keyboard_appearance = KeyboardAppearance::Dark,
            |c| c.return_key = ReturnKeyType::Send,
            |c| c.auto_capitalize = AutoCapitalize::None,
            |c| c.auto_correct = !c.auto_correct,
            |c| c.spell_check = Some(false),
            |c| c.auto_fill = AutoFill::Email,
            |c| {
                c.caret_hidden = true;
                c.style.color = Color::TRANSPARENT;
            },
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut new = old.clone();
            change(&mut new);
            assert!(keyboard_traits_changed(&old, &new), "change {i}");
        }

        let mut new = old.clone();
        new.placeholder = "Notes".into();
        new.style.color = Color::BLACK;
        new.max_length = Some(10);
        new.secure = true;
        assert!(!keyboard_traits_changed(&old, &new));
    }

    /// `autoCorrect` off, and a password shown as text, keep a cut or a paste
    /// as it is: no space added or removed around it (nsh#9167).
    #[test]
    // InputConfig is non-exhaustive outside nsh-core.
    #[allow(clippy::field_reassign_with_default)]
    fn smart_insert_and_delete_follow_auto_correct() {
        // SAFETY: the views are made, used and dropped on this thread alone,
        // outside any window: UIKit never sees them.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let (field, area) = (Field::new(mtm), UITextView::new(mtm));
        let read = |view: &AnyObject| {
            // SAFETY: the getter's real signature; sent as [`send`] does, as
            // a text field answers it by message forwarding.
            unsafe {
                let get: unsafe extern "C-unwind" fn(&AnyObject, Sel) -> isize =
                    std::mem::transmute(objc2::ffi::objc_msgSend as unsafe extern "C-unwind" fn());
                get(view, sel!(smartInsertDeleteType))
            }
        };
        let mut plain = InputConfig::default();
        plain.auto_correct = false;
        let mut password = InputConfig::default();
        password.auto_fill = AutoFill::Password;
        assert!(password.visible_password());
        for view in [field.as_ref(), area.as_ref()] as [&AnyObject; 2] {
            for (config, expected) in [
                (&plain, UITextSmartInsertDeleteType::No),
                (
                    &InputConfig::default(),
                    UITextSmartInsertDeleteType::Default,
                ),
                (&password, UITextSmartInsertDeleteType::No),
            ] {
                traits(view, config);
                assert_eq!(read(view), expected.0);
            }
        }
    }

    /// An `autoFocus` asked for while the input had no window: UIKit answers
    /// `false` to `becomeFirstResponder` for a view without one, and that
    /// answer used to be dropped, since configuration runs once. The ask is
    /// kept on the input and taken when it is in a window, which the keyboard
    /// suite cannot show: a simulator with a hardware keyboard has UIKit take
    /// the field itself.
    #[test]
    fn a_focus_asked_for_without_a_window_is_kept_until_the_view_has_one() {
        // SAFETY: the view is made, used and dropped on this thread alone,
        // outside any window: UIKit never sees it. (A `UIWindow` cannot be
        // made here, and would check for the main thread.)
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let field = Field::new(mtm);

        // No window holds it: the refusal is kept rather than dropped.
        auto_focus_now(field.as_ref());
        assert!(!field.isFirstResponder());
        assert!(field.ivars().focus_when_shown.get());

        // Still no window: the ask survives instead of being taken and lost.
        take_owed_focus(field.as_ref());
        assert!(!field.isFirstResponder());
        assert!(field.ivars().focus_when_shown.get());
    }

    /// `commitComposition` with a value JS wrote while the field had an
    /// edit not reported yet: the value is not set then, and stays held for
    /// the composition's end, which applies it if JS saw every edit by then
    /// rather than losing it.
    #[test]
    fn a_value_commit_composition_cannot_set_waits_for_the_compositions_end() {
        use std::{cell::RefCell, sync::Arc};

        use dispatch2::MainThreadBound;
        use nsh_core::{MountBatch, prelude::*};

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: the views are made, used and dropped on this thread alone,
        // outside any window, as in the test above.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let shared = Arc::new(MainThreadBound::new(RefCell::new(None), mtm));
        // Never dropped, even by a failed assertion: dropping the mounter's
        // cell waits for the main thread, which no test runs.
        let target = std::mem::ManuallyDrop::new(EventTarget::new(
            mtm,
            engine.control(),
            shared,
            crate::scroll_watch::SurfaceScrolls::default(),
        ));
        let mut input = super::Input::new(mtm, 1, &target);
        let Editor::Line(field) = &input.editor else {
            unreachable!("a new input has a single line");
        };
        let field = field.clone();

        // "hi ok" reported (one edit), "ok" composing; JS empties it.
        input.set_text("hi ok");
        input.count = 1;
        assert_eq!(input.compose(Some("ok".into())), Some((true, "ok".into())));
        assert!(!input.set_value("", 1));

        // A change UIKit has not reported yet: the value is not set over it.
        field.setText(Some(&NSString::from_str("hi okx")));
        assert_eq!(input.commit_composition(), None);
        assert_eq!(input.text(), "hi okx");

        // The change is gone again before its callback, and the end finds
        // the text JS knows: the held value applies there.
        field.setText(Some(&NSString::from_str("hi ok")));
        assert_eq!(input.compose(None), Some((false, String::new())));
        assert_eq!(input.text(), "");
        assert_eq!(input.known, "");
    }

    #[cfg(feature = "js")]
    #[test]
    #[ignore = "requires a UIKit main-thread harness"]
    #[allow(clippy::field_reassign_with_default)]
    fn attribute_updates_apply_to_existing_text_and_defer_during_composition() {
        use std::{cell::RefCell, sync::Arc};

        use dispatch2::MainThreadBound;
        use nsh_core::{ApproxTextEngine, MountBatch};
        use nsh_engine::{Bundle, Engine, EngineConfig, MountSink};
        use objc2_core_foundation::{CGPoint, CGRect, CGSize};
        use objc2_ui_kit::{UIViewController, UIWindow};

        struct IgnoreMounts;
        impl MountSink for IgnoreMounts {
            fn submit(&self, _: MountBatch) {}
        }

        let mtm = MainThreadMarker::new().expect("UIKit needs the main thread");
        let engine = Engine::start(
            EngineConfig::new(Bundle::source(String::new())),
            || ApproxTextEngine,
            IgnoreMounts,
        )
        .unwrap();
        let window = UIWindow::new(mtm);
        let bounds = CGRect::new(CGPoint::ZERO, CGSize::new(320.0, 480.0));
        window.setFrame(bounds);
        let controller = UIViewController::new(mtm);
        window.setRootViewController(Some(&controller));
        window.setHidden(false);
        let root = controller.view().expect("root controller view");

        let shared = Arc::new(MainThreadBound::new(RefCell::new(None), mtm));
        let target = EventTarget::new(
            mtm,
            engine.control(),
            shared,
            crate::scroll_watch::SurfaceScrolls::default(),
        );

        let key = language_attr_key();
        let kern_off = nsh_core::FontFeatureSettings::new(&[(*b"kern", 0)]).unwrap();
        let zh = nsh_core::platform::Locale::parse("zh-CN").unwrap();
        let ja = nsh_core::platform::Locale::parse("ja").unwrap();
        let hk = nsh_core::platform::Locale::parse("zh-HK").unwrap();
        let zh_ns = NSString::from_str("zh-CN");
        let ja_ns = NSString::from_str("ja");
        let hk_ns = NSString::from_str("zh-HK");

        for multiline in [false, true] {
            let mut input = Input::new(mtm, 900 + u32::from(multiline), &target);
            input.container.setFrame(CGRect::new(
                CGPoint::new(16.0, 64.0),
                CGSize::new(260.0, 80.0),
            ));
            root.addSubview(&input.container);

            let mut cfg = InputConfig::default();
            cfg.multiline = multiline;
            cfg.placeholder = "直骨".into();
            cfg.locale = Some(zh);
            input.configure(cfg.clone(), &target, mtm);
            input.set_value("直骨", 0);

            let check_lang = |input: &Input, expected: &NSString, off| match &input.editor {
                Editor::Line(field) => {
                    let attr = field.attributedText().expect("field attributedText");
                    assert!(
                        attributed_matches_language(&attr, &key, Some(expected)),
                        "field attributedText did not carry {expected}"
                    );
                    assert!(attributed_matches_kern(&attr, off));
                    assert!(typing_matches_kern(&field.defaultTextAttributes(), off));
                }
                Editor::Area { view, .. } => {
                    let storage = view.textStorage();
                    assert!(
                        attributed_matches_language(&storage, &key, Some(expected)),
                        "textStorage did not carry {expected}"
                    );
                    assert!(attributed_matches_kern(&storage, off));
                    assert!(typing_matches_kern(&view.typingAttributes(), off));
                }
            };
            check_lang(&input, &zh_ns, false);

            // A feature-only change must not be skipped by the locale cache.
            cfg.style.font_feature_settings = kern_off;
            input.configure(cfg.clone(), &target, mtm);
            check_lang(&input, &zh_ns, true);
            input.configure(cfg.clone(), &target, mtm);
            check_lang(&input, &zh_ns, true);
            cfg.style.font_feature_settings = Default::default();
            input.configure(cfg.clone(), &target, mtm);
            check_lang(&input, &zh_ns, false);

            // Start a real UIKit marked-text composition through UITextInput
            // and reconfigure with a new locale while the marked range is live.
            assert!(
                input.editor_view().becomeFirstResponder(),
                "editor did not become first responder (multiline={multiline})"
            );
            let marked = NSString::from_str("zh");
            // SAFETY: UITextField and UITextView conform to UITextInput on the main thread.
            let _: () = unsafe {
                msg_send![
                    input.editor_view(),
                    setMarkedText: &*marked,
                    selectedRange: NSRange::new(marked.length(), 0)
                ]
            };
            assert_eq!(
                marked_text(input.editor_view()).as_deref(),
                Some("zh"),
                "UIKit did not establish markedTextRange (multiline={multiline})"
            );
            let sel_before = selection(input.editor_view());
            input.compose(marked_text(input.editor_view()));

            cfg.locale = Some(ja);
            cfg.style.font_feature_settings = kern_off;
            input.configure(cfg.clone(), &target, mtm);
            assert!(
                input.pending_attributes,
                "locale update should defer during marked text (multiline={multiline})"
            );
            assert!(
                input.pending_font,
                "font update must defer during marked text"
            );
            assert_eq!(
                marked_text(input.editor_view()).as_deref(),
                Some("zh"),
                "configure dropped active marked text (multiline={multiline})"
            );
            assert_eq!(
                selection(input.editor_view()),
                sel_before,
                "configure shifted selection during marked text (multiline={multiline})"
            );

            // Unmark via UIKit and finish composition: the deferred locale must
            // flush onto pre-existing and newly committed text.
            // SAFETY: UITextInput::unmarkText on the main thread.
            let _: () = unsafe { msg_send![input.editor_view(), unmarkText] };
            assert_eq!(marked_text(input.editor_view()), None);
            input.compose(None);
            assert!(!input.pending_attributes);
            assert!(!input.pending_font);
            check_lang(&input, &ja_ns, true);

            // The selection callback must restore typing attributes even when
            // neither the text nor the composition changed.
            input.select(0, 0);
            let typing = input
                .editor
                .typing_attributes()
                .expect("focused editor typing attributes");
            let typing = NSMutableDictionary::dictionaryWithDictionary(&typing);
            set_kern_attribute(&typing, false);
            input.editor.set_typing_attributes(&typing);
            input.compose(None);
            let typing = input
                .editor
                .typing_attributes()
                .expect("focused editor typing attributes");
            assert!(
                typing_matches_kern(&typing, true),
                "selection callback lost explicit kerning"
            );

            // Subsequent locale switch outside composition applies immediately.
            cfg.locale = Some(hk);
            cfg.style.font_feature_settings = Default::default();
            input.configure(cfg, &target, mtm);
            check_lang(&input, &hk_ns, false);

            input.editor_view().resignFirstResponder();
            input.container.removeFromSuperview();
        }
        window.setHidden(true);
    }

    /// The keyboard's trackpad is reported to an input that listens only
    /// from iOS 17: before it, UIKit bounds the trackpad's point to the
    /// input, a point wide for a sink.
    #[test]
    fn the_trackpad_is_reported_from_ios_17_to_an_input_that_listens() {
        assert!(reports_trackpad(true, true));
        assert!(!reports_trackpad(true, false));
        assert!(!reports_trackpad(false, true));
    }

    /// A text area's placeholder is sized to its words at the content box's
    /// width whichever comes first: a batch can lay an input out (its
    /// content box) before it configures it (its placeholder). Sized only
    /// with the content box, the placeholder had no words then, and stayed
    /// zero points tall.
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn a_text_area_placeholder_is_laid_out_with_its_words_and_its_content_box() {
        use std::{cell::RefCell, sync::Arc};

        use dispatch2::MainThreadBound;
        use nsh_core::{
            MountBatch,
            prelude::{IntoElement, component, view},
        };

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: the input and its views are made, used and dropped on this
        // test thread alone, never in a UIWindow.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let shared = Arc::new(MainThreadBound::new(RefCell::new(None), mtm));
        let target = EventTarget::new(
            mtm,
            engine.control(),
            shared.clone(),
            crate::scroll_watch::SurfaceScrolls::default(),
        );
        let placeholder_frame = |input: &Input| match &input.editor {
            Editor::Area { placeholder, .. } => placeholder.frame(),
            Editor::Line(_) => panic!("a multiline input has a text area"),
        };
        let content = Bounds::new(point(px(10.0), px(7.0)), size(px(200.0), px(24.0)));
        let mut config = InputConfig::default();
        config.multiline = true;
        config.placeholder = "Add a note (optional)".into();

        // The content box, then the configuration.
        let mut first = Input::new(mtm, 2, &target);
        first.set_content(content);
        first.configure(config.clone(), &target, mtm);
        let content_first = placeholder_frame(&first);

        // The configuration, then the content box.
        let mut second = Input::new(mtm, 4, &target);
        second.configure(config.clone(), &target, mtm);
        second.set_content(content);
        let config_first = placeholder_frame(&second);

        // Longer words, wrapped at the content box's width.
        config.placeholder = "Add a note (optional), one line after another".repeat(3);
        first.configure(config, &target, mtm);
        let wrapped = placeholder_frame(&first);

        // Taken apart before the checks: a `MainThreadBound` dropped off the
        // main thread waits for it, which a failed check would leave waiting.
        drop((first, second, target));
        drop(engine);
        if let Ok(bound) = Arc::try_unwrap(shared) {
            let _ = bound.into_inner(mtm);
        }

        assert_eq!(content_first.size.width, 200.0);
        assert!(content_first.size.height > 0.0, "{content_first:?}");
        assert_eq!(config_first, content_first);
        assert_eq!(wrapped.size.width, 200.0);
        assert!(
            wrapped.size.height > content_first.size.height,
            "{wrapped:?}"
        );
    }

    /// A text area's text is as tall as the core measures it, which is the
    /// box an input as tall as its text gets, in fonts whose lines CoreText
    /// steps by their ascender and descender (the system font: TextKit's own
    /// unrounded pitch made one line a point taller, so it scrolled and
    /// bounced under a swipe), by more (Helvetica) and with a leading (Times
    /// New Roman), empty, and at a `lineHeight`, which TextKit did not take.
    /// The glyphs are in the middle of that, where TextKit sets them on its
    /// bottom.
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn a_text_area_lays_its_lines_out_as_the_core_measures_them() {
        use std::{cell::RefCell, sync::Arc};

        use dispatch2::MainThreadBound;
        use nsh_core::{
            AttributedText, FontFamily, MountBatch, TextEngine,
            prelude::{IntoElement, component, view},
        };

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: the input and its views are made, used and dropped on this
        // test thread alone, never in a UIWindow.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let shared = Arc::new(MainThreadBound::new(RefCell::new(None), mtm));
        let target = EventTarget::new(
            mtm,
            engine.control(),
            shared.clone(),
            crate::scroll_watch::SurfaceScrolls::default(),
        );
        let text_engine = crate::text::CoreTextEngine::default();
        let width = 240.0;

        let mut laid = Vec::new();
        for family in [None, Some("Helvetica"), Some("Times New Roman")] {
            for line_height in [0.0, 28.0] {
                // Thai is drawn in a font with a leading, which the core
                // counts without a `lineHeight` and TextKit never does.
                let thai = (line_height > 0.0).then_some("หนึ่ง\nสอง\nสาม\nสี่\nห้า\nหก");
                let latin = ["", "Ask anything", "One\nTwo\nThree\nFour\nFive\nSix"];
                for value in latin.into_iter().chain(thai) {
                    let style = ResolvedTextStyle {
                        font_size: Points(16.0),
                        line_height: Points(line_height),
                        font_family: family.map(FontFamily::new),
                        ..Default::default()
                    };
                    laid.push((family, line_height, value, style));
                }
            }
        }
        let laid: Vec<_> = laid
            .into_iter()
            .map(|(family, line_height, value, style)| {
                let measure = |value, style| {
                    let mut text = AttributedText::default();
                    text.push(value, style);
                    text_engine
                        .measure(&text_engine.prepare(&text), Some(Points(width)))
                        .height
                        .0 as CGFloat
                };
                // An empty input measures as a line (`mount.rs`).
                let measured = measure(if value.is_empty() { " " } else { value }, style);
                let natural = ResolvedTextStyle {
                    line_height: Points::ZERO,
                    ..style
                };
                let space = (line_height as CGFloat - measure(" ", natural)).max(0.0);

                let mut config = InputConfig::default();
                config.multiline = true;
                config.scrollbar_visible = false;
                let mut input = Input::new(mtm, 6, &target);
                input.configure(config.clone(), &target, mtm);
                let Editor::Area { view, .. } = &input.editor else {
                    panic!("a multiline input has a text area");
                };
                let view = view.clone();
                // Its scroll and selection callbacks reach for the main
                // thread's mounter, which this test has none of.
                // SAFETY: `None` clears the delegate.
                unsafe { view.setDelegate(None) };
                // UIKit makes scroll indicators on the main thread alone.
                view.setShowsHorizontalScrollIndicator(false);
                config.style = style;
                input.configure(config, &target, mtm);
                // Replacing other text, as an input cleared after a send:
                // an empty text view's line is its typing attributes'.
                input.set_value("Earlier\ntext", 0);
                input.set_value(value, 0);
                input.set_content(Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(width), px(measured as f32)),
                ));
                view.layoutIfNeeded();
                let content = view.contentSize().height + view.contentInset().top;
                // The last line's caret ends where its glyphs do.
                // SAFETY: UITextView adopts UITextInput.
                let caret: CGRect = unsafe {
                    let end: Retained<AnyObject> = msg_send![&view, endOfDocument];
                    msg_send![&view, nshCaretRectForPosition: &*end]
                };
                let bottom = caret.origin.y + caret.size.height - view.contentOffset().y;
                drop(input);
                let low = bottom - (measured - space / 2.0);
                (family, line_height, value, measured, content, low)
            })
            .collect();

        // Taken apart before the checks: a `MainThreadBound` dropped off the
        // main thread waits for it, which a failed check would leave waiting.
        drop(target);
        drop(engine);
        if let Ok(bound) = Arc::try_unwrap(shared) {
            let _ = bound.into_inner(mtm);
        }

        let off: Vec<_> = laid
            .iter()
            .filter(|(.., measured, content, low)| {
                !(-1.0..0.5).contains(&(content - measured)) || low.abs() > 1.0
            })
            .map(|(family, line_height, value, measured, content, low)| {
                format!(
                    "{value:?} in {family:?} at lineHeight {line_height}: the text view's \
                     text is {content} tall, the core measured {measured}, and it ends {low} \
                     too low"
                )
            })
            .collect();
        assert!(off.is_empty(), "{off:#?}");
    }
}
