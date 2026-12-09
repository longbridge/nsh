//! `Form`, `Field` and its parts, `Fieldset` and `FormSubmit`: the wiring of
//! a form, with no look of its own (Base UI's `Form`, `Field` and
//! `Fieldset`).
//!
//! The app owns every value and every check. A `Field` takes its value
//! (`value`, the same the app hands its control), whether it is
//! `required` and the app's `error` for it, and decides when that shows
//! (`validationMode`, its form's or its own): the error is computed by the
//! app as the value changes (a signal, or a resource for a check on a
//! server, whose latest answer is the one it holds), so no validator runs
//! in JS on the form's behalf and an answer that comes late never
//! overwrites a newer one. The field hands its control what assistive
//! technologies need through `FieldControl`, a slot whose one element is
//! the control: its name (`label`), the element describing it (the error
//! while it shows, else the description), `invalid` and `disabled`, and it
//! learns when the control loses the focus there.
//!
//! The form keeps the fields it holds in the order they were made. Its
//! submit (`FormSubmit`, or its ref's `submit()`) shows every field's
//! error from then on; with none it emits `onSubmit` with the values by
//! the fields' names, else it moves the keyboard focus to the first
//! invalid field's control, scrolls it into view and emits `onInvalid`.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use nsh_core::{
    AccessibilityState, JsonValue, LiveRegion, RevealOptions,
    element::{ElementRef, Slot},
    prelude::*,
};

/// When a field's error shows (`validationMode`; Base UI's `validationMode`
/// and React Hook Form's `mode`). Whatever the mode, every error shows from
/// the form's first submit on, and follows the value from then on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PropEnum)]
pub enum ValidationMode {
    /// Only once the form was submitted (the default).
    #[default]
    OnSubmit,
    /// Once the field's control lost the keyboard focus.
    OnBlur,
    /// Once the value changed, or the control lost the focus.
    OnChange,
}

/// What a [`Form`] keeps of each [`Field`] it holds.
#[derive(Clone)]
struct Entry {
    id: u64,
    name: Prop<Option<SharedString>>,
    value: Prop<JsonValue>,
    /// The field's error, shown or not.
    error: Memo<Option<SharedString>>,
    disabled: Memo<bool>,
    control: ElementRef,
    /// Forgets that the value changed and the control was left.
    reset: Rc<dyn Fn()>,
}

/// What the parts of a [`Form`] find of it through context.
#[derive(Clone)]
struct FormContext {
    mode: Prop<ValidationMode>,
    submitted: Signal<bool>,
    submitting: Prop<bool>,
    fields: Rc<RefCell<Vec<Entry>>>,
    next: Rc<Cell<u64>>,
    submit: Rc<dyn Fn()>,
}

/// What the fields of a [`Fieldset`] find of it through context.
#[derive(Clone, Copy)]
struct FieldsetContext {
    disabled: Memo<bool>,
}

/// What the parts of a [`Field`] find of it through context.
#[derive(Clone, Copy)]
struct FieldContext {
    label: Prop<Option<SharedString>>,
    /// The error while it shows.
    shown: Memo<Option<SharedString>>,
    disabled: Memo<bool>,
    control: ElementRef,
    description: ElementRef,
    /// A `FieldDescription` / `FieldError` is in the field.
    has_description: Signal<bool>,
    has_error: Signal<bool>,
    error_part: ElementRef,
    left: Signal<bool>,
}

/// The props of [`Form`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct FormProps {
    /// When its fields' errors show (default `"onSubmit"`); a field's own
    /// `validationMode` wins over it.
    #[prop(default)]
    pub validation_mode: Prop<ValidationMode>,
    /// The app is sending what was submitted: its `FormSubmit` is disabled
    /// and busy, and a submit does nothing.
    #[prop(default)]
    pub submitting: Prop<bool>,
    /// What screen readers call the form, a group.
    pub accessibility_label: Prop<Option<SharedString>>,
    /// The fields, `Fieldset`s, `FormSubmit` and whatever else the app lays
    /// out.
    pub children: Prop<Children>,
}

/// The events of a [`Form`].
#[derive(Debug, Clone, PartialEq, Event)]
#[non_exhaustive]
pub enum FormEvent {
    /// It was submitted with no field in error: the values of its fields
    /// that have a `name` and are not disabled, by name.
    #[args(values)]
    Submit(JsonValue),
    /// It was submitted with fields in error: their names (a field without
    /// one is left out), in the order they were made. The keyboard focus
    /// went to the first one's control.
    #[args(names)]
    Invalid(Vec<SharedString>),
}

/// The methods of a [`Form`]'s ref.
pub struct FormApi {
    submit: Rc<dyn Fn()>,
    reset: Rc<dyn Fn()>,
}

#[methods]
impl FormApi {
    /// Submits it, as its `FormSubmit` does (a Return in its last input).
    pub fn submit(&self) {
        (self.submit)();
    }

    /// Hides the errors again, as before the first submit and before any
    /// value changed: the form starts over (after the app put its values
    /// back, or after a submit went through).
    pub fn reset(&self) {
        (self.reset)();
    }
}

/// A form: the [`Field`]s in it, wherever the app lays them out, and the
/// submit that checks them. It has no look: its `class` and `style` lay out
/// the fields. Submitting it ([`FormSubmit`], or its ref's `submit()`)
/// shows every field's error from then on; with none it emits `onSubmit`
/// with the values by the fields' names, else it moves the keyboard focus
/// to the first field in error, scrolls it into view and emits
/// `onInvalid`. Screen readers hear it as a group, named by
/// `accessibilityLabel`.
#[component(methods = FormApi)]
pub fn Form(props: FormProps, cx: Scope<FormEvent>) -> impl IntoElement {
    let fields: Rc<RefCell<Vec<Entry>>> = Rc::default();
    let submitted = signal(false);
    let submit: Rc<dyn Fn()> = {
        let fields = fields.clone();
        Rc::new(move || {
            if props.submitting.get_untracked() {
                return;
            }
            submitted.set(true);
            let fields = fields.borrow().clone();
            let live = || fields.iter().filter(|f| !f.disabled.get_untracked());
            let invalid: Vec<&Entry> = live()
                .filter(|f| f.error.with_untracked(Option::is_some))
                .collect();
            if let Some(first) = invalid.first() {
                first.control.focus();
                first.control.reveal(RevealOptions::default());
                let names = (invalid.iter())
                    .filter_map(|f| f.name.get_untracked())
                    .collect();
                cx.emit(FormEvent::Invalid(names));
                return;
            }
            let mut values = serde_json::Map::new();
            for field in live() {
                if let Some(name) = field.name.get_untracked() {
                    values.insert(name.to_string(), field.value.get_untracked());
                }
            }
            cx.emit(FormEvent::Submit(JsonValue::Object(values)));
        })
    };
    let reset: Rc<dyn Fn()> = {
        let fields = fields.clone();
        Rc::new(move || {
            submitted.set(false);
            let fields = fields.borrow().clone();
            for field in &fields {
                (field.reset)();
            }
        })
    };
    cx.methods(FormApi {
        submit: submit.clone(),
        reset,
    });
    provide_context(FormContext {
        mode: props.validation_mode,
        submitted,
        submitting: props.submitting,
        fields,
        next: Rc::default(),
        submit,
    });
    view()
        .role(AccessibilityRole::Group)
        .optional_label(props.accessibility_label)
        .child(props.children)
}

/// The props of [`Field`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct FieldProps {
    /// Its key in the values `onSubmit` reports, and its name in
    /// `onInvalid`'s; without one it is checked but not reported.
    pub name: Prop<Option<SharedString>>,
    /// Its value: what the app hands its control (a string, a number, a
    /// boolean, a list, ...), reported as it is.
    #[prop(default)]
    pub value: Prop<JsonValue>,
    /// What screen readers call its control: the text of its
    /// [`FieldLabel`]. Given, the label itself is not read again.
    pub label: Prop<Option<SharedString>>,
    /// It must have a value: `null`, an empty string or list, and `false`
    /// are none (a box that must be checked). Without one, its error is
    /// `requiredMessage`, unless the app's `error` says more.
    #[prop(default)]
    pub required: Prop<bool>,
    /// The error of a `required` field without a value. Without it such a
    /// field is still in error, with no text.
    pub required_message: Prop<Option<SharedString>>,
    /// The app's error for the value now (`null`: none), which it computes
    /// as the value changes; it wins over `requiredMessage`.
    pub error: Prop<Option<SharedString>>,
    /// When its error shows, over its form's (outside a form, default
    /// `"onChange"`).
    pub validation_mode: Prop<Option<ValidationMode>>,
    /// Its control is disabled, and its form neither checks nor reports it
    /// (as a disabled `Fieldset` around it does).
    #[prop(default)]
    pub disabled: Prop<bool>,
    /// Its parts ([`FieldLabel`], [`FieldControl`], [`FieldDescription`],
    /// [`FieldError`]) and whatever else the app lays out.
    pub children: Prop<Children>,
}

/// One value of a [`Form`]: its control ([`FieldControl`]) with its
/// label, description and error, which it wires together for assistive
/// technologies. Its error is the app's `error`, or `requiredMessage` for a
/// `required` field without a value; it shows as `validationMode` says,
/// and from its form's first submit on. Its control is then `invalid`,
/// described by its [`FieldError`] (by its [`FieldDescription`] the rest
/// of the time). It has no look or role of its own: its `class` and
/// `style` lay out its parts.
#[component]
pub fn Field(props: FieldProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let form = use_context::<FormContext>();
    let fieldset = use_context::<FieldsetContext>();
    let disabled =
        computed(move || props.disabled.get() || fieldset.is_some_and(|f| f.disabled.get()));
    let error = computed(move || {
        props.error.get().or_else(|| {
            (props.required.get() && props.value.with(is_empty))
                .then(|| props.required_message.get().unwrap_or_default())
        })
    });
    // The value it had when it was made (or the form was reset): a value
    // that differs changed.
    let baseline = signal(props.value.get_untracked());
    let changed = signal(false);
    effect(move || {
        let differs = props.value.with(|v| baseline.with(|b| b != v));
        if differs && !changed.get_untracked() {
            changed.set(true);
        }
    });
    let left = signal(false);
    let shown = {
        let form = form.clone();
        computed(move || {
            if disabled.get() {
                return None;
            }
            let submitted = form.as_ref().is_some_and(|f| f.submitted.get());
            let mode = props.validation_mode.get().unwrap_or_else(|| match &form {
                Some(form) => form.mode.get(),
                None => ValidationMode::OnChange,
            });
            let due = submitted
                || match mode {
                    ValidationMode::OnSubmit => false,
                    ValidationMode::OnBlur => left.get(),
                    ValidationMode::OnChange => changed.get() || left.get(),
                };
            if due { error.get() } else { None }
        })
    };
    let control = element_ref();
    if let Some(form) = form {
        let id = form.next.get();
        form.next.set(id + 1);
        let reset = Rc::new(move || {
            batch(|| {
                baseline.set(props.value.get_untracked());
                changed.set(false);
                left.set(false);
            });
        });
        form.fields.borrow_mut().push(Entry {
            id,
            name: props.name,
            value: props.value,
            error,
            disabled,
            control,
            reset,
        });
        let fields = form.fields.clone();
        cleanup(move || fields.borrow_mut().retain(|f| f.id != id));
    }
    provide_context(FieldContext {
        label: props.label,
        shown,
        disabled,
        control,
        description: element_ref(),
        has_description: signal(false),
        has_error: signal(false),
        error_part: element_ref(),
        left,
    });
    view().child(props.children)
}

/// No value, for `required`: `null`, an empty string or list, `false`.
fn is_empty(value: &JsonValue) -> bool {
    match value {
        JsonValue::Null | JsonValue::Bool(false) => true,
        JsonValue::String(s) => s.is_empty(),
        JsonValue::Array(a) => a.is_empty(),
        _ => false,
    }
}

/// The props of [`FieldControl`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct FieldControlProps {
    /// The control: one element, an `Input` (or another element that takes
    /// the keyboard focus), which takes the field's wiring.
    pub children: Prop<Option<Slot>>,
}

/// The control of its [`Field`]: its one child (an `Input`), which the
/// field names for screen readers (its `label`), describes (by its
/// [`FieldError`] while the error shows, else by its
/// [`FieldDescription`]), marks `invalid` and `disabled`, and focuses
/// when its form finds it in error; the control losing the keyboard focus
/// is the field's (`validationMode="onBlur"`). What the app gives the
/// element itself fills in the rest. Outside a field it places its child
/// as it is.
#[component]
pub fn FieldControl(props: FieldControlProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let Some(field) = use_context::<FieldContext>() else {
        return props.children.place(|c| c);
    };
    props.children.place(move |c| {
        let f = field;
        let described = move || {
            if f.shown.with(Option::is_some) && f.has_error.get() {
                Some(f.error_part)
            } else if f.has_description.get() {
                Some(f.description)
            } else {
                None
            }
        };
        let (shown, left) = (field.shown, field.left);
        c.element_ref(&field.control)
            .optional_label(field.label)
            .disabled(field.disabled)
            .accessibility_described_by(described)
            .accessibility_state(move || AccessibilityState {
                invalid: shown.with(Option::is_some),
                ..AccessibilityState::default()
            })
            .on_blur(move |_: &()| left.set(true))
    })
}

/// The props of [`FieldLabel`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct FieldLabelProps {
    /// The label: a `Text`.
    pub children: Prop<Children>,
}

/// The label of its [`Field`], as the app lays it out. Screen readers hear
/// it on the control when the field has a `label` (the same text), so then
/// it is hidden from them here.
#[component]
pub fn FieldLabel(props: FieldLabelProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let label = use_context::<FieldContext>().map(|f| f.label);
    view()
        .accessibility_elements_hidden(move || label.is_some_and(|l| l.with(Option::is_some)))
        .child(props.children)
}

/// The props of [`FieldDescription`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct FieldDescriptionProps {
    /// The description: a `Text`.
    pub children: Prop<Children>,
}

/// What its [`Field`] is for (a hint, a format): screen readers read it
/// after the control's name while the field shows no error.
#[component]
pub fn FieldDescription(props: FieldDescriptionProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let mut root = view().child(props.children);
    if let Some(field) = use_context::<FieldContext>() {
        let has = field.has_description;
        has.set(true);
        cleanup(move || has.set(false));
        root = root.element_ref(&field.description);
    }
    root
}

/// The props of [`FieldError`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct FieldErrorProps {
    /// What shows in place of the error's text (an icon and a `Text`);
    /// without children it shows the error's text.
    pub children: Prop<Children>,
}

/// The error of its [`Field`]: shown while the field's error shows (it
/// takes no room otherwise), the text of the error unless the app gives
/// children. Screen readers read it after the control's name while it
/// shows, and announce it as it appears.
#[component]
pub fn FieldError(props: FieldErrorProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let Some(field) = use_context::<FieldContext>() else {
        return view().hidden().into_element();
    };
    let has = field.has_error;
    has.set(true);
    cleanup(move || has.set(false));
    let shown = field.shown;
    let content = if props.children.get_untracked().is_empty() {
        text(move || shown.get().unwrap_or_default()).into_element()
    } else {
        props.children.into_element()
    };
    view()
        .element_ref(&field.error_part)
        .accessibility_live_region(|| LiveRegion::Polite)
        .style_when(move || shown.with(Option::is_none), |s| s.hidden())
        .child(content)
        .into_element()
}

/// The props of [`Fieldset`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct FieldsetProps {
    /// Every field in it is disabled, and its form neither checks nor
    /// reports them.
    #[prop(default)]
    pub disabled: Prop<bool>,
    /// What screen readers call the group: its legend's text.
    pub accessibility_label: Prop<Option<SharedString>>,
    /// Its legend and fields, as the app lays them out.
    pub children: Prop<Children>,
}

/// Fields that belong together (an address), a group for screen readers
/// named by `accessibilityLabel`, and disabled together. It has no look:
/// its `class` and `style` lay it out.
#[component]
pub fn Fieldset(props: FieldsetProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let outer = use_context::<FieldsetContext>();
    provide_context(FieldsetContext {
        disabled: computed(move || props.disabled.get() || outer.is_some_and(|o| o.disabled.get())),
    });
    view()
        .role(AccessibilityRole::Group)
        .optional_label(props.accessibility_label)
        .child(props.children)
}

/// The props of [`FormSubmit`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct FormSubmitProps {
    /// It takes no presses.
    #[prop(default)]
    pub disabled: Prop<bool>,
    /// What screen readers say, when its children have no text that says
    /// it.
    pub accessibility_label: Prop<Option<SharedString>>,
    /// The content: a string, a `Text`, an icon.
    pub children: Prop<Children>,
}

/// The button that submits its [`Form`]: disabled and busy while the form
/// is `submitting`. Its look is the app's (`class`, `style`, `active:`,
/// `disabled:`).
#[component]
pub fn FormSubmit(props: FormSubmitProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let form = use_context::<FormContext>();
    let submitting = form.as_ref().map(|f| f.submitting);
    let busy = move || submitting.is_some_and(|s| s.get());
    view()
        .role(AccessibilityRole::Button)
        .optional_label(props.accessibility_label)
        .disabled(move || props.disabled.get() || busy())
        .accessibility_state(move || AccessibilityState {
            busy: busy(),
            ..AccessibilityState::default()
        })
        .on_press(move |_: &()| {
            if let Some(form) = &form {
                (form.submit)();
            }
        })
        // A string (`<FormSubmit>Save</FormSubmit>`) goes in a text, where
        // it shows; anything else as it is.
        .children_each(props.children, |child, _| {
            if child.__is_string() {
                text("").child(child).into_element()
            } else {
                child.into_element()
            }
        })
}
