//! A scroll view the user jumped to an edge of its content (Home, End, a
//! scrollbar flung to an end) stays there while what it shows is made.
//!
//! Far from the viewport a long document's texts are estimated, not
//! typeset (`cull.rs`): the platform lands Home and End where the
//! estimated extent puts the edge, and the blocks made there are measured
//! for real, which moves the edge. Without a pin the view is left where
//! the estimate put it: rows short of the end (or past the start), and
//! another round of made views each time the user presses again. Pinned,
//! each layout that changes the extent scrolls the view back to its edge
//! in the same batch, and culling makes the views of the edge in the
//! round that follows, before the batch goes out.
//!
//! The pin lasts while the edge settles: it is released by the first
//! commit after its last correction that finds the edge in place, by any
//! move of the user's, and by a scroll the core sends the view (an app's
//! `scrollTo`). It does not make a plain scroll view follow content that
//! keeps growing once it settled. Only plain vertical scroll views pin:
//! lists target their own end (`Core::key_scrolled`, `PinTarget::End`).

use super::*;

/// The edge a scroll view is pinned to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edge {
    Start,
    End,
}

/// A scroll view's pin: its edge, and the batch that last scrolled it
/// back there (or pinned it).
#[derive(Clone, Copy, Debug)]
pub(super) struct EdgePin {
    edge: Edge,
    moved: u64,
}

/// How near an edge a report must land to count as reaching it.
const AT_EDGE: f32 = 1.0;

impl<M: TextEngine> Core<M> {
    /// Scroll view `key` reported a new offset: a jump of more than a
    /// viewport by the user that lands on an edge pins it there, any other
    /// move of the user's releases the pin. Reports that predate the
    /// core's own scrolls ([`issue`](parent_viewport)) change nothing.
    pub(super) fn edge_reported(&mut self, key: Key, applied: u32) {
        let batch = self.batches;
        let node = &mut self.nodes[key as usize];
        let plain = node.kind == Kind::Scroll && node.list.is_none();
        let bounds = parent_viewport::scroll_bounds(node);
        let viewport = node.frame.size.height.0;
        let Some(scroll) = node.scroll.as_deref_mut() else {
            return;
        };
        if !plain || scroll.horizontal || !scroll.dependents.is_empty() {
            return;
        }
        // A report from before the core's scrolls applied, or one of them
        // landing: not the user's move.
        if applied < scroll.issued || scroll.step.1 == 0.0 {
            return;
        }
        let Some((min, max)) = bounds else { return };
        let y = scroll.offset.1;
        let jump = scroll.step.1.abs() > viewport;
        let edge = match () {
            _ if jump && max > min && y >= max - AT_EDGE => Some(Edge::End),
            _ if jump && y <= min + AT_EDGE => Some(Edge::Start),
            _ => None,
        };
        let pin = edge.map(|edge| EdgePin { edge, moved: batch });
        let was = std::mem::replace(&mut scroll.edge, pin);
        if pin.is_some() && was.is_none() {
            self.edge_pinned.push(key);
        }
    }

    /// The core sends scroll view `key` a scroll of its own (an app's
    /// `scrollTo`): it goes where that puts it, not back to an edge.
    pub(super) fn edge_released(&mut self, key: Key) {
        if let Some(scroll) = self.nodes[key as usize].scroll.as_deref_mut() {
            scroll.edge = None;
        }
    }

    /// After a layout: each pinned scroll view whose edge moved scrolls
    /// back to it (sent with the batch, as resize anchors are), and culls
    /// at the new offset in the next round.
    pub(super) fn keep_edge_pins(&mut self) {
        let mut pinned = std::mem::take(&mut self.edge_pinned);
        pinned.retain(|&view| self.keep_edge_pin(view));
        // Pins made while this ran (none today) are kept too.
        pinned.append(&mut self.edge_pinned);
        self.edge_pinned = pinned;
    }

    /// Scrolls `view` back to its edge; whether it is still pinned.
    fn keep_edge_pin(&mut self, view: Key) -> bool {
        let Some(node) = self.nodes.get_mut(view as usize) else {
            return false;
        };
        let bounds = parent_viewport::scroll_bounds(node);
        let batch = self.batches;
        let Some(scroll) = node.scroll.as_deref_mut() else {
            return false;
        };
        let Some(pin) = scroll.edge.as_mut() else {
            return false;
        };
        let Some((min, max)) = bounds.filter(|_| scroll.content.is_some()) else {
            return true;
        };
        let to = match pin.edge {
            Edge::Start => min,
            Edge::End => max,
        };
        let by = to - scroll.offset.1;
        if by.abs() < 0.01 {
            // Settled: in place through a whole later commit.
            if batch > pin.moved {
                scroll.edge = None;
                return false;
            }
        } else {
            pin.moved = batch;
            // Reports of the platform follow; what culling makes next
            // should not wait for them.
            scroll.offset.1 = to;
            self.ask_outer(view, None, by);
            self.cull_moved(view);
        }
        true
    }
}
