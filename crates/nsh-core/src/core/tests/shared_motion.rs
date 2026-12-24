//! What a shared element shows, frame by frame, when its pair changes
//! places again while it moves: the core's batches applied to views that
//! animate as the desktop backends' do (`transition::Live`).

use rustc_hash::FxHashMap;

use super::*;
use crate::{
    LayoutTransition,
    transition::{
        CarriedFrames, Live,
        motion_tests::{Film, Subject, springs},
    },
};

/// A view of the platform's: its frame, and what animates it.
#[derive(Default)]
struct Native {
    frame: Bounds<Points>,
    live: Live,
}

/// Two cells side by side, at `x` 0 and 400, and a shared element (id
/// `shown`) in one of them: [`Subject::aim`] puts a new view of its key in
/// the cell it is aimed at.
struct Scene {
    core: Core<FakeEngine>,
    views: FxHashMap<NodeId, Native>,
    transition: LayoutTransition,
    shown: NodeId,
    /// The element's width in each cell.
    widths: [f32; 2],
    /// Keyed with `sharedBounds`.
    bounds: bool,
    /// [`Subject::value`] is where the right edge of its content is.
    content: bool,
}

const CELLS: [(NodeId, f32); 2] = [(4, 0.0), (6, 400.0)];

impl Scene {
    fn new(transition: LayoutTransition, widths: [f32; 2], bounds: bool) -> Scene {
        use StyleValue::{Number, Str};
        let mut core = core();
        core.set_viewport(size_pt(900.0, 480.0));
        let mut ops = Vec::new();
        for (id, parent, style) in [
            (
                2,
                1,
                vec![("flexDirection", Str("row")), ("height", Number(100.0))],
            ),
            (4, 2, vec![("width", Number(400.0))]),
            (6, 2, vec![("width", Number(400.0))]),
        ] {
            ops.push(Op::Create { id, tag: Tag::View });
            ops.push(style_op(id, &style));
            ops.push(Op::Insert {
                parent,
                child: id,
                before: None,
            });
        }
        apply(&mut core, ops);
        let mut scene = Scene {
            core,
            views: FxHashMap::default(),
            transition,
            shown: 0,
            widths,
            bounds,
            content: false,
        };
        scene.put(0);
        scene
    }

    /// The element shows in `cell` as a new view, the one before it gone.
    fn put(&mut self, cell: usize) -> MountBatch {
        self.swap(1 - cell, cell)
    }

    /// A new view takes its place in the cell it is in.
    fn remake(&mut self, cell: usize) {
        self.swap(cell, cell);
    }

    fn swap(&mut self, from: usize, cell: usize) -> MountBatch {
        use StyleValue::{Number, Str};
        let old = self.shown;
        let id = if old == 0 { 10 } else { old + 2 };
        let mut ops = Vec::new();
        if old != 0 {
            let parent = CELLS[from].0;
            ops.push(Op::Remove { parent, child: old });
            ops.push(Op::Release { id: old + 1 });
            ops.push(Op::Release { id: old });
        }
        let key = Some("photo".into());
        ops.extend([
            Op::Create { id, tag: Tag::View },
            style_op(
                id,
                &[
                    ("width", Number(self.widths[cell])),
                    ("height", Number(20.0)),
                    ("alignItems", Str("flex-end")),
                ],
            ),
            prop_op(id, Prop::SharedTransition(Some(self.transition))),
            prop_op(
                id,
                if self.bounds {
                    Prop::SharedBounds(key)
                } else {
                    Prop::SharedElement(key)
                },
            ),
            // At its right edge, 30 wide.
            Op::Create {
                id: id + 1,
                tag: Tag::View,
            },
            style_op(id + 1, &[("width", Number(30.0)), ("height", Number(10.0))]),
            Op::Insert {
                parent: id,
                child: id + 1,
                before: None,
            },
            Op::Insert {
                parent: CELLS[cell].0,
                child: id,
                before: None,
            },
        ]);
        apply(&mut self.core, ops);
        let batch = self.core.commit().unwrap();
        self.shown = id;
        self.mount(&batch);
        batch
    }

    /// Applies `batch` as a desktop backend does.
    fn mount(&mut self, batch: &MountBatch) {
        let mut update = None;
        let mut carried = CarriedFrames::default();
        for item in &batch.items {
            match *item {
                MountItem::LayoutAnimation(a) => update = a.update,
                MountItem::Delete { id } => {
                    self.views.remove(&id);
                }
                MountItem::FrameFrom { id, from, by } => {
                    if let Some(v) = self.views.get(&from) {
                        carried.carry(id, by, v.frame, Some(&v.live));
                    }
                }
                MountItem::Frame { id, frame } => {
                    let view = self.views.entry(id).or_default();
                    let moved = carried.take(id);
                    match update {
                        Some(t) if view.frame != Bounds::default() => {
                            view.live.move_frame(view.frame, frame, t);
                        }
                        _ => {
                            view.frame = moved.as_ref().map_or(frame, |m| m.shown(frame));
                            view.live.stop_frame();
                            if let Some(moved) = moved {
                                view.live.resume_frame(moved, frame);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Frames `n` display frames apart from a time that goes on.
    fn run(&mut self, from: usize, n: usize) {
        for i in from..from + n {
            self.step(1000.0 + i as f64 * 8.0);
        }
    }

    /// The left edge of view `id` in the window, its parent's being `x`.
    fn left(&self, id: NodeId, x: f32) -> f32 {
        x + self.views[&id].frame.origin.x.0
    }

    fn width(&self, id: NodeId) -> f32 {
        self.views[&id].frame.size.width.0
    }
}

impl Subject for Scene {
    /// Aimed at the `x` of a cell, or at where its content's right edge goes
    /// in it.
    fn aim(&mut self, to: f32) {
        self.put(usize::from(to >= 400.0));
    }

    fn step(&mut self, now: f64) -> bool {
        let mut finished = true;
        for v in self.views.values_mut() {
            let mut style = Box::default();
            finished &= v.live.step_frame(now, &mut v.frame, &mut style).finished;
        }
        finished
    }

    fn value(&self) -> f32 {
        let key = self.core.key(self.shown).unwrap();
        let parent = self.core.nodes[self.core.nodes[key as usize].parent as usize].id;
        let (_, x) = CELLS.iter().find(|(id, _)| *id == parent).unwrap();
        let left = self.left(self.shown, *x);
        if self.content {
            self.left(self.shown + 1, left) + self.width(self.shown + 1)
        } else {
            left
        }
    }
}

#[test]
fn a_shared_element_sent_back_goes_on_from_where_it_shows() {
    for (name, transition) in springs() {
        for frame in [2, 6, 12, 20] {
            let mut scene = Scene::new(transition, [100.0, 100.0], false);
            let film = Film::shoot(&mut scene, &[(0, 400.0), (frame, 0.0)]);
            film.check(&format!("{name}, sent back on frame {frame}"), frame);
        }
    }
}

#[test]
fn a_shared_element_sent_back_twice_goes_on_from_where_it_shows() {
    for (name, transition) in springs() {
        let mut scene = Scene::new(transition, [100.0, 60.0], false);
        let film = Film::shoot(&mut scene, &[(0, 400.0), (8, 0.0), (13, 400.0)]);
        film.check(name, 8);
    }
}

#[test]
fn the_content_of_a_shared_element_sent_back_goes_on_with_it() {
    for (name, transition) in springs() {
        for frame in [2, 6, 12] {
            let mut scene = Scene::new(transition, [100.0, 300.0], false);
            scene.content = true;
            let film = Film::shoot(&mut scene, &[(0, 700.0), (frame, 100.0), (18, 700.0)]);
            film.check(&format!("{name}, sent back on frame {frame}"), frame);
        }
    }
}

/// The old view of a `sharedBounds` pair, which fades out in another view,
/// goes on from where it shows too.
#[test]
fn both_views_of_shared_bounds_sent_back_go_on_from_where_they_show() {
    let (_, transition) = springs()[0];
    let mut scene = Scene::new(transition, [100.0, 300.0], true);
    let first = scene.shown;
    scene.put(1);
    let second = scene.shown;
    assert!(scene.views.contains_key(&first), "it fades");
    scene.run(0, 8);
    let (shown, width) = (scene.left(second, 400.0), scene.width(second));
    assert!(shown > 20.0 && shown < 380.0, "{shown}");
    scene.put(0);
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    assert!(near(scene.left(scene.shown, 0.0), shown));
    assert!(near(scene.width(scene.shown), width));
    // The old one stays in its cell as it fades.
    assert!(near(scene.left(second, 400.0), shown));
    assert!(near(scene.width(second), width));
    // Both keep the speed they had, on to the first one's place.
    scene.run(8, 1);
    assert!(scene.left(scene.shown, 0.0) > shown);
    assert!(near(
        scene.left(scene.shown, 0.0),
        scene.left(second, 400.0)
    ));
    scene.run(9, 200);
    assert_eq!(scene.left(scene.shown, 0.0), 0.0);
}

/// Made again where it was going, it goes on there: it does not jump to it.
#[test]
fn a_shared_element_made_again_on_its_way_goes_on() {
    for (name, transition) in springs() {
        let mut once = Scene::new(transition, [100.0, 100.0], false);
        let mut again = Scene::new(transition, [100.0, 100.0], false);
        for scene in [&mut once, &mut again] {
            scene.put(1);
            scene.run(0, 8);
        }
        again.remake(1);
        for i in 8..200 {
            once.run(i, 1);
            again.run(i, 1);
            let (a, b) = (once.value(), again.value());
            assert!((a - b).abs() < 1.0, "{name}, frame {i}: {a}, {b}");
        }
        assert_eq!(again.value(), 400.0);
    }
}

#[test]
fn a_shared_element_that_rested_hands_no_move_on() {
    let from = |batch: &MountBatch| {
        batch
            .items
            .iter()
            .filter(|m| matches!(m, MountItem::FrameFrom { .. }))
            .count()
    };
    let mut scene = Scene::new(springs()[0].1, [100.0, 100.0], false);
    assert_eq!(from(&scene.put(1)), 0);
    // On its way: it does.
    assert_eq!(from(&scene.put(0)), 1);
}
