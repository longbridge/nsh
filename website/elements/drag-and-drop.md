---
title: Drag and drop
description: "Draggable and DropTarget: dragging a view onto another inside the app, with a preview at the pointer, targets that choose what they take, a drag-over state and the pointer's place for an insertion line, and Escape to cancel."
group: base
demo: el-drag-and-drop
---

# Drag and drop

`Draggable` and `DropTarget` move things inside the app by dragging one view onto another: a row into a group, a
category above another, a card to another column. A `Draggable` carries the app's `value`; each `DropTarget` decides
whether it takes it (`canDrop`), shows that a drag is over it (`data-drag-over:` classes), learns where the pointer is
in it (`onDragOver`, for an insertion line before or after) and receives the value on release (`onDrop`). Files and
links dragged in from other apps arrive through `onFileDrop` instead.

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

`Draggable` and `DropTarget` come from [`nsh/base`](../modules/nsh-base.md), the `nsh-base` crate in Rust. They own the
gesture, the hit testing and the preview, and leave every look to the app: their `class` and `style` style them, with
`data-dragging:` on the source and `data-drag-over:` on the target under the pointer (`group-data-*:` inside, under
`group`). The drag runs natively; JS hears only the events it listens to.

## The gesture

A drag starts once a pointer moved 4 points from where it pressed (a mouse, a trackpad, a pen; on a desktop any
press), and once a finger moved after a long press, so a click on the source is still a press and a context menu still
opens, and a swipe over a list still scrolls it. When it starts, every `DropTarget` that is not `disabled` is measured
and asked whether it takes the value. While it moves, the smallest target under the pointer that takes the value is
the one it is over. Releasing over it drops; releasing anywhere else, pressing Escape, or the system taking the gesture
away cancels, and nothing is dropped.

## Scrolling

While a drag is held near the edge of a scroll view, the scroll view scrolls toward that edge, faster the closer the
pointer is to it, so an item reaches a target out of view in a long sidebar or list. It is the innermost scroll view
under the pointer that can still move, wherever the source is. The targets are measured again as it scrolls, so what
comes under the pointer is what the drag is over. Rust code can do the same for its own gestures with
`ElementRef::auto_scroll(point)`.

## Draggable

| Prop | Rust | Type | Default | Description |
|---|---|---|---|---|
| `value` | `.value(..)` | `unknown` | | What the drag carries: any JSON value in TSX (an id and a name), any value in Rust (`DragValue::new(..)`, read back with `downcast_ref`). |
| `renderPreview` | `.render_preview(..)` | `(value: unknown) => JSX.Element` | | What follows the pointer, its top left corner at the pointer, in an overlay over everything. Without it the source itself follows the pointer, above its siblings, and springs back when the drag is cancelled. |
| `disabled` | `.disabled(..)` | `boolean` | `false` | No drag starts; presses still reach the children. |

| Event | Rust | Payload | Description |
|---|---|---|---|
| `onDragStart` | `.on_drag_start(..)` | `{ value }` | A drag of it started. |
| `onDragEnd` | `.on_drag_end(..)` | `{ value, dropped }` | The drag ended: `dropped` when a target took it, otherwise cancelled. |

## DropTarget

| Prop | Rust | Type | Default | Description |
|---|---|---|---|---|
| `canDrop` | `.can_drop(..)` | `(value: unknown) => boolean` | takes everything | Whether it takes a value, as GPUI's `can_drop`: asked once per drag, when it starts (a JS function answers in the next JS turn, within a frame). A target that refuses a value shows nothing and hears nothing for that drag. |
| `disabled` | `.disabled(..)` | `boolean` | `false` | It takes nothing. |

| Event | Rust | Payload | Description |
|---|---|---|---|
| `onDragEnter` | `.on_drag_enter(..)` | `{ value }` | A drag it takes came over it. |
| `onDragOver` | `.on_drag_over(..)` | `{ value, x, y, width, height }` | The pointer moved over it: `x` and `y` in the target, which is `width` by `height` (`y > height / 2` puts an insertion line after it). |
| `onDragLeave` | `.on_drag_leave(..)` | `{ value }` | The drag left it without dropping, or was cancelled over it. |
| `onDrop` | `.on_drop(..)` | `{ value, x, y, width, height }` | The drag was released over it. |

## Reordering

A list reorders with a `DropTarget` around each item and a `Draggable` inside it. The target keeps where a drop would
land from `onDragOver`, draws its insertion line from that (a top or bottom border), and clears it in `onDragLeave` and
`onDrop`. Its `canDrop` refuses the item itself, so dropping an item on its own place does nothing.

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

## Accessibility

Dragging is a pointer gesture: screen readers and the keyboard do not drag. Give the same moves another way as well,
such as a "Move to" menu or move up and move down actions on the item.

## Testing

`nsh/test`'s `app.drag(source, target)` drags the source onto the middle of what a selector names; `app.drag(source,
{ x, y })` drags it by points, to land on a target's upper or lower half; `app.dragAndHold` and `app.drop()` hold the
drag to look at it, or to press Escape, midway.

```tsx
await app.drag("id:bot-scout", "id:category-Research");
await app.waitFor("Scout moved to Research");
```
