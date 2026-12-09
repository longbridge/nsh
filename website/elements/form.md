---
title: Form
description: "Form, Field and Fieldset: the wiring of a form with no look of its own. A field names, describes and marks its control for screen readers; a submit shows the errors, focuses the first field in error, or reports the values by name."
group: base
---

# Form

`Form`, `Field` and `Fieldset` wire a form together; the look is the app's. The app owns every value and every check:
a `Field` takes its `value` (the same the app hands its control), whether it is `required`, and the app's `error` for
it, which the app computes as the value changes. The field decides when the error shows, and hands its control what
screen readers need: its name, the line that describes it, and whether it is invalid. Submitting the form shows every
error from then on; with none it reports the values by the fields' names, otherwise it moves the keyboard focus to the
first field in error and scrolls it into view.

```tsx tabs
import { Text, mount, signal } from "nsh";
import { Field, FieldControl, FieldDescription, FieldError, FieldLabel, Form, FormSubmit, Input } from "nsh/base";

function App() {
  const email = signal("");
  const check = () => (email() && !email().includes("@") ? "Enter an email address" : null);
  return (
    <Form class="gap-3 p-4" onSubmit={(e) => console.log("send", e.values)}>
      <Field name="email" label="Email" value={email()} required requiredMessage="Email is required" error={check()}>
        <FieldLabel><Text class="text-sm">Email</Text></FieldLabel>
        <FieldControl>
          <Input value={email()} onChange={(e) => email.set(e.value)} class="rounded-lg border px-3 py-2" />
        </FieldControl>
        <FieldDescription><Text class="text-xs text-neutral-500">We never share it.</Text></FieldDescription>
        <FieldError class="text-xs text-red-600" />
      </Field>
      <FormSubmit class="rounded-lg bg-blue-600 px-4 py-2">
        <Text class="text-white">Sign up</Text>
      </FormSubmit>
    </Form>
  );
}

mount(App);
```

```rust tabs
use nsh_base::{field, field_control, field_description, field_error, field_label, form, form_submit, input};
use nsh_core::{JsonValue, prelude::*};

#[component]
fn SignUp() -> impl IntoElement {
    let email = signal(String::new());
    form()
        .on_submit(|values: &JsonValue| log::info!("send {values}"))
        .child(
            field()
                .name("email")
                .label("Email")
                .value(move || JsonValue::String(email.get()))
                .required(true)
                .required_message("Email is required")
                .child(field_label().child(text("Email")))
                .child(field_control().children(
                    input().value(email).on_change(move |t: &str| email.set(t.to_owned())),
                ))
                .child(field_description().child(text("We never share it.")))
                .child(field_error()),
        )
        .child(form_submit().child("Sign up"))
}
```

## When errors show

`validationMode` on the form (or on a field, over the form's) says when a field's error shows:

- `"onSubmit"` (the default): only once the form was submitted.
- `"onBlur"`: once the field's control lost the keyboard focus.
- `"onChange"`: once the value changed, or the control lost the focus. A field outside a form uses this mode.

Whatever the mode, from the form's first submit on every error shows and follows the value: typing a valid value hides
it at once. A field's error is the app's `error`, or `requiredMessage` when the field is `required` and has no value
(`null`, an empty string or list, and `false` count as none, so a box that must be checked is `required` too).

A check that takes time (a name already taken, asked of a server) is the app's as well: compute `error` from a
[resource](../docs/reactivity.md#resource) of the value, so the latest answer is the one the field shows, and an answer that comes
late never replaces a newer one. Set the form's `submitting` while the app sends what was submitted: its
`FormSubmit` is disabled and busy, and a submit does nothing.

## Screen readers

The field's control, the one element in `FieldControl`, is named by the field's `label` (give it the text of the
`FieldLabel`, which screen readers then skip, so it is not heard twice). It is described by its `FieldError` while the
error shows and by its `FieldDescription` otherwise, and it is marked invalid while the error shows. `FieldError` is a
polite live region: the error is announced as it appears. A `Fieldset` is a group named by its
`accessibilityLabel`, and a `Form` a group named by its own.

`FieldControl` gives these to the one element inside it, an `Input` or another element that takes the keyboard focus;
what the app gives the element itself fills in the rest. An `nsh/base` control that has its own
`accessibilityLabel` and `accessibilityDescribedBy` props (a `Select`, a `NumberInput`) takes them directly instead.

## Props

### Form

| Prop | Rust | Type | Default | Description |
|---|---|---|---|---|
| `validationMode` | `.validation_mode(..)` | `"onSubmit" \| "onBlur" \| "onChange"` | `"onSubmit"` | When its fields' errors show. |
| `submitting` | `.submitting(..)` | `boolean` | `false` | The app is sending: `FormSubmit` is disabled and busy, a submit does nothing. |
| `accessibilityLabel` | `.accessibility_label(..)` | `string` | none | What screen readers call the form. |
| `children` | `.child(..)` | `JSX.Element` | none | The fields and whatever else the app lays out. |

### Field

| Prop | Rust | Type | Default | Description |
|---|---|---|---|---|
| `name` | `.name(..)` | `string` | none | Its key in `onSubmit`'s values and its name in `onInvalid`'s. |
| `value` | `.value(..)` | `unknown` | `null` | Its value, reported as it is. |
| `label` | `.label(..)` | `string` | none | What screen readers call its control. |
| `required` | `.required(..)` | `boolean` | `false` | It must have a value. |
| `requiredMessage` | `.required_message(..)` | `string` | none | The error of a required field without a value. |
| `error` | `.error(..)` | `string \| null` | none | The app's error for the value now; wins over `requiredMessage`. |
| `validationMode` | `.validation_mode(..)` | `"onSubmit" \| "onBlur" \| "onChange"` | the form's | When its error shows. |
| `disabled` | `.disabled(..)` | `boolean` | `false` | Its control is disabled; the form neither checks nor reports it. |

`FieldLabel`, `FieldDescription` and `FieldError` take children (`FieldError` shows the error's text without any);
`FieldControl` takes one element. `Fieldset` takes `disabled` (every field in it, and the form neither checks nor
reports them) and `accessibilityLabel`; `FormSubmit` takes `disabled`, `accessibilityLabel` and its content.

## Events

| Event | Rust | Payload | When |
|---|---|---|---|
| `onSubmit` | `.on_submit(..)` | `{ values }` | Submitted with no field in error: the values of the fields that have a `name` and are not disabled. |
| `onInvalid` | `.on_invalid(..)` | `{ names }` | Submitted with fields in error: their names, in the order the fields were made. The focus went to the first. |

## Ref methods

| Method | Description |
|---|---|
| `submit()` | Submits the form, as `FormSubmit` does (from an input's `onSubmit`, the Return key). |
| `reset()` | Hides the errors again, as before the first submit: the form starts over. |
