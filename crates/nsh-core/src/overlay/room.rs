//! What an overlay shown in a popup of its own
//! ([`crate::ViewProps::beyond_root`]) draws past its frame, which its popup
//! needs room for: its shadows and outlines, its views', and where transforms
//! put them.
//!
//! A platform places its open popups after every batch, so an open menu of
//! many rows is not measured whole each time. Each view keeps what it was
//! measured to draw ([`Mark`]). One whose state changes is noted
//! ([`Mark::touch`]) and looked at again after the batch ([`settle`]), alone:
//! if it draws over the same area in its parent (another color), all that was
//! kept stands. If only its place in its parent changed, the views above it
//! take the new one for the old, as far up as that changes theirs. Otherwise,
//! or where the old one was what reached furthest, they are measured again
//! from what their other children kept ([`drawn`]). Comparing what comes out,
//! and not which property changed, leaves none out.

use std::cell::Cell;

use crate::geometry::{Edges, Points};

/// Where the edges of an area are, in a view's coordinates.
pub type Area = Edges<Points>;

/// `a` and `b` in one.
pub fn union(a: Area, b: Area) -> Area {
    Area {
        top: Points(a.top.0.min(b.top.0)),
        right: Points(a.right.0.max(b.right.0)),
        bottom: Points(a.bottom.0.max(b.bottom.0)),
        left: Points(a.left.0.min(b.left.0)),
    }
}

/// What a view and its shown views draw: their frames, out by their shadows
/// and outlines.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn {
    /// With every view at its frame.
    pub rest: Area,
    /// Where the transforms of the views in it put them.
    pub moved: Area,
}

impl Drawn {
    fn union(self, other: Drawn) -> Drawn {
        Drawn {
            rest: union(self.rest, other.rest),
            moved: union(self.moved, other.moved),
        }
    }

    /// What it is, the union of `own` and what the views in it draw, once
    /// one of those draws `to` and not `from`.
    fn replace(self, own: Area, from: Drawn, to: Drawn) -> Option<Drawn> {
        Some(Drawn {
            rest: replace(self.rest, own, from.rest, to.rest)?,
            moved: replace(self.moved, own, from.moved, to.moved)?,
        })
    }
}

/// `all`, the union of `own` and others, with `from` among those `to` now;
/// `None` if that takes looking at the others: on some side `from` alone may
/// have reached as far as `all` does, and `to` does not.
fn replace(all: Area, own: Area, from: Area, to: Area) -> Option<Area> {
    // How far out on each side.
    let out = |a: Area| [-a.left.0, -a.top.0, a.right.0, a.bottom.0];
    let (now, own, from, by) = (out(all), out(own), out(from), out(to));
    let holds = |i: usize| by[i] >= from[i] || from[i] < now[i] || own[i] >= now[i];
    (0..4).all(holds).then(|| union(all, to))
}

/// A view as its own state has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// What it draws itself: its frame, its shadows and its outline.
    pub own: Area,
    /// Its views draw nothing past its frame.
    pub clips: bool,
    /// It does not show.
    pub hidden: bool,
}

/// A platform's view, for measuring.
pub trait View: Sized {
    /// Its mark.
    fn mark(&self) -> &Mark;
    /// Its own part.
    fn look(&self) -> Look;
    /// `drawn`, in its coordinates, in its parent's: at its frame, and
    /// through its transform too.
    fn in_parent(&self, drawn: Drawn) -> Drawn;
    /// The view it is in.
    fn parent(&self) -> Option<Self>;
    /// Calls `f` with each view in it.
    fn each_child(&self, f: &mut dyn FnMut(&Self));
}

/// What a view was measured to draw.
#[derive(Debug, Clone, Copy)]
struct Kept {
    look: Look,
    /// In its coordinates; none of a hidden view, whose views are not
    /// looked at.
    drawn: Option<Drawn>,
    /// `drawn` in its parent's.
    given: Option<Drawn>,
    /// Its state may have changed since.
    touched: bool,
}

/// What a view keeps of being measured: nothing until it is in a popup, and
/// a pointer in every view.
#[derive(Default)]
pub struct Mark(Cell<Option<Box<Kept>>>);

impl std::fmt::Debug for Mark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Mark").field(&self.get()).finish()
    }
}

impl Mark {
    /// The view's state is about to change. Whether to give the view to the
    /// next [`settle`]: it was measured, and not given yet.
    pub fn touch(&self) -> bool {
        let Some(mut kept) = self.0.take() else {
            return false;
        };
        let first = !std::mem::replace(&mut kept.touched, true);
        self.0.set(Some(kept));
        first
    }

    fn get(&self) -> Option<Kept> {
        let kept = self.0.take();
        let copy = kept.as_deref().copied();
        self.0.set(kept);
        copy
    }

    fn set(&self, new: Kept) {
        let mut kept = self.0.take();
        match &mut kept {
            Some(kept) => **kept = new,
            None => kept = Some(Box::new(new)),
        }
        self.0.set(kept);
    }

    /// Forgets what was measured: whether anything was.
    pub fn clear(&self) -> bool {
        self.0.take().is_some()
    }
}

/// `view` and the views above it are to be measured again: a view came into
/// it or left it. Goes up to the first that is already, so for a view in no
/// popup it reads its mark alone.
pub fn children_changed<V: View>(view: V) {
    let mut next = Some(view);
    while let Some(view) = next.filter(|view| view.mark().clear()) {
        next = view.parent();
    }
}

/// A view in `parent` draws `to` there and not `from`.
fn child_moved<V: View>(parent: Option<V>, mut from: Drawn, mut to: Drawn) {
    let mut next = parent;
    while let Some(view) = next {
        let Some(kept) = view.mark().get() else {
            return;
        };
        // Hidden, or cutting it off: it counts for nothing in it.
        let (Some(drawn), Some(given), false) = (kept.drawn, kept.given, kept.look.clips) else {
            return;
        };
        let Some(now) = drawn.replace(kept.look.own, from, to) else {
            return children_changed(view);
        };
        if now == drawn {
            return;
        }
        (from, to) = (given, view.in_parent(now));
        view.mark().set(Kept {
            drawn: Some(now),
            given: Some(to),
            ..kept
        });
        next = view.parent();
    }
}

/// Looks at the views `touched` since the last time ([`Mark::touch`]), and
/// has those measured again whose part in their parents changed.
pub fn settle<V: View>(touched: impl IntoIterator<Item = V>) {
    for view in touched {
        // None once another one's change reached it.
        let Some(kept) = view.mark().get().filter(|kept| kept.touched) else {
            continue;
        };
        let look = view.look();
        let given = match kept.drawn {
            None if look.hidden => None,
            Some(drawn) if look == kept.look => Some(view.in_parent(drawn)),
            _ => {
                children_changed(view);
                continue;
            }
        };
        view.mark().set(Kept {
            given,
            touched: false,
            ..kept
        });
        if let (Some(from), Some(to)) = (kept.given, given)
            && from != to
        {
            child_moved(view.parent(), from, to);
        }
    }
}

/// What overlay `view` and its shown views draw, from what each kept. The
/// views touched were settled ([`settle`]).
pub fn drawn<V: View>(view: &V) -> Drawn {
    let kept = measure(view);
    kept.drawn.unwrap_or(Drawn {
        rest: kept.look.own,
        moved: kept.look.own,
    })
}

fn measure<V: View>(view: &V) -> Kept {
    if let Some(kept) = view.mark().get() {
        return kept;
    }
    let look = view.look();
    let drawn = (!look.hidden).then(|| {
        let mut all = Drawn {
            rest: look.own,
            moved: look.own,
        };
        if !look.clips {
            view.each_child(&mut |child| {
                if let Some(given) = measure(child).given {
                    all = all.union(given);
                }
            });
        }
        all
    });
    let kept = Kept {
        look,
        drawn,
        given: drawn.map(|drawn| view.in_parent(drawn)),
        touched: false,
    };
    view.mark().set(kept);
    kept
}

/// Overlay `view`'s popup closed: its views keep nothing more.
pub fn forget<V: View>(view: &V) {
    if view.mark().clear() {
        view.each_child(&mut |child| forget(child));
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        rc::{Rc, Weak},
    };

    use super::*;

    fn area(left: f32, top: f32, right: f32, bottom: f32) -> Area {
        Area {
            top: Points(top),
            right: Points(right),
            bottom: Points(bottom),
            left: Points(left),
        }
    }

    #[derive(Default)]
    struct Node {
        mark: Mark,
        size: Cell<f32>,
        at: Cell<(f32, f32)>,
        scale: Cell<Option<f32>>,
        shadow: Cell<f32>,
        clips: Cell<bool>,
        hidden: Cell<bool>,
        parent: RefCell<Weak<Node>>,
        children: RefCell<Vec<Tree>>,
        looks: Rc<Cell<usize>>,
    }

    #[derive(Clone)]
    struct Tree(Rc<Node>);

    impl View for Tree {
        fn mark(&self) -> &Mark {
            &self.0.mark
        }

        fn look(&self) -> Look {
            self.0.looks.set(self.0.looks.get() + 1);
            let (size, by) = (self.0.size.get(), self.0.shadow.get());
            Look {
                own: area(-by, -by, size + by, size + by),
                clips: self.0.clips.get(),
                hidden: self.0.hidden.get(),
            }
        }

        fn in_parent(&self, drawn: Drawn) -> Drawn {
            let (x, y) = self.0.at.get();
            let at = |a: Area, by: f32| {
                let [l, t, r, b] = [a.left, a.top, a.right, a.bottom].map(|v| v.0 * by);
                area(l + x, t + y, r + x, b + y)
            };
            Drawn {
                rest: at(drawn.rest, 1.0),
                moved: at(drawn.moved, self.0.scale.get().unwrap_or(1.0)),
            }
        }

        fn parent(&self) -> Option<Self> {
            self.0.parent.borrow().upgrade().map(Tree)
        }

        fn each_child(&self, f: &mut dyn FnMut(&Self)) {
            self.0.children.borrow().iter().for_each(f);
        }
    }

    impl Tree {
        fn new(looks: &Rc<Cell<usize>>, size: f32, at: (f32, f32)) -> Tree {
            let node = Node {
                looks: looks.clone(),
                ..Default::default()
            };
            node.size.set(size);
            node.at.set(at);
            Tree(Rc::new(node))
        }

        fn add(&self, child: &Tree) {
            *child.0.parent.borrow_mut() = Rc::downgrade(&self.0);
            self.0.children.borrow_mut().push(child.clone());
            children_changed(self.clone());
        }

        fn leave(&self) {
            let Some(parent) = self.parent() else { return };
            *self.0.parent.borrow_mut() = Weak::new();
            let mut children = parent.0.children.borrow_mut();
            children.retain(|c| !Rc::ptr_eq(&c.0, &self.0));
            drop(children);
            children_changed(parent);
        }

        /// The whole of it measured, whatever is kept.
        fn walk(&self) -> Drawn {
            let look = self.look();
            let mut all = Drawn {
                rest: look.own,
                moved: look.own,
            };
            if !look.clips {
                for child in self.0.children.borrow().iter() {
                    if !child.0.hidden.get() {
                        all = all.union(child.in_parent(child.walk()));
                    }
                }
            }
            all
        }
    }

    /// A change is measured on its way up alone, and one that changes no
    /// area not at all.
    #[test]
    fn a_change_measures_the_views_above_it_only() {
        let looks = Rc::new(Cell::new(0));
        let overlay = Tree::new(&looks, 100.0, (0.0, 0.0));
        let list = Tree::new(&looks, 100.0, (0.0, 0.0));
        overlay.add(&list);
        let rows: Vec<Tree> = (0..200)
            .map(|i| {
                let row = Tree::new(&looks, 20.0, (0.0, i as f32 * 20.0));
                row.add(&Tree::new(&looks, 10.0, (2.0, 2.0)));
                list.add(&row);
                row
            })
            .collect();
        let measured = |touched: &[&Tree]| {
            let touched = touched.iter().filter(|t| t.0.mark.touch());
            settle(touched.map(|t| (*t).clone()));
            looks.set(0);
            let all = drawn(&overlay);
            let measured = looks.get();
            assert_eq!(all, overlay.walk());
            measured
        };
        assert_eq!(measured(&[]), 402, "all of them once");
        assert_eq!(measured(&[]), 0);
        assert_eq!(measured(&[&rows[7]]), 0, "it draws where it did");
        rows[7].0.at.set((50.0, 140.0));
        assert_eq!(measured(&[&rows[7]]), 0, "still in the list");
        rows[7].0.at.set((90.0, 140.0));
        assert_eq!(measured(&[&rows[7]]), 0, "past its edge");
        rows[7].0.at.set((85.0, 140.0));
        assert_eq!(measured(&[&rows[7]]), 2, "the edge was its: list, overlay");
        rows[8].0.shadow.set(500.0);
        assert_eq!(measured(&[&rows[8]]), 3, "and the row itself");
        rows[9].0.hidden.set(true);
        assert_eq!(measured(&[&rows[9]]), 3);
        rows[9].0.children.borrow()[0].0.size.set(9000.0);
        assert_eq!(measured(&[&rows[9]]), 0, "hidden still");
        forget(&overlay);
        assert!(!rows[3].0.mark.touch(), "nothing is kept");
    }

    /// Whatever changes, in whatever order and number, what is kept comes to
    /// the same as measuring the whole overlay again.
    #[test]
    fn what_is_kept_comes_to_a_whole_walk() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 16) as usize % below
        };
        for _ in 0..40 {
            let looks = Rc::new(Cell::new(0));
            let overlay = Tree::new(&looks, 100.0, (0.0, 0.0));
            let mut views = vec![overlay.clone()];
            for _ in 0..30 {
                let at = (next(200) as f32 - 100.0, next(200) as f32 - 100.0);
                let view = Tree::new(&looks, next(60) as f32, at);
                views[next(views.len())].add(&view);
                views.push(view);
            }
            let mut touched: Vec<Tree> = Vec::new();
            for step in 0..400 {
                for _ in 0..next(4) {
                    let view = views[1 + next(views.len() - 1)].clone();
                    let node = &view.0;
                    let mut state = || {
                        if node.mark.touch() {
                            touched.push(view.clone());
                        }
                    };
                    match next(8) {
                        0 => (state(), node.size.set(next(60) as f32)).1,
                        1 => (state(), node.at.set((next(300) as f32 - 150.0, 5.0))).1,
                        2 => (state(), node.scale.set(Some(next(5) as f32))).1,
                        3 => (state(), node.shadow.set(next(40) as f32)).1,
                        4 => (state(), node.clips.set(!node.clips.get())).1,
                        5 => (state(), node.hidden.set(!node.hidden.get())).1,
                        // Touched for nothing.
                        6 => state(),
                        // Into another view that is not in it, with all in it.
                        _ => {
                            let to = views[next(views.len())].clone();
                            let mut above = Some(to.clone());
                            let inside = std::iter::from_fn(|| {
                                let at = above.take()?;
                                above = at.parent();
                                Some(at)
                            })
                            .any(|at| Rc::ptr_eq(&at.0, node));
                            if !inside {
                                view.leave();
                                // Out of any for a while, now and then.
                                if next(3) > 0 {
                                    to.add(&view);
                                }
                            }
                        }
                    }
                }
                settle(touched.drain(..));
                assert_eq!(drawn(&overlay), overlay.walk(), "step {step}");
            }
        }
    }
}
