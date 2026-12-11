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
//! The pin holds until the user scrolls away from the edge. Only plain
//! vertical scroll views pin: lists target their own end
//! (`Core::key_scrolled`, `PinTarget::End`).

use super::*;

/// The edge a scroll view is pinned to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edge {
    Start,
    End,
}

/// How near an edge a report must land to count as reaching it.
const AT_EDGE: f32 = 1.0;

impl<M: TextEngine> Core<M> {
    /// Scroll view `key` reported a new offset: a jump of more than a
    /// viewport by the user that lands on an edge pins it there, any other
    /// move of the user's releases the pin. Reports that predate the
    /// core's own scrolls ([`issue`](parent_viewport)) change nothing.
    pub(super) fn edge_reported(&mut self, key: Key, applied: u32) {
        let node = &mut self.nodes[key as usize];
        let plain = node.kind == Kind::Scroll && node.list.is_none();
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
        let y = scroll.offset.1;
        let content = scroll.content.map_or(0.0, |c| c.height.0);
        let end = (content - viewport).max(0.0);
        let jump = scroll.step.1.abs() > viewport;
        let edge = match () {
            _ if jump && end > 0.0 && y >= end - AT_EDGE => Some(Edge::End),
            _ if jump && y <= AT_EDGE => Some(Edge::Start),
            _ => None,
        };
        let was = std::mem::replace(&mut scroll.edge, edge);
        if edge.is_some() && was.is_none() {
            self.edge_pinned.push(key);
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
        let viewport = node.frame.size.height.0;
        let Some(scroll) = node.scroll.as_deref_mut() else {
            return false;
        };
        let Some(edge) = scroll.edge else {
            return false;
        };
        let Some(content) = scroll.content else {
            return true;
        };
        let to = match edge {
            Edge::Start => 0.0,
            Edge::End => (content.height.0 - viewport).max(0.0),
        };
        let by = to - scroll.offset.1;
        if by.abs() >= 0.01 {
            // Reports of the platform follow; what culling makes next
            // should not wait for them.
            scroll.offset.1 = to;
            self.ask_outer(view, None, by);
            self.cull_moved(view);
        }
        true
    }
}
