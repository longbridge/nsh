//! What the rules of the stylesheets add, by the resources that lead to each other.
//!
//! A resource that a rule names for an element may draw others for which rules name
//! resources in turn. usvg looks for the cycles among these before it converts any, and
//! leaves out each reference that ends one (`find_circular_references` in
//! `parser/svgtree/parse.rs` of usvg 0.51: compare it when usvg is upgraded). So no
//! resource is drawn in itself, and going along each chain without a resource that is in
//! it already counts all that is drawn.

use super::{
    Added, Drawn, Expansion, TextScan,
    matching::Sheets,
    references::{Reach, ResourceKind, Rounds, Rules, Within},
};

/// A resource that rules name.
struct Named {
    /// Its place among all resources.
    index: u32,
    kind: ResourceKind,
    /// How often one value may have it: more than once for a filter.
    times: u64,
    /// What converting it takes, without what rules add.
    own: Cost,
    draws: Drawn,
    /// The bits of those that rules may name for what it draws, or for itself.
    takes: u64,
}

/// What a resource takes once more: see [`Load`](super::Load).
#[derive(Clone, Copy, Default)]
struct Cost {
    again: u64,
    made: u64,
}

impl Cost {
    fn with(self, other: Self, times: u64) -> Self {
        let add = |all: u64, more: u64| all.saturating_add(more.saturating_mul(times));
        Self {
            again: add(self.again, other.again),
            made: add(self.made, other.made),
        }
    }

    fn most(self, other: Self) -> Self {
        Self {
            again: self.again.max(other.again),
            made: self.made.max(other.made),
        }
    }

    fn added(self) -> Added {
        Added {
            again: self.again,
            made: self.made,
            ..Added::default()
        }
    }
}

/// The resources that rules name, a bit for each.
pub(super) struct Chains {
    named: Vec<Named>,
    /// How many more steps along their chains are taken: many resources for the same
    /// elements have too many.
    left: u32,
    /// The most that rules add to a resource for each element in it, where an element
    /// names it without a rule.
    linked: Cost,
}

const ALL: u64 = u64::MAX;

impl Chains {
    /// What is added to `drawn` if rules name the resources `of` these bits for it, and
    /// those of `free` for what they draw.
    fn add(&mut self, drawn: Drawn, of: u64, free: u64) -> Option<Cost> {
        // An element has one of each kind at most, but all filters of a value.
        let mut most = [Cost::default(); 5];
        for at in 0..self.named.len() {
            let Named { kind, times, .. } = self.named[at];
            if of & 1 << at == 0 || drawn.of(kind as usize) == 0 {
                continue;
            }
            let cost = self.cost(at, free)?;
            let most = &mut most[kind as usize];
            *most = match kind {
                ResourceKind::Filter => most.with(cost, times),
                _ => most.most(cost),
            };
        }
        let mut all = Cost::default();
        for (kind, cost) in most.into_iter().enumerate() {
            all = all.with(cost, drawn.of(kind));
        }
        Some(all)
    }

    /// What the resource `at` this bit takes, if those of `free` may be in it.
    fn cost(&mut self, at: usize, free: u64) -> Option<Cost> {
        self.left = self.left.checked_sub(1)?;
        let Named {
            own, draws, takes, ..
        } = self.named[at];
        let free = free & !(1 << at);
        let of = takes & free;
        if of == 0 {
            return Some(own);
        }
        Some(own.with(self.add(draws, of, free)?, 1))
    }

    /// Takes in that a resource takes `all` instead of its `own`.
    fn link(&mut self, own: Cost, all: Cost) {
        // For each element that it counts as.
        let each = |all: u64, own: u64, elements: u64| (all - own).div_ceil(elements);
        self.linked = self.linked.most(Cost {
            again: each(all.again, own.again, own.again),
            made: each(all.made, own.made, own.again),
        });
    }

    /// `all`, with what rules add to the resources that elements of `total` name.
    fn added(&self, all: Cost, total: &Expansion) -> Added {
        // The shapes are those outside of resources. What is in one counts at each use.
        let inside = match total.again == total.nodes {
            true => 0,
            false => total.again.saturating_sub(total.shapes),
        };
        all.with(self.linked, inside.into()).added()
    }
}

impl TextScan<'_, '_> {
    /// What rules add to `total` if each is for all elements, where they name few
    /// resources that hold no text.
    pub(super) fn added_in_chains(&mut self, total: &Expansion, count: u64) -> Option<Added> {
        if count > 4 {
            return None;
        }
        let mut chains = Chains {
            named: Vec::with_capacity(count as usize),
            left: 128,
            linked: Cost::default(),
        };
        for index in 0..self.references.resources.len() {
            let times = self.references.resources[index].named;
            if times > 0 {
                chains.named.push(self.named(index, times.into())?);
            }
        }
        let drawn = self.drawn(total, None, Rounds::NONE);
        chains.add(drawn, ALL, ALL).map(Cost::added)
    }

    /// The resource at `index` as one that may take all others. `None` if it holds text.
    fn named(&mut self, index: usize, times: u64) -> Option<Named> {
        let kind = self.references.resources[index].kind;
        let (load, _) = self.load(index, kind, true, Some(u64::MAX), Rounds::NONE);
        (load.layout == 0 && load.chars == 0).then_some(Named {
            index: index as u32,
            kind,
            times,
            own: Cost {
                again: load.again,
                made: load.made,
            },
            draws: load.draws,
            takes: ALL,
        })
    }

    /// What `rules` add to `total` if each is for all elements outside of resources, or if
    /// they are `matched` for the elements that these say. What a resource may take is told
    /// by what is in it. `None` if this takes long to tell, or as [`Self::chains`].
    pub(super) fn added_within(
        &mut self,
        total: &Expansion,
        rules: &Rules<'_>,
        sheets: &Sheets<'_, '_>,
        is_matched: bool,
    ) -> Option<Added> {
        let mut chains = self.chains(rules, sheets)?;
        let drawn = self.drawn_outside(total, Rounds::NONE);
        if !is_matched {
            let all = chains.add(drawn, ALL, ALL)?;
            return Some(chains.added(all, total));
        }
        let mut all = Cost::default();
        for name in rules.names.iter().filter(|name| name.reach != Reach::None) {
            let mut named = chains.named.iter();
            let at = named.position(|of| of.index == name.resource)?;
            let kind = chains.named[at].kind as usize;
            let of = self.drawn_for(&name.matched, total, Rounds::NONE).of(kind);
            let times = of.min(drawn.of(kind));
            if times > 0 {
                all = all.with(chains.cost(at, ALL)?, times);
            }
        }
        Some(chains.added(all, total))
    }

    /// The chains of what `rules` name for what each resource draws. `None` if one draws
    /// more than what is written in it or holds text.
    fn chains(&mut self, rules: &Rules<'_>, sheets: &Sheets<'_, '_>) -> Option<Chains> {
        const MAX_NAMED: u64 = 16;
        // More have too much in them for `Within`.
        const MAX_RESOURCES: usize = 1024;

        let is_much = rules.left > MAX_NAMED || self.references.resources.len() > MAX_RESOURCES;
        if is_much || !self.references.may_tell_within(sheets) {
            return None;
        }
        let mut times = vec![0; self.references.resources.len()];
        for name in rules.names.iter().filter(|name| name.reach != Reach::None) {
            times[name.resource as usize] += 1;
        }
        let mut named = Vec::with_capacity(rules.left as usize);
        let mut others = Vec::new();
        for (index, &times) in times.iter().enumerate() {
            let is_named = times > 0;
            if !self.references.is_whole(index) {
                if is_named {
                    return None;
                }
                // It is drawn nowhere.
                continue;
            }
            let body = self.resource_body(index, 0).ok()?;
            // It holds no other resource: that counts as an element too.
            let is_plain = body.again == body.nodes + 1 && body.chars == 0;
            if !is_plain || self.references.linked(index).is_some() {
                return None;
            }
            let all = if is_named { &mut named } else { &mut others };
            all.push(self.named(index, times)?);
        }
        let mut bits = times;
        for (at, of) in named.iter().enumerate() {
            bits[of.index as usize] = 1 << at;
        }
        let mut within = Within::of(rules)?;
        for of in named.iter_mut().chain(&mut others) {
            let index = of.index as usize;
            of.takes = self.references.takes(index, rules, &bits, &mut within)?;
        }
        let mut chains = Chains {
            named,
            left: 512,
            linked: Cost::default(),
        };
        for at in 0..chains.named.len() {
            let own = chains.named[at].own;
            let all = chains.cost(at, ALL)?;
            chains.link(own, all);
        }
        for of in &others {
            let added = chains.add(of.draws, of.takes, ALL)?;
            chains.link(of.own, of.own.with(added, 1));
        }
        Some(chains)
    }
}
