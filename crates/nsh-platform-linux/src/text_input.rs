//! Text inputs: a `gtk::Text` (single line) or a `gtk::TextView` in a
//! `gtk::ScrolledWindow` (`multiline`), hosted in the input's view at the
//! content box the core laid out (inside padding and border).
//!
//! The view draws the decoration (background, border, corners) from the
//! core's style like any other view, so the editors draw only text: a
//! style provider of their own (one per input, on the editors' style
//! contexts) clears GTK's background, padding and frame and sets the
//! font, colors and caret. The placeholder is a `gtk::Label` under the
//! editor for both kinds, shown while the text is empty, so it follows
//! the same provider (GTK's own placeholder of `gtk::Text` is a widget
//! the provider of its parent does not reach).
//!
//! Every user edit increments the input's edit count and reports
//! `onChangeText` with it (always, as the engine keeps the text); a value
//! from JS based on an older count is stale and dropped, with a selection
//! JS set in its batch, so fast typing is never overwritten. The report
//! waits until the main loop is idle (or the input submits, loses the focus,
//! or a shortcut, menu item or focus-keeping press acts on it), so an edit
//! GTK makes in steps
//! reports its result once: a text view replaces a selection (a paste,
//! undo, redo) by a deletion and an insertion, each a `changed` signal. Programmatic changes (JS values, swapping
//! editors) report nothing. Lengths and offsets JS sees are UTF-16 units;
//! GTK counts characters.
//!
//! Return follows the config's `submit()`: a single line `gtk::Text`
//! reports it from its `activate` signal; in a multiline one whose return
//! submits, a plain return (or Ctrl+Return) submits before the text view
//! sees it, while Shift+Return and Alt+Return still insert a line break.
//! The input method sees that return first
//! (`gtk_text_view_im_context_filter_keypress`), so one that commits a
//! composition (CJK input methods) submits nothing.
//!
//! `onKeyPress` reports what typing inserts and deletes, as UIKit does
//! (nothing for pasted or undone text, no Backspace for a selection typed
//! over), and Escape, as on macOS.
//!
//! Input accessory views (`inputAccessoryViewID`) belong over a software
//! keyboard and have no meaning on the desktop: they are never shown.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use gtk4::{self as gtk, glib, prelude::*};
use nsh_core::{
    AutoCapitalize, Bounds, EventKind, EventPayload, InputConfig, KeyboardType, PayloadValue,
    Points, ResolvedTextStyle, SubmitBehavior, TextAlign,
    geometry::{Point, Size, point, px, size},
    tailwind::state,
    text_edit::clip_chars,
};

use crate::{surface::Surface, view::NshView};

/// The widget that edits.
#[derive(Clone)]
enum Editor {
    /// Single line.
    Line(gtk::Text),
    /// Several lines; GTK's text view does not scroll by itself.
    Area {
        scroller: gtk::ScrolledWindow,
        view: gtk::TextView,
    },
}

impl Editor {
    /// The widget that takes focus.
    fn widget(&self) -> gtk::Widget {
        match self {
            Editor::Line(t) => t.clone().upcast(),
            Editor::Area { view, .. } => view.clone().upcast(),
        }
    }

    /// The widget hosted in the view.
    fn host(&self) -> gtk::Widget {
        match self {
            Editor::Line(t) => t.clone().upcast(),
            Editor::Area { scroller, .. } => scroller.clone().upcast(),
        }
    }

    fn text(&self) -> String {
        match self {
            Editor::Line(t) => t.text().into(),
            Editor::Area { view, .. } => {
                let b = view.buffer();
                b.text(&b.start_iter(), &b.end_iter(), false).into()
            }
        }
    }

    /// The selection in characters (`start <= end`).
    fn selection(&self) -> (i32, i32) {
        match self {
            Editor::Line(t) => t.selection_bounds().unwrap_or_else(|| {
                let p = t.position();
                (p, p)
            }),
            Editor::Area { view, .. } => {
                let b = view.buffer();
                let insert = b.iter_at_mark(&b.get_insert()).offset();
                let bound = b.iter_at_mark(&b.selection_bound()).offset();
                (insert.min(bound), insert.max(bound))
            }
        }
    }

    /// The caret's bounds in `target`'s coordinates (`onCaretMove`'s
    /// `bounds`): where the editor draws it, its scrolling applied.
    fn caret_bounds(&self, target: &gtk::Widget) -> Option<Bounds<Points>> {
        let (widget, x, y, width, height): (gtk::Widget, f32, f32, f32, f32) = match self {
            Editor::Line(t) => {
                let (strong, _) = t.compute_cursor_extents(t.position().max(0) as usize);
                let w = t.clone().upcast();
                (w, strong.x(), strong.y(), strong.width(), strong.height())
            }
            Editor::Area { view, .. } => {
                let b = view.buffer();
                let (strong, _) = view.cursor_locations(Some(&b.iter_at_mark(&b.get_insert())));
                let (x, y) = view.buffer_to_window_coords(
                    gtk::TextWindowType::Widget,
                    strong.x(),
                    strong.y(),
                );
                let w = view.clone().upcast();
                (
                    w,
                    x as f32,
                    y as f32,
                    strong.width() as f32,
                    strong.height() as f32,
                )
            }
        };
        let origin = widget.compute_point(target, &gtk::graphene::Point::new(x, y))?;
        Some(Bounds {
            origin: Point::new(Points(origin.x()), Points(origin.y())),
            // GTK reports an empty width; its caret is a line one pixel wide.
            size: Size::new(Points(width.max(1.0)), Points(height)),
        })
    }

    /// The caret in characters.
    fn caret(&self) -> i32 {
        match self {
            Editor::Line(t) => t.position(),
            Editor::Area { view, .. } => {
                let b = view.buffer();
                b.iter_at_mark(&b.get_insert()).offset()
            }
        }
    }

    fn select(&self, start: i32, end: i32) {
        match self {
            Editor::Line(t) => t.select_region(start, end),
            Editor::Area { view, .. } => {
                let b = view.buffer();
                b.select_range(&b.iter_at_offset(end), &b.iter_at_offset(start));
            }
        }
    }

    fn set_text(&self, text: &str) {
        match self {
            Editor::Line(t) => t.set_text(text),
            Editor::Area { view, .. } => view.buffer().set_text(text),
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Editor::Line(t) => t.text_length() == 0,
            Editor::Area { view, .. } => view.buffer().char_count() == 0,
        }
    }

    fn focus(&self) {
        choose_focus(&self.widget());
        match self {
            // Selecting everything on focus is GtkEntry's habit, not an
            // app's.
            Editor::Line(t) => {
                t.grab_focus_without_selecting();
            }
            Editor::Area { view, .. } => {
                view.grab_focus();
            }
        }
    }
}

/// The native side of an input view ([`crate::view::ViewState::input`]).
pub(crate) struct InputState {
    editor: RefCell<Editor>,
    /// Shown while the text is empty, under the editor.
    placeholder: gtk::Label,
    /// The input's own styles, on its editor and placeholder.
    provider: gtk::CssProvider,
    /// The CSS `provider` holds, to skip reloading an unchanged one.
    css: RefCell<String>,
    /// The animated text color over `provider`'s: a sheet of its own, so
    /// frames of a color animation reload one rule, not the whole sheet.
    color_provider: gtk::CssProvider,
    /// The animated color `color_provider` holds.
    anim_color: Cell<Option<nsh_core::Color>>,
    config: RefCell<InputConfig>,
    /// A configuration was applied (auto focus happens on the first).
    configured: Cell<bool>,
    /// Content box; the whole view until the core sends one.
    content: Cell<Option<Bounds<Points>>>,
    /// User edits reported to the engine.
    count: Cell<u32>,
    /// A change made here, not by the user, is being applied.
    applying: Cell<bool>,
    /// A clipped insertion (`maxLength`) is being applied.
    clipping: Cell<bool>,
    /// The key press being handled, until the main loop is idle again.
    key: Cell<Option<(gtk::gdk::Key, gtk::gdk::ModifierType)>>,
    /// A user edit's `onChangeText` (and the selection after it) waits for
    /// the main loop to be idle.
    pending: Cell<bool>,
    /// A paste was asked for: its insertion (and the deletion of the
    /// selection it replaces) types no key.
    pasting: Cell<bool>,
    /// Focus as last reported.
    focused: Cell<bool>,
    /// The caret's blink while focused ([`blink`]), in place of GTK's.
    blink: RefCell<Option<glib::SourceId>>,
    /// A button or finger is down on the editor: `Some(true)` when what
    /// it does keeps the selection (Shift held, not the primary button).
    press: Cell<Option<bool>>,
    /// The press that focused the editor ends by selecting all its text
    /// (`selectTextOnFocus`), unless it made a selection itself.
    select_on_release: Cell<bool>,
    /// Selection as last reported (UTF-16).
    selection: Cell<(u32, u32)>,
    /// The caret as last reported, in the view.
    caret: Cell<Bounds<Points>>,
    /// The input method's composition (its preedit text) while one is in
    /// progress: GTK shows it in the editor, outside the text.
    composition: RefCell<Option<String>>,
    /// Plain Escape was pressed during a composition: cancel it before the
    /// window blurs or navigates if the input method did not consume the key.
    cancelling_composition: Cell<bool>,
    /// A multiline editor's lines of the configured height.
    lines: RefCell<LineBoxes>,
    /// Does the paragraphs off the screen after a width change.
    rewrap: RefCell<Option<glib::SourceId>>,
    /// Does those that scroll on screen before that, in the frame that shows
    /// them.
    scrolled: RefCell<Option<(gtk::gdk::FrameClock, glib::SignalHandlerId)>>,
    /// JS's value set during a composition, with its count: setting the
    /// text then would reset the input method, so it is applied when the
    /// composition ends.
    held: RefCell<Option<(String, u32)>>,
    /// The handlers' context, for reports after programmatic changes.
    cx: std::cell::OnceCell<Ctx>,
    /// The window whose focus widget is watched, and the handler.
    window: RefCell<Option<(glib::WeakRef<gtk::Window>, glib::SignalHandlerId)>>,
    /// The handler that focuses the editor once it is shown (`autoFocus`).
    auto_focus: RefCell<Option<(gtk::Widget, glib::SignalHandlerId)>>,
}

/// What a signal handler needs, without keeping anything alive.
#[derive(Clone)]
struct Ctx {
    surface: Weak<Surface>,
    view: glib::WeakRef<NshView>,
    input: Weak<InputState>,
}

impl Ctx {
    fn get(&self) -> Option<(Rc<Surface>, NshView, Rc<InputState>)> {
        Some((
            self.surface.upgrade()?,
            self.view.upgrade()?,
            self.input.upgrade()?,
        ))
    }

    /// The input, if the user (not this module) changes its text.
    fn user_edit(&self) -> Option<Rc<InputState>> {
        self.input
            .upgrade()
            .filter(|input| !input.applying.get() && !input.clipping.get())
    }

    /// Sends `kind` if JS listens to it.
    fn send(&self, kind: EventKind, payload: impl FnOnce() -> EventPayload) {
        let Some((surface, view, _)) = self.get() else {
            return;
        };
        let (id, listens) = {
            let s = view.state();
            (s.id, s.events.contains(kind))
        };
        if listens {
            surface.event(id, kind, payload());
        }
    }

    /// An insertion: reports the key that typed it, unless it was pasted
    /// (or undone).
    fn inserted(&self, input: &InputState, text: &str) {
        let undo = input
            .key
            .get()
            .is_some_and(|(key, modifiers)| undoes(key, modifiers));
        if !input.pasting.replace(false) && !undo {
            self.key_press(key_of(text));
        }
    }

    /// A deletion: reports Backspace, unless typing (or pasting) replaces
    /// the selection, or it is undone.
    fn deleted(&self, input: &InputState) {
        let quiet = input
            .key
            .get()
            .is_some_and(|(key, modifiers)| types(key, modifiers) || undoes(key, modifiers));
        if !quiet && !input.pasting.get() {
            self.key_press("Backspace");
        }
    }

    fn key_press(&self, key: &str) {
        self.send(EventKind::KeyPress, || {
            EventPayload::Map(vec![("key", PayloadValue::Str(key.to_owned()))])
        });
    }

    /// The text scrolled, or its size or the viewport's changed.
    fn scrolled(&self) {
        if let Some((surface, view, input)) = self.get() {
            report_scroll(&surface, &view, &input);
        }
    }

    /// The text changed.
    fn changed(&self) {
        let Some((_, view, input)) = self.get() else {
            return;
        };
        input.update_placeholder();
        // The field's text paints outside its bounds: see `NshView::changed`.
        view.changed();
        if input.applying.get() {
            return;
        }
        // The user's edits show the caret, as GTK's do; the app's do not.
        blink::restart(&input);
        // Counted now, so JS values based on the text before it are stale.
        input.count.set(input.count.get() + 1);
        if !input.pending.replace(true) {
            // Reported ahead of GDK's redraw (`GDK_PRIORITY_REDRAW`, 120) and
            // before the frame the key starts paints ([`flush_pending`]): the
            // edits of one key are reported together without waiting for
            // default-idle (200) behind redraws.
            PENDING.with(|p| p.borrow_mut().push(self.clone()));
            glib::idle_add_local_full(glib::Priority::HIGH_IDLE, || {
                flush_pending();
                glib::ControlFlow::Break
            });
        }
    }

    /// Reports the user's edits not reported yet, and the selection after
    /// them.
    fn flush_change(&self) {
        let Some((surface, view, input)) = self.get() else {
            return;
        };
        if !input.pending.replace(false) {
            return;
        }
        let text = input.editor.borrow().text();
        // Always reported: the engine keeps the text for layout and for
        // dropping stale values, whether JS listens or not.
        surface.event(
            view.id(),
            EventKind::ChangeText,
            EventPayload::Text {
                text,
                count: input.count.get(),
            },
        );
        self.selection_changed();
    }

    /// A paste (Ctrl+V, Shift+Insert, the context menu) into the editor
    /// `widget`: reports what the clipboard holds (`onPaste`) if the app
    /// listens, read now, on the user's paste (GTK reads it asynchronously:
    /// the report may come after the text it inserts); whether the editor
    /// pastes its text (`pasteBehavior`).
    fn pasting(&self, widget: &gtk::Widget) -> bool {
        let Some((surface, view, input)) = self.get() else {
            return true;
        };
        if view.state().events.contains(EventKind::Paste) {
            let id = view.id();
            let surface = Rc::downgrade(&surface);
            crate::system::read_pasted(widget.clipboard(), move |paste| {
                if let Some(surface) = surface.upgrade() {
                    surface.event(id, EventKind::Paste, EventPayload::Paste(Box::new(paste)));
                }
            });
        }
        let inserts = input.config.borrow().paste_behavior == nsh_core::PasteBehavior::Insert;
        // Its insertion (and the deletion of the selection it replaces)
        // types no key.
        input.pasting.set(inserts);
        inserts
    }

    /// The caret or selection may have moved.
    fn selection_changed(&self) {
        let Some((_, view, input)) = self.get() else {
            return;
        };
        // A programmatic change moves the caret in steps; it is reported
        // once, where it ends. After a user edit, with its change.
        if input.applying.get() || input.pending.get() {
            return;
        }
        let editor = input.editor.borrow().clone();
        if view.state().events.contains(EventKind::SelectionChange) {
            let (start, end) = editor.selection();
            let text = editor.text();
            let range = (
                char_to_utf16(&text, start as usize),
                char_to_utf16(&text, end as usize),
            );
            if input.selection.replace(range) != range {
                self.send(EventKind::SelectionChange, || {
                    EventPayload::Map(vec![
                        ("start", PayloadValue::Number(range.0 as f64)),
                        ("end", PayloadValue::Number(range.1 as f64)),
                    ])
                });
            }
        }
        self.caret_moved();
    }

    /// `onCaretMove` while the input edits, if its caret moved: with the
    /// selection, or as the text view scrolled or the input was laid out
    /// again.
    fn caret_moved(&self) {
        let Some((_, view, input)) = self.get() else {
            return;
        };
        if !input.focused.get()
            || input.applying.get()
            || input.pending.get()
            || !view.state().events.contains(EventKind::CaretMove)
        {
            return;
        }
        let editor = input.editor.borrow().clone();
        let caret = editor.caret_bounds(view.upcast_ref()).unwrap_or_default();
        if input.caret.replace(caret) != caret {
            self.send(EventKind::CaretMove, || EventPayload::caret(caret));
        }
    }

    /// Follows the focus of the window the editor `widget` is shown in.
    fn watch_window(&self, widget: &gtk::Widget) {
        let Some(input) = self.input.upgrade() else {
            return;
        };
        let Some(window) = widget.root().and_then(|r| r.downcast::<gtk::Window>().ok()) else {
            return;
        };
        let mut watched = input.window.borrow_mut();
        if watched
            .as_ref()
            .is_some_and(|(w, _)| w.upgrade().as_ref() == Some(&window))
        {
            return;
        }
        if let Some((old, handler)) = watched.take()
            && let Some(old) = old.upgrade()
        {
            old.disconnect(handler);
        }
        settle_initial_focus(&window);
        let c = self.clone();
        let handler = window.connect_focus_widget_notify(move |_| c.focus_changed());
        *watched = Some((window.downgrade(), handler));
        drop(watched);
        self.focus_changed();
    }

    /// The input method's preedit text changed: empty when its
    /// composition ends (committed or cancelled).
    fn preedit_changed(&self, text: &str) {
        let Some(input) = self.input.upgrade() else {
            return;
        };
        input.composed_line(text);
        if text.is_empty() {
            self.composition_ended();
            return;
        }
        if input.composition.borrow().as_deref() == Some(text) {
            return;
        }
        *input.composition.borrow_mut() = Some(text.to_owned());
        input.set_composing(true);
        self.send_composition(true, text);
    }

    /// Cancels an active input-method composition, returning whether one was
    /// in progress.
    fn cancel_composition(&self) -> bool {
        let Some(input) = self.input.upgrade() else {
            return false;
        };
        input.cancelling_composition.set(false);
        if input.composition.borrow().is_none() {
            return false;
        }
        let editor = input.editor.borrow().clone();
        reset_im_context(&editor);
        self.composition_ended();
        true
    }

    /// The composition ended. The text it committed is inserted around the
    /// same time, so its end is reported once idle, after that text's
    /// `onChangeText`; then the value JS set meanwhile applies.
    fn composition_ended(&self) {
        let Some(input) = self.input.upgrade() else {
            return;
        };
        if input.composition.borrow_mut().take().is_none() {
            return;
        }
        input.set_composing(false);
        let c = self.clone();
        glib::idle_add_local_once(move || {
            let Some((_, view, input)) = c.get() else {
                return;
            };
            if input.composition.borrow().is_some() {
                // Another composition started: this one's value waits for it.
                return;
            }
            c.flush_change();
            c.send_composition(false, "");
            let held = input.held.borrow_mut().take();
            if let Some((text, count)) = held {
                value(&view, &text, count);
            }
        });
    }

    fn send_composition(&self, composing: bool, text: &str) {
        self.send(EventKind::CompositionChange, || {
            EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(composing)),
                ("text", PayloadValue::Str(text.to_owned())),
            ])
        });
    }

    /// Focus entered or left the editor.
    fn focus_changed(&self) {
        let Some((surface, view, input)) = self.get() else {
            return;
        };
        // The window's focus widget, not `has-focus`: an inactive window
        // keeps its focused field, as an app in the background does.
        let widget = input.editor.borrow().widget();
        let focused = widget.root().and_then(|r| r.focus()).is_some_and(|f| {
            f == widget || f.is_ancestor(&widget) || crate::input::in_edit_menu(&f)
        });
        // GTK hands the focus to the first field as a window shows: an
        // input without `autoFocus` gives it back, or its caret would blink
        // (and repaint) until the user does something.
        if focused
            && !input.config.borrow().auto_focus
            && !focus_chosen(&widget)
            && !crate::key_focus::tabbing()
            && !initial_focus_settled(&widget)
        {
            unfocus(&widget);
            return;
        }
        if input.focused.replace(focused) == focused {
            return;
        }
        self.flush_change();
        if !focused {
            input.cancelling_composition.set(false);
            // GTK resets the input method when the focus leaves.
            self.composition_ended();
        }
        crate::input::set_state(&surface, &view, state::FOCUSED, focused);
        blink::restart(&input);
        let kind = if focused {
            EventKind::Focus
        } else {
            EventKind::Blur
        };
        self.send(kind, || EventPayload::None);
        input.select_on_release.set(false);
        if !focused {
            // A release the editor never saw (a menu took the grab).
            input.press.set(None);
        } else if input.config.borrow().select_text_on_focus {
            match input.press.get() {
                // A click focuses before GTK places the caret or selects
                // where it pressed; its release decides.
                Some(keeps) => input.select_on_release.set(!keeps),
                // Keyboard, `focus()` and `autoFocus`: whatever GTK's
                // `gtk-entry-select-on-focus` did, the whole text.
                None => {
                    let editor = input.editor.borrow().clone();
                    editor.select(0, -1);
                }
            }
        }
    }

    /// A press or release on the editor (`selectTextOnFocus`).
    fn pointer(&self, event: &gtk::gdk::Event) {
        use gtk::gdk::EventType as T;
        let Some(input) = self.input.upgrade() else {
            return;
        };
        match event.event_type() {
            // Touches are seen as touches: their emulated buttons would
            // press twice.
            T::ButtonPress | T::ButtonRelease if event.is_pointer_emulated() => {}
            T::ButtonPress | T::TouchBegin => {
                let primary = event
                    .downcast_ref::<gtk::gdk::ButtonEvent>()
                    .is_none_or(|b| b.button() == gtk::gdk::BUTTON_PRIMARY);
                let shift = event
                    .modifier_state()
                    .contains(gtk::gdk::ModifierType::SHIFT_MASK);
                input.press.set(Some(shift || !primary));
            }
            T::ButtonRelease | T::TouchEnd | T::TouchCancel => {
                input.press.set(None);
                if !input.select_on_release.take() {
                    return;
                }
                // After GTK's own release and drag end, which may still
                // move the caret (a press inside an old selection). A drag
                // that selected keeps its range; a double click's second
                // press selects for itself afterwards.
                let weak = self.input.clone();
                glib::idle_add_local_once(move || {
                    let Some(input) = weak.upgrade() else { return };
                    let editor = input.editor.borrow().clone();
                    let (start, end) = editor.selection();
                    if input.focused.get()
                        && start == end
                        && input.config.borrow().select_text_on_focus
                    {
                        editor.select(0, -1);
                    }
                });
            }
            _ => {}
        }
    }

    /// Return submitted the input (`submitBehavior` `submit` or
    /// `blurAndSubmit`).
    fn submitted(&self) {
        let Some(input) = self.input.upgrade() else {
            return;
        };
        self.key_press("Enter");
        self.flush_change();
        let text = input.editor.borrow().text();
        let count = input.count.get();
        self.send(EventKind::SubmitEditing, || EventPayload::Text {
            text,
            count,
        });
        if input.config.borrow().submit() == SubmitBehavior::BlurAndSubmit {
            unfocus(&input.editor.borrow().widget());
        }
    }

    /// The part of `text` an insertion into a text of `current` characters
    /// may add (`maxLength`, [`clip_chars`]).
    fn allowed<'a>(&self, current: impl FnOnce() -> usize, text: &'a str) -> &'a str {
        let max = self
            .input
            .upgrade()
            .and_then(|input| input.config.borrow().max_length);
        match max {
            Some(max) => clip_chars(text, (max as usize).saturating_sub(current())),
            None => text,
        }
    }
}

impl Drop for InputState {
    fn drop(&mut self) {
        if let Some((window, handler)) = self.window.take()
            && let Some(window) = window.upgrade()
        {
            window.disconnect(handler);
        }
        if let Some(source) = self.rewrap.take() {
            source.remove();
        }
        self.forget_scrolled();
    }
}

impl InputState {
    /// Gives the paragraphs that came on screen their line boxes before they
    /// are painted, if a width change left them for later.
    ///
    /// Not at once: GTK also scrolls while it lays lines out, and aborts when
    /// a tag then invalidates one (`gtk_text_view_validate_onscreen`).
    fn scrolled_lines(self: &Rc<Self>) {
        if self.lines.borrow().pending.is_none() || self.scrolled.borrow().is_some() {
            return;
        }
        let Some(clock) = self.editor.borrow().widget().frame_clock() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let handler = clock.connect_layout(move |_| {
            let Some(input) = weak.upgrade() else { return };
            input.forget_scrolled();
            if let Editor::Area { scroller, view } = &*input.editor.borrow() {
                let composition = input.composition.borrow();
                let preedit = composition.as_deref().unwrap_or_default();
                let height = scroller.height() as f32;
                input.lines.borrow_mut().on_screen(view, height, preedit);
                // GTK lays the lines out in this frame's layout, not as it
                // paints them.
                view.queue_allocate();
            }
        });
        clock.request_phase(gtk::gdk::FrameClockPhase::LAYOUT);
        *self.scrolled.borrow_mut() = Some((clock, handler));
    }

    fn forget_scrolled(&self) {
        if let Some((clock, handler)) = self.scrolled.take() {
            clock.disconnect(handler);
        }
    }

    /// Does the paragraphs a width change left for later once the main loop
    /// is idle, a slice at a time.
    fn rewrap(self: &Rc<Self>) {
        if self.lines.borrow().pending.is_none() || self.rewrap.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        let source = glib::idle_add_local_full(LineBoxes::PRIORITY.into(), move || {
            let Some(input) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let more = match &*input.editor.borrow() {
                Editor::Area { view, .. } => {
                    let composition = input.composition.borrow();
                    let preedit = composition.as_deref().unwrap_or_default();
                    input.lines.borrow_mut().rest(view, preedit)
                }
                Editor::Line(_) => false,
            };
            if !more {
                input.rewrap.take();
                input.forget_scrolled();
            }
            more.into()
        });
        *self.rewrap.borrow_mut() = Some(source);
    }

    /// Gives the paragraphs an edit touched their line boxes.
    fn edited_lines(&self) {
        let Editor::Area { view, .. } = &*self.editor.borrow() else {
            return;
        };
        let buffer = view.buffer();
        let composition = self.composition.borrow();
        let preedit = composition.as_deref().unwrap_or_default();
        let mut lines = self.lines.borrow_mut();
        if let Some((start, end)) = lines.edited.take() {
            let first = buffer.iter_at_offset(start).line();
            let last = buffer.iter_at_offset(end).line();
            lines.apply(view, first, last, preedit);
        }
    }

    /// Gives the caret's paragraph its line box with the input method's
    /// composition in it, which is no part of the buffer's text.
    fn composed_line(&self, preedit: &str) {
        if let Editor::Area { view, .. } = &*self.editor.borrow() {
            let buffer = view.buffer();
            let line = buffer.iter_at_mark(&buffer.get_insert()).line();
            self.lines.borrow_mut().apply(view, line, line, preedit);
        }
    }

    /// The placeholder shows while there is no text, nor an input
    /// method's composition (GTK draws its preedit text outside the text).
    fn update_placeholder(&self) {
        let shown = !self.config.borrow().placeholder.is_empty()
            && self.editor.borrow().is_empty()
            && self.composition.borrow().is_none();
        self.placeholder.set_visible(shown);
    }

    /// Marks the editor composing: GTK places its caret at the start of the
    /// preedit text rather than at the input method's cursor in it, so the
    /// caret is hidden until the composition ends (`nsh-composing`, the
    /// input's style sheet), as the candidates show where typing goes.
    fn set_composing(&self, composing: bool) {
        let widget = self.editor.borrow().widget();
        if composing {
            widget.add_css_class("nsh-composing");
        } else {
            widget.remove_css_class("nsh-composing");
        }
        self.update_placeholder();
    }

    /// Sets the text without reporting it, keeping the caret where it
    /// was (at the end if it was there).
    fn replace_text(&self, text: &str) {
        let editor = self.editor.borrow().clone();
        let old = editor.text();
        let caret = editor.caret() as usize;
        let at_end = caret >= old.chars().count();
        self.applying.set(true);
        editor.set_text(text);
        let len = text.chars().count();
        let caret = if at_end { len } else { caret.min(len) } as i32;
        editor.select(caret, caret);
        self.applying.set(false);
        self.update_placeholder();
        if let Some(cx) = self.cx.get() {
            cx.selection_changed();
        }
    }
}

/// The window data key set once the focus in a window was chosen: by the
/// app (`focus()`, `autoFocus`).
const FOCUS_CHOSEN: &str = "nsh-focus-chosen";
/// The window data key set once [`settle_initial_focus`] is scheduled.
const INPUT_TRACKED: &str = "nsh-initial-focus-watched";

/// Records that the focus in `widget`'s window is chosen from now on, so
/// it no longer counts as GTK's own hand-out as the window shows.
pub(crate) fn choose_focus(widget: &gtk::Widget) {
    if let Some(window) = widget.root().and_downcast::<gtk::Window>() {
        // SAFETY: the key is only ever set to a `bool`.
        unsafe { window.set_data(FOCUS_CHOSEN, true) };
    }
}

/// Whether the focus in `widget`'s window was chosen ([`choose_focus`]).
fn focus_chosen(widget: &gtk::Widget) -> bool {
    widget
        .root()
        .and_downcast::<gtk::Window>()
        // SAFETY: the key is only ever set to a `bool`.
        .is_none_or(|window| unsafe { window.data::<bool>(FOCUS_CHOSEN).is_some() })
}

/// The window data key set once a shown window's initial focus settled.
const INITIAL_FOCUS_SETTLED: &str = "nsh-initial-focus-settled";

/// Ends `window`'s initial-focus period once idle after its editors map:
/// GTK hands the focus out as the window shows, before that idle. Later
/// focus moves (Tab, clicks) are left alone.
fn settle_initial_focus(window: &gtk::Window) {
    // SAFETY: the keys are only ever set to a `bool`.
    unsafe {
        if window.data::<bool>(INPUT_TRACKED).is_some() {
            return;
        }
        window.set_data(INPUT_TRACKED, true);
    }
    let weak = window.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(window) = weak.upgrade() {
            // SAFETY: the key is only ever set to a `bool`.
            unsafe { window.set_data(INITIAL_FOCUS_SETTLED, true) };
        }
    });
}

/// Whether `widget`'s window is past its initial focus hand-out.
fn initial_focus_settled(widget: &gtk::Widget) -> bool {
    widget
        .root()
        .and_downcast::<gtk::Window>()
        // SAFETY: the key is only ever set to a `bool`.
        .is_none_or(|window| unsafe { window.data::<bool>(INITIAL_FOCUS_SETTLED).is_some() })
}

/// Takes the focus from `widget` if it has it.
fn unfocus(widget: &gtk::Widget) {
    if let Some(root) = widget.root()
        && root
            .focus()
            .is_some_and(|f| &f == widget || f.is_ancestor(widget))
    {
        root.set_focus(None::<&gtk::Widget>);
    }
}

thread_local! {
    /// The inputs with edits not reported yet ([`Ctx::changed`]).
    static PENDING: RefCell<Vec<Ctx>> = const { RefCell::new(Vec::new()) };
}

/// Reports the edits not reported yet, before a frame after input paints
/// ([`Surface::answer_before_paint`]): GDK starts that frame as it delivers
/// the key, ahead of any idle, so the frame waits for the engine's answer to
/// the new text instead of showing it a frame later.
pub(crate) fn flush_pending() {
    for c in PENDING.with(|p| std::mem::take(&mut *p.borrow_mut())) {
        c.flush_change();
    }
}

/// Sets up an input view.
pub(crate) fn create(surface: &Rc<Surface>, view: &NshView) {
    blink::take_over();
    let placeholder = gtk::Label::new(None);
    placeholder.set_can_target(false);
    placeholder.set_visible(false);
    placeholder.add_css_class("nsh-placeholder");
    let input = Rc::new(InputState {
        editor: RefCell::new(new_editor(false)),
        placeholder,
        provider: gtk::CssProvider::new(),
        color_provider: gtk::CssProvider::new(),
        anim_color: Cell::new(None),
        css: RefCell::new(String::new()),
        config: RefCell::new(InputConfig::default()),
        configured: Cell::new(false),
        content: Cell::new(None),
        count: Cell::new(0),
        applying: Cell::new(false),
        clipping: Cell::new(false),
        key: Cell::new(None),
        pasting: Cell::new(false),
        pending: Cell::new(false),
        focused: Cell::new(false),
        blink: RefCell::new(None),
        press: Cell::new(None),
        select_on_release: Cell::new(false),
        selection: Cell::new((0, 0)),
        caret: Cell::new(Bounds::default()),
        composition: RefCell::new(None),
        cancelling_composition: Cell::new(false),
        lines: RefCell::default(),
        rewrap: RefCell::default(),
        scrolled: RefCell::default(),
        held: RefCell::new(None),
        cx: std::cell::OnceCell::new(),
        window: RefCell::new(None),
        auto_focus: RefCell::new(None),
    });
    add_provider(&input.placeholder, &input.provider);
    let cx = Ctx {
        surface: Rc::downgrade(surface),
        view: view.downgrade(),
        input: Rc::downgrade(&input),
    };
    attach(&cx, &input.editor.borrow(), &input);
    // Bubble-phase guard on the wrapper NshView runs strictly after the editor
    // widget's own target/bubble controllers (including GTK's IM controller)
    // and before the window's key controller, so an Escape that started during
    // a composition cannot also blur or dismiss a `closeOnEscape` window even
    // if the editor reset its IM context and returned `Proceed`.
    let bubble_keys = gtk::EventControllerKey::new();
    let c = cx.clone();
    bubble_keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape
            && let Some(input) = c.input.upgrade()
            && input.cancelling_composition.replace(false)
        {
            c.cancel_composition();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    view.add_controller(bubble_keys);
    let _ = input.cx.set(cx);
    view.state_mut().input = Some(input);
}

/// Adds the input's provider to `widget` (and so to its CSS subnodes,
/// though not to child widgets).
#[allow(deprecated)] // Widget-scoped providers have no replacement.
fn add_provider(widget: &impl IsA<gtk::Widget>, provider: &gtk::CssProvider) {
    widget
        .style_context()
        .add_provider(provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
}

/// Adds the input's style sheets to an editor widget: its own, then the
/// animated color over it.
#[allow(deprecated)] // Widget-scoped providers have no replacement.
fn add_providers(widget: &impl IsA<gtk::Widget>, input: &InputState) {
    add_provider(widget, &input.provider);
    widget.style_context().add_provider(
        &input.color_provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
    );
}

/// Connects an editor's signals.
fn attach(cx: &Ctx, editor: &Editor, input: &InputState) {
    let widget = editor.widget();
    match editor {
        Editor::Line(t) => {
            add_providers(t, input);
            let c = cx.clone();
            t.connect_insert_text(move |t, text, pos| {
                let Some(input) = c.user_edit() else { return };
                let fit = c.allowed(|| usize::from(t.text_length()), text);
                if !fit.is_empty() {
                    c.inserted(&input, fit);
                }
                if fit.len() < text.len() {
                    t.stop_signal_emission_by_name("insert-text");
                    if !fit.is_empty() {
                        input.clipping.set(true);
                        t.insert_text(fit, pos);
                        input.clipping.set(false);
                    }
                }
            });
            let c = cx.clone();
            t.connect_delete_text(move |_, start, end| {
                if start != end
                    && let Some(input) = c.user_edit()
                {
                    c.deleted(&input);
                }
            });
            let c = cx.clone();
            t.connect_paste_clipboard(move |t| {
                if !c.pasting(t.upcast_ref()) {
                    t.stop_signal_emission_by_name("paste-clipboard");
                }
            });
            let c = cx.clone();
            t.connect_changed(move |_| c.changed());
            let c = cx.clone();
            t.connect_preedit_changed(move |_, text| c.preedit_changed(text));
            let c = cx.clone();
            t.connect_local("activate", false, move |_| {
                c.submitted();
                None
            });
            for property in ["cursor-position", "selection-bound"] {
                let c = cx.clone();
                t.connect_notify_local(Some(property), move |_, _| c.selection_changed());
            }
        }
        Editor::Area { scroller, view } => {
            add_providers(scroller, input);
            add_providers(view, input);
            let buffer = view.buffer();
            let c = cx.clone();
            buffer.connect_insert_text(move |b, iter, text| {
                if let Some(input) = c.input.upgrade() {
                    let start = iter.offset();
                    let end = start + text.chars().count() as i32;
                    input.lines.borrow_mut().edit(start, end);
                }
                let Some(input) = c.user_edit() else { return };
                let fit = c.allowed(|| b.char_count().max(0) as usize, text);
                if !fit.is_empty() {
                    c.inserted(&input, fit);
                }
                if fit.len() < text.len() {
                    b.stop_signal_emission_by_name("insert-text");
                    if !fit.is_empty() {
                        input.clipping.set(true);
                        // Inserting revalidates `iter` for the caller.
                        b.insert(iter, fit);
                        input.clipping.set(false);
                    }
                }
            });
            let c = cx.clone();
            buffer.connect_delete_range(move |_, start, end| {
                if let Some(input) = c.input.upgrade() {
                    let at = start.offset().min(end.offset());
                    input.lines.borrow_mut().edit(at, at);
                }
                if start != end
                    && let Some(input) = c.user_edit()
                {
                    c.deleted(&input);
                }
            });
            // Text copied from this editor brings its tags when it is pasted,
            // after its paragraphs have their own (which hold `lines` as they
            // are set).
            let c = cx.clone();
            buffer.connect_apply_tag(move |b, _, _, _| {
                if c.input
                    .upgrade()
                    .is_some_and(|i| i.lines.try_borrow().is_ok())
                {
                    b.stop_signal_emission_by_name("apply-tag");
                }
            });
            let c = cx.clone();
            view.connect_paste_clipboard(move |view| {
                if !c.pasting(view.upcast_ref()) {
                    view.stop_signal_emission_by_name("paste-clipboard");
                }
            });
            let c = cx.clone();
            buffer.connect_changed(move |_| {
                if let Some(input) = c.input.upgrade() {
                    input.edited_lines();
                }
                c.changed();
            });
            let c = cx.clone();
            view.connect_preedit_changed(move |_, text| c.preedit_changed(text));
            let c = cx.clone();
            buffer.connect_mark_set(move |b, _, mark| {
                if *mark == b.get_insert() || *mark == b.selection_bound() {
                    c.selection_changed();
                }
            });
            let c = cx.clone();
            buffer.connect_cursor_position_notify(move |_| c.selection_changed());
            // Scrolling the text moves the caret.
            let c = cx.clone();
            let adjustment = scroller.vadjustment();
            adjustment.connect_value_changed(move |_| {
                if let Some(input) = c.input.upgrade() {
                    input.scrolled_lines();
                }
                c.caret_moved();
            });
            // And moves a built-in bar's thumb, as the text's size does.
            let c = cx.clone();
            adjustment.connect_value_changed(move |_| c.scrolled());
            let c = cx.clone();
            adjustment.connect_changed(move |_| c.scrolled());
        }
    }

    // Focus is followed on the window: focus controllers only hear of it
    // while the window is active.
    let c = cx.clone();
    widget.connect_map(move |w| c.watch_window(w));

    // Whether a focus arrives with a press (`selectTextOnFocus`): seen
    // before the editor's own gestures, which focus it.
    let presses = gtk::EventControllerLegacy::new();
    presses.set_propagation_phase(gtk::PropagationPhase::Capture);
    let c = cx.clone();
    presses.connect_event(move |_, event| {
        c.pointer(event);
        glib::Propagation::Proceed
    });
    widget.add_controller(presses);

    // Backspace in an empty input deletes nothing, so no deletion reports
    // it. A return that submits a multiline input is taken here, before the
    // text view inserts a line break.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let c = cx.clone();
    let area = match editor {
        Editor::Area { view, .. } => Some(view.downgrade()),
        Editor::Line(_) => None,
    };
    keys.connect_key_pressed(move |keys, key, _, modifiers| {
        let Some(input) = c.input.upgrade() else {
            return glib::Propagation::Proceed;
        };
        // A paste that inserted nothing (an empty clipboard) ends here.
        input.pasting.set(false);
        // A key that moves the caret shows it, as typing does.
        blink::restart(&input);
        if input.key.replace(Some((key, modifiers))).is_none() {
            let weak = c.input.clone();
            glib::idle_add_local_once(move || {
                if let Some(input) = weak.upgrade() {
                    input.key.set(None);
                }
            });
        }
        let (editable, submit) = {
            let config = input.config.borrow();
            (config.editable, config.submit())
        };
        if key == gtk::gdk::Key::BackSpace && editable && input.editor.borrow().is_empty() {
            c.key_press("Backspace");
        }
        // Reported as on macOS; the window's keys then leave the field (or
        // dismiss a `closeOnEscape` window), unless plain Escape is cancelling
        // an active input-method composition.
        let plain = !modifiers.intersects(
            gtk::gdk::ModifierType::CONTROL_MASK
                | gtk::gdk::ModifierType::ALT_MASK
                | gtk::gdk::ModifierType::SHIFT_MASK
                | gtk::gdk::ModifierType::SUPER_MASK,
        );
        if key == gtk::gdk::Key::Escape && plain && input.composition.borrow().is_some() {
            if !input.cancelling_composition.replace(true) {
                let weak = c.input.clone();
                glib::idle_add_local_once(move || {
                    if let Some(input) = weak.upgrade() {
                        input.cancelling_composition.set(false);
                    }
                });
            }
            return glib::Propagation::Proceed;
        }
        input.cancelling_composition.set(false);
        if key == gtk::gdk::Key::Escape {
            c.key_press("Escape");
        }
        if editable
            && is_return(key)
            && submits(submit, modifiers)
            && let Some(view) = area.as_ref().and_then(|v| v.upgrade())
            && let Some(event) = keys.current_event()
        {
            // A return that commits a composition belongs to the input
            // method, which has now seen it (the view must not again).
            if !view.im_context_filter_keypress(&event) {
                c.submitted();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    widget.add_controller(keys);
}

fn new_editor(multiline: bool) -> Editor {
    if multiline {
        let view = gtk::TextView::new();
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.set_accepts_tab(false);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_has_frame(false);
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_child(Some(&view));
        Editor::Area { scroller, view }
    } else {
        // GTK gives a bare `GtkText` no role (its entries speak for it),
        // so assistive technologies would skip it.
        Editor::Line(
            gtk::glib::Object::builder::<gtk::Text>()
                .property("accessible-role", gtk::AccessibleRole::TextBox)
                .build(),
        )
    }
}

/// The widget assistive technologies know as the input's text box.
pub(crate) fn editor(view: &NshView) -> Option<gtk::Widget> {
    let input = view.state().input.clone()?;
    Some(input.editor.borrow().widget())
}

/// `Input`.
pub(crate) fn config(surface: &Rc<Surface>, view: &NshView, config: &InputConfig) {
    let Some(input) = view.state().input.clone() else {
        return;
    };
    let multiline = matches!(&*input.editor.borrow(), Editor::Area { .. });
    if config.multiline != multiline {
        let old = input.editor.borrow().clone();
        let text = old.text();
        let focused = input.focused.get();
        view.remove_native(&old.host());
        let editor = new_editor(config.multiline);
        if let Some(cx) = input.cx.get() {
            attach(cx, &editor, &input);
        }
        *input.editor.borrow_mut() = editor.clone();
        // The tags are the old editor's.
        let width = input.lines.borrow().width;
        input.lines.replace(LineBoxes {
            width,
            ..Default::default()
        });
        crate::access::editor_replaced(surface, view, &editor.widget());
        input.replace_text(&text);
        place(view, &input);
        if focused {
            editor.focus();
        }
    }

    let editor = input.editor.borrow().clone();
    let direction = if config.rtl {
        gtk::TextDirection::Rtl
    } else {
        gtk::TextDirection::Ltr
    };
    let xalign = xalign(config.align, config.rtl);
    let pango_lang = config
        .locale
        .map(|locale| gtk::pango::Language::from_string(locale.as_str()));
    let (purpose, hints) = purpose(config);
    match &editor {
        Editor::Line(t) => {
            t.set_visibility(!config.secure);
            // UIKit's and Android's bullet: GTK's default (●) is twice as large.
            t.set_invisible_char('•');
            t.set_editable(config.editable);
            t.set_alignment(xalign);
            t.set_input_purpose(purpose);
            t.set_input_hints(hints);
            t.set_direction(direction);
            t.pango_context().set_language(pango_lang.as_ref());
        }
        Editor::Area { scroller, view } => {
            // A built-in bar of the app's takes the indicator's place.
            let bar = if config.scrollbar_visible {
                gtk::PolicyType::Automatic
            } else {
                gtk::PolicyType::External
            };
            scroller.set_policy(gtk::PolicyType::Never, bar);
            view.set_editable(config.editable);
            view.set_cursor_visible(config.editable && !config.caret_hidden);
            view.set_justification(match config.align {
                TextAlign::Center => gtk::Justification::Center,
                TextAlign::Justify => gtk::Justification::Fill,
                _ if xalign > 0.5 => gtk::Justification::Right,
                _ => gtk::Justification::Left,
            });
            view.set_input_purpose(purpose);
            view.set_input_hints(hints);
            view.set_direction(direction);
            // GTK 4's GtkTextView builds private LTR/RTL Pango contexts and
            // GtkTextLayout's add_text_attrs() does not forward GtkTextTag's
            // language property to Pango for committed body runs, so only
            // single-line GtkText and the placeholder GtkLabel shape by locale.
        }
    }
    if let Editor::Area { view, .. } = &editor {
        input.lines.borrow_mut().configure(view, &config.style);
    }
    let label = &input.placeholder;
    label.set_label(&config.placeholder);
    label.set_xalign(xalign);
    label.set_direction(direction);
    label.pango_context().set_language(pango_lang.as_ref());
    if config.multiline {
        label.set_yalign(0.0);
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_ellipsize(gtk::pango::EllipsizeMode::None);
    } else {
        label.set_yalign(0.5);
        label.set_wrap(false);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    }

    let mut css = css(config);
    if let Editor::Area { .. } = &editor {
        // The label's lines as high as the typed ones.
        css.push_str(&placeholder_line_height(
            input.lines.borrow().placeholder_height(&config.style),
        ));
    } else if config.style.line_height.0 > 0.0 {
        css.push_str(&placeholder_line_height(config.style.line_height.0));
    }
    if *input.css.borrow() != css {
        input.provider.load_from_string(&css);
        *input.css.borrow_mut() = css;
    }
    *input.config.borrow_mut() = config.clone();
    report_scroll(surface, view, &input);
    input.update_placeholder();
    let first = !input.configured.replace(true);
    if first && config.auto_focus {
        auto_focus(&input, &editor);
    }
    place(view, &input);
}

/// Reports how far a multiline input's text scrolled while a bar of the
/// app's follows it (`InputConfig::report_scroll`).
fn report_scroll(surface: &Surface, view: &NshView, input: &InputState) {
    if !input.config.borrow().report_scroll {
        return;
    }
    let Editor::Area { scroller, .. } = &*input.editor.borrow() else {
        return;
    };
    let v = scroller.vadjustment();
    let width = px(scroller.width() as f32);
    let (offset, upper, page) = (v.value() as f32, v.upper() as f32, v.page_size() as f32);
    surface.control(|c| {
        c.input_scroll(
            view.id(),
            point(Points::ZERO, px(offset)),
            size(width, px(upper.max(page))),
            size(width, px(page)),
        );
    });
}

/// `Command::ScrollTo` for a multiline input: scrolls its text (a built-in
/// bar's drags).
pub(crate) fn scroll_to(view: &NshView, y: Points) {
    let Some(input) = view.state().input.clone() else {
        return;
    };
    if let Editor::Area { scroller, .. } = &*input.editor.borrow() {
        let v = scroller.vadjustment();
        let max = (v.upper() - v.page_size()).max(v.lower());
        v.set_value((y.0 as f64).clamp(v.lower(), max));
    }
}

/// Focuses the editor once it is on screen.
fn auto_focus(input: &Rc<InputState>, editor: &Editor) {
    let widget = editor.widget();
    if widget.is_mapped() {
        editor.focus();
        return;
    }
    let weak = Rc::downgrade(input);
    let handler = widget.connect_map(move |_| {
        let Some(input) = weak.upgrade() else { return };
        if let Some((widget, handler)) = input.auto_focus.borrow_mut().take() {
            widget.disconnect(handler);
        }
        input.editor.borrow().focus();
    });
    *input.auto_focus.borrow_mut() = Some((widget, handler));
}

/// Places the editor and the placeholder at the content box.
fn place(view: &NshView, input: &Rc<InputState>) {
    let content = input.content.get().unwrap_or_else(|| {
        let f = view.state().frame;
        Bounds {
            origin: Point {
                x: Points(0.0),
                y: Points(0.0),
            },
            size: Size {
                width: f.size.width,
                height: f.size.height,
            },
        }
    });
    if content.size.width.0 <= 0.0 || content.size.height.0 <= 0.0 {
        return;
    }
    let label = &input.placeholder;
    // The placeholder goes first: hosted widgets are drawn in order.
    match &*input.editor.borrow() {
        Editor::Line(t) => {
            // GTK centers one line in the field's height, as UIKit does;
            // a box shorter than the line grows around its center.
            let min = |w: &gtk::Widget| w.measure(gtk::Orientation::Vertical, -1).0 as f32;
            let height = content
                .size
                .height
                .0
                .max(min(t.upcast_ref()))
                .max(min(label.upcast_ref()));
            let rect = Bounds {
                origin: Point::new(
                    content.origin.x,
                    content.origin.y + (content.size.height - Points(height)) / 2.0,
                ),
                size: Size::new(content.size.width, Points(height)),
            };
            view.set_native(label, rect);
            view.set_native(t, rect);
        }
        Editor::Area {
            scroller,
            view: text,
        } => {
            // GTK's text view leaves its adjustment as it is while it
            // animates a scroll to the caret, and a new line starts one
            // just before the core grows the box for it: the scroll would
            // end a line down, at the old height, with a scroll bar.
            // Ending it lets the allocation coming for the new height set
            // the adjustment up again (and back to the top if everything
            // fits).
            if scroller.height() as f32 != content.size.height.0
                && let Some(adjustment) = text.vadjustment()
            {
                adjustment.set_value(adjustment.value());
            }
            let width = content.size.width.0.max(0.0) as i32;
            let height = label.measure(gtk::Orientation::Vertical, width).0 as f32;
            let config = input.config.borrow();
            let line_height = input.lines.borrow().placeholder_height(&config.style);
            let lift = placeholder_lift(text, label, &config, line_height, width);
            drop(config);
            view.set_native(
                label,
                Bounds {
                    origin: Point::new(content.origin.x, content.origin.y + Points(lift as f32)),
                    size: Size::new(content.size.width, content.size.height.max(Points(height))),
                },
            );
            // A field that shows nothing (an editor's own text sink) may be
            // laid out smaller than a character and its line: scrolling to
            // its caret then never settles, and every input method update
            // moves the caret, and the candidates the input method places
            // at it, by a pixel. It gets room for a line of a character or
            // two (more would move its caret off the editor's), and leaves
            // the pointer to what is under it.
            let invisible = {
                let config = input.config.borrow();
                config.caret_hidden && config.style.color.0 & 0xff == 0
            };
            scroller.set_can_target(!invisible);
            let content = if invisible {
                let line = text.create_pango_layout(Some("Ag")).pixel_size().1
                    + text.pixels_above_lines()
                    + text.pixels_below_lines();
                let line = line as f32;
                Bounds {
                    size: Size::new(
                        content.size.width.max(Points(line * 2.0)),
                        content.size.height.max(Points(line + 2.0)),
                    ),
                    ..content
                }
            } else {
                content
            };
            // The width the view gives the scroller.
            let width = content.size.width.0.ceil() as i32;
            let composition = input.composition.borrow();
            let preedit = composition.as_deref().unwrap_or_default();
            let height = content.size.height.0;
            input.lines.borrow_mut().wrap(text, width, height, preedit);
            input.rewrap();
            view.set_native(scroller, content);
        }
    }
}

/// Gives a text view's lines the configured height, on one baseline.
///
/// A text view ignores CSS's `line-height`, so the extra space goes around
/// the text rather than in the line (the caret is as tall as the text
/// between these pixels): above and below a paragraph, all of it between
/// its wrapped parts. A fallback font (CJK in a Latin font) makes a line
/// taller and puts its baseline lower than the main font's, so with the same
/// pixels the first such character typed would move the text down, and past
/// a box of one line's height, which then scrolls to the caret. Such a
/// paragraph has a tag of its own (a paragraph takes the pixels of its first
/// character): a line height factor shrinks its runs around their centers
/// until the baseline is the main font's, and pixels make up the height. A
/// wrapped part of it without the fallback font shrinks too, and stands a
/// little closer to its neighbours.
///
/// Without a `lineHeight` every line takes the main font's height with its
/// line gap, as [`crate::text`] measures the input's box: a text view, like
/// Pango, leaves the gap out. The line height factor then stretches the runs
/// too, as pixels are whole and the gap is not ([`natural_line`]). Here each
/// run has a factor of its own, for the wrapped line it is on
/// ([`natural_factors`]): one for the whole paragraph would squeeze the lines
/// that hold only the main font.
///
/// Those lines depend on the width. As GTK does with its own line layout, a
/// width change does the paragraphs on screen at once ([`Self::on_screen`])
/// and the rest while the main loop is idle ([`Self::rest`]). Until then they
/// keep the boxes of an older width, a few pixels off.
///
/// GTK gives an input method's composition no line height: one in a taller
/// fallback font makes its own line taller until it is committed, with
/// either kind of line.
#[derive(Default)]
struct LineBoxes {
    /// What the boxes were measured for.
    measured: Option<Measured>,
    /// The width the lines wrap at (0: not laid out yet).
    width: i32,
    /// The height of a line without a `lineHeight`.
    natural: f32,
    /// The main font's ascent and height.
    main: (f32, f32),
    /// The tags of the text that does not have the main font's box.
    tags: Vec<(ParagraphBox, gtk::TextTag)>,
    /// A tag without a look, on the text whose boxes may be another width's.
    /// It moves with the text as that is edited.
    pending: Option<gtk::TextTag>,
    /// The character range edited, until the buffer says it has changed.
    edited: Option<(i32, i32)>,
}

/// What [`LineBoxes`] were measured for.
#[derive(Clone, PartialEq)]
struct Measured {
    view: gtk::TextView,
    font: gtk::pango::FontDescription,
    /// The configured height (0: none).
    height: i32,
    /// What else changes where the lines wrap.
    letter_spacing: f32,
    features: String,
}

impl LineBoxes {
    /// Just before GTK lays out the lines off the screen, which it then does
    /// once, and after input and painting.
    const PRIORITY: i32 = gtk::TEXT_VIEW_PRIORITY_VALIDATE as i32 - 1;
    /// How long the main thread does paragraphs before it looks for input: a
    /// quarter of a frame at 120 Hz.
    const SLICE: std::time::Duration = std::time::Duration::from_millis(2);

    /// Measures the boxes for `style`, unless they are measured already.
    fn configure(&mut self, view: &gtk::TextView, style: &ResolvedTextStyle) {
        let font = crate::text::main_font_description(style);
        let height = style.line_height.0.round() as i32;
        let measured = Measured {
            view: view.clone(),
            font,
            height,
            letter_spacing: style.letter_spacing.0,
            features: font_features(style),
        };
        if self.measured.as_ref() == Some(&measured) {
            return;
        }
        let table = view.buffer().tag_table();
        let tags = self.tags.drain(..).map(|(_, tag)| tag);
        for tag in tags.chain(self.pending.take()) {
            table.remove(&tag);
        }
        self.main = font_line(view, &measured.font, "Ag");
        let metrics = view.pango_context().metrics(Some(&measured.font), None);
        let gap = metrics.height() - metrics.ascent() - metrics.descent();
        self.natural = natural_line(self.main.1, gap.max(0) as f32 / gtk::pango::SCALE as f32);
        let main = self.plain_box(height);
        view.set_pixels_above_lines(main.above);
        view.set_pixels_below_lines(main.below);
        view.set_pixels_inside_wrap(main.inside);
        self.measured = Some(measured);
        self.apply(view, 0, view.buffer().line_count() - 1, "");
    }

    /// The box of the lines without a tag, `height` high (0: naturally). The
    /// empty line at the end of a text is always one: it has no character to
    /// tag.
    fn plain_box(&self, height: i32) -> ParagraphBox {
        let height = if height > 0 {
            height
        } else {
            self.natural.round() as i32
        };
        paragraph_box(height, self.main, self.main)
    }

    /// The height of the placeholder's lines in `style`, the one measured.
    fn placeholder_height(&self, style: &ResolvedTextStyle) -> f32 {
        if style.line_height.0 > 0.0 {
            style.line_height.0
        } else {
            self.natural
        }
    }

    /// Notes an edit of the characters from `start` to `end`.
    fn edit(&mut self, start: i32, end: i32) {
        let (start, end) = match self.edited {
            Some((s, e)) => (s.min(start), e.max(end)),
            None => (start, end),
        };
        self.edited = Some((start, end));
    }

    /// Notes the width the lines wrap at, in a view `height` high. What a run
    /// beside others needs depends on the lines, so paragraphs with such runs
    /// are done again: here those on screen, the others in [`Self::rest`].
    fn wrap(&mut self, view: &gtk::TextView, width: i32, height: f32, preedit: &str) {
        let wraps = self.measured.as_ref().is_some_and(|m| m.height <= 0);
        if std::mem::replace(&mut self.width, width) != width && wraps {
            let buffer = view.buffer();
            let (start, end) = buffer.bounds();
            if self.pending.is_none() && next_mixed(start).is_some() {
                let tag = gtk::TextTag::new(None);
                buffer.tag_table().add(&tag);
                self.pending = Some(tag);
            }
            if let Some(pending) = &self.pending {
                buffer.apply_tag(pending, &start, &end);
            }
            if !preedit.is_empty() {
                let caret = buffer.iter_at_mark(&buffer.get_insert()).line();
                self.apply(view, caret, caret, preedit);
            }
        }
        self.on_screen(view, height, preedit);
    }

    /// Does the pending paragraphs on screen in a view `height` high.
    ///
    /// It adds up the heights the paragraphs have at the new width, as GTK
    /// still has the old ones where it has not laid the text out again. One
    /// that is not measured here counts as a single line, so some below the
    /// screen are done too.
    fn on_screen(&mut self, view: &gtk::TextView, height: f32, preedit: &str) {
        if self.pending.is_none() {
            return;
        }
        // GTK keeps the first paragraph where it is. Where that leaves the
        // view past the end of the text it scrolls, and so comes back here.
        let y = view.vadjustment().map_or(0.0, |a| a.value()) as i32;
        let (first, top) = view.line_at_y(y);
        let (first, over) = (first.line(), (y - top) as f32);
        let mut below = 0.0;
        for line in first..view.buffer().line_count() {
            if below >= over + height {
                break;
            }
            below += self.redo(view, line, preedit);
        }
    }

    /// Does the paragraph `line` if it is pending: the least height it has.
    fn redo(&mut self, view: &gtk::TextView, line: i32, preedit: &str) -> f32 {
        let mut lines = 1;
        if let Some(pending) = &self.pending
            && let Some(start) = view.buffer().iter_at_line(line)
            && start.has_tag(pending)
            && next_mixed(start) == Some(line)
        {
            lines = self.apply(view, line, line, preedit);
        }
        // GTK rounds a paragraph's height.
        (lines as f32 * self.natural).floor()
    }

    /// Does pending paragraphs from the top for [`Self::SLICE`]: whether any
    /// are left.
    fn rest(&mut self, view: &gtk::TextView, preedit: &str) -> bool {
        let until = std::time::Instant::now() + Self::SLICE;
        let buffer = view.buffer();
        while let Some(pending) = self.pending.clone() {
            let mut start = buffer.start_iter();
            if !start.has_tag(&pending) && !start.forward_to_tag_toggle(Some(&pending)) {
                buffer.tag_table().remove(&pending);
                self.pending = None;
                break;
            }
            start.set_line_offset(0);
            let mixed = next_mixed(start).and_then(|line| buffer.iter_at_line(line));
            let end = mixed.unwrap_or(buffer.end_iter());
            buffer.remove_tag(&pending, &start, &end);
            if let Some(mixed) = mixed.filter(|at| *at == start || at.has_tag(&pending)) {
                self.apply(view, mixed.line(), mixed.line(), preedit);
            }
            if std::time::Instant::now() >= until {
                return true;
            }
        }
        false
    }

    /// Gives the paragraphs `first` to `last` their boxes. `preedit` is the
    /// input method's composition, shown at the caret. Returns how many lines
    /// they have at least.
    fn apply(&mut self, view: &gtk::TextView, first: i32, last: i32, preedit: &str) -> usize {
        let Some(measured) = self.measured.clone() else {
            return 0;
        };
        let mut lines = 0;
        let height = measured.height;
        let buffer = view.buffer();
        let caret = buffer.iter_at_mark(&buffer.get_insert());
        let plain = self.plain_box(height);
        for line in first..=last {
            let Some(start) = buffer.iter_at_line(line) else {
                break;
            };
            let mut end = start;
            if !end.ends_line() {
                end.forward_to_line_end();
            }
            let mut text = buffer.text(&start, &end, true).to_string();
            let mut composed = 0..0;
            if line == caret.line() && !preedit.is_empty() {
                let at = buffer.text(&start, &caret, true).len();
                text.insert_str(at, preedit);
                composed = at..at + preedit.len();
            }
            // The boxes, and the character of the paragraph each starts at.
            let mut wrapped = 1;
            let boxes = if height > 0 {
                let metrics = if text.is_ascii() {
                    self.main
                } else {
                    font_line(view, &measured.font, &text)
                };
                vec![(0, paragraph_box(height, self.main, metrics))]
            } else if text.is_ascii() {
                vec![(0, natural_main_box(self.natural, self.main))]
            } else {
                let runs = font_runs(view, &measured, self.width, &text);
                wrapped = runs.len();
                self.natural_boxes(&runs, &text, composed)
            };
            lines += wrapped;
            let mut next = start;
            next.forward_line();
            if let Some(pending) = &self.pending {
                buffer.remove_tag(pending, &start, &next);
            }
            let tags: Vec<_> = boxes
                .iter()
                .map(|(_, b)| (*b != plain).then(|| self.tag(&buffer, *b)))
                .collect();
            for (i, tag) in tags.iter().enumerate() {
                let mut from = start;
                from.forward_chars(boxes[i].0);
                let mut to = next;
                if let Some((end, _)) = boxes.get(i + 1) {
                    to = start;
                    to.forward_chars(*end);
                }
                // Setting what is set would lay the paragraph out again.
                for (_, other) in &self.tags {
                    if Some(other) != tag.as_ref() {
                        buffer.remove_tag(other, &from, &to);
                    }
                }
                if let Some(tag) = tag {
                    let mut tagged = from;
                    let whole = from.has_tag(tag)
                        && (!tagged.forward_to_tag_toggle(Some(tag)) || tagged >= to);
                    if !whole {
                        buffer.apply_tag(tag, &from, &to);
                    }
                }
            }
        }
        lines
    }

    /// The boxes of a paragraph of `text` without a `lineHeight`, each with
    /// the character it starts at, from the runs of its `lines`. The bytes
    /// `composed` of the text are an input method's, not the buffer's.
    fn natural_boxes(
        &self,
        lines: &[Vec<FontRun>],
        text: &str,
        composed: std::ops::Range<usize>,
    ) -> Vec<(i32, ParagraphBox)> {
        // GTK does not shrink the composition, so pixels would come on top of
        // its own line's height.
        let (above, mut below) = if composed.is_empty() {
            natural_pixels(self.natural, self.main, lines.iter().flatten())
        } else {
            (0, 0)
        };
        let inside = above + below;
        // Without pixels a line of fallback fonts alone has its baseline too
        // low. The last one can still have pixels below: the box would cut off
        // what hangs under it.
        let last = lines.iter().rposition(|line| !line.is_empty());
        if let Some(last) = last.filter(|_| inside == 0 && composed.is_empty()) {
            below = natural_pixels(self.natural, self.main, &lines[last]).1;
        }
        let mut factors: Vec<(usize, f32)> = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let pixels = if Some(i) == last {
                above + below
            } else {
                inside
            };
            let height = self.natural - pixels as f32;
            let shrinks = natural_factors(height, self.main, line);
            factors.extend(line.iter().zip(shrinks).map(|(run, f)| (run.start, f)));
        }
        // A line's runs come in the order they are drawn.
        factors.sort_unstable_by_key(|(start, _)| *start);
        let mut boxes: Vec<(i32, ParagraphBox)> = Vec::new();
        let (mut chars, mut byte) = (0, 0);
        for (start, shrink) in factors {
            // Where the run starts in the buffer's text.
            let to = start.max(byte);
            let skip = composed.start.clamp(byte, to)..composed.end.clamp(byte, to);
            chars += text[byte..skip.start].chars().count() + text[skip.end..to].chars().count();
            byte = to;
            let b = ParagraphBox {
                above,
                below,
                inside,
                shrink,
            };
            // A run of the composition alone has no text to tag.
            if boxes.last().is_some_and(|(at, _)| *at == chars as i32) {
                boxes.pop();
            }
            if boxes.last().is_none_or(|(_, last)| *last != b) {
                boxes.push((chars as i32, b));
            }
        }
        // A paragraph takes the pixels of its first character, in a run or not.
        match boxes.first_mut() {
            Some((at, _)) => *at = 0,
            None => boxes.push((0, natural_main_box(self.natural, self.main))),
        }
        boxes
    }

    /// The tag of `paragraph`.
    fn tag(&mut self, buffer: &gtk::TextBuffer, paragraph: ParagraphBox) -> gtk::TextTag {
        if let Some((_, tag)) = self.tags.iter().find(|(p, _)| *p == paragraph) {
            return tag.clone();
        }
        let tag = gtk::TextTag::builder()
            .pixels_above_lines(paragraph.above)
            .pixels_below_lines(paragraph.below)
            .pixels_inside_wrap(paragraph.inside)
            .build();
        if paragraph.shrink != 1.0 {
            tag.set_property("line-height", paragraph.shrink);
        }
        buffer.tag_table().add(&tag);
        self.tags.push((paragraph, tag.clone()));
        tag
    }
}

/// The next paragraph from the start of one, `at`, that has a tag on a part of
/// it: several fonts. The others need the same boxes at any width.
fn next_mixed(mut at: gtk::TextIter) -> Option<i32> {
    while at.forward_to_tag_toggle(None::<&gtk::TextTag>) && !at.is_end() {
        if !at.starts_line() {
            return Some(at.line());
        }
    }
    None
}

/// The ascent and height of a line of `text` in `font`, with its fallback
/// fonts.
fn font_line(view: &gtk::TextView, font: &gtk::pango::FontDescription, text: &str) -> (f32, f32) {
    let layout = view.create_pango_layout(Some(text));
    layout.set_font_description(Some(font));
    let pixels = |units: i32| units as f32 / gtk::pango::SCALE as f32;
    (pixels(layout.baseline()), pixels(layout.size().1))
}

/// A run of a line in one font.
#[derive(Clone, Copy, Debug)]
struct FontRun {
    /// Its first byte in the paragraph.
    start: usize,
    ascent: f32,
    height: f32,
}

impl FontRun {
    /// How far its center, which a line height factor leaves in place, is
    /// above the baseline.
    fn center(&self) -> f32 {
        self.ascent - self.height / 2.0
    }
}

/// The runs of each line of `text`, with its fallback fonts, as a text view
/// `width` pixels wide wraps it (0: not wrapped).
fn font_runs(
    view: &gtk::TextView,
    measured: &Measured,
    width: i32,
    text: &str,
) -> Vec<Vec<FontRun>> {
    let layout = view.create_pango_layout(Some(text));
    layout.set_font_description(Some(&measured.font));
    if width > 0 {
        // The view keeps a pixel for its caret.
        layout.set_width((width - 1).max(1).saturating_mul(gtk::pango::SCALE));
        layout.set_wrap(gtk::pango::WrapMode::WordChar);
    }
    let attrs = gtk::pango::AttrList::new();
    if measured.letter_spacing != 0.0 {
        let spacing = (measured.letter_spacing * gtk::pango::SCALE as f32) as i32;
        attrs.insert(gtk::pango::AttrInt::new_letter_spacing(spacing));
    }
    if !measured.features.is_empty() {
        attrs.insert(gtk::pango::AttrFontFeatures::new(&measured.features));
    }
    layout.set_attributes(Some(&attrs));
    let pixels = |units: i32| units as f32 / gtk::pango::SCALE as f32;
    let mut lines = vec![Vec::new()];
    let mut iter = layout.iter();
    loop {
        if let Some(run) = iter.run_readonly() {
            let (_, logical) = iter.run_extents();
            lines.last_mut().expect("a line").push(FontRun {
                start: run.item().offset() as usize,
                ascent: pixels(iter.baseline() - logical.y()),
                height: pixels(logical.height()),
            });
        } else {
            // Each line ends with no run.
            lines.push(Vec::new());
        }
        if !iter.next_run() {
            break;
        }
    }
    // Nothing follows the last line.
    lines.pop_if(|line| line.is_empty());
    lines
}

/// What puts a paragraph's lines on the main font's baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ParagraphBox {
    /// Pixels above and below it.
    above: i32,
    below: i32,
    /// Pixels between its wrapped lines.
    inside: i32,
    /// The factor of its runs' heights.
    shrink: f32,
}

/// The height of a line without a `lineHeight` in a font `height` high that
/// asks for `gap` between lines.
///
/// A text view rounds a paragraph's height. Where the gap would only make it
/// round up past the line's own height, the line stays just below that:
/// the lines of a text would else not fit the box measured for them. A
/// hundredth of a pixel does not count: layout rounds that box too.
fn natural_line(height: f32, gap: f32) -> f32 {
    let line = height + gap;
    let whole = height.round().max((line + 0.01).floor());
    // Half a pixel rounds up; Pango rounds to 1/1024 of one.
    line.min(whole + 0.49).max(height)
}

/// The box of text in the `main` font (ascent, height) alone, in lines
/// `height` high without a `lineHeight`.
fn natural_main_box(height: f32, main: (f32, f32)) -> ParagraphBox {
    ParagraphBox {
        above: 0,
        below: 0,
        inside: 0,
        shrink: height / main.1.max(1.0),
    }
}

/// The run that sets the box of lines with `runs`, the others shrinking into
/// it: one in the `main` font (ascent, height), else the one that puts the
/// baseline the nearest to that font's.
fn leading_run<'a>(
    main: (f32, f32),
    runs: impl IntoIterator<Item = &'a FontRun>,
) -> Option<&'a FontRun> {
    let center = main.0 - main.1 / 2.0;
    let off = |run: &FontRun| (run.center() - center).abs();
    runs.into_iter().min_by(|a, b| off(a).total_cmp(&off(b)))
}

/// The pixels above and below the lines of a paragraph with `runs`, part of
/// their `height`, that put a line of fallback fonts alone on the `main`
/// font's baseline, to a quarter of a pixel. A paragraph with text in the main font
/// has none: a line of that font has no room for them.
fn natural_pixels<'a>(
    height: f32,
    main: (f32, f32),
    runs: impl IntoIterator<Item = &'a FontRun>,
) -> (i32, i32) {
    // The main font's height tells it: Pango may move its baseline a little on
    // a line that starts in another font.
    let Some(lead) = leading_run(main, runs).filter(|run| run.height != main.1) else {
        return (0, 0);
    };
    // Each pixel on one side moves the center of the rest by half of one.
    let off = 2.0 * (lead.center() - (main.0 - main.1 / 2.0));
    // The rest reaches from the baseline at least: pixels stay on their side.
    let baseline = main.0 + (height - main.1) / 2.0;
    let most = if off > 0.0 {
        height - baseline
    } else {
        baseline
    };
    let pixels = off.abs().min(most).round() as i32;
    if off > 0.0 { (0, pixels) } else { (pixels, 0) }
}

/// The line height factor of each of a line's `runs` for the line to be
/// `height` high. The factor scales a run around its center.
fn natural_factors(height: f32, main: (f32, f32), runs: &[FontRun]) -> Vec<f32> {
    let Some(lead) = leading_run(main, runs) else {
        return Vec::new();
    };
    let center = lead.center();
    // A line reaches to its baseline, also from a run scaled off it.
    let scaled = height.min(2.0 * (height - center.abs())).max(1.0);
    let (above, below) = (scaled / 2.0 + center, scaled / 2.0 - center);
    runs.iter()
        .map(|run| {
            if (run.ascent, run.height) == (lead.ascent, lead.height) {
                return scaled / run.height.max(1.0);
            }
            // As much as fits on either side of its center; 0 is no factor.
            let half = (above - run.center()).min(below + run.center());
            (2.0 * half / run.height.max(1.0)).clamp(0.01, 1.0)
        })
        .collect()
}

/// The box of a paragraph whose line has `metrics` (ascent, height) among
/// lines `height` high of the `main` font: that font stands centered, with
/// no pixels if it is taller. Pixels are whole,
/// rounded as the text view rounds its lines (`pixel_size` rounds up); the
/// shrinking is not, for the baselines to meet exactly.
fn paragraph_box(height: i32, main: (f32, f32), metrics: (f32, f32)) -> ParagraphBox {
    let baseline = ((height - main.1.round() as i32).max(0) / 2) as f32 + main.0;
    // A run shrinks around its center, half of it off its ascent.
    let excess = (metrics.0 - baseline).max(0.0);
    let shrunk = (metrics.1 - 2.0 * excess).max(1.0);
    let above = (baseline - metrics.0).max(0.0).round() as i32;
    let below = (height - above - shrunk.round() as i32).max(0);
    ParagraphBox {
        above,
        below,
        inside: above + below,
        shrink: shrunk / metrics.1.max(1.0),
    }
}

/// How far to move a multiline placeholder for its first line to stand on
/// the first typed line's baseline. A label's line with a fallback font
/// (CJK in a Latin font) sits lower than the font's own: each run is
/// centered in the line height around its own font, and the line starts at
/// the highest of them. Measured from the config, as the label only takes
/// the style sheet's font and line height on its next frame.
fn placeholder_lift(
    text: &gtk::TextView,
    label: &gtk::Label,
    config: &InputConfig,
    line_height: f32,
    width: i32,
) -> i32 {
    let font = crate::text::main_font_description(&config.style);
    let baseline = |layout: gtk::pango::Layout| {
        layout.set_font_description(Some(&font));
        layout.baseline() as f32 / gtk::pango::SCALE as f32
    };
    let typed = baseline(text.create_pango_layout(Some("Ag")));
    let layout = label.create_pango_layout(Some(&config.placeholder));
    layout.set_width(width.saturating_mul(gtk::pango::SCALE));
    layout.set_wrap(gtk::pango::WrapMode::WordChar);
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(gtk::pango::AttrInt::new_line_height_absolute(
        (line_height * gtk::pango::SCALE as f32) as i32,
    ));
    layout.set_attributes(Some(&attrs));
    (typed + text.pixels_above_lines() as f32 - baseline(layout)).round() as i32
}

/// The horizontal alignment of the text (0: left, 1: right).
fn xalign(align: TextAlign, rtl: bool) -> f32 {
    match align {
        TextAlign::Center => 0.5,
        TextAlign::Right => 1.0,
        TextAlign::Left | TextAlign::Justify => 0.0,
        TextAlign::Auto if rtl => 1.0,
        TextAlign::Auto => 0.0,
    }
}

/// What the input method is told about the field.
fn purpose(config: &InputConfig) -> (gtk::InputPurpose, gtk::InputHints) {
    let purpose = match (config.secure, config.keyboard) {
        (true, KeyboardType::Number) => gtk::InputPurpose::Pin,
        (true, _) => gtk::InputPurpose::Password,
        (false, KeyboardType::Default) => gtk::InputPurpose::FreeForm,
        (false, KeyboardType::Number) => gtk::InputPurpose::Digits,
        (false, KeyboardType::Decimal | KeyboardType::Numeric) => gtk::InputPurpose::Number,
        (false, KeyboardType::NumbersAndPunctuation) => gtk::InputPurpose::FreeForm,
        (false, KeyboardType::Email) => gtk::InputPurpose::Email,
        (false, KeyboardType::Phone) => gtk::InputPurpose::Phone,
        (false, KeyboardType::Url) => gtk::InputPurpose::Url,
    };
    // A visible password is typed as it is: never capitalized, checked,
    // completed or learned.
    let password = config.visible_password();
    let mut hints = match config.auto_capitalize {
        _ if password => gtk::InputHints::NONE,
        AutoCapitalize::None => gtk::InputHints::NONE,
        AutoCapitalize::Sentences => gtk::InputHints::UPPERCASE_SENTENCES,
        AutoCapitalize::Words => gtk::InputHints::UPPERCASE_WORDS,
        AutoCapitalize::Characters => gtk::InputHints::UPPERCASE_CHARS,
    };
    hints |= if config.auto_correct && !password {
        gtk::InputHints::SPELLCHECK | gtk::InputHints::WORD_COMPLETION
    } else {
        gtk::InputHints::NO_SPELLCHECK
    };
    if config.secure || password {
        hints |= gtk::InputHints::PRIVATE;
    }
    (purpose, hints)
}

/// The input's style sheet: GTK's decoration off (the view draws the
/// node's), the font and colors of the config on.
fn css(config: &InputConfig) -> String {
    use std::fmt::Write;
    let s = &config.style;
    let css_color = |c| crate::decor::rgba(c).to_str().to_string();
    let color = css_color(s.color);
    let mut font = String::new();
    if let Some(families) = s.font_family.and_then(|f| css_families(&f.name())) {
        let _ = write!(font, "font-family: {families}; ");
    }
    let _ = write!(
        font,
        "font-size: {}px; font-weight: {}; font-style: {}; letter-spacing: {}px;",
        s.font_size.0,
        s.font_weight,
        if s.italic { "italic" } else { "normal" },
        s.letter_spacing.0,
    );
    let features = font_features(s);
    if !features.is_empty() {
        let _ = write!(font, " font-feature-settings: {features};");
    }
    if s.font_variation_settings != Default::default() {
        let _ = write!(
            font,
            " font-variation-settings: {};",
            s.font_variation_settings.css()
        );
    }
    let caret = if config.caret_hidden {
        "transparent".to_owned()
    } else {
        config.caret_color.map_or_else(|| color.clone(), css_color)
    };
    let placeholder = config
        .placeholder_color
        .map_or_else(|| format!("alpha({color}, 0.5)"), css_color);
    let mut css = format!(
        "text, textview, textview > text, scrolledwindow, label.nsh-placeholder {{ \
         background: none; border: none; box-shadow: none; outline: none; padding: 0; \
         margin: 0; min-height: 0; min-width: 0; color: {color}; caret-color: {caret}; \
         -gtk-secondary-caret-color: {caret}; {font} }}\n\
         label.nsh-placeholder {{ color: {placeholder}; opacity: 1; }}\n\
         text.nsh-composing, textview.nsh-composing, textview.nsh-composing > text, \
         text.nsh-caret-off, textview.nsh-caret-off, textview.nsh-caret-off > text {{ \
         caret-color: transparent; \
         -gtk-secondary-caret-color: transparent; }}\n"
    );
    // Always set: GTK themes draw the selection with the background this
    // sheet clears, and hide it while the window is in the backdrop. iOS
    // tints it with the system blue when there is no `selectionColor`; a
    // translucent one is drawn as written.
    let selection = css_color(nsh_core::selection::highlight_color(
        config
            .selection_color
            .unwrap_or(nsh_core::Color(0x007a_ffff)),
        nsh_core::geometry::percentage(0.3),
    ));
    let _ = writeln!(
        css,
        "text > selection, textview > text > selection, \
         text > selection:backdrop, textview > text > selection:backdrop {{ \
         background-color: {selection}; color: {color}; }}"
    );
    css
}

/// The OpenType features of `style` as CSS and Pango write them, empty for
/// none.
fn font_features(style: &ResolvedTextStyle) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for (tag, value) in style.font_feature_settings.effective(style.font_variant) {
        if !out.is_empty() {
            out.push_str(", ");
        }
        let tag = std::str::from_utf8(&tag).expect("validated ASCII tag");
        let _ = write!(out, "\"{tag}\" {value}");
    }
    out
}

/// The rule that makes the placeholder's lines `height` pixels high.
fn placeholder_line_height(height: f32) -> String {
    format!("label.nsh-placeholder {{ line-height: {height}px; }}\n")
}

/// A `fontFamily` as a CSS family list, with the names [`crate::text`]
/// maps; `None` for the desktop's UI font, which GTK widgets use without
/// one (`gtk-font-name`).
fn css_families(name: &str) -> Option<String> {
    let families: Vec<String> = name
        .split(',')
        .map(|f| f.trim().trim_matches(['"', '\'']))
        .filter(|f| !f.is_empty())
        .filter_map(|f| match f {
            "system-ui" | "sans-serif" | "ui-sans-serif" => None,
            "ui-monospace" | "monospace" => Some("monospace".to_owned()),
            "ui-serif" | "serif" => Some("serif".to_owned()),
            f => Some(format!("\"{}\"", f.replace(['"', '\\'], ""))),
        })
        .collect();
    (!families.is_empty()).then(|| families.join(", "))
}

/// The text input `view` holds now (`None`: it is no input).
#[cfg(feature = "dev")]
pub(crate) fn current_text(view: &NshView) -> Option<String> {
    let input = view.state().input.clone()?;
    let text = input.editor.borrow().text();
    Some(text)
}

/// Whether the input `view` inserts what is pasted (`pasteBehavior`).
#[cfg(feature = "dev")]
pub(crate) fn pastes_text(view: &NshView) -> bool {
    view.state().input.clone().is_some_and(|input| {
        input.config.borrow().paste_behavior == nsh_core::PasteBehavior::Insert
    })
}

/// `InputValue`: JS's text, unless the user typed since JS saw `count`.
/// True when it is dropped as stale: a selection JS set with it is stale
/// too.
pub(crate) fn value(view: &NshView, text: &str, count: u32) -> bool {
    let Some(input) = view.state().input.clone() else {
        return false;
    };
    if count < input.count.get() {
        return true;
    }
    if input.editor.borrow().text() == text {
        return false;
    }
    if input.composition.borrow().is_some() {
        *input.held.borrow_mut() = Some((text.to_owned(), count));
        return false;
    }
    input.replace_text(text);
    false
}

/// The view's animated values changed (a frame of a native animation):
/// applies an animated text color to the editor.
pub(crate) fn animated(view: &NshView) {
    let (input, color) = {
        let s = view.state();
        let Some(input) = s.input.clone() else { return };
        (input, s.anim.color)
    };
    if input.anim_color.replace(color) == color {
        return;
    }
    let css = color.map_or_else(String::new, |c| {
        let c = crate::decor::rgba(c).to_str();
        format!("text, textview, textview > text {{ color: {c}; }}")
    });
    input.color_provider.load_from_string(&css);
}

/// `InputContent`.
pub(crate) fn content(view: &NshView, content: Bounds<Points>) {
    let Some(input) = view.state().input.clone() else {
        return;
    };
    input.content.set(Some(content));
    place(view, &input);
    // The text wraps again once GTK lays the editor out at its new size
    // (before idle callbacks run).
    if let Some(cx) = input.cx.get() {
        let c = cx.clone();
        glib::idle_add_local_once(move || c.caret_moved());
    }
}

/// An input accessory inserted into `parent`. There is no software
/// keyboard to show it over on the desktop, so it stays unmounted.
pub(crate) fn accessory(_surface: &Rc<Surface>, _parent: &NshView, child: &NshView) {
    log::debug!("input accessory {} is not shown on Linux", child.id());
}

/// Cancels an active input-method composition in the focused input under
/// `host`, returning `true` when one was active.
pub(crate) fn cancel_composition_in(host: &NshView) -> bool {
    let Some(focus) = host.root().and_then(|r| r.focus()) else {
        return false;
    };
    let Some(view) = focus
        .ancestor(NshView::static_type())
        .and_then(|v| v.downcast::<NshView>().ok())
    else {
        return false;
    };
    let Some(input) = view.state().input.clone() else {
        return false;
    };
    input.cx.get().is_some_and(Ctx::cancel_composition)
}

/// Resets the GTK input-method context attached to `editor` (both multiline
/// `gtk::TextView` and single-line `gtk::Text`).
fn reset_im_context(editor: &Editor) {
    match editor {
        Editor::Area { view, .. } => view.reset_im_context(),
        Editor::Line(text) => {
            for item in text.observe_controllers().into_iter().flatten() {
                if let Ok(controller) = item.downcast::<gtk::EventControllerKey>()
                    && let Some(im) = controller.im_context()
                {
                    im.reset();
                }
            }
        }
    }
}

#[cfg(all(test, feature = "dev"))]
pub(crate) fn use_simple_im_for_test(view: &NshView) {
    let Some(input) = view.state().input.clone() else {
        return;
    };
    let widget = input.editor.borrow().widget();
    for item in widget.observe_controllers().into_iter().flatten() {
        if let Ok(controller) = item.downcast::<gtk::EventControllerKey>()
            && let Some(im) = controller.im_context()
            && let Ok(multi) = im.downcast::<gtk::IMMulticontext>()
        {
            multi.set_context_id(Some("gtk-im-context-simple"));
        }
    }
}

#[cfg(all(test, feature = "dev"))]
pub(crate) fn native_preedit_for_test(view: &NshView) -> String {
    let Some(input) = view.state().input.clone() else {
        return String::new();
    };
    let widget = input.editor.borrow().widget();
    for item in widget.observe_controllers().into_iter().flatten() {
        if let Ok(controller) = item.downcast::<gtk::EventControllerKey>()
            && let Some(im) = controller.im_context()
        {
            let (preedit, _, _) = im.preedit_string();
            return preedit.to_string();
        }
    }
    String::new()
}

/// Whether `view`'s input is multiline (false for a view with none).
pub(crate) fn multiline(view: &NshView) -> bool {
    view.state()
        .input
        .as_ref()
        .is_some_and(|input| input.config.borrow().multiline)
}

/// Whether an input method is composing in `view`.
pub(crate) fn is_composing(view: &NshView) -> bool {
    view.state()
        .input
        .as_ref()
        .is_some_and(|i| i.composition.borrow().is_some())
}

#[cfg(all(test, feature = "dev"))]
pub(crate) fn is_composing_for_test(view: &NshView) -> bool {
    is_composing(view)
}

/// `focus()`.
pub(crate) fn focus(view: &NshView) {
    let input = view.state().input.clone();
    if let Some(input) = input {
        input.editor.borrow().focus();
    }
}

/// `blur()`.
pub(crate) fn blur(view: &NshView) {
    let input = view.state().input.clone();
    if let Some(input) = input {
        unfocus(&input.editor.borrow().widget());
    }
}

/// Unfocuses whatever input of the surface has focus, in any of its
/// windows (the main one and the app's own).
pub(crate) fn blur_all(surface: &Rc<Surface>) {
    let mut roots = vec![surface.root.clone()];
    roots.extend(crate::window::roots(surface).into_iter().map(|(_, r)| r));
    for root in roots {
        blur_in(root.upcast_ref());
    }
}

/// Unfocuses the input under `root` that has its window's focus, if any.
pub(crate) fn blur_in(root: &gtk::Widget) {
    if let Some(window) = root.root()
        && let Some(focus) = window.focus()
        && (focus.is::<gtk::Text>() || focus.is::<gtk::TextView>())
        && focus.is_ancestor(root)
    {
        window.set_focus(None::<&gtk::Widget>);
    }
}

/// Reports any pending edit of the focused input under `root` before the
/// main loop reaches idle, so a shortcut, menu item or press that keeps the
/// field focused sees the text already typed.
pub(crate) fn flush_in(root: &gtk::Widget) {
    if let Some(cx) = root
        .root()
        .and_then(|window| window.focus())
        .filter(|focus| focus.is_ancestor(root))
        .and_then(|focus| focus.ancestor(NshView::static_type()))
        .and_downcast::<NshView>()
        .and_then(|view| view.state().input.as_ref()?.cx.get().cloned())
    {
        cx.flush_change();
    }
}

/// `setSelection` (UTF-16 offsets).
pub(crate) fn set_selection(view: &NshView, start: u32, end: u32) {
    let Some(input) = view.state().input.clone() else {
        return;
    };
    let editor = input.editor.borrow().clone();
    let text = editor.text();
    editor.select(
        utf16_to_char(&text, start) as i32,
        utf16_to_char(&text, end) as i32,
    );
}

/// `Command::CommitComposition`: GTK resets the input method, as it does
/// when the focus leaves or the text changes under it, and the input method
/// ends its preedit there (`preedit_changed`), committing it or dropping it
/// as on a blur. A value JS wrote during the composition replaces what was
/// composed now rather than at that end: a commit coming then would be a
/// newer edit, and the value would be dropped as stale.
pub(crate) fn commit_composition(view: &NshView) {
    let Some(input) = view.state().input.clone() else {
        return;
    };
    if input.composition.borrow().is_none() {
        return;
    }
    let held = input.held.borrow_mut().take();
    // Not borrowed while GTK resets: the input method's signals come back here.
    let editor = input.editor.borrow().clone();
    let widget: &gtk::Widget = match &editor {
        Editor::Line(t) => t.upcast_ref(),
        Editor::Area { view, .. } => view.upcast_ref(),
    };
    if let Some(im) = im_context(widget) {
        im.reset();
    }
    if let Some((text, count)) = held
        && count >= input.count.get()
    {
        input.replace_text(&text);
    }
}

/// Whether the input method of the field `focus` (an input's editor or a
/// widget in it) takes the key `event`, offered before the app's bindings,
/// which run in the capture phase and would otherwise take it from the
/// field ([`crate::key_focus::press`]). False for a widget of no input, or
/// a read-only one (whose editor has no input method).
pub(crate) fn input_method_takes(focus: &gtk::Widget, event: &gtk::gdk::Event) -> bool {
    let Some(view) = focus
        .ancestor(NshView::static_type())
        .and_downcast::<NshView>()
    else {
        return false;
    };
    let Some(input) = view.state().input.clone() else {
        return false;
    };
    // Not borrowed while the input method runs: its signals come back here.
    let editor = input.editor.borrow().widget();
    if editor != *focus && !focus.is_ancestor(&editor) {
        return false;
    }
    im_context(&editor).is_some_and(|im| im.filter_keypress(event))
}

/// The input method context of an editor (`gtk::Text`, `gtk::TextView`).
/// GTK keeps it private and hands it to the editor's own key controller
/// (`gtk_event_controller_key_set_im_context`) while it is editable. It is
/// reset here rather than through `gtk_text_view_reset_im_context`, which
/// `gtk::Text` has no public counterpart of, and which resets only after
/// a key the input method took (`im-update`), not a composition that
/// reached the editor without one.
fn im_context(editor: &gtk::Widget) -> Option<gtk::IMContext> {
    let controllers = editor.observe_controllers();
    (0..controllers.n_items()).find_map(|i| {
        controllers
            .item(i)
            .and_downcast::<gtk::EventControllerKey>()?
            .im_context()
    })
}

/// `Command::InsertText`: `text` in place of the selection, as the user's
/// edit, through the editors' own keybinding signals, so GTK records it in
/// the undo history (`gtk_editable_insert_text` from outside an edit would
/// clear it, as a new `value` does). The input's handlers see it as a
/// paste: `maxLength` clips it, `onChangeText` reports it, no key does. A
/// text view inserts in one user action, one undo step; a line records a
/// replaced selection as its own step, as its own paste does.
pub(crate) fn insert_text(view: &NshView, text: &str) {
    let Some(input) = view.state().input.clone() else {
        return;
    };
    let (editable, multiline) = {
        let config = input.config.borrow();
        (config.editable, config.multiline)
    };
    if !editable {
        log::warn!("insertText: the input is read-only");
        return;
    }
    if input.composition.borrow().is_some() {
        // The input method's text would be committed around it.
        log::warn!("insertText: an input method is composing; nothing inserted");
        return;
    }
    let text = nsh_core::text_edit::pasted(text, multiline);
    let editor = input.editor.borrow().clone();
    // Neither the deletion nor the insertion types a key.
    input.pasting.set(true);
    match &editor {
        Editor::Line(t) => {
            if t.selection_bounds().is_some() {
                t.emit_by_name::<()>("delete-from-cursor", &[&gtk::DeleteType::Chars, &1i32]);
            }
            if !text.is_empty() {
                t.emit_by_name::<()>("insert-at-cursor", &[&text]);
            }
        }
        Editor::Area { view, .. } => {
            let buffer = view.buffer();
            buffer.begin_user_action();
            buffer.delete_selection(true, view.is_editable());
            if !text.is_empty() {
                buffer.insert_interactive_at_cursor(&text, view.is_editable());
            }
            buffer.end_user_action();
            view.scroll_mark_onscreen(&buffer.get_insert());
        }
    }
    input.pasting.set(false);
}

/// Return or Enter.
fn is_return(key: gtk::gdk::Key) -> bool {
    use gtk::gdk::Key;
    matches!(key, Key::Return | Key::KP_Enter | Key::ISO_Enter)
}

/// Whether a return with `modifiers` submits a multiline input whose
/// return does `behavior`: Shift+Return and Alt+Return insert a line break
/// all the same, as in desktop chat apps.
fn submits(behavior: SubmitBehavior, modifiers: gtk::gdk::ModifierType) -> bool {
    use gtk::gdk::ModifierType as M;
    behavior != SubmitBehavior::Newline && !modifiers.intersects(M::SHIFT_MASK | M::ALT_MASK)
}

/// Whether `key` types (a character, or a line break), replacing the
/// selection rather than deleting it.
fn types(key: gtk::gdk::Key, modifiers: gtk::gdk::ModifierType) -> bool {
    use gtk::gdk::ModifierType as M;
    let shortcut = modifiers.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK);
    !shortcut && (is_return(key) || key.to_unicode().is_some_and(|c| !c.is_control()))
}

/// Whether `key` is Undo or Redo (Ctrl+Z, Ctrl+Shift+Z, Ctrl+Y), whose
/// edits type no key.
fn undoes(key: gtk::gdk::Key, modifiers: gtk::gdk::ModifierType) -> bool {
    use gtk::gdk::{Key, ModifierType as M};
    modifiers.contains(M::CONTROL_MASK) && matches!(key.to_lower(), Key::z | Key::y)
}

/// The key an insertion reports (`onKeyPress`).
fn key_of(text: &str) -> &str {
    if text == "\n" { "Enter" } else { text }
}

/// The UTF-16 offset of character `chars` of `s` (clamped to its end).
fn char_to_utf16(s: &str, chars: usize) -> u32 {
    s.chars().take(chars).map(char::len_utf16).sum::<usize>() as u32
}

/// The character offset of UTF-16 offset `units` of `s`: an offset inside
/// a surrogate pair moves past the pair; one past the end clamps.
fn utf16_to_char(s: &str, units: u32) -> usize {
    let mut at = 0;
    for (i, c) in s.chars().enumerate() {
        if at >= units as usize {
            return i;
        }
        at += c.len_utf16();
    }
    s.chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_boxes() {
        let plain = |above, below| ParagraphBox {
            above,
            below,
            inside: above + below,
            shrink: 1.0,
        };
        let main = (14.0, 18.0);
        assert_eq!(paragraph_box(24, main, main), plain(3, 3));
        assert_eq!(paragraph_box(25, main, main), plain(3, 4));
        assert_eq!(paragraph_box(12, main, main), plain(0, 0));
        // A fallback font's taller line, shrunk onto the main font's baseline
        // (17) and height: 25 high, its ascent 20, loses 3 on either side.
        let tall = paragraph_box(24, (16.0, 21.0), (20.0, 25.0));
        assert_eq!((tall.above, tall.below), (0, 5));
        assert_eq!(tall.shrink, 19.0 / 25.0);
        // One that leaves the baseline alone keeps its height.
        assert_eq!(paragraph_box(30, (16.0, 21.0), (20.0, 25.0)), plain(0, 5));
        // Fractions of a pixel count: the baselines meet exactly.
        let tall = paragraph_box(24, (16.25, 21.0), (20.5, 25.0));
        assert_eq!(tall.shrink, 18.5 / 25.0);
    }

    /// The caret is the font's height, centered in a line of the configured
    /// height.
    #[test]
    fn a_line_height_keeps_the_caret_at_the_fonts_height() {
        crate::gtk_test::run(|| {
            let view = gtk::TextView::new();
            view.buffer().set_text("one\ntwo");
            let style = ResolvedTextStyle {
                font_size: Points(15.0),
                line_height: Points(24.0),
                ..Default::default()
            };
            // The text view's own font, as `css` gives it: the line box is
            // measured for it, and the theme's may be another height.
            let provider = gtk::CssProvider::new();
            provider.load_from_string("textview { font-size: 15px; }");
            add_provider(&view, &provider);
            let mut lines = LineBoxes::default();
            lines.configure(&view, &style);
            let window = gtk::Window::new();
            window.set_child(Some(&view));
            window.present();
            crate::gtk_test::wait_until(|| view.height() > 0);
            let buffer = view.buffer();
            let (first, _) = view.cursor_locations(Some(&buffer.start_iter()));
            let (second, _) = view.cursor_locations(Some(&buffer.end_iter()));
            window.destroy();
            assert_eq!(second.y() - first.y(), 24);
            assert!(first.height() < 24, "caret {}", first.height());
            assert_eq!(first.y(), (24 - first.height()) / 2);
        });
    }

    /// A fallback font in a line (CJK here) leaves the line's height and
    /// baseline as they are, typed or composed.
    #[test]
    fn a_fallback_font_keeps_the_lines_baseline() {
        crate::gtk_test::run(|| {
            for font_size in [15.5, 16.0, 17.0] {
                let view = gtk::TextView::new();
                let style = ResolvedTextStyle {
                    font_size: Points(font_size),
                    line_height: Points(24.0),
                    ..Default::default()
                };
                let provider = gtk::CssProvider::new();
                provider.load_from_string(&format!("textview {{ font-size: {font_size}px; }}"));
                add_provider(&view, &provider);
                let window = gtk::Window::new();
                window.set_child(Some(&view));
                window.present();
                crate::gtk_test::wait_until(|| view.height() > 0);
                let mut lines = LineBoxes::default();
                lines.configure(&view, &style);
                let font = crate::text::main_font_description(&style);
                let buffer = view.buffer();
                let mut set = |text: &str| {
                    buffer.set_text(text);
                    lines.apply(&view, 0, buffer.line_count() - 1, "");
                };
                // Where a line of `text` has its baseline with `shrink`.
                let baseline = |text: &str, shrink: f32| {
                    let layout = view.create_pango_layout(Some(text));
                    layout.set_font_description(Some(&font));
                    let attrs = gtk::pango::AttrList::new();
                    attrs.insert(gtk::pango::AttrFloat::new_line_height(f64::from(shrink)));
                    layout.set_attributes(Some(&attrs));
                    layout.baseline() as f32 / gtk::pango::SCALE as f32
                };
                let height = || view.line_yrange(&buffer.start_iter()).1;
                set("NSH");
                assert!(crate::gtk_test::wait_until(|| height() == 24));
                let main = font_line(&view, &font, "Ag");
                let centered = ((24 - main.1.round() as i32) / 2) as f32 + main.0;
                // Without a CJK font on the machine no fallback font lowers the
                // baseline, so there is nothing to keep still.
                let fallback = font_line(&view, &font, "\u{7684}");
                if paragraph_box(24, main, fallback).shrink == 1.0 {
                    window.destroy();
                    continue;
                }
                for text in ["NSH\u{7684}", "\u{7684}\u{7684}"] {
                    set(text);
                    assert!(
                        crate::gtk_test::wait_until(|| height() == 24),
                        "{text} at {font_size}: {}",
                        height()
                    );
                    let metrics = font_line(&view, &font, text);
                    let shrink = paragraph_box(24, main, metrics).shrink;
                    assert!(
                        (baseline(text, shrink) - centered).abs() < 0.1,
                        "{text} at {font_size}"
                    );
                }
                // Only a paragraph with the fallback font takes its box.
                set("NSH\n\u{7684}");
                assert!(buffer.start_iter().tags().is_empty());
                let second = buffer.iter_at_line(1).expect("a second line");
                assert!(!second.tags().is_empty());
                assert_eq!(view.line_yrange(&second).0, 24);
                // Taking the character out takes its box back.
                set("NSH");
                assert!(buffer.start_iter().tags().is_empty());
                // A composition in the fallback font counts, and ends.
                lines.apply(&view, 0, 0, "\u{7684}");
                assert!(!buffer.start_iter().tags().is_empty());
                lines.apply(&view, 0, 0, "");
                assert!(buffer.start_iter().tags().is_empty());
                window.destroy();
            }
        });
    }

    /// Lines without a `lineHeight` keep to the font's natural height with
    /// its line gap, whole pixels of it for a paragraph.
    #[test]
    fn natural_boxes() {
        // A gap that reaches the next whole pixel, or not; none.
        assert_eq!(natural_line(22.5, 0.5), 23.0);
        assert_eq!(natural_line(22.5, 0.495), 22.995);
        assert_eq!(natural_line(18.0, 0.25), 18.25);
        assert_eq!(natural_line(19.0, 0.75), 19.49);
        assert_eq!(natural_line(15.75, 0.0), 15.75);
        let main = (14.5, 18.0);
        assert_eq!(natural_main_box(18.0, main).shrink, 1.0);
        assert_eq!(natural_main_box(18.5, main).shrink, 18.5 / 18.0);
        let run = |(ascent, height)| FontRun {
            start: 0,
            ascent,
            height,
        };
        // How far a line reaches above and below its baseline.
        let reach = |runs: &[FontRun], factors: &[f32]| {
            let sides = runs.iter().zip(factors).map(|(run, f)| {
                let half = run.height * f / 2.0;
                (half + run.center(), half - run.center())
            });
            sides.fold((0f32, 0f32), |(a, d), (up, down)| (a.max(up), d.max(down)))
        };
        let (latin, cjk, emoji) = (run(main), run((18.5, 23.0)), run((15.0, 19.0)));
        // Beside the main font the others shrink into its box, which is as
        // on a line of its own.
        assert_eq!(natural_pixels(18.5, main, &[cjk, latin]), (0, 0));
        assert_eq!(natural_factors(18.5, main, &[latin]), [18.5 / 18.0]);
        // Also with its baseline moved by a line that starts in another font.
        let moved = run((main.0 + 0.42, main.1));
        assert_eq!(natural_pixels(18.5, main, &[cjk, moved]), (0, 0));
        for runs in [[latin, cjk, emoji], [emoji, cjk, latin]] {
            let factors = natural_factors(18.5, main, &runs);
            let (above, below) = reach(&runs, &factors);
            assert!((above - 14.75).abs() < 0.01, "{factors:?}: {above}");
            assert!((below - 3.75).abs() < 0.01, "{factors:?}: {below}");
        }
        // Alone they fill the height, and pixels put them on its baseline.
        for (main, runs) in [
            (main, &[cjk][..]),
            (main, &[cjk, emoji]),
            // One whose scaled run ends above the baseline.
            ((13.25, 18.0), &[cjk]),
        ] {
            let (over, under) = natural_pixels(18.5, main, runs);
            let height = 18.5 - (over + under) as f32;
            let factors = natural_factors(height, main, runs);
            let (above, below) = reach(runs, &factors);
            assert!((above + below - height).abs() < 0.01, "{runs:?}");
            assert!((over as f32 + above - main.0 - 0.25).abs() <= 0.5);
        }
    }

    /// Whether Chinese is drawn in a fallback font here. CI's runners have no
    /// font for it, so no line there mixes two fonts.
    fn has_chinese_font() -> bool {
        let layout = gtk::TextView::new().create_pango_layout(Some("\u{4e2d}"));
        let found = layout.unknown_glyphs_count() == 0;
        if !found {
            eprintln!("skipped: no font for Chinese is installed");
        }
        found
    }

    /// An area without a `lineHeight` lays its lines out as high as a text of
    /// the same style, which its box is measured as: with the font's line gap,
    /// and in fallback fonts too.
    #[test]
    fn natural_lines_are_as_high_as_a_texts() {
        use nsh_core::TextEngine;
        crate::gtk_test::run(|| {
            let engine = crate::text::PangoTextEngine::new("sans-serif".into());
            let window = gtk::Window::new();
            let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
            window.set_child(Some(&column));
            window.present();
            let wrapped = "wrapped text ".repeat(12);
            // The fallback font on one of the wrapped lines, or on some.
            let with_cjk = format!("{wrapped}\u{4e2d}");
            let cjk_inside = format!("{wrapped}\u{4e2d} {wrapped}");
            let with_emoji = format!("{wrapped}\u{1f600}");
            let cjk = "\u{4e2d}\u{6587}".repeat(30);
            let cjk_with_latin = format!("{cjk} wrapped {cjk}");
            let cjk_with_emoji = format!("{cjk}\u{1f600}{cjk}");
            let ten = ["Line"; 10].join("\n");
            let mut areas = Vec::new();
            let chinese = has_chinese_font();
            // At 20 px a line of Liberation Sans is 22.3 px high, 23 with its gap.
            for family in ["Liberation Sans", "Liberation Mono"] {
                for font_size in [16.0, 20.0] {
                    let style = ResolvedTextStyle {
                        font_size: Points(font_size),
                        font_family: Some(nsh_core::FontFamily::new(family)),
                        ..Default::default()
                    };
                    let provider = gtk::CssProvider::new();
                    provider.load_from_string(&css(&InputConfig {
                        style,
                        ..Default::default()
                    }));
                    for (text, lines) in [
                        ("Grace", 1),
                        ("", 1),
                        ("a\n", 2),
                        ("a\n\nb", 3),
                        (&ten, 10),
                        ("\u{4f60}\n\u{597d}", 2),
                        ("a\u{4f60}\nb", 2),
                        ("\u{1f600}\na\u{1f600}", 2),
                        (&wrapped, 0),
                        (&with_cjk, 0),
                        (&cjk_inside, 0),
                        (&with_emoji, 0),
                        (&cjk, 0),
                        (&cjk_with_latin, 0),
                        (&cjk_with_emoji, 0),
                    ] {
                        if !chinese && text.contains(['\u{4e2d}', '\u{4f60}']) {
                            continue;
                        }
                        let view = gtk::TextView::new();
                        view.set_wrap_mode(gtk::WrapMode::WordChar);
                        view.set_size_request(220, -1);
                        view.set_halign(gtk::Align::Start);
                        add_provider(&view, &provider);
                        column.append(&view);
                        let mut boxes = LineBoxes::default();
                        boxes.configure(&view, &style);
                        let buffer = view.buffer();
                        buffer.set_text(text);
                        boxes.apply(&view, 0, buffer.line_count() - 1, "");
                        // Laid out narrower first: other runs share a line then.
                        boxes.wrap(&view, 120, f32::MAX, "");
                        boxes.wrap(&view, 220, f32::MAX, "");
                        let mut measured = nsh_core::AttributedText::default();
                        measured.push(text, style);
                        if text.is_empty() || text.ends_with('\n') {
                            measured.push("\u{200b}", style);
                        }
                        // A text view keeps a pixel of its width for the caret.
                        let width = Some(Points(219.0));
                        let height = engine.measure(&engine.prepare(&measured), width).height.0;
                        areas.push((family, font_size, text.to_owned(), lines, view, height));
                    }
                }
            }
            // The sum of the paragraphs' heights, once all are laid out.
            let end = |view: &gtk::TextView| {
                let buffer = view.buffer();
                (0..buffer.line_count()).try_fold(0, |sum, line| {
                    let (_, height) = view.line_yrange(&buffer.iter_at_line(line)?);
                    (height > 0).then_some(sum + height)
                })
            };
            assert!(crate::gtk_test::wait_until(|| {
                areas
                    .iter()
                    .all(|(.., view, _)| view.width() == 220 && end(view).is_some())
            }));
            // A click at the caret of a character finds that character (past
            // a line's end, where a space may hang, GTK finds none).
            for (family, size, text, _, view, _) in &areas {
                let mut at = view.buffer().start_iter();
                while !at.is_end() {
                    if !at.ends_line() && at.char() != ' ' {
                        let caret = view.cursor_locations(Some(&at)).0;
                        let middle = caret.y() + caret.height() / 2;
                        let found = view.iter_at_location(caret.x(), middle);
                        let found = found.map(|i| i.offset());
                        assert_eq!(found, Some(at.offset()), "{family} at {size}: {text:?}");
                    }
                    at.forward_cursor_position();
                }
            }
            // Where each wrapped line of a view starts, and its caret there.
            let carets = |view: &gtk::TextView| {
                let mut at = view.buffer().start_iter();
                let mut out = vec![view.cursor_locations(Some(&at)).0.y()];
                while view.forward_display_line(&mut at) {
                    out.push(view.cursor_locations(Some(&at)).0.y());
                }
                out
            };
            // The last line's caret hangs as far under its paragraph, whether
            // or not the lines above it hold the main font too: to a pixel.
            for (family, size, text, _, view, _) in &areas {
                if text != &cjk_with_latin {
                    continue;
                }
                let hang = |view: &gtk::TextView| {
                    let mut at = view.buffer().end_iter();
                    let (y, height) = view.line_yrange(&at);
                    at.backward_char();
                    let caret = view.cursor_locations(Some(&at)).0;
                    caret.y() + caret.height() - y - height
                };
                let alone = areas
                    .iter()
                    .find(|(f, s, t, ..)| (f, s, t) == (family, size, &cjk))
                    .map(|(.., view, _)| hang(view))
                    .expect("an area");
                let off = hang(view) - alone;
                assert!(off.abs() <= 1, "{family} at {size}: {off}");
            }
            // The character at the end moves none of the lines above its own.
            for (family, size, text, _, view, _) in &areas {
                if ![&with_cjk, &with_emoji].contains(&text) {
                    continue;
                }
                let latin = areas
                    .iter()
                    .find(|(f, s, t, ..)| (f, s, t) == (family, size, &wrapped))
                    .map(|(.., view, _)| carets(view))
                    .expect("an area");
                let above = latin.len() - 1;
                assert_eq!(carets(view)[..above], latin[..above], "{family} at {size}");
            }
            let heights: Vec<_> = areas
                .iter()
                .map(|(family, size, text, lines, view, height)| {
                    let name = format!("{family} at {size}: {text:?}");
                    (name, *lines, end(view).expect("laid out"), *height)
                })
                .collect();
            window.destroy();
            for (name, lines, got, height) in heights {
                // A text view's paragraphs are whole pixels high.
                let slack = 0.51 * lines.max(1) as f32;
                assert!(
                    (got as f32 - height).abs() <= slack,
                    "{name}: {got}, and {height} as a text"
                );
            }
        });
    }

    /// An input method that composes what the test tells it to.
    mod composer {
        use std::cell::RefCell;

        use gtk4::{gio, glib, prelude::*, subclass::prelude::*};

        thread_local! {
            static PREEDIT: RefCell<String> = const { RefCell::new(String::new()) };
        }

        #[derive(Default)]
        pub(super) struct Imp;

        #[glib::object_subclass]
        impl ObjectSubclass for Imp {
            const NAME: &'static str = "NshTestComposerIm";
            type Type = Im;
            type ParentType = gtk4::IMContext;
        }

        impl ObjectImpl for Imp {}

        impl IMContextImpl for Imp {
            fn preedit_string(&self) -> (glib::GString, gtk4::pango::AttrList, i32) {
                let text = PREEDIT.with_borrow(|text| glib::GString::from(text.as_str()));
                (text, gtk4::pango::AttrList::new(), 0)
            }
        }

        glib::wrapper! {
            pub(super) struct Im(ObjectSubclass<Imp>) @extends gtk4::IMContext;
        }

        /// Makes it the input method of `view`.
        pub(super) fn attach(view: &gtk4::TextView) -> gtk4::IMContext {
            gio::IOExtensionPoint::implement(
                "gtk-im-module",
                Im::static_type(),
                "nsh-test-composer",
                0,
            )
            .expect("GTK's extension point");
            let im = super::im_context(view.upcast_ref()).expect("an input method");
            im.downcast_ref::<gtk4::IMMulticontext>()
                .expect("GTK's own context")
                .set_context_id(Some("nsh-test-composer"));
            im
        }

        /// Composes `text`, as an input method does.
        pub(super) fn compose(im: &gtk4::IMContext, text: &str) {
            PREEDIT.set(text.to_owned());
            im.emit_by_name::<()>("preedit-changed", &[]);
        }
    }

    /// A composition without a `lineHeight` leaves the wrapped lines it is not
    /// on as they are, and in the main font its own too. GTK shrinks no
    /// composition: a taller font makes that line taller, by no more than
    /// the font is.
    #[test]
    fn a_composition_keeps_the_other_lines() {
        crate::gtk_test::run(|| {
            if !has_chinese_font() {
                return;
            }
            let style = ResolvedTextStyle {
                font_size: Points(16.0),
                font_family: Some(nsh_core::FontFamily::new("Liberation Sans")),
                ..Default::default()
            };
            let wrapped = "wrapped text ".repeat(12);
            let cjk = "\u{4e2d}\u{6587}".repeat(30);
            let view = gtk::TextView::new();
            view.set_wrap_mode(gtk::WrapMode::WordChar);
            view.set_size_request(220, -1);
            view.set_halign(gtk::Align::Start);
            view.set_valign(gtk::Align::Start);
            let provider = gtk::CssProvider::new();
            provider.load_from_string(&css(&InputConfig {
                style,
                ..Default::default()
            }));
            add_provider(&view, &provider);
            let boxes = Rc::new(RefCell::new(LineBoxes::default()));
            boxes.borrow_mut().configure(&view, &style);
            boxes.borrow_mut().wrap(&view, 220, f32::MAX, "");
            // As `preedit_changed` does, before the view shows the text.
            let b = boxes.clone();
            view.connect_preedit_changed(move |view, text| {
                let buffer = view.buffer();
                let line = buffer.iter_at_mark(&buffer.get_insert()).line();
                b.borrow_mut().apply(view, line, line, text);
            });
            let window = gtk::Window::new();
            window.set_child(Some(&view));
            window.present();
            crate::gtk_test::wait_until(|| view.width() == 220);
            let im = composer::attach(&view);
            let buffer = view.buffer();
            let font = crate::text::main_font_description(&style);
            let taller = font_line(&view, &font, "\u{4e2d}").1 - boxes.borrow().natural;
            let height = || {
                // The view lays the paragraph out again on its next frames.
                let settled = std::time::Instant::now() + std::time::Duration::from_millis(150);
                crate::gtk_test::wait_until(|| std::time::Instant::now() >= settled);
                view.line_yrange(&buffer.end_iter()).1
            };
            let first_lines = || {
                let mut at = buffer.start_iter();
                (0..4)
                    .map(|_| {
                        let y = view.cursor_locations(Some(&at)).0.y();
                        view.forward_display_line(&mut at);
                        y
                    })
                    .collect::<Vec<_>>()
            };
            let mut seen = Vec::new();
            for (text, preedit) in [
                (&wrapped, "ni"),
                (&wrapped, "\u{4f60}"),
                (&cjk, "ni"),
                (&cjk, "\u{4f60}"),
            ] {
                buffer.set_text(text);
                buffer.place_cursor(&buffer.end_iter());
                boxes.borrow_mut().apply(&view, 0, 0, "");
                let (before, above) = (height(), first_lines());
                composer::compose(&im, preedit);
                let (during, above_during) = (height(), first_lines());
                composer::compose(&im, "");
                seen.push((text, preedit, before, during, height()));
                if *text == wrapped {
                    assert_eq!(above, above_during, "{preedit}");
                }
            }
            window.destroy();
            for (text, preedit, before, during, after) in seen {
                let name = format!("{preedit} in {text}: {before}, {during}, {after}");
                assert_eq!(before, after, "{name}");
                let grown = if preedit.is_ascii() { 0.0 } else { taller };
                assert!(((during - before) as f32 - grown).abs() <= 1.0, "{name}");
            }
        });
    }

    /// A shown area of paragraphs in two fonts.
    struct Area {
        surface: Rc<Surface>,
        window: gtk::Window,
        input: Rc<InputState>,
        scroller: gtk::ScrolledWindow,
        view: gtk::TextView,
        config: InputConfig,
    }

    impl Area {
        const ID: nsh_core::NodeId = 2;

        /// `count` paragraphs in a box `width` × `height`, all laid out.
        fn new(count: usize, width: f32, height: f32) -> Area {
            use nsh_core::{MountItem, ROOT_ID, ViewKind};
            let config = InputConfig {
                multiline: true,
                style: ResolvedTextStyle {
                    font_size: Points(16.0),
                    font_family: Some(nsh_core::FontFamily::new("Liberation Sans")),
                    ..Default::default()
                },
                ..Default::default()
            };
            let surface = crate::gtk_test::surface();
            let id = Area::ID;
            crate::gtk_test::apply(
                &surface,
                &[
                    MountItem::Create {
                        id,
                        kind: ViewKind::Input,
                    },
                    MountItem::Insert {
                        parent: ROOT_ID,
                        child: id,
                        before: None,
                    },
                    MountItem::Input {
                        id,
                        config: Box::new(config.clone()),
                    },
                ],
            );
            let input = crate::gtk_test::view(&surface, id).state().input.clone();
            let input = input.expect("input state");
            let Editor::Area { scroller, view } = input.editor.borrow().clone() else {
                panic!("a multiline editor");
            };
            let window = gtk::Window::new();
            window.set_default_size(700, 500);
            window.set_child(Some(&surface.root));
            window.present();
            let area = Area {
                surface,
                window,
                input,
                scroller,
                view,
                config,
            };
            let text: Vec<_> = (0..count).map(paragraph).collect();
            area.view.buffer().set_text(&text.join("\n"));
            area.resize(width, height);
            area.settle();
            area
        }

        fn resize(&self, width: f32, height: f32) {
            let frame = crate::gtk_test::frame(0.0, 0.0, width, height);
            crate::gtk_test::apply(
                &self.surface,
                &[
                    nsh_core::MountItem::Frame {
                        id: Area::ID,
                        frame,
                    },
                    nsh_core::MountItem::InputContent {
                        id: Area::ID,
                        content: frame,
                    },
                ],
            );
        }

        fn configure(&self, config: &InputConfig) {
            let view = crate::gtk_test::view(&self.surface, Area::ID);
            super::config(&self.surface, &view, config);
        }

        fn pending(&self) -> bool {
            self.input.lines.borrow().pending.is_some()
        }

        /// Waits until the editor has the size of the box and nothing is left
        /// to do, by it or by GTK.
        fn settle(&self) {
            assert!(crate::gtk_test::wait_until(|| {
                let content = self.input.content.get().expect("a box").size;
                self.view.width() as f32 == content.width.0
                    && self.scroller.height() as f32 == content.height.0
                    && !self.pending()
                    && self.input.rewrap.borrow().is_none()
            }));
            // GTK is through once an idle of a lower priority runs.
            let idle = Rc::new(Cell::new(false));
            let set = idle.clone();
            glib::idle_add_local_once(move || set.set(true));
            assert!(crate::gtk_test::wait_until(|| idle.get()));
        }

        /// Runs the main loop until a part of the pending work is done.
        fn begin(&self) {
            let before = self.pending_start().expect("pending work");
            assert!(crate::gtk_test::wait_until(
                || self.pending_start() != Some(before)
            ));
            assert!(self.pending(), "too little text to stop in the middle");
        }

        /// Whether one of the paragraphs `lines` is pending.
        fn waits(&self, mut lines: std::ops::RangeInclusive<usize>) -> bool {
            let pending = self.input.lines.borrow().pending.clone();
            let buffer = self.view.buffer();
            pending.is_some_and(|tag| {
                lines.any(|i| {
                    buffer
                        .iter_at_line(i as i32)
                        .is_some_and(|at| at.has_tag(&tag))
                })
            })
        }

        /// The first pending character.
        fn pending_start(&self) -> Option<i32> {
            let pending = self.input.lines.borrow().pending.clone()?;
            let mut at = self.view.buffer().start_iter();
            (at.has_tag(&pending) || at.forward_to_tag_toggle(Some(&pending))).then(|| at.offset())
        }

        /// The boxes of each paragraph: where they start, and what they are.
        fn boxes(&self) -> Vec<Vec<(i32, Option<ParagraphBox>)>> {
            boxes(&self.view, &self.input.lines.borrow())
        }

        /// The boxes a new editor `width` wide gives this text.
        fn expected(&self, width: i32) -> Vec<Vec<(i32, Option<ParagraphBox>)>> {
            let view = gtk::TextView::new();
            view.set_wrap_mode(gtk::WrapMode::WordChar);
            add_providers(&view, &self.input);
            let mut lines = LineBoxes {
                width,
                ..Default::default()
            };
            view.buffer().set_text(&self.input.editor.borrow().text());
            lines.configure(&view, &self.input.config.borrow().style);
            boxes(&view, &lines)
        }

        /// The first and last paragraph on screen, where GTK has them now.
        fn shown(&self) -> std::ops::RangeInclusive<usize> {
            let y = self.scroller.vadjustment().value() as i32;
            let line = |y| self.view.line_at_y(y).0.line() as usize;
            line(y)..=line(y + self.view.height() - 1)
        }

        /// Checks each frame painted from now on: the paragraphs it shows have
        /// the boxes of a new editor `width` wide.
        fn watch(&self, width: i32) -> Watch {
            let expected = self.expected(width);
            let clock = self.view.frame_clock().expect("a shown view");
            let (input, view) = (self.input.clone(), self.view.clone());
            let bar = self.scroller.vadjustment();
            let frames = Rc::new(Cell::new(0));
            let wrong = Rc::new(RefCell::new(Vec::new()));
            let (count, found) = (frames.clone(), wrong.clone());
            let handler = clock.connect_after_paint(move |_| {
                if view.width() != width {
                    return;
                }
                let lines = input.lines.borrow();
                frames.set(frames.get() + 1);
                let y = bar.value() as i32;
                let line = |y| view.line_at_y(y).0.line();
                for i in line(y)..=line(y + view.height() - 1) {
                    if paragraph_boxes(&view, &lines, i) != expected[i as usize] {
                        wrong.borrow_mut().push((i, y));
                    }
                }
            });
            Watch {
                clock,
                handler: Some(handler),
                frames: count,
                wrong: found,
            }
        }

        fn close(self) {
            self.window.destroy();
        }
    }

    /// The frames painted since [`Area::watch`].
    struct Watch {
        clock: gtk::gdk::FrameClock,
        handler: Option<glib::SignalHandlerId>,
        frames: Rc<Cell<i32>>,
        /// The paragraphs painted with other boxes, and the scroll offsets.
        wrong: Rc<RefCell<Vec<(i32, i32)>>>,
    }

    impl Watch {
        /// Waits for another frame.
        fn frame(&self) {
            let before = self.frames.get();
            assert!(crate::gtk_test::wait_until(|| self.frames.get() > before));
        }

        fn end(mut self) {
            self.clock
                .disconnect(self.handler.take().expect("a handler"));
            assert_eq!(*self.wrong.borrow(), [], "paragraphs painted wrong");
        }
    }

    /// About 130 Chinese characters with a Latin word somewhere in them.
    fn paragraph(i: usize) -> String {
        let cjk = |n| "\u{4e2d}\u{6587}".repeat(n);
        let before = 5 + i * 7 % 50;
        format!("{} wrapped {}", cjk(before), cjk(61 - before))
    }

    fn boxes(view: &gtk::TextView, lines: &LineBoxes) -> Vec<Vec<(i32, Option<ParagraphBox>)>> {
        (0..view.buffer().line_count())
            .map(|line| paragraph_boxes(view, lines, line))
            .collect()
    }

    fn paragraph_boxes(
        view: &gtk::TextView,
        lines: &LineBoxes,
        line: i32,
    ) -> Vec<(i32, Option<ParagraphBox>)> {
        let at = |at: &gtk::TextIter| {
            let mut on = lines.tags.iter().filter(|(_, tag)| at.has_tag(tag));
            let found = on.next().map(|(b, _)| *b);
            assert!(on.next().is_none(), "two boxes at {}", at.offset());
            found
        };
        let mut iter = view.buffer().iter_at_line(line).expect("a line");
        let mut out = vec![(0, at(&iter))];
        while iter.forward_to_tag_toggle(None::<&gtk::TextTag>) && iter.line() == line {
            out.push((iter.line_offset(), at(&iter)));
        }
        out.dedup_by_key(|(_, b)| *b);
        out
    }

    /// A width change does the paragraphs on screen at once and the rest when
    /// idle, for the newest width, and then stops.
    #[test]
    fn a_width_change_does_the_screen_first() {
        crate::gtk_test::run(|| {
            if !has_chinese_font() {
                return;
            }
            let area = Area::new(300, 220.0, 200.0);
            let bar = area.scroller.vadjustment();
            let old = area.boxes();
            assert_eq!(old, area.expected(220));
            // Scrolled to the top, the middle, and the end, where a wider
            // view shows more paragraphs above.
            for part in [0.0, 0.5, 1.0] {
                area.resize(220.0, 200.0);
                area.settle();
                bar.set_value((bar.upper() - bar.page_size()) * part);
                area.settle();
                let watch = area.watch(600);
                area.resize(600.0, 400.0);
                let expected = area.expected(600);
                let done = area.boxes();
                let off = (0..300).filter(|i| done[*i] != expected[*i]).count();
                assert!(off > 100, "{off} paragraphs left at {part}");
                watch.frame();
                area.settle();
                watch.end();
                assert_eq!(area.boxes(), expected, "at {part}");
            }
            // The newest width wins, also over work half done.
            area.resize(300.0, 400.0);
            area.begin();
            area.resize(350.0, 400.0);
            area.resize(400.0, 400.0);
            area.settle();
            assert_eq!(area.boxes(), area.expected(400));
            // Back to the old width.
            area.resize(220.0, 200.0);
            area.settle();
            area.resize(500.0, 200.0);
            area.begin();
            area.resize(220.0, 200.0);
            area.settle();
            assert_eq!(area.boxes(), old);
            area.close();
        });
    }

    /// What scrolls on screen before its turn is done as it does.
    #[test]
    fn scrolling_does_the_paragraphs_it_shows() {
        crate::gtk_test::run(|| {
            if !has_chinese_font() {
                return;
            }
            let area = Area::new(600, 220.0, 200.0);
            let bar = area.scroller.vadjustment();
            let mut width = 400;
            for part in [0.6, 0.62, 0.3, 1.0, 0.8] {
                bar.set_value(0.0);
                area.settle();
                let watch = area.watch(width);
                area.resize(width as f32, 200.0);
                watch.frame();
                bar.set_value((bar.upper() - bar.page_size()) * part);
                let shown = area.shown();
                assert!(area.waits(shown), "too little text to scroll in time");
                watch.frame();
                area.settle();
                watch.end();
                assert_eq!(area.boxes(), area.expected(width), "at {part}");
                width = 700 - width;
            }
            // A box that grows shows more of them.
            let watch = area.watch(width);
            area.resize(width as f32, 100.0);
            watch.frame();
            area.resize(width as f32, 480.0);
            watch.frame();
            area.settle();
            watch.end();
            area.close();
        });
    }

    /// Paragraphs above the screen that change height leave what is on screen
    /// where it is, the caret too.
    #[test]
    fn paragraphs_above_the_screen_move_nothing() {
        crate::gtk_test::run(|| {
            if !has_chinese_font() {
                return;
            }
            let area = Area::new(300, 220.0, 200.0);
            let bar = area.scroller.vadjustment();
            for part in [0.5, 1.0] {
                area.resize(220.0, 200.0);
                area.settle();
                bar.set_value((bar.upper() - bar.page_size()) * part);
                area.settle();
                // The caret goes on the paragraph in the middle of the screen.
                let middle = area.view.line_at_y(bar.value() as i32 + 100).0;
                area.view.buffer().place_cursor(&middle);
                area.settle();
                area.resize(300.0, 200.0);
                assert!(crate::gtk_test::wait_until(|| area.view.width() == 300));
                let caret = || {
                    let caret = area.view.cursor_locations(None).0;
                    (caret.y() - bar.value() as i32, caret.height())
                };
                let (at, first) = (caret(), *area.shown().start());
                let (value, mut moved) = (bar.value(), 0.0f64);
                let mut frames = 0;
                assert!(area.pending());
                let idle = Rc::new(Cell::new(false));
                let set = idle.clone();
                glib::idle_add_local_once(move || set.set(true));
                assert!(crate::gtk_test::wait_until(|| {
                    assert_eq!((caret(), *area.shown().start()), (at, first), "at {part}");
                    moved = moved.max((bar.value() - value).abs());
                    frames += 1;
                    idle.get() && !area.pending()
                }));
                assert!(frames > 5, "{frames} turns of the main loop");
                // The paragraphs above did change.
                assert!(moved > 100.0, "{moved} px at {part}");
                area.settle();
                assert_eq!(area.boxes(), area.expected(300));
            }
            area.close();
        });
    }

    /// The text and its style can change while paragraphs wait.
    #[test]
    fn edits_and_styles_while_paragraphs_wait() {
        crate::gtk_test::run(|| {
            if !has_chinese_font() {
                return;
            }
            let area = Area::new(300, 220.0, 200.0);
            let buffer = area.view.buffer();
            let line = |line| buffer.iter_at_line(line).expect("a line");
            type Edit<'a> = &'a dyn Fn();
            let edits: [(&str, Edit); 6] = [
                ("typing in one that waits", &|| {
                    buffer.insert(&mut line(200), "\u{4e2d} word \u{6587}");
                }),
                ("a paragraph at the top", &|| {
                    buffer.insert(&mut line(0), "word \u{4e2d}\n\n");
                }),
                ("joining one done and one that waits", &|| {
                    let waits = buffer.iter_at_offset(area.pending_start().expect("work"));
                    let mut before = waits;
                    before.backward_chars(3);
                    buffer.delete(&mut before.clone(), &mut waits.clone());
                }),
                ("deleting many", &|| {
                    buffer.delete(&mut line(20), &mut line(120));
                }),
                ("pasting text that waits", &|| {
                    let (from, to) = (line(100), line(103));
                    buffer.insert_range(&mut line(1), &from, &to);
                }),
                ("deleting the end", &|| {
                    buffer.delete(&mut line(150), &mut buffer.end_iter());
                }),
            ];
            let mut width = 400;
            for (name, edit) in edits {
                area.resize(width as f32, 200.0);
                area.begin();
                edit();
                area.settle();
                assert_eq!(area.boxes(), area.expected(width), "{name}");
                width = 700 - width - 10;
            }
            // Text pasted from beside a Latin word to a line without one leaves
            // its boxes behind.
            let at = |i, chars| {
                let mut at = line(i);
                at.forward_chars(chars);
                at
            };
            buffer.insert_range(&mut at(1, 110), &at(10, 48), &at(10, 50));
            assert_eq!(area.boxes(), area.expected(700 - width - 10), "pasting");
            area.close();

            let area = Area::new(300, 220.0, 200.0);
            let mut config = area.config.clone();
            for (width, size, height) in [(400, 20.0, 0.0), (300, 20.0, 30.0), (400, 16.0, 0.0)] {
                area.resize(width as f32, 200.0);
                if size != 16.0 && height == 0.0 {
                    area.begin();
                }
                config.style.font_size = Points(size);
                config.style.line_height = Points(height);
                area.configure(&config);
                assert!(!area.pending(), "a new style does all");
                area.settle();
                assert_eq!(
                    area.boxes(),
                    area.expected(width),
                    "{size} px, {height} high"
                );
            }
            area.close();
        });
    }

    /// Nothing is left in the main loop, nor in the text, once the work is
    /// done or its input goes.
    #[test]
    fn waiting_paragraphs_end_with_their_input() {
        crate::gtk_test::run(|| {
            if !has_chinese_font() {
                return;
            }
            let source = |area: &Area| {
                let id = area.input.rewrap.borrow().as_ref().map(|id| id.as_raw())?;
                // SAFETY: only looks the source up.
                let found = unsafe {
                    glib::ffi::g_main_context_find_source_by_id(std::ptr::null_mut(), id)
                };
                (!found.is_null()).then_some(id)
            };
            let gone = |id| {
                // SAFETY: only looks the source up.
                unsafe {
                    glib::ffi::g_main_context_find_source_by_id(std::ptr::null_mut(), id).is_null()
                }
            };
            // Done: the tag that marks the text goes too.
            let area = Area::new(300, 220.0, 200.0);
            area.resize(400.0, 200.0);
            let id = source(&area).expect("a source");
            let tags = area.view.buffer().tag_table();
            let size = tags.size();
            area.settle();
            assert!(gone(id));
            assert_eq!(tags.size(), size - 1);

            // A single line in the meantime, and back.
            area.resize(300.0, 200.0);
            area.begin();
            let id = source(&area).expect("a source");
            let mut config = area.config.clone();
            config.multiline = false;
            area.configure(&config);
            assert!(crate::gtk_test::wait_until(|| gone(id)));
            assert!(area.input.rewrap.borrow().is_none());
            area.configure(&area.config);
            let Editor::Area { view, .. } = area.input.editor.borrow().clone() else {
                panic!("a multiline editor");
            };
            assert_eq!(boxes(&view, &area.input.lines.borrow()), area.expected(300));

            // The input goes.
            let area = Area::new(300, 220.0, 200.0);
            area.resize(400.0, 200.0);
            area.begin();
            let id = source(&area).expect("a source");
            let input = Rc::downgrade(&area.input);
            crate::gtk_test::apply(
                &area.surface,
                &[
                    nsh_core::MountItem::Remove { id: Area::ID },
                    nsh_core::MountItem::Delete { id: Area::ID },
                ],
            );
            area.close();
            assert!(input.upgrade().is_none(), "the input is freed");
            assert!(gone(id));
        });
    }

    /// Whether `view` draws something red: the caret of the test below.
    fn draws_red(window: &gtk::Window, view: &gtk::TextView) -> bool {
        let paintable = gtk::WidgetPaintable::new(Some(view));
        let snapshot = gtk::Snapshot::new();
        let (w, h) = (view.width() as f32, view.height() as f32);
        paintable.snapshot(&snapshot, f64::from(w), f64::from(h));
        let bounds = gtk::graphene::Rect::new(0.0, 0.0, w, h);
        let Some(node) = snapshot.to_node() else {
            return false;
        };
        let texture = window
            .renderer()
            .expect("a shown window has a renderer")
            .render_texture(&node, Some(&bounds));
        let mut downloader = gtk::gdk::TextureDownloader::new(&texture);
        downloader.set_format(gtk::gdk::MemoryFormat::R8g8b8a8Premultiplied);
        let (bytes, _) = downloader.download_bytes();
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] > 160 && p[1] < 80 && p[2] < 80 && p[3] > 160)
    }

    /// GTK draws an area's caret at the start of the preedit text.
    #[test]
    fn a_composing_area_hides_its_caret() {
        crate::gtk_test::run(|| {
            let view = gtk::TextView::new();
            view.buffer().set_text("one");
            let config = InputConfig {
                caret_color: Some(nsh_core::Color(0xff0000ff)),
                ..Default::default()
            };
            let provider = gtk::CssProvider::new();
            provider.load_from_string(&css(&config));
            add_provider(&view, &provider);
            let window = gtk::Window::new();
            window.set_child(Some(&view));
            window.present();
            crate::gtk_test::wait_until(|| view.height() > 0);
            view.grab_focus();
            view.set_cursor_visible(true);
            let shown = crate::gtk_test::wait_until(|| draws_red(&window, &view));
            view.add_css_class("nsh-composing");
            // The caret blinks: it has to stay away for longer than a blink.
            let settled = std::time::Instant::now() + std::time::Duration::from_millis(200);
            crate::gtk_test::wait_until(|| std::time::Instant::now() >= settled);
            let until = std::time::Instant::now() + std::time::Duration::from_millis(2500);
            let mut hidden = true;
            crate::gtk_test::wait_until(|| {
                hidden &= !draws_red(&window, &view);
                std::time::Instant::now() >= until
            });
            window.destroy();
            assert!(shown, "the caret shows before composing");
            assert!(hidden, "the caret hides while composing");
        });
    }

    /// `commit_composition` resets the input method each editor composes
    /// through: its preedit reaches the editor's `preedit-changed`.
    #[test]
    fn editors_give_their_input_method() {
        crate::gtk_test::run(|| {
            let line = gtk::Text::new();
            let area = gtk::TextView::new();
            let heard = Rc::new(Cell::new(0));
            let h = heard.clone();
            line.connect_preedit_changed(move |_, _| h.set(h.get() + 1));
            let h = heard.clone();
            area.connect_preedit_changed(move |_, _| h.set(h.get() + 10));
            for editor in [line.upcast_ref::<gtk::Widget>(), area.upcast_ref()] {
                im_context(editor)
                    .expect("an input method")
                    .emit_by_name::<()>("preedit-changed", &[]);
            }
            assert_eq!(heard.get(), 11);
            // A read-only line has none to compose through.
            line.set_editable(false);
            assert!(im_context(line.upcast_ref()).is_none());
        });
    }

    #[test]
    fn utf16_offsets() {
        let s = "a😀b";
        assert_eq!(char_to_utf16(s, 0), 0);
        assert_eq!(char_to_utf16(s, 1), 1);
        assert_eq!(char_to_utf16(s, 2), 3);
        assert_eq!(char_to_utf16(s, 3), 4);
        assert_eq!(char_to_utf16(s, 9), 4);
        assert_eq!(utf16_to_char(s, 0), 0);
        assert_eq!(utf16_to_char(s, 1), 1);
        assert_eq!(utf16_to_char(s, 2), 2);
        assert_eq!(utf16_to_char(s, 3), 2);
        assert_eq!(utf16_to_char(s, 4), 3);
        assert_eq!(utf16_to_char(s, 99), 3);
    }

    #[test]
    fn keys() {
        assert_eq!(key_of("\n"), "Enter");
        assert_eq!(key_of("x"), "x");
    }

    #[test]
    fn typing_keys() {
        use gtk::gdk::{Key, ModifierType as M};
        assert!(types(Key::a, M::empty()));
        assert!(types(Key::A, M::SHIFT_MASK));
        assert!(types(Key::Return, M::empty()));
        assert!(!types(Key::BackSpace, M::empty()));
        assert!(!types(Key::Delete, M::empty()));
        assert!(!types(Key::x, M::CONTROL_MASK));
        assert!(undoes(Key::z, M::CONTROL_MASK));
        assert!(undoes(Key::Z, M::CONTROL_MASK | M::SHIFT_MASK));
        assert!(!undoes(Key::z, M::empty()));
    }

    #[test]
    fn returns_that_submit() {
        use gtk::gdk::ModifierType as M;
        assert!(submits(SubmitBehavior::Submit, M::empty()));
        assert!(submits(SubmitBehavior::BlurAndSubmit, M::CONTROL_MASK));
        assert!(!submits(SubmitBehavior::Submit, M::SHIFT_MASK));
        assert!(!submits(SubmitBehavior::BlurAndSubmit, M::ALT_MASK));
        assert!(!submits(SubmitBehavior::Newline, M::empty()));
    }

    #[test]
    fn families() {
        assert_eq!(css_families("system-ui"), None);
        assert_eq!(css_families("ui-monospace").as_deref(), Some("monospace"));
        assert_eq!(
            css_families("Inter, 'Noto Sans', serif").as_deref(),
            Some("\"Inter\", \"Noto Sans\", serif")
        );
    }

    #[test]
    fn input_font_features_override_variants_and_reset() {
        let mut config = InputConfig::default();
        config.style.font_variant = nsh_core::FontVariant(nsh_core::FontVariant::TABULAR_NUMS);
        assert!(css(&config).contains("font-feature-settings: \"tnum\" 1;"));
        config.style.font_feature_settings =
            nsh_core::FontFeatureSettings::parse("'tnum' 0, 'ss01' 3").unwrap();
        assert!(css(&config).contains("font-feature-settings: \"ss01\" 3, \"tnum\" 0;"));
        config.style.font_feature_settings = Default::default();
        config.style.font_variant = Default::default();
        assert!(!css(&config).contains("font-feature-settings"));
    }

    #[test]
    fn alignment() {
        assert_eq!(xalign(TextAlign::Auto, false), 0.0);
        assert_eq!(xalign(TextAlign::Auto, true), 1.0);
        assert_eq!(xalign(TextAlign::Center, true), 0.5);
    }

    /// A pending user edit waits for the main loop to be idle, and `flush_in`
    /// reports it immediately for the focused input under `root` without
    /// touching an input in a sibling subtree of the same window.
    #[test]
    fn flush_in_reports_pending_edits_under_root_only() {
        use nsh_core::{MountItem, ROOT_ID, ViewKind};

        use crate::gtk_test::{apply, frame, run, surface, view, wait_until};

        run(|| {
            for multiline in [false, true] {
                let surface = surface();
                apply(
                    &surface,
                    &[
                        MountItem::Create {
                            id: 2,
                            kind: ViewKind::Input,
                        },
                        MountItem::Insert {
                            parent: ROOT_ID,
                            child: 2,
                            before: None,
                        },
                        MountItem::Frame {
                            id: 2,
                            frame: frame(0.0, 0.0, 160.0, 40.0),
                        },
                        MountItem::Input {
                            id: 2,
                            config: Box::new(InputConfig {
                                multiline,
                                ..Default::default()
                            }),
                        },
                    ],
                );
                let field = view(&surface, 2);
                surface.root.set_hexpand(true);
                surface.root.set_vexpand(true);
                let host = gtk::Box::new(gtk::Orientation::Vertical, 0);
                let other = gtk::Box::new(gtk::Orientation::Vertical, 0);
                host.append(&surface.root);
                host.append(&other);
                let window = gtk::Window::new();
                window.set_default_size(200, 200);
                window.set_child(Some(&host));
                window.present();
                assert!(wait_until(|| field.is_mapped() && field.width() > 0));
                focus(&field);
                assert!(wait_until(|| {
                    RootExt::focus(&window).is_some_and(|f| f.is_ancestor(&field))
                }));
                let input = field.state().input.clone().expect("input state");
                let editor = input.editor.borrow().clone();
                // User edit (outside `applying`): queues `flush_change` for idle.
                editor.set_text("hello");
                assert!(
                    input.pending.get(),
                    "edit waits for idle (multiline={multiline})"
                );

                // A sibling root in the same window does not flush this input.
                flush_in(other.upcast_ref());
                assert!(
                    input.pending.get(),
                    "sibling root leaves edit pending (multiline={multiline})"
                );

                // Flushing the input's own root reports the edit synchronously.
                flush_in(surface.root.upcast_ref());
                assert!(
                    !input.pending.get(),
                    "flush_in clears pending before idle (multiline={multiline})"
                );
                window.destroy();
            }
        });
    }

    #[test]
    fn single_line_input_and_placeholder_follow_pango_language() {
        use nsh_core::{MountItem, ROOT_ID, ViewKind};

        use crate::gtk_test::{apply, frame, run, surface, view};

        run(|| {
            let surface = surface();
            let zh = nsh_core::platform::Locale::parse("zh-CN").unwrap();
            let ja = nsh_core::platform::Locale::parse("ja").unwrap();
            let mut cfg = InputConfig {
                multiline: false,
                placeholder: "直骨海".into(),
                locale: Some(zh),
                ..Default::default()
            };
            apply(
                &surface,
                &[
                    MountItem::Create {
                        id: 2,
                        kind: ViewKind::Input,
                    },
                    MountItem::Insert {
                        parent: ROOT_ID,
                        child: 2,
                        before: None,
                    },
                    MountItem::Frame {
                        id: 2,
                        frame: frame(0.0, 0.0, 160.0, 32.0),
                    },
                    MountItem::Input {
                        id: 2,
                        config: Box::new(cfg.clone()),
                    },
                ],
            );
            let field = view(&surface, 2);
            let input = field.state().input.clone().expect("input state");
            let Editor::Line(text) = input.editor.borrow().clone() else {
                panic!("expected single-line GtkText");
            };
            assert_eq!(
                text.pango_context()
                    .language()
                    .map(|l| l.to_string())
                    .as_deref(),
                Some("zh-cn")
            );
            assert_eq!(
                input
                    .placeholder
                    .pango_context()
                    .language()
                    .map(|l| l.to_string())
                    .as_deref(),
                Some("zh-cn")
            );

            cfg.locale = Some(ja);
            config(&surface, &field, &cfg);
            assert_eq!(
                text.pango_context()
                    .language()
                    .map(|l| l.to_string())
                    .as_deref(),
                Some("ja")
            );
            assert_eq!(
                input
                    .placeholder
                    .pango_context()
                    .language()
                    .map(|l| l.to_string())
                    .as_deref(),
                Some("ja")
            );

            cfg.locale = None;
            config(&surface, &field, &cfg);
            assert_ne!(
                text.pango_context()
                    .language()
                    .map(|l| l.to_string())
                    .as_deref(),
                Some("ja")
            );
        });
    }
}

/// The caret's blink. GTK fades the caret of a focused field in and out on
/// the frame clock, which repaints the window every refresh for as long as
/// it blinks (10 s after the last keystroke): a key then waits for the next
/// of those frames, which the compositor paces to the refresh, and its
/// answer reaches the screen a refresh late. Inputs blink their caret here
/// instead, with GTK's settings, by switching it on and off
/// (`nsh-caret-off`, the input's style sheet): two repaints a blink, and a
/// key paints at once.
mod blink {
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };

    use gtk4::{self as gtk, glib, prelude::*};

    use super::InputState;

    /// The blink GTK's settings ask for: the period, and how long after the
    /// last edit the caret blinks before it stays on.
    #[derive(Clone, Copy)]
    struct Blink {
        time: Duration,
        timeout: Duration,
    }

    thread_local! {
        /// `None` until taken over, then `Some(None)` when the user turned
        /// blinking off.
        static BLINK: Cell<Option<Option<Blink>>> = const { Cell::new(None) };
    }

    /// Turns GTK's blink off once, keeping what its settings asked for.
    pub(super) fn take_over() {
        if BLINK.get().is_some() {
            return;
        }
        let Some(settings) = gtk::Settings::default() else {
            return;
        };
        let blink = settings.is_gtk_cursor_blink().then(|| Blink {
            time: Duration::from_millis(settings.gtk_cursor_blink_time().max(100) as u64),
            timeout: Duration::from_secs(settings.gtk_cursor_blink_timeout().max(1) as u64),
        });
        BLINK.set(Some(blink));
        if blink.is_some() {
            settings.set_gtk_cursor_blink(false);
        }
    }

    /// Shows the caret of `input` and, while it is focused, blinks it anew:
    /// on focus, on edits and on keys, as GTK does.
    pub(super) fn restart(input: &std::rc::Rc<InputState>) {
        if let Some(source) = input.blink.take() {
            source.remove();
        }
        let widget = input.editor.borrow().widget();
        widget.remove_css_class("nsh-caret-off");
        let Some(Some(blink)) = BLINK.get() else {
            return;
        };
        if !input.focused.get() {
            return;
        }
        let started = Instant::now();
        let weak = std::rc::Rc::downgrade(input);
        // On for two thirds of the period, off for one, as GTK does.
        let on = blink.time * 2 / 3;
        let off = blink.time / 3;
        schedule(weak, on, off, started, blink.timeout, true);
    }

    fn schedule(
        weak: std::rc::Weak<InputState>,
        on: Duration,
        off: Duration,
        started: Instant,
        timeout: Duration,
        visible: bool,
    ) {
        let Some(input) = weak.upgrade() else {
            return;
        };
        let delay = if visible { on } else { off };
        let next = weak.clone();
        let source = glib::timeout_add_local_once(delay, move || {
            let Some(input) = next.upgrade() else {
                return;
            };
            input.blink.take();
            let widget = input.editor.borrow().widget();
            if !input.focused.get() {
                widget.remove_css_class("nsh-caret-off");
                return;
            }
            // Past the timeout the caret stays on.
            if visible && started.elapsed() < timeout {
                widget.add_css_class("nsh-caret-off");
                schedule(next, on, off, started, timeout, false);
            } else if !visible {
                widget.remove_css_class("nsh-caret-off");
                schedule(next, on, off, started, timeout, true);
            }
        });
        *input.blink.borrow_mut() = Some(source);
    }
}
