//! Rows of scroll views that take presses but have no view in the window:
//! they got their listener after they were mounted, and a listener needs no
//! view ([`NshView::settle_leaf`]). AppKit's key view loop goes through views
//! only, so [`crate::text_input::tab`] asks here, for each step of the loop,
//! which of those rows it passes, and only the row Tab stops at becomes a view.
use std::{cell::Cell, cmp::Ordering};

use nsh_core::{EventKind, ViewKind};
use objc2::rc::Retained;
use objc2_app_kit::NSView;
use objc2_quartz_core::CATransaction;

use crate::{surface::Surface, view::NshView};

thread_local! {
    /// Whether there ever was such a row: most apps need no look for them.
    static ANY: Cell<bool> = const { Cell::new(false) };
}

/// A row that takes presses stays a leaf.
pub(crate) fn note() {
    ANY.set(true);
}

/// The top left corner of a row, by which AppKit orders the views of one parent.
type Place = (f32, f32);

/// A row that is a stop, or has some in it.
pub(crate) struct Stop {
    at: Place,
    /// The leaf of the scroll view.
    row: NshView,
    leaves: Vec<NshView>,
}

impl Stop {
    /// Makes the stops views; the one there is if it is the row itself.
    pub(crate) fn settle(&self) -> Option<&NshView> {
        self.leaves.iter().for_each(settle);
        (self.leaves[..] == [self.row.clone()]).then_some(&self.row)
    }

    pub(crate) fn is_leaf(&self) -> bool {
        self.row.is_leaf_layer()
    }
}

struct Page {
    scroll: NshView,
    container: Retained<NSView>,
    /// In the order of Tab.
    stops: Vec<Stop>,
}

/// The stops of Tab that are leaves, by scroll view, the innermost ones first.
#[derive(Default)]
pub(crate) struct LeafStops(Vec<Page>);

/// The row a leaf of a scroll view is or is in.
fn row_of(leaf: &NshView) -> Option<(NshView, NshView)> {
    let mut row = leaf.clone();
    while row.is_leaf_layer() {
        let parent = row.parent_view()?;
        if parent.kind() == ViewKind::Scroll {
            return Some((row, parent));
        }
        row = parent;
    }
    None
}

impl LeafStops {
    /// Those in `scope`, but not in `but`.
    pub(crate) fn new(surface: &Surface, scope: &NSView, but: Option<&NSView>) -> Self {
        let mut pages = Self::default();
        if !ANY.get() {
            return pages;
        }
        let leaves: Vec<NshView> = match surface.mounter.try_borrow() {
            Ok(mounter) => (mounter.views.values())
                .filter(|v| v.is_leaf_layer() && v.state().events.contains(EventKind::Press))
                .cloned()
                .collect(),
            Err(_) => return pages,
        };
        let mut by_scroll: Vec<(NshView, Vec<Stop>)> = Vec::new();
        for leaf in &leaves {
            if !crate::input::is_key_stop(leaf) {
                continue;
            }
            let Some((row, scroll)) = row_of(leaf) else {
                // Its row became a view for something else.
                settle(leaf);
                continue;
            };
            let at = place(row.placed_rect().origin);
            let stop = Stop {
                at,
                row,
                leaves: vec![leaf.clone()],
            };
            match by_scroll.iter_mut().find(|(s, _)| *s == scroll) {
                Some((_, stops)) => stops.push(stop),
                None => by_scroll.push((scroll, vec![stop])),
            }
        }
        for (scroll, mut stops) in by_scroll {
            let container = scroll.container();
            if !crate::view::is_descendant(&container, scope)
                || but.is_some_and(|view| container.isDescendantOf(view))
                || container.isHiddenOrHasHiddenAncestor()
            {
                continue;
            }
            stops.sort_by(|a, b| compare(&scroll, (a.at, a.row.ns()), (b.at, b.row.ns())));
            stops.dedup_by(|b, a| {
                let same = a.row == b.row;
                if same {
                    a.leaves.append(&mut b.leaves);
                }
                same
            });
            // Rows beside each other that do not start at one height: only
            // AppKit knows which is first. So with the panel of an open
            // overlay that `KeyLoop` puts among them.
            let mut bottom = f32::NEG_INFINITY;
            let mut top = f32::NEG_INFINITY;
            let staggered = stops.iter().any(|stop| {
                let y = stop.at.0;
                // Not a hair's breadth of rounding.
                let beside = y > top && y < bottom - 0.5;
                top = y;
                bottom = bottom.max(y + stop.row.placed_rect().size.height as f32);
                beside
            });
            if staggered || panel_in(surface, &container) {
                for stop in &stops {
                    stop.settle();
                }
                continue;
            }
            pages.0.push(Page {
                scroll,
                container,
                stops,
            });
        }
        // A page in a page is passed before the rest of that one.
        let depth = |page: &Page| {
            std::iter::successors(crate::view::superview(&page.container), |v| {
                crate::view::superview(v)
            })
            .count()
        };
        pages
            .0
            .sort_by_cached_key(|page| std::cmp::Reverse(depth(page)));
        pages
    }

    /// The first row that the step of the key view loop from `at` to `next`
    /// passes.
    pub(crate) fn between(&self, at: &NSView, next: &NSView, backward: bool) -> Option<&Stop> {
        // Forwards the loop goes from a view to those in it, and on to the
        // next one; backwards the other way around.
        let (first, second) = if backward { (next, at) } else { (at, next) };
        let mut pages = self.0.iter();
        if backward {
            pages.rev().find_map(|p| p.between(first, second, true))
        } else {
            pages.find_map(|p| p.between(first, second, false))
        }
    }
}

impl Page {
    /// The first of its rows between two views next to each other in the loop.
    fn between(&self, first: &NSView, second: &NSView, backward: bool) -> Option<&Stop> {
        let container = &*self.container;
        let after = child_in(container, first);
        if after.is_none() && !std::ptr::eq(first, container) {
            return None;
        }
        let before = child_in(container, second);
        let side = |stop: &Stop, child: &NSView| {
            let child = (place(child.frame().origin), child);
            compare(&self.scroll, (stop.at, stop.row.ns()), child)
        };
        let mut stops = self.stops.iter().filter(|stop| {
            after.as_deref().is_none_or(|v| side(stop, v).is_gt())
                && before.as_deref().is_none_or(|v| side(stop, v).is_lt())
        });
        if backward {
            stops.next_back()
        } else {
            stops.next()
        }
    }
}

/// Which of two rows of `scroll` Tab reaches first: from the top, then from the
/// left, then in the order of the rows.
fn compare(scroll: &NshView, a: (Place, &NSView), b: (Place, &NSView)) -> Ordering {
    let by = |a: f32, b: f32| a.total_cmp(&b);
    by(a.0.0, b.0.0)
        .then_with(|| by(a.0.1, b.0.1))
        .then_with(|| {
            let rows = scroll.child_views();
            let at = |view: &NSView| rows.iter().position(|row| std::ptr::eq(row.ns(), view));
            at(a.1).cmp(&at(b.1))
        })
}

/// Whether the panel of an open overlay comes among the views in `container`
/// in the order of Tab.
fn panel_in(surface: &Surface, container: &NSView) -> bool {
    crate::popup::any_open()
        && crate::popup::overlays_of(&crate::input::event_root(surface))
            .iter()
            .filter_map(|overlay| crate::text_input::tab_predecessor(surface, overlay))
            .any(|v| crate::view::is_descendant(&v, container))
}

/// The child of `container` that `view` is or is in.
fn child_in(container: &NSView, view: &NSView) -> Option<Retained<NSView>> {
    let mut at = Retained::from(view);
    loop {
        let parent = crate::view::superview(&at)?;
        if std::ptr::eq(&*parent, container) {
            return Some(at);
        }
        at = parent;
    }
}

fn place(origin: objc2_foundation::NSPoint) -> Place {
    (origin.y as f32, origin.x as f32)
}

/// Makes `view`, if it is a leaf of a scroll view's row or takes presses, a view
/// of the window: AppKit gives the focus to no other.
pub(crate) fn settle(view: &NshView) {
    if view.is_leaf_layer()
        && (view.in_leaf_row() || view.state().events.contains(EventKind::Press))
        && let Some(parent) = view.parent_view()
    {
        // In the transaction the focus is drawn in: one of its own
        // (`surface::quiet`) lays out and draws the window at once.
        let animated = !CATransaction::disableActions();
        CATransaction::setDisableActions(true);
        view.unleaf(&parent);
        CATransaction::setDisableActions(!animated);
    }
}
