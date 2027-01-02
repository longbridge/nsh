//! A node's cached layouts, as Taffy's `Cache` keeps them, sized to what
//! the node used.
//!
//! Taffy's `Cache` keeps room for nine measuring answers inline, 408 bytes
//! a node, while most nodes are asked one or two: a page of a few thousand
//! rows carried a megabyte of empty slots. This keeps the final layout
//! inline and the measuring answers in a list that grows to what is
//! stored, up to the same nine (more in a terminal), with the same keys,
//! lookups and eviction (an entry used since it was stored gets a second
//! chance).
//!
//! The final layout is not kept here: its node keeps what its parent's
//! last full layout gave it and what it gave back (`LayoutNode::last` in
//! `layout_tree.rs`), the same input and output, for its boundary
//! relayouts. The cache only says whether that one still stands and is
//! handed it to answer from.

use std::{
    cell::Cell,
    num::{NonZeroU8, NonZeroU16},
};

use taffy::{
    AvailableSpace, CollapsibleMarginSet, LayoutInput, LayoutOutput, RequestedAxis, RunMode, Size,
    SizingMode,
};

use super::layout_tree::Images;

/// What a node's layouts are cached by that its input does not tell:
/// `View::keyed_nest` of it, and in a terminal what it read of the boxes
/// around it (`terminal_layout::Around::key`), in 15 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Place(NonZeroU16);

impl Place {
    const SET: u16 = 1 << 15;

    pub(crate) fn new(bits: u16) -> Self {
        debug_assert!(bits < Self::SET);
        Self(NonZeroU16::new(bits | Self::SET).unwrap_or(NonZeroU16::MIN))
    }

    /// The place, in the one bit `Around::key` leaves, told apart from the
    /// same one where the node was a surface and is none, or the reverse.
    pub(crate) fn in_other_surface(self, other: bool) -> Self {
        Self(self.0 | u16::from(other) << 14)
    }

    pub(crate) fn get(self) -> u16 {
        self.0.get() & !Self::SET
    }
}

/// As many measuring answers as Taffy keeps.
pub(crate) const CACHE_SIZE: usize = 9;

/// As many as a node keeps in a terminal, where a color lays boxes out again
/// around it: a row of a panel in a scroll view is measured at more widths
/// than nine with the panel's line and without it. They take no more memory: a
/// list grown to nine has room for 16.
pub(crate) const TERMINAL_CACHE_SIZE: usize = 16;

const INFINITY_BITS: u32 = f32::INFINITY.to_bits();
const NEG_INFINITY_BITS: u32 = f32::NEG_INFINITY.to_bits();
const SIGN_BIT_1: u64 = 1u64 << 63;
const SIGN_BIT_2: u64 = 1u64 << 31;
const BOTH_SIGN_BITS_MASK: u64 = SIGN_BIT_1 | SIGN_BIT_2;
const NON_SIGN_BITS_MASK: u64 = !BOTH_SIGN_BITS_MASK;
const X_AXIS_VALUE_MASK: u64 = (u32::MAX as u64) << 32;

fn option_key(input: Option<f32>) -> u32 {
    input.map_or(INFINITY_BITS, f32::to_bits)
}

fn space_key(input: AvailableSpace) -> u32 {
    match input {
        AvailableSpace::Definite(value) => (-value).to_bits(),
        AvailableSpace::MinContent => NEG_INFINITY_BITS,
        AvailableSpace::MaxContent => INFINITY_BITS,
    }
}

fn mixed_key(known: Option<f32>, space: AvailableSpace) -> u32 {
    known.map_or_else(|| space_key(space), f32::to_bits)
}

/// What an input is looked up by: Taffy's own key.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    known_space: u64,
    /// The parent's size, its sign bits the axes asked for.
    parent: u64,
    /// The node's [`Place`], and above it whether its width and its height are
    /// definite: compared at once, as most nodes are looked up several times
    /// in each layout of what they are in.
    place: u32,
}

impl Key {
    /// `input` told apart by `parent` instead of its parent's size.
    fn of(input: &LayoutInput, parent: Size<Option<f32>>, place: Place) -> Self {
        let axis = match input.axis {
            RequestedAxis::Horizontal => SIGN_BIT_1,
            RequestedAxis::Vertical => SIGN_BIT_2,
            RequestedAxis::Both => BOTH_SIGN_BITS_MASK,
        };
        let known = input.known_dimensions;
        let space = input.available_space;
        let definite = input.known_dimensions_are_definite;
        let definite = u32::from(definite.width || known.width.is_none())
            | u32::from(definite.height || known.height.is_none()) << 1;
        Key {
            known_space: (mixed_key(known.width, space.width) as u64) << 32
                | mixed_key(known.height, space.height) as u64,
            parent: ((option_key(parent.width) as u64) << 32 | option_key(parent.height) as u64)
                & NON_SIGN_BITS_MASK
                | axis,
            place: definite << 16 | u32::from(place.0.get()),
        }
    }

    fn place(&self) -> Place {
        Place::new(self.place as u16 & !Place::SET)
    }

    /// Whether a measuring answer stored under this key answers `other`.
    fn answers(&self, other: &Key) -> bool {
        let axes = self.parent & BOTH_SIGN_BITS_MASK;
        self.known_space == other.known_space
            && self.place == other.place
            && self.parent & X_AXIS_VALUE_MASK & NON_SIGN_BITS_MASK
                == other.parent & X_AXIS_VALUE_MASK & NON_SIGN_BITS_MASK
            && (axes == BOTH_SIGN_BITS_MASK || axes == other.parent & BOTH_SIGN_BITS_MASK)
    }
}

fn mode(input: &LayoutInput) -> u8 {
    let collapsible = input.vertical_margins_are_collapsible;
    matches!(input.sizing_mode, SizingMode::InherentSize) as u8
        | (collapsible.start as u8) << 1
        | (collapsible.end as u8) << 2
}

/// The items in a node that read the width of the box they are in
/// (`View::widths_in`), and whether a `ComputeSize` layout of the node can
/// depend on `known_dimensions_are_definite.height`, in one byte of the node.
#[derive(Clone, Copy)]
pub(super) struct Widths(NonZeroU8);

impl Widths {
    pub(super) fn new(own: bool, under: u8, def_height: bool) -> Self {
        Self(NonZeroU8::MIN | u8::from(own) << 1 | u8::from(def_height) << 2 | under << 3)
    }

    /// Whether the node has such items itself.
    pub(super) fn own(self) -> bool {
        self.0.get() & 2 != 0
    }

    /// Whether a `ComputeSize` layout of the node can depend on
    /// `known_dimensions_are_definite.height`.
    pub(super) fn def_height(self) -> bool {
        self.0.get() & 4 != 0
    }

    /// How many boxes that have are inside each other in it, up to a limit.
    pub(super) fn under(self) -> u8 {
        self.0.get() >> 3
    }
}

/// A node's cached layouts.
pub(crate) struct LayoutCache {
    /// The node's last full layout, which its node keeps, stands: what it
    /// was given and gave back answers the same input again, in this place.
    laid_out: Option<Place>,
    measures: Vec<(Key, Size<f32>)>,
    /// Which measuring answers were used since stored: a bit each.
    used: Cell<u16>,
    next: u8,
    mode: u8,
    /// `View::widths_in` the node (`layout_tree.rs`), once asked: that only
    /// changes with its cache cleared.
    pub(super) widths_in: Cell<Option<Widths>>,
    /// The images in the node (`View::images_in`), once asked, likewise.
    pub(super) images: Cell<Option<Images>>,
}

impl LayoutCache {
    pub(crate) const fn new() -> Self {
        LayoutCache {
            laid_out: None,
            measures: Vec::new(),
            used: Cell::new(0),
            next: 0,
            mode: 0,
            widths_in: Cell::new(None),
            images: Cell::new(None),
        }
    }

    /// The answer cached for `input`, if any, told apart by `parent` instead
    /// of its parent's size. `last` is the node's last full layout, its
    /// `parent` keyed as this one's is: the output stored with the last
    /// [`LayoutCache::store`] of a full layout, which the cache does not keep
    /// itself.
    pub(crate) fn get(
        &self,
        input: &LayoutInput,
        parent: Size<Option<f32>>,
        place: Place,
        last: Option<(&LayoutInput, Size<Option<f32>>, &LayoutOutput)>,
    ) -> Option<LayoutOutput> {
        if self.mode != mode(input) {
            return None;
        }
        let key = Key::of(input, parent, place);
        match input.run_mode {
            RunMode::PerformLayout => last
                .filter(|&(given, parent, _)| {
                    self.laid_out
                        .is_some_and(|at| Key::of(given, parent, at) == key)
                })
                .map(|(_, _, output)| output.clone()),
            RunMode::ComputeSize => {
                let index = self.measures.iter().position(|(k, _)| k.answers(&key))?;
                self.used.set(self.used.get() | 1 << index);
                Some(LayoutOutput::from_outer_size(self.measures[index].1))
            }
            RunMode::PerformHiddenLayout => None,
        }
    }

    /// Caches `output` as the answer to `input`, keyed as in
    /// [`LayoutCache::get`], keeping up to `most` measuring answers: the same
    /// each time until it is cleared. Of a full layout only the fact is kept:
    /// the caller keeps the input and output, and passes them there.
    pub(crate) fn store(
        &mut self,
        input: &LayoutInput,
        parent: Size<Option<f32>>,
        place: Place,
        output: LayoutOutput,
        most: usize,
    ) {
        debug_assert!(most <= u16::BITS as usize);
        if input.run_mode == RunMode::PerformHiddenLayout {
            return;
        }
        let mode = mode(input);
        if self.mode != mode {
            self.clear();
            self.mode = mode;
        }
        if input.run_mode == RunMode::PerformLayout {
            self.laid_out = Some(place);
            return;
        }
        let key = Key::of(input, parent, place);
        if output.margins_can_collapse_through
            || output.top_margin != CollapsibleMarginSet::ZERO
            || output.bottom_margin != CollapsibleMarginSet::ZERO
        {
            return;
        }
        let used = self.used.get_mut();
        if let Some(index) = self.measures.iter().position(|(k, _)| *k == key) {
            self.measures[index].1 = output.size;
            *used |= 1 << index;
            return;
        }
        if self.measures.len() < most {
            *used |= 1 << self.measures.len();
            self.measures.push((key, output.size));
            return;
        }
        while *used & (1 << self.next) != 0 {
            *used &= !(1 << self.next);
            self.next = (self.next + 1) % most as u8;
        }
        let index = self.next as usize;
        self.measures[index] = (key, output.size);
        *used |= 1 << index;
        self.next = (self.next + 1) % most as u8;
    }

    pub(crate) fn clear(&mut self) {
        self.laid_out = None;
        self.widths_in.set(None);
        self.images.set(None);
        self.clear_measures();
    }

    pub(crate) fn clear_measures(&mut self) {
        // Its room is kept: a node cleared is mostly laid out again.
        self.measures.clear();
        *self.used.get_mut() = 0;
        self.next = 0;
    }

    /// Whether the node's last full layout stands.
    pub(crate) fn is_laid_out(&self) -> bool {
        self.laid_out.is_some()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.laid_out.is_none() && self.measures.is_empty()
    }

    /// The places its layouts are cached by.
    pub(crate) fn places(&self) -> impl Iterator<Item = Place> {
        let measured = self.measures.iter().map(|(key, _)| key.place());
        self.laid_out.into_iter().chain(measured)
    }
}

#[cfg(test)]
mod tests {
    use taffy::Line;

    use super::*;

    fn input(width: f32) -> LayoutInput {
        LayoutInput {
            run_mode: RunMode::ComputeSize,
            sizing_mode: SizingMode::InherentSize,
            axis: RequestedAxis::Both,
            known_dimensions: Size {
                width: Some(width),
                height: None,
            },
            known_dimensions_are_definite: Size {
                width: true,
                height: true,
            },
            parent_size: Size::NONE,
            available_space: Size {
                width: AvailableSpace::MaxContent,
                height: AvailableSpace::MaxContent,
            },
            vertical_margins_are_collapsible: Line::FALSE,
        }
    }

    fn output(width: f32) -> LayoutOutput {
        LayoutOutput::from_outer_size(Size {
            width,
            height: width,
        })
    }

    /// Answers as Taffy's own cache does, store for store.
    #[test]
    fn answers_as_taffy() {
        let mut ours = LayoutCache::new();
        let mut theirs = taffy::Cache::new();
        let widths = [
            0., 1., 2., 3., 1., 4., 5., 6., 7., 8., 9., 2., 10., 1., 11., 12., 3.,
        ];
        for (i, &w) in widths.iter().enumerate() {
            ours.store(&input(w), Size::NONE, Place::new(0), output(w), CACHE_SIZE);
            theirs.store(&input(w), output(w));
            for probe in 0..14 {
                let probe = input(probe as f32);
                if i % 3 == 0 {
                    assert_eq!(
                        ours.get(&probe, Size::NONE, Place::new(0), None),
                        theirs.get(&probe)
                    );
                }
            }
        }
        let mut layout = input(3.);
        layout.run_mode = RunMode::PerformLayout;
        ours.store(&layout, Size::NONE, Place::new(0), output(3.), CACHE_SIZE);
        theirs.store(&layout, output(3.));
        // The node keeps the full layout's input and output.
        let last = (layout, output(3.));
        let kept = Some((&last.0, Size::NONE, &last.1));
        assert_eq!(
            ours.get(&layout, Size::NONE, Place::new(0), kept),
            theirs.get(&layout)
        );
        assert!(ours.get(&layout, Size::NONE, Place::new(0), kept).is_some());
        let mut other = layout;
        other.known_dimensions.width = Some(4.);
        assert_eq!(
            ours.get(&other, Size::NONE, Place::new(0), kept),
            theirs.get(&other)
        );
        layout.sizing_mode = SizingMode::ContentSize;
        assert_eq!(
            ours.get(&layout, Size::NONE, Place::new(0), kept),
            theirs.get(&layout)
        );
        ours.clear();
        theirs.clear();
        assert!(ours.is_empty() && theirs.is_empty());
    }
}
