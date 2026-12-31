//! The diff view's view: a vertical scroll view that fills the view, over a
//! box of every row's height, which holds the sides (two side by side, or
//! one) and over them the separators, the app's hunk actions, its
//! annotations and its add control. The view is as tall as its rows when
//! the app gives it no height, up to its `max-h-*`. A side is a gutter of
//! line numbers (which select lines) beside
//! a horizontal scroll view of the text (the split sides scroll together;
//! with soft wrap nothing scrolls sideways). Rows are as tall as their
//! wrapped lines and the annotations under them. Only the rows in view
//! (and a few around them) are made.

use std::{
    hash::{Hash, Hasher},
    rc::Rc,
};

use nsh_core::{
    element::{EventKind, EventPayload, Style},
    prelude::*,
};

use super::{
    DiffAnnotation, DiffExpand, DiffIndicators, DiffLayout, DiffSeparator, DiffSide,
    DiffViewClasses, DiffViewPart, DiffViewProps, DiffViewStyles,
    controller::{Dv, Look, RowCell, Span, Tint},
    files::FileId,
    geometry,
    layout::Row,
    review::HoverPart,
};
use crate::{
    text_view::{merge_styles, state_part_style},
    theme,
};

/// Added lines' green.
pub(crate) const ADDED: AdaptiveColor = AdaptiveColor::rgb(0x16a34a, 0x4ade80);
/// Deleted lines' red.
pub(crate) const DELETED: AdaptiveColor = AdaptiveColor::rgb(0xdc2626, 0xf87171);
/// The width of a bar indicator.
const BAR: f32 = 3.0;
/// On medium lines replacing wraps while scrolling can cost more
/// than mounting the line once.
const FULL_WRAPS: usize = 1024;
/// The room around a gutter's numbers and before a line's text.
pub(crate) const PAD: f32 = 8.0;

/// `el` with the classes and styles of `list`, in order (later parts win).
fn parts<E: Element>(el: E, props: DiffViewProps, list: &'static [DiffViewPart]) -> E {
    // The two props alone: a view keeps what its bindings hold.
    let (classes, styles) = (props.classes, props.styles);
    el.app_class(move || part_classes(classes, list))
        .inline_style(move || part_styles(styles, list))
}

fn part_classes(classes: Prop<DiffViewClasses>, list: &[DiffViewPart]) -> Option<SharedString> {
    classes.with(|c| {
        let joined: Vec<&str> = list
            .iter()
            .filter_map(|p| c.get(*p).map(|s| s.as_str()))
            .collect();
        (!joined.is_empty()).then(|| SharedString::from(joined.join(" ")))
    })
}

fn part_styles(styles: Prop<DiffViewStyles>, list: &[DiffViewPart]) -> Style {
    styles.with(|s| merge_styles(list.iter().filter_map(|p| s.get(*p))))
}

pub(crate) fn part<E: Element>(el: E, props: DiffViewProps, part: DiffViewPart) -> E {
    el.app_class(move || props.classes.with(|c| c.get(part).cloned()))
        .inline_style(move || props.styles.with(|s| merge_styles(s.get(part))))
}

/// Which column a side shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Old,
    New,
    /// Unified: both numbers, either line.
    Both,
}

impl Column {
    /// The side it shows, `None` for both.
    fn side(self) -> Option<DiffSide> {
        match self {
            Column::Old => Some(DiffSide::Old),
            Column::New => Some(DiffSide::New),
            Column::Both => None,
        }
    }
}

/// The diff view.
pub(crate) fn render(dv: Dv) -> impl IntoElement {
    let props = dv.props;
    let (scroll_dv, layout_dv) = (dv.clone(), dv.clone());
    let (start_dv, wheel_dv) = (dv.clone(), dv.clone());
    let height = {
        let dv = dv.clone();
        move || dv.rows_height()
    };
    let rows = visible_rows(dv.clone());
    let split_dv = dv.clone();
    let unified_dv = dv.clone();
    // The component ref must name the vertical scroller for floating scroll-edge controls.
    scroll()
        .element_ref(&dv.vscroll)
        .text_color(move || theme().foreground)
        // The app's own font: the core grows it by the user's text size, as the
        // controller's `drawn_font` measures it.
        .font_family(move || crate::editor::controller::font_family(props.font_family.get()))
        .text_size(move || Length::from(props.font_size.get()))
        .line_height(move || {
            nsh_core::LineHeight::from(crate::terminal::row_height(props.line_height.get()))
        })
        .on_scroll_drag_start(move |_: &Point<Points>| start_dv.user_scrolled())
        .on_wheel(move |_: &WheelEvent| wheel_dv.user_scrolled())
        .on_scroll(move |e: &ScrollEvent| {
            let y = e.offset.y;
            scroll_dv.content_scroll_y.set(y);
            scroll_dv.viewport.set(e.size);
            // Lines scrolled into view far past the parse are guessed.
            scroll_dv.schedule_highlight();
            scroll_dv.scrolled_to(y);
            scroll_dv.jump_pending();
        })
        .on_layout(move |b: &Bounds<Points>| {
            layout_dv.viewport.set(b.size);
            layout_dv.jump_pending();
        })
        .child(
            view()
                .flex_shrink_0()
                .h(move || super::controller::clamp_inset(props.content_inset.get()).top),
        )
        .child(
            view()
                .relative()
                .flex_shrink_0()
                .ml(move || super::controller::clamp_inset(props.content_inset.get()).left)
                .mr(move || super::controller::clamp_inset(props.content_inset.get()).right)
                .h(move || Length::from(height()))
                .child(
                    when(
                        move || props.layout.get() == DiffLayout::Split,
                        move || {
                            view()
                                .absolute()
                                .inset_0()
                                .flex_row()
                                .child(
                                    side(split_dv.clone(), Column::Old, rows)
                                        .border_r_1()
                                        .border_color(move || theme().border),
                                )
                                .child(side(split_dv.clone(), Column::New, rows))
                        },
                    )
                    .otherwise(move || {
                        view().absolute().inset_0().flex_row().child(side(
                            unified_dv.clone(),
                            Column::Both,
                            rows,
                        ))
                    }),
                )
                .child(separators(dv.clone(), rows))
                .child(super::files::headers(dv.clone(), rows))
                .child(hunk_actions(dv.clone(), rows))
                .child(annotations(dv.clone(), rows))
                .child(add_controls(dv.clone())),
        )
        .child(
            view()
                .flex_shrink_0()
                .h(move || super::controller::clamp_inset(props.content_inset.get()).bottom),
        )
}

/// The height of a line, found once for all the rows that take a clone.
pub(super) fn line_height(dv: &Dv) -> impl Fn() -> Points + Clone + 'static {
    let (rev, st) = (dv.rev, dv.st.clone());
    let height = computed(move || {
        rev.get();
        st.borrow().font.line_height
    });
    move || height.get()
}

/// The rows in view.
fn visible_rows(dv: Dv) -> Memo<Vec<usize>> {
    computed(move || {
        dv.rev.get();
        dv.visible_rows().collect()
    })
}

/// A side: its gutter beside its text.
fn side(dv: Dv, column: Column, rows: Memo<Vec<usize>>) -> View {
    let props = dv.props;
    part(
        view().flex_1().flex_row().min_w(px(0.0)).overflow_hidden(),
        props,
        DiffViewPart::Side,
    )
    .child(gutter(dv.clone(), column, rows))
    .child(content(dv, column, rows))
}

/// A cell's row, kept up to date.
fn cell_memo(dv: &Dv, row: usize, column: Column) -> Memo<Option<RowCell>> {
    let (rev, hl_rev, props, st) = (dv.rev, dv.hl_rev, dv.props, dv.st.clone());
    computed(move || {
        rev.get();
        hl_rev.get();
        let inline = props.inline.get();
        st.borrow_mut().cell(row, column.side(), inline)
    })
}

/// The width of a number column, found once for all the rows: it looks at
/// every hunk of the patch.
fn number_width(dv: &Dv) -> impl Fn() -> Points + Clone + 'static {
    let dv = dv.clone();
    let width = computed(move || {
        dv.rev.get();
        dv.st.borrow().number_width()
    });
    move || width.get()
}

/// The width of the `+` / `−` column (`indicators="classic"`).
fn sign_width(dv: &Dv) -> impl Fn() -> Points + Clone + 'static {
    let (rev, st, props) = (dv.rev, dv.st.clone(), dv.props);
    move || {
        rev.get();
        if props.indicators.get() == DiffIndicators::Classic {
            st.borrow().column * 2.0
        } else {
            px(0.0)
        }
    }
}

/// The width of the gutter of `column`.
fn gutter_width(dv: &Dv, column: Column) -> impl Fn() -> Points + Clone + 'static {
    let props = dv.props;
    let nw = number_width(dv);
    let sw = sign_width(dv);
    move || {
        let numbers = if props.line_numbers.get() {
            let n = if column == Column::Both { 2.0 } else { 1.0 };
            nw() * n + px(PAD * (n + 1.0))
        } else {
            px(0.0)
        };
        numbers + sw() + px(BAR)
    }
}

/// The gutter of a side: numbers and indicators. Pressing it selects
/// lines: a press one, a Shift-press up to it, a drag with the mouse those
/// it goes over (a finger scrolls).
fn gutter(dv: Dv, column: Column, rows: Memo<Vec<usize>>) -> impl IntoElement {
    let props = dv.props;
    let number_width = number_width(&dv);
    let sign_width = sign_width(&dv);
    let width = gutter_width(&dv, column);
    // A row gets which of its views have the background only as it is made, so
    // it is in its key.
    let shown = move || {
        let boxed = background_in_box(props, column);
        rows.with(|rows| rows.iter().map(|&row| (row, boxed)).collect::<Vec<_>>())
    };
    // The side a press at `x` selects on, and whether the other side's
    // line does where it has none (unified rows).
    let pick = {
        let dv = dv.clone();
        move |x: Points| match column {
            Column::Old => (DiffSide::Old, false),
            Column::New => (DiffSide::New, false),
            Column::Both => {
                let numbers = props.line_numbers.get_untracked();
                let edge = px(PAD * 1.5) + dv.st.borrow().number_width();
                if numbers && x < edge {
                    (DiffSide::Old, true)
                } else {
                    (DiffSide::New, true)
                }
            }
        }
    };
    let desktop = is_desktop();
    let (down, tap, mov, up, end) = (dv.clone(), dv.clone(), dv.clone(), dv.clone(), dv.clone());
    let tap_pick = pick.clone();
    let lh = line_height(&dv);
    part(
        view()
            .flex_none()
            .relative()
            .w(move || Length::from(width()))
            .bg(move || theme().background),
        props,
        DiffViewPart::Gutter,
    )
    // The mouse alone presses it on the desktops: no stop of Tab, and no
    // button to assistive technologies, which read its numbers.
    .when(desktop, |v| v.focusable(false).accessible(false))
    .on(EventKind::PressDown, move |p: &EventPayload| {
        if let (true, EventPayload::Press(e)) = (desktop, p) {
            let (side, either) = pick(e.position.x);
            let shift = e.modifiers.shift;
            down.line_press(e.position, e.page_position, side, either, shift, true);
        }
    })
    .on(EventKind::Press, move |p: &EventPayload| {
        if desktop {
            return;
        }
        let EventPayload::Press(e) = p else { return };
        let (side, either) = tap_pick(e.position.x);
        tap.line_press(e.position, e.page_position, side, either, false, false);
    })
    // The mouse selects lines as it drags (a finger scrolls): the gutter
    // takes its touches, which the scroll view around it keeps off.
    .claim_touches(TouchClaim::on_start().ask(move |request: &ClaimRequest| {
        if desktop {
            request.claim();
        }
    }))
    .keep_touches(desktop)
    .on_responder_move(move |e: &ResponderEvent| mov.line_drag_to(e.page))
    .on_responder_release(move |_: &ResponderEvent| up.line_release(true))
    .on_responder_terminate(move |_: &ResponderEvent| end.line_release(false))
    .child(each(
        shown,
        |shown: &(usize, bool)| *shown,
        move |shown, _| {
            gutter_row(
                dv.clone(),
                shown.get_untracked(),
                column,
                lh.clone(),
                number_width.clone(),
                sign_width.clone(),
            )
        },
    ))
}

/// Whether the rows of `column` have their background on the box in their place
/// rather than on the place itself.
///
/// The core keeps each style it has seen, and no two rows have the same place,
/// so all the places of a row must have the same style or each row adds one
/// more. In a unified diff its two places have the same background. The sides
/// of a split one have their own, and where the app styles the line its insets
/// keep the background off the place: there no place has it.
fn background_in_box(props: DiffViewProps, column: Column) -> bool {
    column != Column::Both
        || props.classes.with(DiffViewClasses::lines_set)
        || props.styles.with(DiffViewStyles::lines_set)
}

/// The place of row `row` in a column (its `part`): its top and height, kept
/// up to date. It reports the pointer over it.
fn row_place(dv: &Dv, row: usize, column: Column, part: HoverPart) -> View {
    let (top, height) = (dv.placing(), dv.placing());
    let (hover_in, hover_out) = (dv.clone(), dv.clone());
    view()
        .absolute()
        .left_0()
        .right_0()
        .top(move || Length::from(top.top(row)))
        .h(move || Length::from(height.height(row)))
        .on_mouse_enter(move |_: &MouseEvent| hover_in.hover_in(row, part, column.side()))
        .on_mouse_leave(move |_: &MouseEvent| hover_out.hover_out(row, part))
}

/// The tint of a selected line: over the row's background and under its
/// text. It has a background and nothing else, no `pointer_events` either
/// (what is under it gets a press on it anyway): on macOS it is then only a
/// layer beside a line of code, which needs no view of its own to be on top.
fn selected_tint(props: DiffViewProps) -> View {
    part(
        view().absolute().inset_0().bg(theme().selection()),
        props,
        DiffViewPart::LineSelected,
    )
}

fn gutter_row(
    dv: Dv,
    (row, boxed): (usize, bool),
    column: Column,
    lh: impl Fn() -> Points + Clone + 'static,
    number_width: impl Fn() -> Points + Clone + 'static,
    sign_width: impl Fn() -> Points + Clone + 'static,
) -> impl IntoElement {
    let props = dv.props;
    let gutter_cell = {
        let dv = dv.clone();
        computed(move || {
            dv.rev.get();
            let [old, new] = dv.st.borrow().gutter_cells(row)?;
            Some(match column {
                Column::Old => (old, None),
                Column::New => (new, None),
                Column::Both if new.0 == Tint::Filler => (old, old.1),
                Column::Both => (new, old.1),
            })
        })
    };
    // Bottom to top: the row's background, the tint while the row is selected,
    // a box with the numbers, made again for another line: the core then
    // updates its views where they are, all but those of a region in it. With
    // the background on the place the tint is beside the box, which then has no
    // region to make again; else the box has both.
    let changes = props.background;
    let kind = move || gutter_cell.with(|cell| cell.as_ref().map(|((tint, _), _)| *tint));
    let place = row_place(&dv, row, column, HoverPart::Gutter).when(!boxed, |place| {
        place.bg(move || row_background(changes, kind()))
    });
    let selected = computed(dv.row_selected(row, column.side()));
    let tint_of_selected = move || dynamic(move || selected.get().then(|| selected_tint(props)));
    let numbers = move || {
        let ((tint, number), old_number) = gutter_cell.get()?;
        // A name per line for tests (`diff-line:new:2`): a line number's
        // text is ambiguous when an old and a new line share it. A named
        // view has a native view of its own, and on macOS a number has none
        // if it is right in that: so not on a view within this one.
        let named = match (column, tint) {
            (_, Tint::Filler) => None,
            (Column::Old, _) | (Column::Both, Tint::Deleted) => Some(("old", number)),
            _ => Some(("new", number)),
        };
        let mut el = view().absolute().inset_0();
        if boxed {
            el = made_background(el, changes, tint).child(tint_of_selected());
        }
        if let Some((side, Some(number))) = named {
            el = el.test_id(&format!("diff-line:{side}:{number}"));
        }
        // The numbers and signs beside the first wrapped line.
        let lh = lh.clone();
        let mut first = view()
            .absolute()
            .left_0()
            .right_0()
            .top_0()
            .h(move || Length::from(lh()))
            .flex_row()
            .items_center();
        if props.line_numbers.get() {
            let numbers: Vec<Option<usize>> = match column {
                Column::Old | Column::New => vec![number],
                Column::Both => {
                    let (old, new) = match tint {
                        Tint::Deleted => (number, None),
                        Tint::Added => (None, number),
                        _ => (old_number, number),
                    };
                    vec![old, new]
                }
            };
            let sides = match column {
                Column::Old => [Some(DiffSide::Old), None],
                Column::New => [Some(DiffSide::New), None],
                Column::Both => [Some(DiffSide::Old), Some(DiffSide::New)],
            };
            for (number, side) in numbers.into_iter().zip(sides) {
                let label = number.map(|n| n.to_string()).unwrap_or_default();
                let pressed = number.and(side).map(|side| (dv.clone(), side));
                let number_width = number_width.clone();
                let list: &'static [DiffViewPart] = match tint {
                    Tint::Added => &[DiffViewPart::LineNumber, DiffViewPart::LineNumberAdded],
                    Tint::Deleted => &[DiffViewPart::LineNumber, DiffViewPart::LineNumberDeleted],
                    _ => &[DiffViewPart::LineNumber],
                };
                first = first.child(parts(
                    text(label)
                        .w(move || Length::from(number_width()))
                        .ml(px(PAD))
                        .text_right()
                        .text_color(move || theme().muted_foreground)
                        // The gutter takes the mouse's presses and drags
                        // (a press target here would take them from it);
                        // on touch screens the number takes its tap, so
                        // a tap with no place to read (assistive
                        // technologies) selects its line too.
                        .when_some(pressed.filter(|_| !is_desktop()), |t, (dv, side)| {
                            t.on_press(move || dv.number_press(row, side))
                        }),
                    props,
                    list,
                ));
            }
        }
        if props.indicators.get() == DiffIndicators::Classic {
            let (sign, which) = match tint {
                Tint::Added => ("+", Some(DiffViewPart::IndicatorAdded)),
                Tint::Deleted => ("−", Some(DiffViewPart::IndicatorDeleted)),
                _ => ("", None),
            };
            let sign_width = sign_width.clone();
            let sign = text(sign)
                .ml(px(PAD))
                .w(move || Length::from(sign_width()))
                .text_color(move || match tint {
                    Tint::Added => ADDED,
                    Tint::Deleted => DELETED,
                    _ => theme().muted_foreground,
                });
            first = first.child(match which {
                Some(p) => part(sign, props, p),
                None => sign,
            });
        }
        el = el.child(first);
        if props.indicators.get() == DiffIndicators::Bars {
            let which = match tint {
                Tint::Added => Some((DiffViewPart::IndicatorAdded, ADDED)),
                Tint::Deleted => Some((DiffViewPart::IndicatorDeleted, DELETED)),
                _ => None,
            };
            if let Some((p, color)) = which {
                el = el.child(part(
                    view()
                        .absolute()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .w(px(BAR))
                        .bg(color),
                    props,
                    p,
                ));
            }
        }
        Some(el)
    };
    place
        .when(!boxed, |place| place.child(tint_of_selected()))
        .child(dynamic(numbers))
}

/// The tint of a row's background, `None` for none. `changes`: whether
/// changed lines have one (`background`).
fn line_tint(changes: Prop<bool>, tint: Tint) -> Option<AdaptiveColor> {
    match tint {
        Tint::Context => None,
        Tint::Filler => Some(theme().muted.opacity(0.5)),
        Tint::Added if changes.get() => Some(ADDED.opacity(0.12)),
        Tint::Deleted if changes.get() => Some(DELETED.opacity(0.12)),
        _ => None,
    }
}

fn background_of(changes: Prop<bool>, kind: Tint) -> AdaptiveColor {
    line_tint(changes, kind).unwrap_or(AdaptiveColor::TRANSPARENT)
}

/// The background of a row's place, for the appearance now: one color, so a
/// row whose kind changes takes it without its styles made again. The
/// appearance is that of the window the view was made in.
fn row_background(changes: Prop<bool>, kind: Option<Tint>) -> Hsla {
    color(kind.map_or(AdaptiveColor::TRANSPARENT, |kind| {
        background_of(changes, kind)
    }))
}

/// Gives `el`, made for one line of `kind`, the background of its row: a color
/// for both appearances where it can, which needs no binding of its own.
fn made_background(el: View, changes: Prop<bool>, kind: Tint) -> View {
    match kind {
        Tint::Filler => el.bg(move || background_of(changes, kind)),
        _ => el.bg(background_of(changes, kind)),
    }
}

/// The text of a side, in a horizontal scroll view (the split sides
/// scroll together; with soft wrap the text is the view's width).
fn content(dv: Dv, column: Column, rows: Memo<Vec<usize>>) -> impl IntoElement {
    let props = dv.props;
    let width = {
        let dv = dv.clone();
        move || {
            dv.rev.get();
            // A terminal's side is as wide as its box, its lines cut
            // short with `…` at its edge ([`line_texts`]).
            if props.soft_wrap.get() || crate::terminal::is_terminal() {
                return Length::from(relative(1.0));
            }
            let st = dv.st.borrow();
            // The split sides are as wide as the wider, so they scroll
            // together to the end.
            let text = st
                .text_width(DiffSide::Old)
                .max(st.text_width(DiffSide::New));
            Length::from(text + px(PAD * 2.0))
        }
    };
    let height = {
        let dv = dv.clone();
        move || dv.rows_height()
    };
    let columns = {
        let dv = dv.clone();
        computed(move || {
            dv.rev.get();
            dv.st.borrow().wrap_columns
        })
    };
    let document = {
        let dv = dv.clone();
        move || {
            dv.rev.get();
            Some(dv.st.borrow_mut().document(column.side()))
        }
    };
    // Each row in view, whether it takes presses, and whether its background is
    // on its box. A row gets the two only as it is made, so they are in its key.
    let shown = {
        let dv = dv.clone();
        move || {
            let press = props.select_line_on_press.get();
            if press {
                dv.rev.get();
            }
            let boxed = background_in_box(props, column);
            rows.with(|rows| {
                let st = dv.st.borrow();
                let takes = |row| press && st.line_side(row, column.side()).is_some();
                rows.iter()
                    .map(|&row| (row, takes(row), boxed))
                    .collect::<Vec<_>>()
            })
        }
    };
    let typed = computed(move || props.styles.with(DiffViewStyles::lines_typed));
    let lh = line_height(&dv);
    let (scrolled, laid_out) = (dv.clone(), dv.clone());
    let side = column.side();
    let mut el = scroll().horizontal().flex_1();
    if let Some(side) = side {
        el = el
            .element_ref(&dv.hscroll[side as usize])
            .on_scroll(move |e: &ScrollEvent| scrolled.side_scrolled(Some(side), e.offset.x));
        dv.hscroll_told.borrow_mut()[side as usize].clear();
    } else {
        el = el.on_scroll_end(move |at: &Point<Points>| scrolled.side_scrolled(None, at.x));
    }
    // Another layout goes on where the text is scrolled. The unified text
    // and the old side are one scroll view, which keeps its place
    // ([`when`]); the new side is made anew. If the wider unified text was
    // held at its earlier end without emitting `on_scroll_end`, the reused
    // old side needs `scroll_to` once split is mounted.
    let x = dv.hscroll_x.get();
    if x != px(0.0) {
        if side == Some(DiffSide::Old) {
            let dv = dv.clone();
            nsh_core::element::after_render(move || {
                if dv.viewport.try_get().is_some() && dv.st.borrow().split {
                    let x = dv.hscroll_x.get();
                    if x != px(0.0) {
                        dv.scroll_hscroll(DiffSide::Old, x);
                    }
                }
            });
        } else {
            el = el.content_offset(point(x, px(0.0)));
        }
    }
    // One side's box tells the width lines wrap at (the split sides are
    // as wide).
    if column != Column::Old {
        el = el.on_layout(move |b: &Bounds<Points>| laid_out.text_box_laid_out(b.size.width));
    }
    el.child(
        part(
            // Each side's text is a selectable area of its own: a drag
            // selects the code across its rows, never into the other side
            // of a split view, and the gutter's numbers and signs, the
            // separators and the app's controls (all outside it) stay out.
            // Only the rows in view are mounted: the document has the rest.
            view()
                .selectable(true)
                .__selection_document(document)
                .relative()
                .min_w(relative(1.0))
                .w(width)
                .h(move || Length::from(height())),
            props,
            DiffViewPart::Content,
        )
        .child(each(
            shown,
            |shown: &(usize, bool, bool)| *shown,
            move |shown, _| {
                line_row(
                    dv.clone(),
                    shown.get_untracked(),
                    typed,
                    column,
                    columns,
                    lh.clone(),
                )
            },
        )),
    )
}

fn line_row(
    dv: Dv,
    (row, pressable, boxed): (usize, bool, bool),
    typed: Memo<bool>,
    column: Column,
    columns: Memo<Option<usize>>,
    lh: impl Fn() -> Points + Clone + 'static,
) -> impl IntoElement {
    let props = dv.props;
    let cell = cell_memo(&dv, row, column);
    let place = row_place(&dv, row, column, HoverPart::Text);
    let selected = computed(dv.row_selected(row, column.side()));
    let changes = props.background;
    let press = pressable.then(|| {
        let dv = dv.clone();
        Rc::new(move || {
            let side = dv.st.borrow().line_side(row, column.side());
            if let Some(side) = side {
                dv.number_press(row, side);
            }
        })
    });
    // In the row's place, not the place itself: a part's styles may set the
    // insets, the margins or the size, and must not move the row. In it, under
    // its text: the app's decorations' look of the row, and the tint while it
    // is selected.
    let line = move || {
        let press = press.clone();
        view()
            .absolute()
            .inset_0()
            .when_some(press, |line, press| line.on_press(move || press()))
    };
    if boxed {
        // A box is made for each new cell. A background that changed on the same
        // view would be merged with the app's classes afresh for every row and
        // every change, and fill the core's caches of merged styles; views made
        // with the same styles share one.
        let (classes, styles) = (props.classes, props.styles);
        return place.child(dynamic(move || {
            let cell = cell.get()?;
            let kind = cell.kind;
            let list = line_parts(kind);
            let line = state_part_style(
                made_background(line(), changes, kind)
                    .app_class(move || part_classes(classes, list)),
                typed.get(),
                move || part_styles(styles, list),
            )
            .children(line_look(&cell.line))
            .child(dynamic(move || {
                selected.get().then(|| selected_tint(props))
            }));
            Some(line.children(line_texts(&dv, cell, row, column, columns.get(), &lh)))
        }));
    }
    // What is under the text: a change of the text alone leaves it, and the
    // box stays as the kind of the row's line changes.
    let under = computed(move || {
        cell.with(|cell| cell.as_ref().map(|cell| (cell.kind, cell.line.clone())))
    });
    // On the place, as in the gutter ([`background_in_box`]).
    let background = move || {
        let kind = under.with(|under| under.as_ref().map(|(kind, _)| *kind));
        row_background(changes, kind)
    };
    place.bg(background).child(
        line()
            .child(dynamic(move || {
                let mut els = Vec::new();
                els.extend(under.with(|under| line_look(&under.as_ref()?.1)));
                if selected.get() {
                    els.push(selected_tint(props));
                }
                els
            }))
            .child(dynamic(move || match cell.get() {
                Some(cell) => line_texts(&dv, cell, row, column, columns.get(), &lh),
                None => Vec::new(),
            })),
    )
}

/// The look the app's decorations give a row, `None` for none.
fn line_look(line: &Look) -> Option<View> {
    (!line.is_empty()).then(|| {
        let el = view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::None);
        look(el, line.clone())
    })
}

/// The parts of a row's box of code, by the kind of its line.
fn line_parts(kind: Tint) -> &'static [DiffViewPart] {
    match kind {
        Tint::Added => &[DiffViewPart::Line, DiffViewPart::LineAdded],
        Tint::Deleted => &[DiffViewPart::Line, DiffViewPart::LineDeleted],
        Tint::Filler => &[DiffViewPart::Line, DiffViewPart::Filler],
        Tint::Context => &[DiffViewPart::Line],
    }
}

/// The text of row `row`, a line each `columns` wide (`None`: one line).
fn line_texts(
    dv: &Dv,
    cell: RowCell,
    row: usize,
    column: Column,
    columns: Option<usize>,
    lh: &(impl Fn() -> Points + Clone + 'static),
) -> Vec<AnyElement> {
    let props = dv.props;
    let tint = cell.kind;
    let wrapped = columns.is_some();
    let lines = match columns {
        Some(columns) => {
            let joined: String = cell.spans.iter().map(|s| s.text.as_str()).collect();
            let starts = geometry::wrap_starts(&joined, columns);
            // Only a long line needs a window. The browser selects
            // from the DOM itself, without the selection document.
            if starts.len() > FULL_WRAPS && nsh_core::element::os() != nsh_core::platform::Os::Web {
                dv.rev.get();
                let document = dv.st.borrow_mut().document(column.side());
                if let Some(ids) = document.part_ids(row as u32) {
                    let count = starts.len();
                    let wraps = geometry::Wraps::new(&joined, starts, cell.spans, ids.start);
                    let visible = visible_wraps(dv.clone(), row, count);
                    let lh = lh.clone();
                    return vec![each(
                        visible,
                        |index: &usize| *index,
                        move |index, _| {
                            let index = index.get_untracked();
                            let (id, spans) = wraps.part(index);
                            code_text(props, tint, id, index, lh.clone(), spans)
                        },
                    )];
                }
            }
            geometry::wrap_spans(cell.spans, &starts)
        }
        None => vec![cell.spans],
    };
    let line = |(index, spans): (usize, Vec<Span>)| {
        let line = code_text(props, tint, row as u32, index, lh.clone(), spans);
        // In a terminal every line, changed or not, ends in `…`
        // where the side cuts it, as a terminal's diff shows a
        // line too long for its pane (its side is as wide as its
        // box: [`content`]).
        // Elsewhere an unwrapped line stays one line: the side is as
        // wide as its longest line measured, and a text the platform
        // draws a little wider is cut there, never wrapped over the
        // next row.
        match (wrapped, crate::terminal::is_terminal()) {
            (false, true) => line.right(px(PAD)).truncate(),
            (false, false) => line
                .number_of_lines(1u32)
                .text_overflow(nsh_core::EllipsizeMode::Clip),
            (true, _) => line,
        }
        .into_element()
    };
    lines.into_iter().enumerate().map(line).collect()
}

/// Follow a small scroll a wrap at a time instead of mounting a screen
/// of text at once. The other side and the annotations can be taller,
/// so intersect the window with this side's text.
fn visible_wraps(dv: Dv, row: usize, count: usize) -> Memo<Vec<usize>> {
    let window = crate::window::RowWindow::following(10);
    computed(move || {
        let y = dv.content_scroll_y.get() - dv.content_inset().top - dv.row_top(row);
        let lh = dv.st.borrow().font.line_height.max(px(1.0));
        let height = dv.viewport.get().height.max(lh);
        let first = (y.0 / lh.0).floor() as usize;
        let end = ((y + height).0 / lh.0).ceil() as usize;
        window
            .rows(first.min(count)..end.min(count), count)
            .collect()
    })
}

fn code_text(
    props: DiffViewProps,
    tint: Tint,
    id: u32,
    index: usize,
    lh: impl Fn() -> Points + 'static,
    spans: Vec<Span>,
) -> Text {
    let spans = spans
        .into_iter()
        .map(|span| span_view(props, span, tint))
        .collect::<Vec<_>>();
    // The code's lines select across rows in the side's area
    // ([`content`]); a filler (no line on this side) stays out,
    // so a copy has no blank line for it.
    // The platform's own highlight: the line selection's tint is
    // the theme's selection color, and the two stay apart.
    let line = text("")
        .when(tint != Tint::Filler, |t| {
            t.select_text().__document_line(id)
        })
        // A wrapped line's later parts continue its first:
        // a copy gives the line whole.
        .when(index > 0, |t| t.continues_text(true))
        .absolute()
        .left(px(PAD))
        .children(spans);
    // To the end of the row: in a browser a drag that ends beside the
    // text would else be on the look or the tint under it, which come
    // before the text, and leave the line out of the selection.
    #[cfg(target_arch = "wasm32")]
    let line = line.right_0().text_left();
    match index {
        0 => line.top_0(),
        _ => line.top(move || Length::from(lh() * index as f32)),
    }
}

fn span_view(props: DiffViewProps, span: Span, tint: Tint) -> AnyElement {
    let mut el = text(span.text);
    if let Some(token) = span.token {
        *el.style() = token.style();
    }
    if span.changed {
        let (color, which) = match tint {
            Tint::Deleted => (DELETED, DiffViewPart::WordDeleted),
            _ => (ADDED, DiffViewPart::WordAdded),
        };
        el = el.bg(color.opacity(0.3));
        if span.look.is_empty() {
            el = part(el, props, which);
        } else {
            // The word's part, then the app's decorations over it.
            let Look { class, style } = span.look;
            el = el
                .app_class(move || {
                    props.classes.with(|c| {
                        let joined: Vec<&str> = c
                            .get(which)
                            .map(|s| s.as_str())
                            .into_iter()
                            .chain(class.as_deref())
                            .collect();
                        (!joined.is_empty()).then(|| SharedString::from(joined.join(" ")))
                    })
                })
                .inline_style(move || {
                    props
                        .styles
                        .with(|s| merge_styles(s.get(which).into_iter().chain(style.as_ref())))
                });
        }
    } else {
        el = look(el, span.look);
    }
    el.into_element()
}

/// `el` with the classes and style the app's decorations give it.
fn look<E: Element>(mut el: E, look: Look) -> E {
    if let Some(class) = look.class {
        el = el.app_class(Some(class));
    }
    if let Some(style) = look.style {
        el = el.inline_style(style);
    }
    el
}

/// What a separator shows, which is also its key (see `files::FileRow`).
#[derive(Clone, PartialEq, Eq)]
enum SeparatorRow {
    Default {
        /// Its file, in a patch.
        file: Option<FileId>,
        /// Its index among its file's (or the two texts') separators.
        index: usize,
        lines: usize,
        header: Option<SharedString>,
    },
    /// The app's: its renderer gets the whole separator.
    Custom(DiffSeparator),
}

impl Hash for SeparatorRow {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Self::Default { file, index, .. } => (file, index).hash(state),
            Self::Custom(separator) => separator.gap.hash(state),
        }
    }
}

#[derive(Clone, PartialEq)]
struct SeparatorItem {
    row: usize,
    /// Which one it is now (`expand`'s): it moves with the files above.
    gap: usize,
    content: SeparatorRow,
}

/// The separators in view, across the view.
fn separators(dv: Dv, rows: Memo<Vec<usize>>) -> impl IntoElement {
    let lh = line_height(&dv);
    let list = {
        let dv = dv.clone();
        computed(move || {
            dv.rev.get();
            let custom = dv.props.render_separator.with_untracked(Option::is_some);
            let st = dv.st.borrow();
            rows.with(|rows| {
                rows.iter()
                    .filter_map(|&row| {
                        let Row::Separator {
                            gap,
                            lines,
                            first,
                            last,
                            header,
                        } = st.rows.get(row)?
                        else {
                            return None;
                        };
                        let header = header.clone();
                        let content = if custom {
                            SeparatorRow::Custom(DiffSeparator {
                                gap: *gap as u32,
                                lines: *lines as u32,
                                first: *first,
                                last: *last,
                                header,
                            })
                        } else {
                            let (file, index) = match st.files.header_of(*gap) {
                                Some((file, index)) => (Some(file), index),
                                None => (None, *gap),
                            };
                            SeparatorRow::Default {
                                file,
                                index,
                                lines: *lines,
                                header,
                            }
                        };
                        Some(SeparatorItem {
                            row,
                            gap: *gap,
                            content,
                        })
                    })
                    .collect::<Vec<_>>()
            })
        })
    };
    each(
        list,
        |item: &SeparatorItem| item.content.clone(),
        move |item, _| separator(dv.clone(), item, lh.clone()),
    )
}

fn separator(
    dv: Dv,
    item: ReadSignal<SeparatorItem>,
    lh: impl Fn() -> Points + Clone + 'static,
) -> impl IntoElement {
    let props = dv.props;
    let top = dv.placing();
    let place = move |el: View| {
        el.absolute()
            .left_0()
            .right_0()
            .top(move || Length::from(top.top(item.with(|item| item.row))))
            .h(move || Length::from(lh()))
    };
    let (lines, header) = match item.get_untracked().content {
        SeparatorRow::Default { lines, header, .. } => (lines, header),
        SeparatorRow::Custom(sep) => {
            return place(view())
                .children(
                    props
                        .render_separator
                        .get_untracked()
                        .map(|render| render.render(format!("gap:{}", sep.gap), sep).flex_1()),
                )
                .into_element();
        }
    };
    let expandable = header.is_none();
    let label = header.unwrap_or_else(|| format!("⋯ {lines}").into());
    part(
        place(view())
            .flex_row()
            .items_center()
            .px(px(PAD))
            .bg(move || theme().muted)
            .text_color(move || theme().muted_foreground)
            .child(text(label)),
        props,
        DiffViewPart::Separator,
    )
    // A patch's hunk header has no lines to show: no button.
    .when(expandable, |v| {
        v.role(AccessibilityRole::Button)
            .label(match lines {
                1 => "Show 1 hidden line".to_owned(),
                lines => format!("Show {lines} hidden lines"),
            })
            .on_press(move || {
                let gap = item.with_untracked(|item| item.gap);
                dv.expand(gap, DiffExpand::All, 0);
            })
    })
    .into_element()
}

/// The app's actions of the changes whose first row is in view (in a
/// terminal, whose last row is: they take a row of their own below it).
fn hunk_actions(dv: Dv, rows: Memo<Vec<usize>>) -> impl IntoElement {
    let props = dv.props;
    let list = {
        let dv = dv.clone();
        computed(move || {
            dv.rev.get();
            if props.render_hunk_actions.get().is_none() {
                return Vec::new();
            }
            let st = dv.st.borrow();
            rows.get()
                .into_iter()
                .filter_map(|row| {
                    let Row::Line { hunk: Some(h), .. } = st.rows.get(row)? else {
                        return None;
                    };
                    // A terminal's actions take the row after the change's
                    // last (`State::action_rows`), others overlay its first.
                    let neighbour = if st.action_rows {
                        st.rows.get(row + 1)
                    } else {
                        row.checked_sub(1).and_then(|r| st.rows.get(r))
                    };
                    let starts = match neighbour {
                        Some(Row::Line { hunk: Some(p), .. }) => p != h,
                        _ => true,
                    };
                    starts
                        .then(|| st.hunk(*h).map(|hunk| (row, hunk)))
                        .flatten()
                })
                .collect::<Vec<_>>()
        })
    };
    each(
        list,
        |(row, hunk)| (*row, *hunk),
        move |item, _| {
            let (row, hunk) = item.get_untracked();
            let top = dv.clone();
            // A stable view per change, which `each` keeps while the change
            // stays in view.
            part(
                view().absolute().right(px(PAD)).top(move || {
                    // A terminal's: the row it takes after the change (and
                    // its annotations).
                    let at = if top.st.borrow().action_rows {
                        top.row_top(row + 1) - top.st.borrow().font.line_height
                    } else {
                        top.row_top(row)
                    };
                    Length::from(at)
                }),
                props,
                DiffViewPart::HunkActions,
            )
            .child(dynamic(move || {
                let render = props.render_hunk_actions.get()?;
                Some(render.render(format!("hunk:{}", hunk.index), hunk))
            }))
        },
    )
}

/// The app's annotations whose lines show, under their lines across their
/// side (split) or the view, as tall as they lay out. One is made the first
/// time its row is among the rows made (`rows`: the ones in view and a reach
/// around them) and stays made while its line is in the diff (`State::shown`);
/// the others wait, as tall as the ones that showed (`State::place`).
fn annotations(dv: Dv, rows: Memo<Vec<usize>>) -> impl IntoElement {
    let props = dv.props;
    let list = {
        let dv = dv.clone();
        computed(move || {
            dv.rev.get();
            if props.render_annotation.get().is_none() {
                // The cards go: what was made of them goes too, or the ones
                // far from the view would be made again with the renderer.
                dv.st.borrow_mut().cards_gone();
                return Vec::new();
            }
            // Nothing to make (the rows are not read: no scroll makes this
            // list again).
            if dv.st.borrow().annotations.is_empty() {
                return Vec::new();
            }
            let split = props.layout.get() == DiffLayout::Split;
            let rows = rows.get();
            let mut made = Vec::new();
            {
                let mut st = dv.st.borrow_mut();
                let st = &mut *st;
                // One that was made stays made while its line shows; one
                // whose line is collapsed goes, and comes back near the view
                // only.
                for (annotation, placed) in st.annotations.iter().zip(&st.placed) {
                    let Some((row, _)) = placed else {
                        st.shown.remove(&annotation.id);
                        continue;
                    };
                    if rows.binary_search(row).is_ok() || st.shown.contains(&annotation.id) {
                        st.shown.insert(annotation.id.clone());
                        made.push((annotation.clone(), split));
                    }
                }
            }
            made
        })
    };
    each(
        list,
        |item: &(DiffAnnotation, bool)| item.clone(),
        move |item, _| {
            let (annotation, split) = item.get_untracked();
            let (top, laid_out) = (dv.clone(), dv.clone());
            let (id_top, id_layout) = (annotation.id.clone(), annotation.id.clone());
            let mut el = view()
                .absolute()
                .top(move || Length::from(top.annotation_top(&id_top).unwrap_or_default()))
                .on_layout(move |b: &Bounds<Points>| {
                    laid_out.annotation_laid_out(&id_layout, b.size.height)
                });
            el = match (split, annotation.side) {
                (true, DiffSide::Old) => el.left_0().w(relative(0.5)),
                (true, DiffSide::New) => el.left(relative(0.5)).w(relative(0.5)),
                (false, _) => el.left_0().right_0(),
            };
            part(el, props, DiffViewPart::Annotation).child(dynamic(move || {
                let render = props.render_annotation.get()?;
                let key = format!("annotation:{}", annotation.id);
                Some(render.render(key, annotation.clone()))
            }))
        },
    )
}

/// The app's control to add an annotation, at the right of the gutter of
/// the hovered line and of the last selected line.
fn add_controls(dv: Dv) -> impl IntoElement {
    let props = dv.props;
    let lh = line_height(&dv);
    let list = {
        let dv = dv.clone();
        computed(move || {
            let split = props.layout.get() == DiffLayout::Split;
            dv.add_controls()
                .into_iter()
                .map(|(row, side, key, range)| (row, side, key, range, split))
                .collect::<Vec<_>>()
        })
    };
    each(
        list,
        |item| *item,
        move |item, _| {
            let (row, side, key, range, split) = item.get_untracked();
            let column = match (split, side) {
                (true, DiffSide::Old) => Column::Old,
                (true, DiffSide::New) => Column::New,
                (false, _) => Column::Both,
            };
            let width = gutter_width(&dv, column);
            let (top, keep, out) = (dv.clone(), dv.clone(), dv.clone());
            let lh = lh.clone();
            let mut el = view()
                .absolute()
                .top(move || Length::from(top.row_top(row)))
                .h(move || Length::from(lh()))
                .w(move || Length::from(width()))
                .flex_row()
                .justify_end()
                .items_center()
                // Only the app's control takes presses: the gutter under
                // the rest of the box keeps them.
                .pointer_events(PointerEvents::BoxNone)
                .on_mouse_enter(move |_: &MouseEvent| {
                    keep.hover_in(row, HoverPart::Control, Some(side))
                })
                .on_mouse_leave(move |_: &MouseEvent| out.hover_out(row, HoverPart::Control));
            el = if split && side == DiffSide::New {
                el.left(relative(0.5))
            } else {
                el.left_0()
            };
            part(el, props, DiffViewPart::AddAnnotation).child(dynamic(move || {
                let render = props.render_add_annotation.get()?;
                Some(render.render(key, range))
            }))
        },
    )
}
