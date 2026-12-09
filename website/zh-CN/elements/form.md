---
title: Form
description: "Form、Field 与 Fieldset：表单的连接逻辑，没有自己的外观。字段为读屏命名、描述并标记它的控件；提交时显示错误、聚焦第一个出错的字段，或按名称报告各个值。"
group: base
---

# Form

`Form`、`Field` 和 `Fieldset` 把表单连接起来，外观由应用决定。每个值、每项检查都归应用所有：`Field` 接收它的
`value`（与应用交给控件的值相同）、是否 `required`，以及应用为它算出的 `error`（随值变化而重新计算）。字段决定错误何时显示，
并把读屏需要的信息交给它的控件：名称、描述它的那一行文字，以及是否无效。提交表单后，从此每个错误都会显示；没有错误时，
它按字段名报告各个值，否则把键盘焦点移到第一个出错的字段，并把它滚动到可见处。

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

## 错误何时显示

表单上的 `validationMode`（或字段自己的，优先于表单的）决定字段的错误何时显示：

- `"onSubmit"`（默认）：表单提交之后才显示。
- `"onBlur"`：字段的控件失去键盘焦点之后。
- `"onChange"`：值改变之后，或控件失去焦点之后。表单之外的字段使用这个模式。

无论哪种模式，从表单第一次提交起，每个错误都会显示并跟随值变化：输入有效的值后错误立即消失。字段的错误是应用的
`error`；字段为 `required` 而没有值时（`null`、空字符串或空列表、`false` 都算没有值，因此必须勾选的复选框也用
`required`），错误是 `requiredMessage`。

需要时间的检查（向服务器询问名称是否已被占用）同样由应用负责：用值的 [resource](../docs/reactivity.md#resource) 计算
`error`，字段显示的总是最新的结果，迟到的回答不会覆盖更新的回答。应用发送提交内容期间设置表单的 `submitting`：
`FormSubmit` 被禁用并显示为忙碌，提交不起作用。

## 读屏

字段的控件（`FieldControl` 中唯一的元素）以字段的 `label` 命名（把 `FieldLabel` 的文字给它，读屏随后会跳过
`FieldLabel`，不会读两遍）。错误显示时它由 `FieldError` 描述，其余时候由 `FieldDescription` 描述，错误显示期间它被标记为无效。
`FieldError` 是礼貌（polite）的实时区域：错误出现时会被播报。`Fieldset` 是以 `accessibilityLabel` 命名的组，`Form` 也是以自己的
`accessibilityLabel` 命名的组。

`FieldControl` 把这些交给它里面唯一的元素：一个 `Input` 或其他能获得键盘焦点的元素；应用给这个元素的属性补足其余部分。
自带 `accessibilityLabel` 和 `accessibilityDescribedBy` 属性的 `nsh/base` 控件（`Select`、`NumberInput`）直接使用这些属性。

## 属性

### Form

| 属性 | Rust | 类型 | 默认值 | 说明 |
|---|---|---|---|---|
| `validationMode` | `.validation_mode(..)` | `"onSubmit" \| "onBlur" \| "onChange"` | `"onSubmit"` | 字段的错误何时显示。 |
| `submitting` | `.submitting(..)` | `boolean` | `false` | 应用正在发送：`FormSubmit` 被禁用并显示为忙碌，提交不起作用。 |
| `accessibilityLabel` | `.accessibility_label(..)` | `string` | 无 | 读屏对表单的称呼。 |
| `children` | `.child(..)` | `JSX.Element` | 无 | 字段以及应用布局的其他内容。 |

### Field

| 属性 | Rust | 类型 | 默认值 | 说明 |
|---|---|---|---|---|
| `name` | `.name(..)` | `string` | 无 | 它在 `onSubmit` 的 values 中的键，以及在 `onInvalid` 中的名称。 |
| `value` | `.value(..)` | `unknown` | `null` | 它的值，按原样报告。 |
| `label` | `.label(..)` | `string` | 无 | 读屏对它的控件的称呼。 |
| `required` | `.required(..)` | `boolean` | `false` | 必须有值。 |
| `requiredMessage` | `.required_message(..)` | `string` | 无 | 必填字段没有值时的错误。 |
| `error` | `.error(..)` | `string \| null` | 无 | 应用对当前值给出的错误；优先于 `requiredMessage`。 |
| `validationMode` | `.validation_mode(..)` | `"onSubmit" \| "onBlur" \| "onChange"` | 表单的 | 它的错误何时显示。 |
| `disabled` | `.disabled(..)` | `boolean` | `false` | 它的控件被禁用；表单既不检查也不报告它。 |

`FieldLabel`、`FieldDescription` 和 `FieldError` 接收子元素（`FieldError` 没有子元素时显示错误文字）；`FieldControl`
接收一个元素。`Fieldset` 接收 `disabled`（其中每个字段都被禁用，表单既不检查也不报告它们）和 `accessibilityLabel`；
`FormSubmit` 接收 `disabled`、`accessibilityLabel` 和它的内容。

## 事件

| 事件 | Rust | 载荷 | 时机 |
|---|---|---|---|
| `onSubmit` | `.on_submit(..)` | `{ values }` | 提交时没有字段出错：带 `name` 且未禁用的字段的值。 |
| `onInvalid` | `.on_invalid(..)` | `{ names }` | 提交时有字段出错：它们的名称，按字段创建的顺序。焦点已移到第一个。 |

## ref 方法

| 方法 | 说明 |
|---|---|
| `submit()` | 提交表单，和 `FormSubmit` 一样（可在输入框的 `onSubmit`，即回车键中调用）。 |
| `reset()` | 重新隐藏错误，和第一次提交之前一样：表单重新开始。 |
