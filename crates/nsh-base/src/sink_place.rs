//! Where the text editors' sink (`sink_text.rs`) stands while the text
//! scrolls under it. It follows the caret from outside the scroll views, so
//! a scroll moves it in its parent, unlike what it scrolls. On macOS a view
//! that moves has AppKit lay out the whole window again and update its
//! tracking areas, on every frame. Nothing needs the sink at the caret
//! before the scroll ends, so it waits where it is.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use nsh_core::{
    ScrolledPlace,
    prelude::*,
    time::{Instant, now},
};

/// A scroll that reports nothing for this long is over: not every one tells
/// its end (one the app or the editor makes).
const QUIET: Duration = Duration::from_millis(150);

/// Whether an editor scrolls.
#[derive(Clone)]
pub(crate) struct Scrolling {
    on: Signal<bool>,
    /// The moves reported so far.
    moves: Rc<Cell<u64>>,
    /// When the last one was.
    last: Rc<Cell<Option<Instant>>>,
    owner: Owner,
}

impl Scrolling {
    pub(crate) fn new(owner: Owner) -> Self {
        Self {
            on: signal(false),
            moves: Rc::default(),
            last: Rc::default(),
            owner,
        }
    }

    /// The scroll view reported another offset. Before the editor takes it.
    pub(crate) fn moved(&self) {
        // The terminal's cursor stands at the sink.
        if crate::terminal::is_terminal() {
            return;
        }
        self.moves.set(self.moves.get() + 1);
        // A move alone, as a notch of a wheel, is followed and needs no end.
        let now = now();
        let before = self.last.replace(Some(now));
        if !self.on.get_untracked()
            && before.is_some_and(|before| now.duration_since(before) < QUIET)
        {
            self.on.set(true);
            self.wait();
        }
    }

    /// The scroll view came to rest.
    pub(crate) fn ended(&self) {
        // First: `hold` reads it as `on` changes.
        self.last.set(None);
        self.on.set(false);
    }

    /// Ends the scroll once it reported nothing for [`QUIET`].
    fn wait(&self) {
        let (this, seen) = (self.clone(), self.moves.get());
        self.owner.run(|| {
            drop(set_timeout(QUIET, move || {
                if !this.on.get_untracked() {
                    return;
                }
                if this.moves.get() == seen {
                    this.ended();
                } else {
                    this.wait();
                }
            }));
        });
    }

    /// `place`, kept from the second move of a scroll on while `held` answers
    /// the same: what else moves the sink. The first is followed, as the
    /// editor bringing its caret into view makes one and leaves it there.
    /// `None` keeps the sink at the caret all the same (an input method
    /// opens its candidates there).
    ///
    /// Tells the platform which point the `sink` follows (`follows` of its
    /// place) from the first move on, as an input method may ask before the
    /// sink is there, and takes it back at the end or as the caret moves.
    /// Both go out with the sink's own move: a batch of their own would cost
    /// the platform's thread, and an effect or a bound property would run
    /// for each move of the caret.
    pub(crate) fn hold<K, P>(
        &self,
        sink: ElementRef,
        held: impl Fn() -> Option<K> + 'static,
        place: impl Fn() -> P + 'static,
        follows: impl Fn(&P) -> ScrolledPlace + 'static,
    ) -> Memo<P>
    where
        K: PartialEq + 'static,
        P: Clone + PartialEq + 'static,
    {
        struct Last<K, P> {
            key: K,
            at: P,
            /// The moves before the first it followed.
            moves: u64,
            /// The moves when the key last changed.
            keyed: u64,
        }
        let (on, moves, reported) = (self.on, self.moves.clone(), self.last.clone());
        let told = Cell::new(None);
        let tell = move |place: Option<ScrolledPlace>| {
            if told.get() != place {
                told.set(place);
                sink.follow_scrolled(place);
            }
        };
        let last: RefCell<Option<Last<K, P>>> = RefCell::default();
        computed(move || {
            let on = on.get();
            let Some(key) = held() else {
                *last.borrow_mut() = None;
                let at = place();
                tell(on.then(|| follows(&at)));
                return at;
            };
            let (since, keyed) = match &*last.borrow() {
                Some(last) if on && last.key == key => {
                    if moves.get() > last.moves + 1 {
                        return last.at.clone();
                    }
                    (last.moves, last.keyed)
                }
                // A move brought it here: the scroll's first.
                Some(last) if last.key == key => (moves.get().saturating_sub(1), last.keyed),
                _ => (moves.get(), moves.get()),
            };
            let at = place();
            let scrolls = on || (moves.get() > keyed && reported.get().is_some());
            tell(scrolls.then(|| follows(&at)));
            *last.borrow_mut() = Some(Last {
                key,
                at: at.clone(),
                moves: since,
                keyed,
            });
            at
        })
    }
}
