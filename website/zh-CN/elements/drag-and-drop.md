---
title: Drag and drop
description: "Draggable 与 DropTarget：在应用内把一个视图拖到另一个视图上，指针处显示预览，目标自行决定接受什么，提供拖入状态和指针位置以绘制插入线，按 Escape 取消。"
group: base
demo: el-drag-and-drop
---

# Drag and drop

`Draggable` 和 `DropTarget` 通过把一个视图拖到另一个视图上来在应用内移动内容：把一行拖进一个分组、把一个分类拖到另一个之上、把卡片拖到另一列。`Draggable` 携带应用的 `value`；每个 `DropTarget` 决定是否接受它（`canDrop`），用 `data-drag-over:` 类显示有拖动经过，通过 `onDragOver` 得知指针在其中的位置（用来在前或后绘制插入线），并在松开时收到该值（`onDrop`）。从其他应用拖入的文件和链接仍通过 `onFileDrop` 到达。

```tsx tabs
import { mount, signal, Text, View } from "nsh";
import { Draggable, DropTarget } from "nsh/base";
import { Window } from "nsh/desktop";

type Bot = { id: string; name: string };

function App() {
  const groups = signal<Record<string, Bot[]>>({
    Support: [{ id: "scout", name: "Scout" }],
    Research: [{ id: "ledger", name: "Ledger" }],
  });
  const move = (bot: Bot, to: string) => {
    const next: Record<string, Bot[]> = {};
    for (const [name, bots] of Object.entries(groups())) next[name] = bots.filter((b) => b.id !== bot.id);
    next[to].push(bot);
    groups.set(next);
  };
  return (
    <View class="gap-3 p-4">
      <Each of={Object.keys(groups())}>
        {(name) => (
          <DropTarget
            canDrop={(bot) => !groups()[name()].some((b) => b.id === (bot as Bot).id)}
            onDrop={({ value }) => move(value as Bot, name())}
            class="gap-1 rounded-lg p-2 data-drag-over:bg-accent"
          >
            <Text class="text-xs font-semibold text-muted-foreground">{name()}</Text>
            <Each of={groups()[name()]}>
              {(bot) => (
                <Draggable
                  value={bot()}
                  renderPreview={(b) => <Text class="rounded-md bg-primary px-3 py-1 text-primary-foreground">{(b as Bot).name}</Text>}
                  class="data-dragging:opacity-40"
                >
                  <View onPress={() => console.log("open", bot().name)} class="rounded-md bg-muted px-3 py-2">
                    <Text>{bot().name}</Text>
                  </View>
                </Draggable>
              )}
            </Each>
          </DropTarget>
        )}
      </Each>
    </View>
  );
}

mount(() => (
  <Window id="main">
    <App />
  </Window>
));
```

```rust tabs
use nsh_base::{CanDrop, DragValue, DropTargetEvent, draggable, drop_target};
use nsh_core::prelude::*;

#[derive(Clone, PartialEq)]
struct BotId(&'static str);

fn sidebar() -> impl IntoElement {
    let moved = signal(None::<&'static str>);
    view()
        .gap_3()
        .child(
            draggable()
                .value(DragValue::new(BotId("scout")))
                .render_preview(|_: &DragValue| text("Scout"))
                .child(text("Scout")),
        )
        .child(
            drop_target()
                .can_drop(CanDrop::new(|v: &DragValue| v.downcast_ref::<BotId>().is_some()))
                .on_drop(move |e: &DropTargetEvent| {
                    if let DropTargetEvent::Drop(v, ..) = e {
                        moved.set(v.downcast_ref::<BotId>().map(|b| b.0));
                    }
                })
                .child(text("Research")),
        )
}
```

`Draggable` 和 `DropTarget` 来自 [`nsh/base`](../modules/nsh-base.md)，在 Rust 中是 `nsh-base` crate。它们负责手势、命中测试和预览，外观全部交给应用：用 `class` 和 `style` 设置样式，拖动源带 `data-dragging:`，指针下的目标带 `data-drag-over:`（在设置了 `group` 的视图内部用 `group-data-*:`）。拖动在原生层运行，JS 只收到它监听的事件。

## 手势

指针（鼠标、触控板、触控笔；桌面上任何按下）从按下处移动 4 点后开始拖动，手指则在长按后移动才开始，因此单击拖动源仍是一次按下，上下文菜单照常打开，在列表上滑动仍会滚动列表。开始时，所有未 `disabled` 的 `DropTarget` 都会被测量，并被询问是否接受该值。移动过程中，指针下接受该值的最小目标就是当前经过的目标。在其上松开即放下；在其他位置松开、按 Escape 或系统收回手势都会取消，不会放下任何内容。

## 滚动

拖动停在滚动视图边缘附近时，该滚动视图会朝那个边缘滚动，指针越靠近边缘滚得越快，因此可以把一项拖到长侧边栏或列表中当前看不到的目标上。滚动的是指针下方仍能移动的最内层滚动视图，与拖动源所在的位置无关。滚动过程中会重新测量各个目标，因此拖动经过的就是滚到指针下方的内容。Rust 代码可以用 `ElementRef::auto_scroll(point)` 为自己的手势实现同样的效果。

## Draggable

| 属性 | Rust | 类型 | 默认值 | 说明 |
|---|---|---|---|---|
| `value` | `.value(..)` | `unknown` | | 拖动携带的内容：TSX 中为任意 JSON 值（例如 id 和名称），Rust 中为任意值（`DragValue::new(..)`，用 `downcast_ref` 取回）。 |
| `renderPreview` | `.render_preview(..)` | `(value: unknown) => JSX.Element` | | 跟随指针的内容，左上角位于指针处，显示在覆盖一切的浮层中。不提供时，拖动源本身会跟随指针并位于兄弟视图之上，取消时弹回原位。 |
| `disabled` | `.disabled(..)` | `boolean` | `false` | 不会开始拖动；按下仍会传给子元素。 |

| 事件 | Rust | 参数 | 说明 |
|---|---|---|---|
| `onDragStart` | `.on_drag_start(..)` | `{ value }` | 开始拖动它。 |
| `onDragEnd` | `.on_drag_end(..)` | `{ value, dropped }` | 拖动结束：有目标接受时 `dropped` 为真，否则为取消。 |

## DropTarget

| 属性 | Rust | 类型 | 默认值 | 说明 |
|---|---|---|---|---|
| `canDrop` | `.can_drop(..)` | `(value: unknown) => boolean` | 接受一切 | 是否接受某个值，对应 GPUI 的 `can_drop`：每次拖动开始时询问一次（JS 函数在下一个 JS 轮次内回答，一帧之内）。拒绝该值的目标在这次拖动中不显示任何状态，也不收到任何事件。 |
| `disabled` | `.disabled(..)` | `boolean` | `false` | 不接受任何内容。 |

| 事件 | Rust | 参数 | 说明 |
|---|---|---|---|
| `onDragEnter` | `.on_drag_enter(..)` | `{ value }` | 它接受的拖动进入其上方。 |
| `onDragOver` | `.on_drag_over(..)` | `{ value, x, y, width, height }` | 指针在其上移动：`x` 和 `y` 为目标内的坐标，目标大小为 `width` × `height`（`y > height / 2` 时把插入线放在其后）。 |
| `onDragLeave` | `.on_drag_leave(..)` | `{ value }` | 拖动未放下就离开了它，或在其上被取消。 |
| `onDrop` | `.on_drop(..)` | `{ value, x, y, width, height }` | 在其上松开。 |

## 重新排序

可重新排序的列表在每一项外放一个 `DropTarget`，内部放一个 `Draggable`。目标在 `onDragOver` 中记录放下的位置，据此绘制插入线（上边框或下边框），并在 `onDragLeave` 和 `onDrop` 中清除。它的 `canDrop` 拒绝该项自身，因此把一项放回原位不会有任何效果。

```tsx
<DropTarget
  canDrop={(v) => (v as Item).id !== item.id}
  onDragOver={({ y, height }) => line.set(y > height / 2 ? "after" : "before")}
  onDragLeave={() => line.set(null)}
  onDrop={({ value, y, height }) => {
    line.set(null);
    moveItem(value as Item, item, y > height / 2);
  }}
  style={{ borderTopWidth: 2, borderTopColor: line() === "before" ? accent : "transparent", borderBottomWidth: 2, borderBottomColor: line() === "after" ? accent : "transparent" }}
>
  <Draggable value={item}>{/* the row */}</Draggable>
</DropTarget>
```

## 无障碍

拖动是一种指针手势：屏幕阅读器和键盘不会拖动。请同时用其他方式提供相同的移动操作，例如"移动到"菜单，或该项上的上移和下移操作。

## 测试

`nsh/test` 的 `app.drag(source, target)` 把拖动源拖到选择器所指视图的中央；`app.drag(source, { x, y })` 按点数拖动，用来落在目标的上半部或下半部；`app.dragAndHold` 和 `app.drop()` 让拖动停在中途，以便查看或按 Escape。

```tsx
await app.drag("id:bot-scout", "id:category-Research");
await app.waitFor("Scout moved to Research");
```
