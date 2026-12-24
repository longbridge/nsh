//! Animated `scroll_to_position` in a long document, on a scroll view that
//! moves as the platforms' do: frame by frame, its end moved along when the
//! core keeps the content in place.

use std::{cell::RefCell, collections::HashMap};

use nsh_base::rich_editor::view::{RichEditor, RichEditorApi, RichEditorScrollOptions};
use nsh_core::{
    Command, Core, EventKind, EventPayload, MountItem, NodeId, ScrollAlignment,
    element::{Environment, JsEvent},
    geometry::point,
};

use super::*;

const BLOCKS: usize = 400;
const TARGET: usize = BLOCKS / 2;
/// The frames of an animated scroll: 300 ms at 60 Hz.
const FRAMES: usize = 18;

thread_local! {
    static SESSION: RefCell<Option<EditorSession>> = const { RefCell::new(None) };
}

/// Texts of many lengths, so that no estimate of a block's height is right.
fn label(i: usize) -> String {
    format!("row{i:03} {}", "some words ".repeat(8 + i * 37 % 60))
}

/// The position before block `index`.
fn position(index: usize) -> u32 {
    (0..index).map(|i| label(i).len() as u32 + 2).sum()
}

#[component]
fn Jumps() -> impl IntoElement {
    let session = SESSION.with_borrow(Clone::clone).expect("a session");
    let editor = component_ref::<RichEditor>();
    view()
        .size_full()
        .child(view().h(px(10.0)).on_press(move || {
            let mut options = RichEditorScrollOptions::default();
            options.block = Some(ScrollAlignment::Start);
            editor
                .api::<RichEditorApi>()
                .expect("the editor is mounted")
                .scroll_to_position(position(TARGET), Some(options));
        }))
        .child(
            rich_editor()
                .component_ref(&editor)
                .editor(session)
                .flex_1()
                .min_h(px(0.0)),
        )
}

/// A scroll on its way.
#[derive(Clone, Copy)]
struct Motion {
    from: f32,
    to: f32,
    frame: usize,
}

struct Window {
    core: Core<nsh_core::ApproxTextEngine>,
    parents: HashMap<NodeId, NodeId>,
    frames: HashMap<NodeId, Bounds<Points>>,
    texts: HashMap<NodeId, String>,
    contents: HashMap<NodeId, f32>,
    button: Option<NodeId>,
    offset: f32,
    applied: u32,
    motion: Option<Motion>,
    /// Where each `ScrollTo` went.
    sent: Vec<f32>,
    /// How far the core moved the scroll view since the last `ScrollTo`.
    shifted: f32,
}

impl Window {
    fn open() -> Self {
        let texts: Vec<String> = (0..BLOCKS).map(label).collect();
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        SESSION.set(Some(session(paragraphs(&texts))));
        let mut core = Core::new(nsh_core::ApproxTextEngine, Size::new(px(800.0), px(600.0)));
        core.set_environment(Environment {
            os: Os::Linux,
            idiom: Idiom::Desktop,
            ..Default::default()
        });
        core.set_content_culling(true);
        core.mount_root(&nsh_core::element::Root::of::<Jumps>());
        let mut window = Self {
            core,
            parents: HashMap::new(),
            frames: HashMap::new(),
            texts: HashMap::new(),
            contents: HashMap::new(),
            button: None,
            offset: 0.0,
            applied: 0,
            motion: None,
            sent: Vec::new(),
            shifted: 0.0,
        };
        window.settle();
        window
    }

    /// The editor's scroll view, the one whose content is the tallest.
    fn scroll(&self) -> NodeId {
        let tallest = self.contents.iter().max_by(|a, b| a.1.total_cmp(b.1));
        *tallest.expect("a scroll view").0
    }

    /// Commits until nothing changes, handing the views' events back as the
    /// engine does.
    fn settle(&mut self) {
        let mut events = Vec::new();
        for _ in 0..200 {
            self.core.take_events(&mut events);
            let answered = !events.is_empty();
            for event in events.drain(..) {
                match event {
                    JsEvent::Event(id, kind, payload) => {
                        self.core.component_event(id, kind, &payload);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => self.core.component_layout(host, id, &listener, frame),
                    _ => {}
                }
            }
            match self.core.commit() {
                Some(batch) => self.mount(&batch.items),
                None if !answered => return,
                None => {}
            }
        }
        panic!("the editor does not settle");
    }

    fn mount(&mut self, items: &[MountItem]) {
        let applied = self.applied;
        for item in items {
            match item {
                MountItem::Insert { parent, child, .. } => {
                    self.parents.insert(*child, *parent);
                }
                MountItem::Frame { id, frame } => {
                    if frame.size.height == px(10.0) {
                        self.button = self.button.or(Some(*id));
                    }
                    self.frames.insert(*id, *frame);
                }
                MountItem::Text { id, text, .. } => {
                    self.texts.insert(*id, text.text.to_string());
                }
                MountItem::ScrollContent { id, size } => {
                    self.contents.insert(*id, size.height.0);
                }
                MountItem::Delete { id } => {
                    self.frames.remove(id);
                    self.texts.remove(id);
                    self.contents.remove(id);
                }
                MountItem::ScrollBy { id, dy, .. } if *id == self.scroll() => {
                    self.applied += 1;
                    self.offset += dy.0;
                    self.shifted += dy.0;
                    if let Some(motion) = &mut self.motion {
                        motion.from += dy.0;
                        motion.to += dy.0;
                    }
                }
                MountItem::Command {
                    id,
                    command: Command::ScrollTo { y, .. },
                } if *id == self.scroll() => {
                    self.applied += 1;
                    self.sent.push(y.0);
                    self.shifted = 0.0;
                    self.motion = Some(Motion {
                        from: self.offset,
                        to: y.0,
                        frame: 0,
                    });
                }
                _ => {}
            }
        }
        if self.applied != applied {
            self.report();
        }
    }

    fn at(&self) -> Point<Points> {
        point(px(0.0), px(self.offset))
    }

    fn report(&mut self) {
        self.core
            .set_scroll_offset(self.scroll(), self.at(), self.applied);
    }

    fn event(&mut self, kind: EventKind) {
        let at = EventPayload::Scroll(self.at());
        self.core.component_event(self.scroll(), kind, &at);
    }

    fn jump(&mut self) {
        let button = self.button.expect("the button");
        self.core
            .component_event(button, EventKind::Press, &EventPayload::None);
        self.settle();
    }

    /// One frame of the scroll on its way; whether there was one.
    fn frame(&mut self) -> bool {
        let Some(mut motion) = self.motion else {
            return false;
        };
        motion.frame += 1;
        let left = 1.0 - motion.frame as f32 / FRAMES as f32;
        self.offset = motion.from + (motion.to - motion.from) * (1.0 - left.powi(3));
        self.motion = (motion.frame < FRAMES).then_some(motion);
        if self.motion.is_none() {
            // The end is told before the offset it ends at.
            self.event(EventKind::ScrollEnd);
        }
        self.report();
        self.settle();
        true
    }

    /// The scrolls run to their ends.
    fn rest(&mut self) {
        for _ in 0..40 * FRAMES {
            if !self.frame() {
                return;
            }
        }
        panic!("the view never comes to rest");
    }

    /// The wheel turns by `by` points: it takes the scroll on from where it
    /// goes.
    fn wheel(&mut self, by: f32) {
        let goal = self.motion.map_or(self.offset, |motion| motion.to);
        self.motion = Some(Motion {
            from: self.offset,
            to: goal + by,
            frame: 0,
        });
    }

    /// How far below the viewport's top the target is.
    fn beside(&self) -> f32 {
        let label = label(TARGET);
        let found = self.texts.iter().find(|(_, text)| **text == label);
        let (mut id, mut y) = (*found.expect("the target is laid out").0, 0.0);
        while id != self.scroll() {
            y += self.frames[&id].origin.y.0;
            id = self.parents[&id];
        }
        y - self.offset
    }
}

/// Texts laid out on the way move the target, also after the scroll was
/// aligned with it as often as it is on its way: it is where it belongs
/// once the view rests.
#[test]
fn an_animated_scroll_ends_at_its_target() {
    let mut window = Window::open();
    window.jump();
    window.rest();
    let beside = window.beside();
    assert!(beside.abs() < 1.0, "{beside} points beside the target");
    let at = window.offset;
    window.settle();
    assert_eq!((window.offset, window.motion.is_some()), (at, false));
}

/// Where the core moves the scroll along with the content it keeps in
/// place, the end of the scroll is not the offset it was sent to.
#[test]
fn an_animated_scroll_the_core_moves_on_its_way_ends_at_its_target() {
    for frame in [6, 12, 17] {
        let mut window = Window::open();
        window.jump();
        for _ in 0..frame {
            window.frame();
        }
        window.core.set_viewport(Size::new(px(700.0), px(600.0)));
        window.settle();
        assert_ne!(window.shifted, 0.0, "the text above wraps differently");
        window.rest();
        let beside = window.beside();
        assert!(
            beside.abs() < 1.0,
            "resized at frame {frame}: {beside} points beside the target"
        );
    }
}

/// The user turns the wheel back during the scroll: the view goes where
/// they take it and stays there.
#[test]
fn a_wheel_during_an_animated_scroll_keeps_the_view() {
    for frame in [6, 12, 17] {
        for by in [-120.0, -900.0, 300.0] {
            let mut window = Window::open();
            window.jump();
            for _ in 0..frame {
                window.frame();
            }
            let sent = window.sent.clone();
            window.wheel(by);
            window.rest();
            assert_eq!(window.sent, sent, "a wheel by {by} at frame {frame}");
            // Nor does what is laid out later take it back.
            window.wheel(-200.0);
            window.rest();
            assert_eq!(window.sent, sent, "a wheel by {by} at frame {frame}");
        }
    }
}

/// Early on, what is laid out on the way can align the scroll again and
/// override the wheel. Where it did not, coming to rest must not either.
#[test]
fn a_rest_does_not_override_an_early_wheel() {
    let mut held = 0;
    for frame in 1..6 {
        for by in [-48.0, -192.0, -900.0, 300.0] {
            let mut window = Window::open();
            window.jump();
            for _ in 0..frame {
                window.frame();
            }
            let sent = window.sent.len();
            window.wheel(by);
            for _ in 1..FRAMES {
                window.frame();
            }
            if window.sent.len() > sent {
                continue;
            }
            held += 1;
            window.rest();
            assert_eq!(window.sent.len(), sent, "a wheel by {by} at frame {frame}");
        }
    }
    assert!(held > 0, "every wheel was overridden");
}

/// So does a finger or a touchpad that takes the scroll, also when it lets
/// go where the scroll went.
#[test]
fn a_drag_during_an_animated_scroll_keeps_the_view() {
    for back in [false, true] {
        let mut window = Window::open();
        window.jump();
        for _ in 0..12 {
            window.frame();
        }
        let sent = window.sent.clone();
        let goal = window.motion.take().expect("a scroll on its way").to;
        window.event(EventKind::ScrollDragStart);
        window.offset = if back { goal - 700.0 } else { goal };
        window.report();
        window.settle();
        window.event(EventKind::ScrollDragEnd);
        window.event(EventKind::ScrollEnd);
        window.settle();
        assert_eq!(window.sent, sent, "back: {back}");
        assert!(window.motion.is_none());
    }
}
