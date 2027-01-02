//! Signals, memos, effects and owners on a Rust runtime.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use super::*;

/// Makes what `setup` makes in a root of a fresh runtime (its effects run
/// once the root is made, as in Solid), then runs `check` on it.
fn run<T>(setup: impl FnOnce() -> T, check: impl FnOnce(T)) {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, made) = create_root(setup);
    check(made);
    owner.dispose();
}

#[test]
fn signals_drive_memos_and_effects() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    run(
        move || {
            let count = signal(1);
            let doubled = computed(move || count.get() * 2);
            effect(move || log.borrow_mut().push(doubled.get()));
            (count, doubled)
        },
        |(count, doubled)| {
            count.set(2);
            count.set(2);
            count.update(|n| *n += 1);
            assert_eq!(*seen.borrow(), [2, 4, 6]);
            assert_eq!(doubled.get_untracked(), 6);
        },
    );
}

#[test]
fn a_signal_reuses_its_value_unless_a_reader_still_holds_it() {
    run(
        || signal(1_i32),
        |s| {
            let at = s.with(std::ptr::from_ref);
            s.set(2);
            assert_eq!(s.with(std::ptr::from_ref), at);
            s.update(|n| *n += 1);
            assert_eq!(s.with(std::ptr::from_ref), at);
            s.with(|old| {
                assert!(s.try_set(4));
                assert_eq!(*old, 3);
                assert_eq!(s.get(), 4);
            });
        },
    );
}

#[test]
fn a_panicking_update_keeps_the_signal_readable_and_notifies() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    run(
        move || {
            let list = signal(vec![1]);
            effect(move || log.borrow_mut().push(list.get()));
            list
        },
        |list| {
            let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                list.update(|v| {
                    v.push(2);
                    panic!("update failed");
                });
            }));
            assert!(failed.is_err());
            assert_eq!(
                list.get_untracked(),
                [1, 2],
                "the change made before the panic stays"
            );
            assert_eq!(*seen.borrow(), [vec![1], vec![1, 2]], "readers see it");
            list.update(|v| v.push(3));
            assert_eq!(list.get_untracked(), [1, 2, 3]);
        },
    );
}

#[test]
fn equality_disposing_a_signal_cannot_write_its_replacement() {
    #[derive(Clone, Default)]
    struct OnCompare(Option<Rc<dyn Fn() -> bool>>);

    impl PartialEq for OnCompare {
        fn eq(&self, next: &Self) -> bool {
            next.0.as_ref().is_some_and(|f| f())
        }
    }

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    for (update, equal) in [(false, false), (false, true), (true, false)] {
        let (owner, original) = create_root(|| signal(OnCompare::default()));
        let replacement = Rc::new(Cell::new(None));
        let made = replacement.clone();
        let next = OnCompare(Some(Rc::new(move || {
            owner.dispose();
            let (_, other) = create_root(|| signal(42));
            assert_eq!(other.handle.id, original.handle.id);
            made.set(Some(other));
            equal
        })));
        if update {
            original.update(|value| {
                // A write inside the update gives its writeback a value to compare with.
                original.set(OnCompare::default());
                *value = next;
            });
        } else {
            assert!(!original.try_set(next));
        }
        assert_eq!(replacement.get().expect("made in the comparison").get(), 42);
    }
}

#[test]
fn signals_without_equality_notify_every_write() {
    let runs = Rc::new(RefCell::new(0));
    let r = runs.clone();
    run(
        move || {
            let ticks = signal_with(Vec::<u8>::new(), SignalEquals::Never);
            effect(move || {
                ticks.with(|_| ());
                *r.borrow_mut() += 1;
            });
            ticks
        },
        |ticks| {
            ticks.set(Vec::new());
            assert_eq!(*runs.borrow(), 2);
        },
    );
}

#[test]
fn what_an_owner_made_goes_with_it() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let cleaned = Rc::new(RefCell::new(false));
    let c = cleaned.clone();
    let (owner, count) = create_root(move || {
        let count = signal(0);
        cleanup(move || *c.borrow_mut() = true);
        count
    });
    assert_eq!(count.try_get(), Some(0));
    owner.dispose();
    assert!(*cleaned.borrow());
    assert_eq!(count.try_get(), None, "the signal went with its owner");
    assert!(!count.try_set(1));
}

#[test]
fn a_stored_value_of_a_disposed_owner_is_skipped_by_try_with() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, list) = create_root(|| stored(vec![1, 2]));
    assert_eq!(list.try_with(|l| l.len()), Some(2));
    owner.dispose();
    assert_eq!(list.try_with(|l| l.len()), None, "it went with its owner");
}

#[test]
fn a_computation_disposed_while_it_runs_stops_quietly() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let owner_cell: Rc<Cell<Option<Owner>>> = Rc::default();
    let ran = Rc::new(Cell::new(false));
    let (set_owner, still_ran) = (owner_cell.clone(), ran.clone());
    let (owner, trigger) = create_root(move || {
        let trigger = signal(0);
        let gone = computed(move || trigger.get() + 1);
        let (set_owner, still_ran) = (set_owner.clone(), still_ran.clone());
        computed(move || {
            let n = trigger.get();
            if n == 1 {
                // The list letting a row go while one of its memos runs.
                set_owner.get().expect("the owner").dispose();
                // A sibling of the running memo went with it.
                gone.get();
                still_ran.set(true);
            }
            n
        });
        trigger
    });
    owner_cell.set(Some(owner));
    trigger.set(1);
    assert!(!ran.get(), "the run stopped once its owner was disposed");
    assert!(
        runtime.take_failures().is_empty(),
        "a run let go by its own read is no failure"
    );
}

/// Where a panic aborts (the web), nothing can stop the run: it goes on to
/// its end with the values it had, and they go with the round.
#[test]
fn a_run_that_cannot_be_unwound_ends_with_the_values_it_had() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let before = runtime.slots_in_use();
    let owner_cell: Rc<Cell<Option<Owner>>> = Rc::default();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let value = Rc::new(());
    let held = Rc::downgrade(&value);
    let (set_owner, log) = (owner_cell.clone(), seen.clone());
    let (owner, trigger) = create_root(move || {
        let trigger = signal(0);
        let kept = signal(value);
        let gone = computed(move || trigger.get() * 10 + 7);
        computed(move || {
            let n = trigger.get();
            if n == 1 {
                set_owner.get().expect("the owner").dispose();
                let made = signal(3);
                let derived = computed(move || made.get() + 1);
                kept.with(|_| ());
                log.borrow_mut()
                    .push((gone.get(), made.get(), derived.get()));
            }
            n
        });
        trigger
    });
    owner_cell.set(Some(owner));
    trigger.set(1);
    // `gone` was made first, so it ran first.
    assert_eq!(*seen.borrow(), [(17, 3, 4)], "it ran once, to its end");
    assert!(held.upgrade().is_none(), "the values went with the round");
    assert_eq!(runtime.slots_in_use(), before, "nothing stays");
    assert!(runtime.take_failures().is_empty());
}

/// As above, let go by a memo the run reads (a list whose rows changed)
/// rather than by itself, two runs deep.
#[test]
fn a_pulled_memo_that_lets_its_readers_go_leaves_their_values_for_the_round() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let (outer, rows) = create_root(|| signal(2));
    let before = runtime.slots_in_use();
    let cell: Rc<Cell<Option<Owner>>> = Rc::default();
    let retired = cell.clone();
    // Another row that goes with it, which nothing that runs is part of.
    let value = Rc::new(());
    let held = Rc::downgrade(&value);
    let (other, _) = outer.run(|| create_root(|| signal(value)));
    let moves = outer.run(move || {
        computed(move || {
            if rows.get() == 1
                && let Some(row) = retired.take()
            {
                other.dispose();
                row.dispose();
            }
        })
    });
    let freed = Rc::new(Cell::new(false));
    let at_once = freed.clone();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let (row, label) = outer.run(|| {
        create_root(move || {
            let sibling = signal(5);
            let inner = computed(move || {
                let n = rows.get();
                moves.get();
                at_once.set(held.upgrade().is_none());
                sibling.get() + n
            });
            computed(move || {
                let n = rows.get() * 100;
                let sum = n + inner.get() + sibling.get();
                log.borrow_mut().push(sum);
                sum
            })
        })
    });
    cell.set(Some(row));
    crate::reactive::handler_batch(Rust, || {
        rows.set(1);
        // What it was before (200 + 7 + 5), also when it is read again.
        assert_eq!((label.get(), label.get()), (212, 212));
    });
    // 100, what `inner` was before the run that let it go (7), and 5.
    assert_eq!(seen.borrow().last(), Some(&112));
    assert!(freed.get(), "the other row's value went at once");
    assert!(!row.is_live());
    assert_eq!(runtime.slots_in_use(), before + 1, "only the list's memo");
    // `rows` stays and is what they read: none of them runs again.
    let ran = seen.borrow().len();
    rows.set(3);
    rows.set(1);
    assert_eq!(seen.borrow().len(), ran, "what went runs no more");
    assert_eq!(runtime.slots_in_use(), before + 1);
    assert!(runtime.take_failures().is_empty());
    outer.dispose();
}

/// What was provided to a run is still found after it was let go: by a memo
/// and by an effect, let go by what they read or by themselves, by what they
/// make then, and after another owner went inside them. It goes with the
/// round. A run that is not stopped but reads nothing that went (a native
/// one) finds nothing, as before.
#[test]
fn a_run_that_goes_on_finds_the_context_it_had() {
    #[derive(Clone)]
    struct Theme(Rc<String>);
    let theme = || use_context::<Theme>().map_or("none".into(), |t| t.0.to_string());
    for finishes in [true, false] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        r::FINISHES_RUNS.set(finishes);
        let before = runtime.slots_in_use();
        for case in 0..5 {
            let (outer, (rows, go)) = create_root(|| (signal(2), signal(false)));
            let cell: Rc<Cell<Option<Owner>>> = Rc::default();
            let lets_go = cell.clone();
            let list = outer.run(|| {
                computed(move || {
                    if rows.get() == 1
                        && let Some(row) = lets_go.take()
                    {
                        row.dispose();
                    }
                })
            });
            let seen: Rc<RefCell<Vec<String>>> = Rc::default();
            let value = Rc::new("row".to_string());
            let held = Rc::downgrade(&value);
            let (log, own) = (seen.clone(), cell.clone());
            let (row, label) = outer.run(|| {
                provide_context(Theme(Rc::new("outer".into())));
                create_root(move || {
                    provide_context(Theme(value));
                    let see = move || log.borrow_mut().push(theme());
                    let one = move || rows.get_untracked() == 1;
                    match case {
                        // A memo, and an effect, that a read lets go.
                        0 => computed(move || {
                            rows.get();
                            list.get();
                            see();
                        }),
                        1 => {
                            effect(move || {
                                if go.get() {
                                    rows.set(1);
                                }
                                list.get_untracked();
                                see();
                            });
                            computed(|| ())
                        }
                        // One that lets itself go, and what it provided.
                        2 => computed(move || {
                            rows.get();
                            provide_context(Theme(Rc::new("run".into())));
                            if one() {
                                own.take().expect("the row").dispose();
                            }
                            see();
                        }),
                        // What it makes then.
                        3 => computed(move || {
                            rows.get();
                            list.get();
                            let see = see.clone();
                            computed(see);
                        }),
                        // Another owner that goes inside it, with its own.
                        _ => computed(move || {
                            rows.get();
                            list.get();
                            let see = see.clone();
                            let (other, ()) = Owner::detached().run(|| create_root(|| ()));
                            other.run(|| {
                                provide_context(Theme(Rc::new("other".into())));
                                let see = see.clone();
                                computed(move || {
                                    other.dispose();
                                    see();
                                });
                            });
                            see();
                        }),
                    }
                })
            });
            cell.set(Some(row));
            seen.borrow_mut().clear();
            crate::reactive::handler_batch(Rust, || {
                if case == 1 {
                    go.set(true);
                } else {
                    rows.set(1);
                }
                label.get();
            });
            let found = seen.take();
            if finishes {
                let expected: &[&str] = match case {
                    2 => &["run"],
                    4 => &["other", "row"],
                    _ => &["row"],
                };
                assert_eq!(found, expected, "case {case}");
            } else {
                // What is made then does not run at all.
                let expected: &[&str] = match case {
                    3 => &[],
                    4 => &["none", "none"],
                    _ => &["none"],
                };
                assert_eq!(found, expected, "native, case {case}");
            }
            assert!(!row.is_live());
            assert!(
                held.upgrade().is_none(),
                "case {case}: it went with the round"
            );
            outer.dispose();
            assert_eq!(runtime.slots_in_use(), before, "case {case}");
            assert!(runtime.take_failures().is_empty());
        }
    }
}

/// A run in a root of its own, made under an owner it does not go with, is
/// not let go with that owner: it leaves no context to what runs later.
#[test]
fn a_run_that_stays_leaves_no_context_behind() {
    #[derive(Clone)]
    struct Theme(&'static str);
    let theme = || use_context::<Theme>().map_or("none", |t| t.0);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let (x, (go, stays)) = create_root(|| {
        provide_context(Theme("x"));
        let (x, go) = (Owner::current(), signal(false));
        let stays = create_root(|| {
            computed(move || {
                if go.get() {
                    x.dispose();
                }
                use_context::<Theme>().map_or("none", |t| t.0)
            })
        })
        .1;
        (go, stays)
    });
    batch(|| {
        go.set(true);
        assert_eq!(stays.get(), "x");
        assert_eq!(x.run(theme), "none", "its run ended");
    });
}

/// A live memo that a run reads after it was let go is not part of it: under
/// an owner that is gone it finds no context, whoever reads it first.
#[test]
fn a_live_run_does_not_see_the_context_of_one_that_went_around_it() {
    #[derive(Clone)]
    struct Theme(&'static str);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let (early, ()) = create_root(|| ());
    early.dispose();
    let runs = Rc::new(Cell::new(0));
    let (count, (go, other)) = (runs.clone(), {
        let go = signal(false);
        let other = computed(move || {
            go.get();
            early.run(|| use_context::<Theme>().map_or("none", |t| t.0))
        });
        (go, other)
    });
    let (_, label) = create_root(|| {
        provide_context(Theme("row"));
        let row = Owner::current();
        computed(move || {
            if go.get() {
                row.dispose();
                assert_eq!(other.get(), "none");
                assert_eq!(use_context::<Theme>().expect("its own").0, "row");
                count.set(count.get() + 1);
            }
        })
    });
    crate::reactive::handler_batch(Rust, || {
        go.set(true);
        label.get();
    });
    assert_eq!(runs.get(), 1);
    assert_eq!(other.get(), "none");
}

/// What was provided to a run is dropped once that run ended, and may make
/// nodes then: they take no slot the run still writes to.
#[test]
fn a_context_that_makes_a_signal_as_it_drops_gets_a_slot_of_its_own() {
    thread_local!(static MADE: RefCell<Option<Signal<i32>>> = const { RefCell::new(None) });
    struct Makes;
    impl Drop for Makes {
        fn drop(&mut self) {
            let made = Owner::detached().run(|| create_root(|| signal(7)).1);
            MADE.with(|m| m.replace(Some(made)));
        }
    }
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let (row, ()) = create_root(|| {
        provide_context(Rc::new(Makes));
        let row = Owner::current();
        effect(move || row.dispose());
    });
    assert!(!row.is_live());
    assert_eq!(MADE.take().expect("it was dropped").get(), 7);
}

/// Two runs, one inside the other, let go one by one from the inner: each
/// sees its own context to its end. Under an owner that is gone the run's is
/// seen, and once the runs ended none.
#[test]
fn runs_let_go_one_by_one_each_see_their_own_context() {
    #[derive(Clone)]
    struct Theme(&'static str);
    let theme = || use_context::<Theme>().map_or("none", |t| t.0);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let themed = |name| {
        create_root(move || {
            provide_context(Theme(name));
            Owner::current()
        })
        .0
    };
    let early = themed("early");
    early.dispose();
    let seen: Rc<RefCell<Vec<&str>>> = Rc::default();
    let (outer, inner) = (themed("outer"), themed("inner"));
    let log = seen.clone();
    batch(|| {
        outer.run(|| {
            computed(move || {
                let see = || log.borrow_mut().push(theme());
                let log_inner = log.clone();
                inner.run(|| {
                    computed(move || {
                        let see = || log_inner.borrow_mut().push(theme());
                        inner.dispose();
                        see();
                        outer.dispose();
                        see();
                        early.run(see);
                    })
                });
                see();
                early.scope(see);
            })
        });
        // Its run ended, the round did not.
        early.run(|| seen.borrow_mut().push(theme()));
        outer.run(|| seen.borrow_mut().push(theme()));
        seen.borrow_mut().push(theme());
    });
    assert_eq!(
        *seen.borrow(),
        [
            "inner", "inner", "inner", "outer", "outer", "none", "none", "none"
        ]
    );
}

/// Rows that go with a run that was let go leave nothing more to note, and are
/// not looked at closely. A run that begins after them is one again, and so is
/// the live one that let them go.
#[test]
fn a_run_let_go_after_other_rows_sees_its_context() {
    #[derive(Clone)]
    struct Theme(&'static str);
    let theme = || use_context::<Theme>().map_or("none", |t| t.0);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let before = runtime.slots_in_use();
    let themed = |name| {
        create_root(move || {
            provide_context(Theme(name));
            Owner::current()
        })
        .0
    };
    for pulled in [false, true] {
        let seen: Rc<RefCell<Vec<&str>>> = Rc::default();
        let (outer, list) = (themed("outer"), themed("list"));
        let (late, last) = (themed("late"), themed("last"));
        let rows = move || (0..4).for_each(|_| themed("row").dispose());
        let log = seen.clone();
        batch(|| {
            outer.run(|| {
                computed(move || {
                    let own = |owner: Owner| {
                        let log = log.clone();
                        owner.run(|| {
                            computed(move || {
                                rows();
                                log.borrow_mut().push(theme());
                                owner.dispose();
                                rows();
                                log.borrow_mut().push(theme());
                            })
                        });
                    };
                    if pulled {
                        // The live run inside lets this one go, then rows,
                        // then itself.
                        let log = log.clone();
                        list.run(|| {
                            computed(move || {
                                outer.dispose();
                                rows();
                                list.dispose();
                                rows();
                                log.borrow_mut().push(theme());
                            })
                        });
                    } else {
                        outer.dispose();
                        rows();
                    }
                    log.borrow_mut().push(theme());
                    own(late);
                    log.borrow_mut().push(theme());
                    own(last);
                    log.borrow_mut().push(theme());
                })
            });
        });
        let mut expected = vec!["outer", "late", "late", "outer", "last", "last", "outer"];
        if pulled {
            expected.insert(0, "list");
        } else {
            list.dispose();
        }
        assert_eq!(*seen.borrow(), expected, "pulled: {pulled}");
        assert_eq!(runtime.slots_in_use(), before, "pulled: {pulled}");
    }
}

/// A run inside which its computation ran again hides those around it. Rows
/// that went in the inner one say nothing of these: each still sees its own
/// context when it goes later.
#[test]
fn a_run_hidden_as_rows_went_sees_its_context_when_it_goes() {
    #[derive(Clone)]
    struct Theme(&'static str);
    let theme = || use_context::<Theme>().map_or("none", |t| t.0);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let themed = |name| {
        create_root(move || {
            provide_context(Theme(name));
            Owner::current()
        })
        .0
    };
    for itself_first in [false, true] {
        let (other, x) = create_root(|| signal(0));
        let (first, hidden) = (themed("first"), themed("hidden"));
        let (inner, again) = (themed("inner"), themed("again"));
        let seen: Rc<RefCell<Vec<&str>>> = Rc::default();
        let log = seen.clone();
        let innermost = move || {
            let itself: Rc<Cell<Option<Memo<i32>>>> = Rc::default();
            let own = itself.clone();
            let memo = again.run(|| {
                computed(move || {
                    let n = x.get();
                    if n == 1 {
                        x.set(2);
                        own.get().expect("itself").get_untracked();
                    } else if n == 2 {
                        themed("row").dispose();
                    }
                    n
                })
            });
            itself.set(Some(memo));
            x.set(1);
            memo.get_untracked();
            if itself_first {
                inner.dispose();
            }
            hidden.dispose();
        };
        batch(|| {
            first.run(|| {
                computed(move || {
                    first.dispose();
                    let log = log.clone();
                    hidden.run(|| {
                        computed(move || {
                            inner.run(|| computed(innermost));
                            log.borrow_mut().push(theme());
                        })
                    });
                })
            });
        });
        assert_eq!(*seen.borrow(), ["hidden"], "itself first: {itself_first}");
        for owner in [inner, again, other] {
            owner.dispose();
        }
        assert_eq!(runtime.slots_in_use(), 0, "itself first: {itself_first}");
    }
}

/// A run whose slot another node took before it ended, and one inside which
/// its computation ran again: once they ended, the run around them sees its
/// own context.
#[test]
fn a_run_let_go_sees_its_context_after_one_inside_it_ended() {
    #[derive(Clone)]
    struct Theme(&'static str);
    let theme = || use_context::<Theme>().map_or("none", |t| t.0);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let before = runtime.slots_in_use();
    for again in [false, true] {
        let themed = |name| {
            create_root(move || {
                provide_context(Theme(name));
                Owner::current()
            })
            .0
        };
        let (outer, inner) = (themed("outer"), themed("inner"));
        let (other, x) = create_root(|| signal(0));
        let seen: Rc<RefCell<Vec<&str>>> = Rc::default();
        let log = seen.clone();
        batch(|| {
            outer.run(|| {
                effect(move || {
                    let see = || log.borrow_mut().push(theme());
                    if again {
                        let itself: Rc<Cell<Option<Memo<i32>>>> = Rc::default();
                        let (own, log) = (itself.clone(), log.clone());
                        let memo = inner.run(|| {
                            computed(move || {
                                signal(0);
                                let n = x.get();
                                if n == 1 {
                                    x.set(2);
                                    own.get().expect("itself").get_untracked();
                                }
                                log.borrow_mut().push(theme());
                                n
                            })
                        });
                        itself.set(Some(memo));
                        x.set(1);
                        memo.get_untracked();
                    } else {
                        let log = log.clone();
                        inner.run(|| {
                            render_effect(move || {
                                inner.dispose();
                                other.run(|| render_effect(|| ()));
                                log.borrow_mut().push(theme());
                            })
                        });
                    }
                    outer.dispose();
                    see();
                    inner.dispose();
                    see();
                })
            });
        });
        let expected: &[&str] = match again {
            true => &["inner", "inner", "none", "outer", "outer"],
            false => &["inner", "outer", "outer"],
        };
        assert_eq!(*seen.borrow(), expected, "again: {again}");
        other.dispose();
        assert_eq!(runtime.slots_in_use(), before, "again: {again}");
    }
}

/// A computation that ran again inside its own run went in the inner one.
/// What runs between the two sees its own context, not that of the run that
/// ended; and where the outer one is not known, it sees none rather than what
/// another run around it saw.
#[test]
fn a_run_let_go_never_sees_the_context_of_another() {
    #[derive(Clone)]
    struct Theme(&'static str);
    let theme = || use_context::<Theme>().map_or("none", |t| t.0);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let themed = |name| {
        create_root(move || {
            provide_context(Theme(name));
            Owner::current()
        })
        .0
    };
    let (other, x) = create_root(|| signal(0));

    // Outside any round: the slot of the outer one is free, then another's.
    let row = themed("row");
    let seen: Rc<RefCell<Vec<&str>>> = Rc::default();
    let log = seen.clone();
    row.run(|| {
        effect(move || {
            if x.get() == 1 {
                row.dispose();
                other.run(|| effect(|| ()));
                return;
            }
            let log = log.clone();
            render_effect(move || {
                provide_context(Theme("between"));
                x.set(1);
                log.borrow_mut().push(theme());
            });
        })
    });
    assert_eq!(*seen.borrow(), ["between"]);

    // It owns nothing, so its first run is not known once it runs again.
    let (around, inside) = (themed("around"), themed("inside"));
    x.set(0);
    let log = seen.clone();
    seen.borrow_mut().clear();
    batch(|| {
        around.run(|| {
            computed(move || {
                let itself: Rc<Cell<Option<Memo<i32>>>> = Rc::default();
                let (own, log) = (itself.clone(), log.clone());
                let memo = inside.run(|| {
                    computed(move || {
                        let n = x.get();
                        match (n, own.get()) {
                            (1, Some(memo)) => {
                                around.dispose();
                                x.set(2);
                                memo.get_untracked();
                            }
                            (2, _) => inside.dispose(),
                            _ => return n,
                        }
                        log.borrow_mut().push(theme());
                        n
                    })
                });
                itself.set(Some(memo));
                x.set(1);
                memo.get_untracked();
            })
        });
    });
    assert_eq!(*seen.borrow(), ["inside", "none"]);
    other.dispose();
    assert_eq!(runtime.slots_in_use(), 0);
}

/// A run that an owner around it left alone, and that goes later: it sees
/// what it had by then, and what runs after it nothing of it.
#[test]
fn a_run_that_goes_later_sees_what_it_had_then() {
    #[derive(Clone)]
    struct Theme(&'static str);
    let theme = || use_context::<Theme>().map_or("none", |t| t.0);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let seen: Rc<RefCell<Vec<&str>>> = Rc::default();
    let log = seen.clone();
    create_root(|| {
        let first = Owner::current();
        create_root(|| {
            let own = Owner::current();
            render_effect(move || {
                first.dispose();
                provide_context(Theme("later"));
                own.dispose();
                log.borrow_mut().push(theme());
            });
        });
    });
    assert_eq!(*seen.borrow(), ["later"]);

    // A memo that stayed runs twice more, the second time inside the first,
    // which nothing tells of. It goes, and so does the run around it.
    seen.borrow_mut().clear();
    let themed = |name| {
        create_root(move || {
            provide_context(Theme(name));
            Owner::current()
        })
        .0
    };
    let (far, x) = create_root(|| signal(0));
    let (outer, between, base) = (themed("outer"), themed("between"), themed("base"));
    let inside = base.run(|| themed("inside"));
    let log = seen.clone();
    batch(|| {
        outer.run(|| {
            render_effect(move || {
                outer.dispose();
                let itself: Rc<Cell<Option<Memo<i32>>>> = Rc::default();
                let own = itself.clone();
                let memo = inside.run(|| {
                    computed(move || {
                        let n = x.get();
                        match (n, own.get()) {
                            (1, Some(memo)) => {
                                x.set(2);
                                memo.get_untracked();
                                between.dispose();
                            }
                            (2, _) => inside.dispose(),
                            _ => base.dispose(),
                        }
                        n
                    })
                });
                itself.set(Some(memo));
                let log = log.clone();
                between.run(|| {
                    render_effect(move || {
                        x.set(1);
                        memo.get_untracked();
                        log.borrow_mut().push(theme());
                    })
                });
            })
        });
    });
    assert_eq!(*seen.borrow(), ["none"]);
    far.dispose();
    assert_eq!(runtime.slots_in_use(), 0);
}

/// The slot of a run that went is another computation's, while a run inside
/// it lets more go: it still sees its context.
#[test]
fn a_run_whose_slot_was_used_again_sees_its_context() {
    #[derive(Clone)]
    struct Theme(&'static str);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let theme = Rc::new(Cell::new("none"));
    let seen = theme.clone();
    let (far, ()) = create_root(|| ());
    create_root(|| {
        provide_context(Theme("row"));
        let row = Owner::current();
        render_effect(move || {
            far.run(|| {
                let (own, ()) = create_root(|| ());
                own.run(|| {
                    render_effect(move || {
                        row.dispose();
                        far.run(|| render_effect(|| ()));
                        own.dispose();
                    })
                });
            });
            seen.set(use_context::<Theme>().map_or("none", |t| t.0));
        });
    });
    assert_eq!(theme.get(), "row");
    far.dispose();
    assert_eq!(runtime.slots_in_use(), 0);
}

/// While the owner of a run goes, a cleanup beside that run disposes another
/// owner: the run still sees its context.
#[test]
fn a_cleanup_that_disposes_another_owner_leaves_the_run_its_context() {
    #[derive(Clone)]
    struct Theme(&'static str);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let theme = Rc::new(Cell::new("not run"));
    let seen = theme.clone();
    let (far, go) = create_root(|| signal(false));
    let (other, ()) = create_root(|| ());
    create_root(|| {
        provide_context(Theme("row"));
        let row = Owner::current();
        render_effect(move || {
            if go.get() {
                row.dispose();
                seen.set(use_context::<Theme>().map_or("none", |t| t.0));
            }
        });
        render_effect(move || cleanup(move || other.dispose()));
    });
    go.set(true);
    assert_eq!(theme.get(), "row");
    far.dispose();
    assert_eq!(runtime.slots_in_use(), 0);
}

/// The other ways a run is let go where it cannot be unwound; each reads on.
#[test]
fn what_goes_on_after_its_owner_reads_all_it_made_or_had() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let before = runtime.slots_in_use();
    let log: Rc<RefCell<Vec<i32>>> = Rc::default();
    let cell: Rc<Cell<Option<Owner>>> = Rc::default();
    let took = || log.take();

    // What it makes from then on works as ever until the run ends.
    let (own, seen) = (cell.clone(), log.clone());
    let (owner, go) = create_root(move || {
        let go = signal(false);
        effect(move || {
            if go.get() {
                own.take().expect("the owner").dispose();
                let made = signal(0);
                let twice = computed(move || made.get() * 2);
                made.update(|n| *n += 1);
                made.update(|n| *n += 1);
                seen.borrow_mut().extend([made.get(), twice.get()]);
            }
        });
        go
    });
    cell.set(Some(owner));
    go.set(true);
    assert_eq!(took(), [2, 4]);

    // A memo it makes then goes before the signals its cleanup reads.
    let (own, seen) = (cell.clone(), log.clone());
    let (owner, go) = create_root(move || {
        let go = signal(false);
        let had = signal(4);
        effect(move || {
            if go.get() {
                own.take().expect("the owner").dispose();
                let made = signal(6);
                let seen = seen.clone();
                computed(move || {
                    let seen = seen.clone();
                    cleanup(move || seen.borrow_mut().extend([had.get(), made.get()]));
                });
            }
        });
        go
    });
    cell.set(Some(owner));
    go.set(true);
    assert_eq!(took(), [4, 6]);

    // One it makes reads a later one, also when a cleanup writes as they go.
    let (own, seen) = (cell.clone(), log.clone());
    let (owner, go) = create_root(move || {
        let go = signal(false);
        effect(move || {
            if go.get() {
                own.take().expect("the owner").dispose();
                let made = signal(1);
                let later: Rc<Cell<Option<Memo<i32>>>> = Rc::default();
                let (reads, seen) = (later.clone(), seen.clone());
                computed(move || {
                    let n = made.get();
                    if let Some(later) = reads.get() {
                        seen.borrow_mut().push(n + later.get());
                    }
                });
                computed(move || cleanup(move || made.set(2)));
                later.set(Some(computed(|| 10)));
            }
        });
        go
    });
    cell.set(Some(owner));
    go.set(true);
    assert_eq!(took(), [12]);

    // By a cleanup of what it reads from, a root of its own.
    let (outer, rows) = create_root(|| signal(2));
    let watcher: Rc<Cell<Option<Owner>>> = Rc::default();
    let (watches, own) = (watcher.clone(), cell.clone());
    let (row, sibling) = create_root(move || {
        cleanup(move || watches.take().expect("the watcher").dispose());
        signal(8)
    });
    cell.set(Some(row));
    let lets_go: Rc<Cell<Option<Memo<()>>>> = Rc::default();
    let (pulled, seen) = (lets_go.clone(), log.clone());
    // Made first, so it runs first and brings the other up to date.
    let (watches, ()) = create_root(move || {
        computed(move || {
            if rows.get() == 1 {
                pulled.get().expect("the other").get();
                seen.borrow_mut().push(sibling.get());
            }
        });
    });
    watcher.set(Some(watches));
    lets_go.set(Some(outer.run(|| {
        computed(move || {
            if rows.get() == 1 {
                own.take().expect("the row").dispose();
            }
        })
    })));
    rows.set(1);
    assert_eq!(took(), [8]);
    outer.dispose();

    // By the first run of a memo it makes.
    let (own, seen) = (cell.clone(), log.clone());
    let (owner, go) = create_root(move || {
        let go = signal(false);
        effect(move || {
            if go.get() {
                let own = own.clone();
                let made = computed(move || {
                    own.take().expect("the owner").dispose();
                    7
                });
                seen.borrow_mut().push(made.get());
            }
        });
        go
    });
    cell.set(Some(owner));
    go.set(true);
    assert_eq!(took(), [7]);

    // By a round that a write in it runs, where it began outside any: that
    // round's end leaves the values to the next one.
    let (outer, rows) = create_root(|| signal(2));
    let own = cell.clone();
    outer.run(move || {
        effect(move || {
            if rows.get() == 1 {
                own.take().expect("the row").dispose();
            }
        });
    });
    let (row, sibling) = create_root(|| signal(5));
    cell.set(Some(row));
    let seen = log.clone();
    row.scope(|| {
        computed(move || {
            rows.set(1);
            assert!(!row.is_live(), "it went at once");
            seen.borrow_mut().push(sibling.get());
        });
    });
    assert_eq!(took(), [5]);
    rows.set(0);
    outer.dispose();

    // With an owner it was made to go with.
    let (other, go) = create_root(|| signal(false));
    let lets_go: Rc<Cell<Option<Memo<()>>>> = Rc::default();
    let (pulled, seen) = (lets_go.clone(), log.clone());
    // Made first, so it runs first and brings the other up to date.
    let (view, ()) = create_root(move || {
        let own = signal(3);
        computed(move || {
            if go.get() {
                pulled.get().expect("the other").get();
                seen.borrow_mut().push(own.get());
            }
        });
    });
    lets_go.set(Some(other.run(|| {
        computed(move || {
            if go.get() {
                other.dispose();
            }
        })
    })));
    view.dispose_with(other);
    go.set(true);
    assert_eq!(took(), [3]);

    // The same, let go by a memo that is part of neither: the owner has no
    // cleanup, and what the run reads was made by it or by one around it.
    for nested in [false, true] {
        let (other, go) = create_root(|| signal(false));
        let place: Rc<Cell<Option<Owner>>> = Rc::default();
        let inner = place.clone();
        let (outer, own) = create_root(move || {
            if nested {
                effect(move || {
                    signal(0);
                    inner.set(Some(Owner::current()));
                });
            } else {
                inner.set(Some(Owner::current()));
            }
            signal(3)
        });
        let lets_go: Rc<Cell<Option<Memo<()>>>> = Rc::default();
        let (pulled, seen) = (lets_go.clone(), log.clone());
        let (view, ()) = create_root(move || {
            computed(move || {
                if go.get() {
                    pulled.get().expect("the other").get();
                    seen.borrow_mut().push(own.get());
                }
            });
        });
        lets_go.set(Some(other.run(|| {
            computed(move || {
                if go.get() {
                    outer.dispose();
                }
            })
        })));
        view.dispose_with(place.take().expect("the place"));
        go.set(true);
        assert_eq!(took(), [3], "nested: {nested}");
        go.set(false);
        go.set(true);
        assert_eq!(took(), [0; 0], "it runs no more");
        other.dispose();
    }

    // By a memo that ran again inside its own run, so what runs leads round.
    let (other, (go, again)) = create_root(|| (signal(false), signal(0)));
    let itself: Rc<Cell<Option<Memo<i32>>>> = Rc::default();
    let (own, pulled, seen) = (cell.clone(), itself.clone(), log.clone());
    // Made first, so it runs first and brings the other up to date.
    create_root(move || {
        let sibling = signal(9);
        own.set(Some(Owner::current()));
        computed(move || {
            if go.get() {
                pulled.get().expect("the other").get();
                seen.borrow_mut().push(sibling.get());
            }
        });
    });
    let (own, me, first) = (cell.clone(), itself.clone(), Cell::new(true));
    let inside: Rc<Cell<Option<Owner>>> = Rc::default();
    let set_inside = inside.clone();
    itself.set(Some(other.run(|| {
        computed(move || {
            let n = again.get();
            if go.get() && first.replace(false) {
                again.set(1);
                let me = me.clone();
                let (inner, n) = create_root(move || {
                    computed(move || me.get().expect("itself").get_untracked()).get_untracked()
                });
                assert_eq!(n, 1, "it ran again, inside");
                set_inside.set(Some(inner));
                own.take().expect("the row").dispose();
            }
            n
        })
    })));
    go.set(true);
    assert_eq!(took(), [9]);
    inside.take().expect("the memo made inside").dispose();
    other.dispose();

    // By the memo that made it, which runs again.
    let maker: Rc<Cell<Option<Memo<i32>>>> = Rc::default();
    let child: Rc<Cell<Option<Memo<i32>>>> = Rc::default();
    let (made_by, makes, seen) = (maker.clone(), child.clone(), log.clone());
    let (owner, src) = create_root(move || {
        let src = signal(0);
        maker.set(Some(computed(move || {
            let n = src.get();
            let own = signal(n + 10);
            let (made_by, seen) = (made_by.clone(), seen.clone());
            makes.set(Some(computed(move || {
                if src.get() == 1
                    && let Some(maker) = made_by.take()
                {
                    maker.get();
                    seen.borrow_mut().push(own.get());
                }
                0
            })));
            n
        })));
        src
    });
    batch(|| {
        src.set(1);
        child.get().expect("the child").get();
    });
    assert_eq!(took(), [10]);
    owner.dispose();

    assert!(runtime.take_failures().is_empty());
    assert_eq!(runtime.slots_in_use(), before, "nothing stays");
}

/// Rows a list lets go while runs are nested: those that nothing runs in go
/// at once, also ones that a run was in before; the one that the readers are
/// in stays readable to the end of the round.
#[test]
fn only_the_row_that_runs_is_kept_when_a_pulled_list_drops_many() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let before = runtime.slots_in_use();
    let (outer, (tick, drops)) = create_root(|| (signal(0), signal(false)));
    type Row = (Owner, std::rc::Weak<()>);
    let rows: Rc<RefCell<Vec<Row>>> = Rc::default();
    let kept_early = Rc::new(Cell::new(usize::MAX));
    let (cells, count) = (rows.clone(), kept_early.clone());
    let value = Rc::new(());
    let held_after = Rc::downgrade(&value);
    let after = Cell::new(Some(outer.run(|| create_root(|| signal(value))).0));
    let list = outer.run(move || {
        computed(move || {
            let n = tick.get();
            // A row that goes in each round marks what runs around the list.
            create_root(|| signal(n)).0.dispose();
            if drops.get() {
                let gone = std::mem::take(&mut *cells.borrow_mut());
                let (last, others) = gone.split_last().expect("rows");
                for (row, _) in others {
                    row.dispose();
                }
                count.set(others.iter().filter(|(_, v)| v.upgrade().is_some()).count());
                last.0.dispose();
                // One that nothing ran in, after a run was let go.
                after.take().expect("the row after").dispose();
            }
            n
        })
    });
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut readers = Vec::new();
    for at in 0..4 {
        let value = Rc::new(());
        let held = Rc::downgrade(&value);
        let log = seen.clone();
        let (row, reader) = outer.run(|| {
            create_root(move || {
                signal(value);
                let own = signal(at);
                // Two runs, the inner one under an owner deeper in the row.
                let (deeper, inner) = create_root(|| computed(move || list.get() + own.get()));
                deeper.dispose_with(Owner::current());
                computed(move || {
                    let sum = tick.get() * 100 + inner.get() + own.get();
                    log.borrow_mut().push(sum);
                    sum
                })
            })
        });
        rows.borrow_mut().push((row, held));
        readers.push(reader);
    }
    // Each row's readers pull the list once, which keeps every row.
    for (at, reader) in readers.iter().enumerate() {
        batch(|| {
            tick.update(|n| *n += 1);
            let n = at as i32 + 1;
            assert_eq!(reader.get(), n * 101 + 2 * at as i32);
        });
    }
    let held = rows.borrow()[3].1.clone();
    seen.take();
    batch(|| {
        tick.set(5);
        drops.set(true);
        readers[3].get();
        assert!(held.upgrade().is_some(), "what runs still reads its row");
        assert!(held_after.upgrade().is_some(), "and what went after it");
    });
    assert_eq!(kept_early.get(), 0, "the other rows went at once");
    // 500, what `inner` was before the run that let it go (4 + 3), and 3.
    assert_eq!(seen.take(), [510]);
    assert!(held.upgrade().is_none(), "its values went with the round");
    assert!(held_after.upgrade().is_none(), "and the other's");
    assert!(runtime.take_failures().is_empty());
    outer.dispose();
    assert_eq!(runtime.slots_in_use(), before, "nothing stays");
}

/// A root that a run was in, made to go with another owner only after that.
#[test]
fn a_root_that_ran_before_it_goes_with_an_owner_is_kept_with_it() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let (outer, (tick, drops)) = create_root(|| (signal(0), signal(false)));
    let (place, own) = outer.run(|| create_root(|| signal(3)));
    let list = outer.run(move || {
        computed(move || {
            create_root(|| signal(0)).0.dispose();
            if drops.get() {
                place.dispose();
            }
            tick.get()
        })
    });
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let (view, reader) = outer.run(|| {
        create_root(move || {
            computed(move || {
                let n = tick.get() + list.get();
                log.borrow_mut().push(n + own.get());
            })
        })
    });
    batch(|| {
        tick.set(1);
        reader.get();
    });
    view.dispose_with(place);
    batch(|| {
        tick.set(2);
        drops.set(true);
        reader.get();
    });
    // The list's memo gives what it is now: it is not let go itself.
    assert_eq!(seen.take(), [3, 5, 7]);
    assert!(!view.is_live());
    assert!(runtime.take_failures().is_empty());
    outer.dispose();
}

/// What a run makes in an owner that is gone lasts to the end of the round,
/// and so does what goes after it, though no run was let go.
#[test]
fn a_row_that_goes_after_something_was_made_in_a_gone_owner_is_kept() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let before = runtime.slots_in_use();
    let (outer, tick) = create_root(|| signal(0));
    let gone = outer.run(|| create_root(|| ()).0);
    gone.dispose();
    let value = Rc::new(());
    let held = Rc::downgrade(&value);
    let row = outer.run(|| create_root(|| signal(value)).0);
    let during = Rc::new(Cell::new(false));
    let (still, at_end) = (held.clone(), during.clone());
    let reader = outer.run(|| {
        let list = computed(move || {
            if tick.get() == 1 {
                // This marks what runs; the next leaves something for later.
                create_root(|| signal(0)).0.dispose();
                gone.run(|| signal(0));
                row.dispose();
                at_end.set(still.upgrade().is_some());
            }
        });
        computed(move || {
            tick.get();
            list.get();
        })
    });
    batch(|| {
        tick.set(1);
        // Two runs, the list's inside this one.
        reader.get();
    });
    assert!(during.get(), "the run may still read it");
    assert!(held.upgrade().is_none(), "it went with the round");
    assert!(runtime.take_failures().is_empty());
    outer.dispose();
    assert_eq!(runtime.slots_in_use(), before, "nothing stays");
}

/// Rows that let an owner go in a run of their own before go at once when
/// nothing in them runs, and stay when something does, however often a list
/// lets such rows go.
#[test]
fn rows_that_ran_before_go_at_once_unless_they_run() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    r::FINISHES_RUNS.set(true);
    let before = runtime.slots_in_use();
    let (outer, tick) = create_root(|| signal(0));
    // Two computations run in it when it lets one go.
    let row = move || {
        let value = Rc::new(());
        let held = Rc::downgrade(&value);
        let (row, _) = create_root(|| {
            signal(value);
            effect(|| {
                computed(|| create_root(|| signal(0)).0.dispose());
            });
        });
        (row, held)
    };
    let idle = Rc::new(RefCell::new(vec![outer.run(row)]));
    let busy: Rc<RefCell<Option<Owner>>> = Rc::default();
    let place: Rc<Cell<Option<(Owner, Owner)>>> = Rc::default();
    let kept_idle = Rc::new(Cell::new(0));
    let (rows, reading, joins, kept) =
        (idle.clone(), busy.clone(), place.clone(), kept_idle.clone());
    let list = outer.run(move || {
        computed(move || {
            for (row, held) in rows.borrow_mut().drain(..) {
                row.dispose();
                kept.set(kept.get() + held.upgrade().is_some() as i32);
            }
            if let Some((view, place)) = joins.take() {
                // Around what runs only from now on, after a look at it.
                view.dispose_with(place);
                place.dispose();
            } else if let Some(row) = reading.take() {
                row.dispose();
            }
            tick.get()
        })
    });
    // More often than there are marks.
    for n in 1..=600 {
        let value = Rc::new(());
        let mut held = Rc::downgrade(&value);
        let (view, reader) = outer.run(|| {
            create_root(|| {
                signal(value);
                computed(move || tick.get() + list.get())
            })
        });
        idle.borrow_mut().push(outer.run(row));
        let goes = n % 3 != 0;
        if n % 3 == 1 {
            *busy.borrow_mut() = Some(view);
        } else if n % 3 == 2 {
            // The value is the place's, which goes with what runs in it.
            let value = Rc::new(());
            held = Rc::downgrade(&value);
            let made = outer.run(|| create_root(|| signal(value)).0);
            place.set(Some((view, made)));
        }
        batch(|| {
            tick.set(n);
            // Let go in its run, it gives what it was before.
            let was = if goes { 2 * n - 2 } else { 2 * n };
            assert_eq!(reader.get_untracked(), was);
            assert!(held.upgrade().is_some(), "round {n}: what runs is kept");
        });
        assert_eq!(held.upgrade().is_none(), goes, "round {n}");
        view.dispose();
        assert_eq!(kept_idle.get(), 0, "round {n}: nothing ran in the others");
    }
    assert!(runtime.take_failures().is_empty());
    outer.dispose();
    assert_eq!(runtime.slots_in_use(), before, "nothing stays");
}

#[test]
fn a_removed_list_row_never_starts_its_queued_computation() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, (data, rows)) = create_root(|| (signal(0), signal(0)));
    let cell: Rc<Cell<Option<Owner>>> = Rc::default();
    let retired = cell.clone();
    let moves = outer.run(move || {
        computed(move || {
            if rows.get() == 1 {
                retired.get().unwrap().dispose();
            }
        })
    });
    let runs = Rc::new(Cell::new(0));
    let observed = runs.clone();
    let (row, ()) = outer.run(|| {
        create_root(move || {
            moves.node().before_children();
            let entry = signal(42);
            computed(move || {
                let _ = data.get();
                observed.set(observed.get() + 1);
                entry.get()
            });
        })
    });
    cell.set(Some(row));
    assert_eq!(runs.get(), 1);
    batch(|| {
        // The row is queued first, before the structural memo. It must
        // still settle that memo before starting, without cancellation.
        data.set(1);
        rows.set(1);
    });
    assert!(!row.is_live());
    assert_eq!(runs.get(), 1, "the removed row never started again");
    assert!(runtime.take_failures().is_empty());
    outer.dispose();
}

// A handler and a user effect both run inside an update round. Pulling a
// row memo there must not settle the list in the middle of app code.
#[test]
fn a_row_removing_itself_can_finish_its_handler() {
    row_removing_itself_can_finish(false);
}

#[test]
fn a_row_removing_itself_can_finish_its_user_effect() {
    row_removing_itself_can_finish(true);
}

fn row_removing_itself_can_finish(in_effect: bool) {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, (rows, trigger)) = create_root(|| (signal(vec![0, 1, 2, 3, 4]), signal(false)));
    let cell: Rc<Cell<Option<Owner>>> = Rc::default();
    let retired = cell.clone();
    let moves = outer.run(move || {
        computed(move || {
            if rows.with(Vec::len) < 5 {
                retired.get().unwrap().dispose();
            }
        })
    });
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let (row, action) = outer.run(|| {
        create_root(move || {
            moves.node().before_children();
            let left = computed(move || rows.with(Vec::len));
            let pressed = signal(0);
            let action = Rc::new(move || {
                rows.update(|rows| {
                    rows.remove(0);
                });
                let count = left.get();
                pressed.set(1);
                log.borrow_mut().push((count, pressed.get()));
            });
            if in_effect {
                let action = action.clone();
                effect(move || {
                    if trigger.get() {
                        action();
                    }
                });
            }
            action
        })
    });
    cell.set(Some(row));
    if in_effect {
        trigger.set(true);
    } else {
        crate::reactive::handler_batch(Rust, || row.scope(|| action()));
    }
    assert_eq!(
        *seen.borrow(),
        [(4, 1)],
        "app code completed with fresh data"
    );
    assert!(
        !row.is_live(),
        "the row was disposed after app code finished"
    );
    assert!(runtime.take_failures().is_empty());
    outer.dispose();
}

#[test]
fn a_failed_list_prerequisite_is_not_retried_for_every_row_binding() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, data) = create_root(|| signal(0));
    let attempts = Rc::new(Cell::new(0));
    let tries = attempts.clone();
    let moves = outer.run(move || {
        computed(move || {
            let value = data.get();
            tries.set(tries.get() + 1);
            assert_ne!(value, 1, "list keys failed");
        })
    });
    let reads = Rc::new(Cell::new(0));
    let (row, ()) = outer.run(|| {
        create_root(|| {
            moves.node().before_children();
            for _ in 0..10 {
                let reads = reads.clone();
                computed(move || {
                    data.get();
                    reads.set(reads.get() + 1);
                });
            }
        })
    });
    assert_eq!(attempts.get(), 1);
    data.set(1);
    assert_eq!(attempts.get(), 2, "one failed attempt for this update");
    assert_eq!(runtime.take_failures().len(), 1);
    assert_eq!(reads.get(), 20, "all ten bindings ran");
    data.set(2);
    assert_eq!(attempts.get(), 3, "a new dependency value retries the list");
    assert_eq!(reads.get(), 30);
    assert!(runtime.take_failures().is_empty());
    row.dispose();
    outer.dispose();
}

#[test]
fn a_pending_row_settles_its_list_before_looking_upstream() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, (data, rows, marker)) = create_root(|| (signal(0), signal(0), signal(false)));
    let cell: Rc<Cell<Option<Owner>>> = Rc::default();
    let retired = cell.clone();
    let (moves, derived) = outer.run(move || {
        (
            computed(move || {
                if rows.get() == 1 {
                    retired.get().unwrap().dispose();
                }
            }),
            computed(move || data.get() % 2),
        )
    });
    let (row, ()) = outer.run(|| {
        create_root(|| {
            moves.node().before_children();
            computed(move || derived.get());
        })
    });
    cell.set(Some(row));
    outer.run(move || {
        computed(move || {
            if marker.get() {
                assert!(!row.is_live(), "the earlier Pending row settled its list");
            }
        });
    });
    batch(|| {
        data.set(2);
        assert_eq!(derived.get(), 0); // Equal output leaves the row Pending.
        marker.set(true);
        rows.set(1);
    });
    assert!(!row.is_live());
    assert!(runtime.take_failures().is_empty());
    outer.dispose();
}

#[test]
fn settling_a_list_does_not_run_a_replacement_in_the_retired_rows_slot() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, (data, rows, replacement_data)) = create_root(|| (signal(0), signal(0), signal(0)));
    let cell: Rc<Cell<Option<Owner>>> = Rc::default();
    let replacements = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::new(RefCell::new(Vec::new()));
    let (retired, made, seen) = (cell.clone(), replacements.clone(), log.clone());
    let moves = outer.run(move || {
        computed(move || {
            if rows.get() == 1 {
                retired.get().unwrap().dispose();
                outer.run(|| {
                    for _ in 0..4 {
                        let seen = seen.clone();
                        made.borrow_mut().push(computed(move || {
                            if replacement_data.get() == 1 {
                                seen.borrow_mut().push("replacement");
                            }
                        }));
                    }
                });
                replacement_data.set(1);
            }
        })
    });
    let (row, old) = outer.run(|| {
        create_root(|| {
            moves.node().before_children();
            computed(move || data.get())
        })
    });
    cell.set(Some(row));
    let seen = log.clone();
    outer.run(move || {
        computed(move || {
            if data.get() == 1 {
                seen.borrow_mut().push("marker");
            }
        });
    });
    batch(|| {
        data.set(1); // Queue the old row before the marker and structure.
        rows.set(1);
    });
    assert!(
        replacements
            .borrow()
            .iter()
            .any(|memo| memo.node().0.id == old.node().0.id)
    );
    assert_eq!(
        *log.borrow(),
        [
            "marker",
            "replacement",
            "replacement",
            "replacement",
            "replacement"
        ]
    );
    assert!(runtime.take_failures().is_empty());
    outer.dispose();
}

#[test]
fn settling_a_list_does_not_rerun_a_reentered_rows_old_queue_entry() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, (data, rows, marker)) = create_root(|| (signal(0), signal(0), signal(false)));
    let target: Rc<Cell<Option<Memo<i32>>>> = Rc::default();
    let pulled = target.clone();
    let moves = outer.run(move || {
        computed(move || {
            if rows.get() == 1 {
                untracked(|| pulled.get().unwrap().get());
                data.set(2);
            }
        })
    });
    let log = Rc::new(RefCell::new(Vec::new()));
    let seen = log.clone();
    let (row, memo) = outer.run(|| {
        create_root(move || {
            moves.node().before_children();
            computed(move || {
                let value = data.get();
                if value != 0 {
                    seen.borrow_mut().push(value);
                }
                value
            })
        })
    });
    target.set(Some(memo));
    let seen = log.clone();
    outer.run(move || {
        computed(move || {
            if marker.get() {
                seen.borrow_mut().push(-1);
            }
        });
    });
    batch(|| {
        data.set(1);
        marker.set(true);
        rows.set(1);
    });
    assert_eq!(
        *log.borrow(),
        [1, -1, 2],
        "only the newly queued run follows the marker"
    );
    assert!(runtime.take_failures().is_empty());
    row.dispose();
    outer.dispose();
}

#[test]
fn nested_list_row_computations_follow_their_updated_positions() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, (data, rows, index)) = create_root(|| (signal(0), signal(0), signal(0)));
    let moves = outer.run(move || computed(move || index.set(rows.get())));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let (row, (nested, ())) = outer.run(|| {
        create_root(move || {
            moves.node().before_children();
            // The inner list's rows stay clean while the outer list moves.
            let inner_moves = computed(|| ());
            create_root(move || {
                inner_moves.node().before_children();
                computed(move || log.borrow_mut().push((data.get(), index.get())));
            })
        })
    });
    nested.dispose_with(row);
    batch(|| {
        data.set(1);
        rows.set(7);
    });
    assert_eq!(*seen.borrow(), [(0, 0), (1, 7)]);
    row.dispose();
    data.set(2);
    assert_eq!(seen.borrow().len(), 2, "the nested row was released");
    assert!(runtime.take_failures().is_empty());
    outer.dispose();
}

#[test]
fn a_list_prerequisite_does_not_follow_a_reused_slot() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, (data, rows)) = create_root(|| (signal(0), signal(0)));
    let (old_owner, old) = create_root(|| computed(|| ()));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let (row, ()) = outer.run(|| {
        create_root(move || {
            old.node().before_children();
            computed(move || {
                data.get();
                log.borrow_mut().push("row");
            });
        })
    });
    old_owner.dispose();
    let log = seen.clone();
    let (replacement_owner, replacement) = create_root(move || {
        computed(move || {
            rows.get();
            log.borrow_mut().push("replacement");
        })
    });
    assert_eq!(
        old.node().0.id,
        replacement.node().0.id,
        "the slot was reused"
    );
    assert_ne!(old.node().0.generation, replacement.node().0.generation);
    seen.borrow_mut().clear();
    batch(|| {
        data.set(1);
        rows.set(1);
    });
    assert_eq!(*seen.borrow(), ["row", "replacement"]);
    row.dispose();
    replacement_owner.dispose();
    outer.dispose();
}

#[test]
fn a_live_run_reading_a_disposed_node_is_still_a_failure() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (gone_owner, gone) = create_root(|| signal(0));
    gone_owner.dispose();
    let (_, ()) = create_root(|| {
        computed(move || gone.get());
    });
    let failures = runtime.take_failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].1.contains("after its owner was disposed"),
        "{}",
        failures[0].1
    );
}

#[test]
fn a_computation_disposed_in_a_nested_read_stops_quietly() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, (a, b)) = create_root(|| (signal(0), signal(0)));
    let row_owner: Rc<Cell<Option<Owner>>> = Rc::default();
    let ran = Rc::new(Cell::new(false));
    let (dispose_row, still_ran) = (row_owner.clone(), ran.clone());
    let killer = outer.run(move || {
        computed(move || {
            let n = b.get();
            if n == 1 {
                dispose_row.get().expect("the row owner").dispose();
            }
            n
        })
    });
    let (owner, ()) = create_root(move || {
        let sibling = signal(0);
        let still_ran = still_ran.clone();
        computed(move || {
            let n = a.get();
            if n == 1 {
                // Nested live memo disposes this row's owner.
                killer.get();
                // Back in the disposed row memo: reading a sibling stops quietly.
                sibling.get();
                still_ran.set(true);
            }
            n
        });
    });
    row_owner.set(Some(owner));
    batch(|| {
        a.set(1);
        b.set(1);
    });
    assert!(!ran.get(), "the outer run stopped once its owner went");
    assert!(
        runtime.take_failures().is_empty(),
        "disposal during a nested read is no failure"
    );
    outer.dispose();
}

#[test]
#[should_panic(expected = "after its owner was disposed")]
fn reading_a_disposed_signal_panics() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, count) = create_root(|| signal(0));
    owner.dispose();
    count.get();
}

#[test]
fn context_reaches_what_is_made_below() {
    #[derive(Clone, PartialEq, Debug)]
    struct Accent(&'static str);
    run(
        || {
            provide_context(Accent("blue"));
            let (_, found) = create_root(use_context::<Accent>);
            (found, use_context::<u32>())
        },
        |(found, missing)| {
            assert_eq!(found, Some(Accent("blue")));
            assert_eq!(missing, None);
        },
    );
}

#[test]
fn a_panicking_effect_is_reported_with_its_owner() {
    let runtime = Runtime::default();
    let (owner, ()) = {
        let _entered = runtime.enter();
        create_root(|| effect(|| panic!("boom")))
    };
    let failures = runtime.take_failures();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].1, "boom");
    assert_ne!(failures[0].0, owner, "the effect's own node ran it");
}

#[test]
fn batches_and_untracked_reads() {
    let runs = Rc::new(RefCell::new(0));
    let r = runs.clone();
    run(
        move || {
            let a = signal(0);
            let b = signal(0);
            effect(move || {
                a.get();
                untracked(|| b.get());
                *r.borrow_mut() += 1;
            });
            (a, b)
        },
        |(a, b)| {
            batch(|| {
                a.set(1);
                a.set(2);
            });
            b.set(5);
            assert_eq!(*runs.borrow(), 2);
        },
    );
}

#[test]
fn what_is_made_under_an_owner_disposed_while_it_runs_goes_at_once() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let before = runtime.slots_in_use();
    let (owner, ()) = create_root(|| {
        let _ = signal(0);
    });
    let cleaned = Rc::new(RefCell::new(false));
    let runs = Rc::new(RefCell::new(0));
    let (c, r) = (cleaned.clone(), runs.clone());
    let (made, root) = owner.scope(move || {
        // A listener closing the view it belongs to, then going on.
        owner.dispose();
        let made = signal(1);
        effect(move || *r.borrow_mut() += 1);
        cleanup(move || *c.borrow_mut() = true);
        let (root, inner) = create_root(|| signal(2));
        (made, (root, inner))
    });
    assert_eq!(made.try_get(), None, "disposed at once");
    assert_eq!(root.1.try_get(), None, "a root made there too");
    assert!(!root.0.is_live());
    assert_eq!(*runs.borrow(), 0, "the effect never runs");
    assert!(*cleaned.borrow(), "a cleanup runs at once");
    assert_eq!(runtime.slots_in_use(), before, "nothing stays");
}

#[test]
fn an_owner_disposed_in_a_nested_run_is_not_current_again() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let before = runtime.slots_in_use();
    let (outer, ()) = create_root(|| ());
    let (inner, ()) = outer.run(|| create_root(|| ()));
    let made = outer.scope(|| {
        inner.scope(|| outer.dispose());
        // Back under `outer`, gone meanwhile.
        signal(1)
    });
    assert_eq!(made.try_get(), None);
    inner.dispose();
    assert_eq!(runtime.slots_in_use(), before);
}

#[test]
fn a_listener_of_a_disposed_owner_does_not_run() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let runs = Rc::new(RefCell::new(0));
    let r = runs.clone();
    let (owner, listener) = create_root(move || {
        crate::element::Listener::<()>::from(move |_: &()| *r.borrow_mut() += 1)
    });
    listener.call(&());
    assert_eq!(*runs.borrow(), 1);
    owner.dispose();
    listener.call(&());
    assert_eq!(*runs.borrow(), 1, "its view is gone");
}

#[test]
fn a_stored_value_reads_without_subscribing() {
    let runs = Rc::new(RefCell::new(0));
    let r = runs.clone();
    run(
        move || {
            let cache = stored(1);
            effect(move || {
                let _ = cache.get();
                *r.borrow_mut() += 1;
            });
            cache
        },
        |cache| {
            assert_eq!(cache.get(), 1);
            cache.replace(2);
            assert_eq!(cache.get(), 2);
            assert_eq!(*runs.borrow(), 1, "nothing subscribed to it");
        },
    );
}

/// A computation reads a memo that is to run again, and the memo's run
/// lets the owner both are in go (as a list's rows memo lets a cell's
/// content go), then nodes are made elsewhere and take the freed slots:
/// the read gives the memo's last value, never a new node's, and neither
/// run writes its result into a node made in its slot.
#[test]
fn a_memo_disposed_while_a_read_brings_it_up_to_date_gives_its_last_value() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, (a, b)) = create_root(|| (signal(0), signal(0)));
    let cell: Rc<std::cell::Cell<Option<Owner>>> = Rc::default();
    let made: Rc<RefCell<Vec<Signal<i32>>>> = Rc::default();
    let read = Rc::new(RefCell::new(Vec::new()));
    let (c, m, r) = (cell.clone(), made.clone(), read.clone());
    let (owner, ()) = create_root(move || {
        let memo: Rc<std::cell::Cell<Option<Memo<i32>>>> = Rc::default();
        let slot = memo.clone();
        // Runs first when `a` and `b` change together, and reads the memo
        // before it ran.
        let _reader = computed(move || {
            a.get();
            if let Some(memo) = slot.get() {
                r.borrow_mut().push(memo.get());
            }
        });
        memo.set(Some(computed(move || {
            let n = b.get();
            if n == 1 {
                c.get().expect("the cell").dispose();
                m.borrow_mut()
                    .extend(outer.run(|| (0..8).map(|_| signal(-1)).collect::<Vec<_>>()));
            }
            n * 10
        })));
    });
    cell.set(Some(owner));
    batch(|| {
        a.set(1);
        b.set(1);
    });
    assert_eq!(*read.borrow(), [0]);
    let values: Vec<i32> = made.borrow().iter().map(|s| s.get()).collect();
    assert_eq!(values, [-1; 8]);
    outer.dispose();
}

/// As above, with computations taking the freed slots: once the read
/// returns, what the reader reads goes to no one, never to a computation
/// made in its slot, which would then run again for a source it never
/// read.
#[test]
fn a_reader_let_go_by_the_memo_it_reads_tracks_into_no_new_computation() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, (a, b, x)) = create_root(|| (signal(0), signal(0), signal(0)));
    let cell: Rc<std::cell::Cell<Option<Owner>>> = Rc::default();
    let runs: Rc<RefCell<Vec<u32>>> = Rc::default();
    let made: Rc<RefCell<Vec<Memo<()>>>> = Rc::default();
    let (c, r, m) = (cell.clone(), runs.clone(), made.clone());
    let (owner, ()) = create_root(move || {
        let memo: Rc<std::cell::Cell<Option<Memo<i32>>>> = Rc::default();
        let slot = memo.clone();
        // Runs first when `a` and `b` change together, reads the memo
        // before it ran, then `x`.
        let _reader = computed(move || {
            a.get();
            if let Some(memo) = slot.get() {
                memo.get();
                x.get();
            }
        });
        memo.set(Some(computed(move || {
            let n = b.get();
            if n == 1 {
                c.get().expect("the cell").dispose();
                let (r, m) = (r.clone(), m.clone());
                outer.run(move || {
                    for i in 0..8 {
                        r.borrow_mut().push(0);
                        let r = r.clone();
                        m.borrow_mut()
                            .push(computed(move || r.borrow_mut()[i] += 1));
                    }
                });
            }
            n * 10
        })));
    });
    cell.set(Some(owner));
    batch(|| {
        a.set(1);
        b.set(1);
    });
    assert_eq!(*runs.borrow(), [1; 8]);
    x.set(1);
    for memo in made.borrow().iter() {
        memo.get();
    }
    assert_eq!(*runs.borrow(), [1; 8]);
    outer.dispose();
}

/// A computation's cleanup lets the computation go, and nodes made after
/// take its slot: cleaning it stops there, and runs no cleanup of theirs.
#[test]
fn a_computation_let_go_by_its_cleanup_leaves_the_nodes_in_its_slot_alone() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, a) = create_root(|| signal(0));
    let cell: Rc<std::cell::Cell<Option<Owner>>> = Rc::default();
    let cleaned: Rc<RefCell<Vec<u32>>> = Rc::default();
    let (c, k) = (cell.clone(), cleaned.clone());
    let (owner, ()) = create_root(move || {
        let _cleaning = computed(move || {
            a.get();
            let (c, k) = (c.clone(), k.clone());
            cleanup(move || {
                c.get().expect("the cell").dispose();
                outer.run(move || {
                    for i in 0..8 {
                        k.borrow_mut().push(0);
                        let k = k.clone();
                        computed(move || {
                            let k = k.clone();
                            cleanup(move || k.borrow_mut()[i] += 1);
                        });
                    }
                });
            });
        });
    });
    cell.set(Some(owner));
    a.set(1);
    assert_eq!(*cleaned.borrow(), [0; 8]);
    outer.dispose();
    assert_eq!(*cleaned.borrow(), [1; 8]);
}

/// Large list memo update benchmark: 10k row memos updated 100 times.
/// `cargo test --release -p nsh-core --lib bench_list_memo_updates -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_list_memo_updates() {
    use std::{hint::black_box, time::Instant};

    const ROWS: usize = 10_000;
    const UPDATES: usize = 100;

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, (trigger, memos)) = create_root(|| {
        let trigger = signal(0usize);
        let memos: Vec<Memo<usize>> = (0..ROWS)
            .map(|row| computed(move || black_box(trigger.get().wrapping_add(row))))
            .collect();
        (trigger, memos)
    });

    for i in 1..=5 {
        trigger.set(black_box(i));
    }

    let start = Instant::now();
    for i in 6..6 + UPDATES {
        trigger.set(black_box(i));
    }
    let elapsed = start.elapsed();

    assert_eq!(memos[ROWS - 1].get(), (5 + UPDATES) + (ROWS - 1));
    assert!(runtime.take_failures().is_empty());
    eprintln!(
        "bench_list_memo_updates: {ROWS} rows x {UPDATES} updates = {:.3} ms ({:.1} ns/call)",
        elapsed.as_secs_f64() * 1000.0,
        elapsed.as_nanos() as f64 / (ROWS * UPDATES) as f64,
    );
    owner.dispose();
}

#[test]
fn nested_batches_flush_only_at_outermost_exit() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    run(
        move || {
            let a = signal(0);
            let b = signal(0);
            effect(move || log.borrow_mut().push((a.get(), b.get())));
            (a, b)
        },
        |(a, b)| {
            assert_eq!(*seen.borrow(), [(0, 0)]);
            batch(|| {
                a.set(1);
                batch(|| {
                    b.set(2);
                });
                // Inner batch joined the outer round and must not flush yet.
                assert_eq!(*seen.borrow(), [(0, 0)]);
                a.set(3);
            });
            assert_eq!(*seen.borrow(), [(0, 0), (3, 2)]);
        },
    );
}

#[test]
fn batch_panic_flushes_and_leaves_graph_clean() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    run(
        move || {
            let a = signal(0);
            let b = signal(0);
            effect(move || log.borrow_mut().push((a.get(), b.get())));
            (a, b)
        },
        |(a, b)| {
            // Panic escaping an outer batch flushes writes and closes the round.
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                batch(|| {
                    a.set(1);
                    panic!("outer batch boom");
                });
            }));
            assert!(panicked.is_err());
            assert_eq!(*seen.borrow(), [(0, 0), (1, 0)]);
            assert!(!graph().in_round());

            // Panic in an inner batch caught inside an outer batch does not flush early.
            batch(|| {
                a.set(2);
                let inner = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    batch(|| {
                        b.set(5);
                        panic!("inner batch boom");
                    });
                }));
                assert!(inner.is_err());
                assert_eq!(*seen.borrow(), [(0, 0), (1, 0)]);
                b.set(6);
            });
            assert_eq!(*seen.borrow(), [(0, 0), (1, 0), (2, 6)]);

            // Graph remains usable outside batches afterwards.
            a.set(9);
            assert_eq!(*seen.borrow(), [(0, 0), (1, 0), (2, 6), (9, 6)]);
        },
    );
}

#[test]
fn untracked_panic_restores_listener() {
    let runs = Rc::new(RefCell::new(0));
    let r = runs.clone();
    run(
        move || {
            let a = signal(0);
            let b = signal(0);
            let c = signal(0);
            effect(move || {
                a.get();
                let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    untracked(|| {
                        untracked(|| {
                            b.get();
                        });
                        panic!("untracked boom");
                    });
                }));
                assert!(caught.is_err());
                // Listener must be restored so `c` is still tracked.
                c.get();
                *r.borrow_mut() += 1;
            });
            (a, b, c)
        },
        |(a, b, c)| {
            assert_eq!(*runs.borrow(), 1);
            b.set(1);
            assert_eq!(*runs.borrow(), 1, "`b` was read untracked");
            c.set(1);
            assert_eq!(*runs.borrow(), 2, "`c` subscribed after panic unwind");
            a.set(1);
            assert_eq!(*runs.borrow(), 3);
        },
    );
}

#[test]
fn with_untracked_updates_stale_and_pending_memos_without_subscribing() {
    let effect_runs = Rc::new(RefCell::new(0));
    let r = effect_runs.clone();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    run(
        move || {
            let trigger = signal(0);
            let base = signal(1);
            let doubled = computed(move || base.get() * 2);
            let quadrupled = computed(move || doubled.get() * 2);
            let bound_prop = crate::element::Prop::bind(move || base.get() + 10);
            let read_only = base.read_only();
            effect(move || {
                trigger.get();
                let d = doubled.with_untracked(|v| *v);
                let q = quadrupled.get_untracked();
                let p = bound_prop.with_untracked(|v| *v);
                let ro = read_only.with_untracked(|v| *v);
                s.borrow_mut().push((d, q, p, ro));
                *r.borrow_mut() += 1;
            });
            (trigger, base, doubled, quadrupled, bound_prop, read_only)
        },
        |(trigger, base, doubled, quadrupled, bound_prop, read_only)| {
            assert_eq!(*effect_runs.borrow(), 1);
            assert_eq!(*seen.borrow(), [(2, 4, 11, 1)]);

            // Inside a batch, memos are stale/pending until read or flushed.
            batch(|| {
                base.set(5);
                assert_eq!(doubled.with_untracked(|v| *v), 10);
                assert_eq!(quadrupled.get_untracked(), 20);
                assert_eq!(bound_prop.get_untracked(), 15);
                assert_eq!(read_only.get_untracked(), 5);
            });
            // Effect did not subscribe to `base`, `doubled`, `quadrupled`, `bound_prop`, or `read_only`.
            assert_eq!(*effect_runs.borrow(), 1);

            trigger.set(1);
            assert_eq!(*effect_runs.borrow(), 2);
            assert_eq!(*seen.borrow(), [(2, 4, 11, 1), (10, 20, 15, 5)]);
        },
    );
}

#[test]
fn owner_run_nested_and_panic_restores_owner_and_listener() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, ()) = create_root(|| ());
    let (other, ()) = create_root(|| ());

    // Top-level panic inside `Owner::run` (opens and closes its own round).
    let top_caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        other.run(|| {
            assert_eq!(Owner::current(), other);
            panic!("top-level owner run boom");
        });
    }));
    assert!(top_caught.is_err());
    assert_eq!(Owner::current(), Owner::detached());
    assert!(!graph().in_round());

    // Nested panic inside an effect restores both owner and listener.
    let runs = Rc::new(RefCell::new(0));
    let r = runs.clone();
    let watched = outer.run(|| {
        let watched = signal(0);
        let r = r.clone();
        effect(move || {
            let before = Owner::current();
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                other.run(|| {
                    assert_eq!(Owner::current(), other);
                    outer.run(|| {
                        assert_eq!(Owner::current(), outer);
                    });
                    assert_eq!(Owner::current(), other);
                    panic!("owner run boom");
                });
            }));
            assert!(caught.is_err());
            assert_eq!(Owner::current(), before);
            // Listener was restored so `watched` still tracks into this effect.
            watched.get();
            *r.borrow_mut() += 1;
        });
        watched
    });
    assert!(!graph().in_round());
    assert_eq!(*runs.borrow(), 1);
    watched.set(1);
    assert_eq!(*runs.borrow(), 2);
    other.dispose();
    outer.dispose();
}

#[test]
fn create_root_panic_disposes_partial_root_and_restores_state() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (outer, ()) = create_root(|| ());

    // Top-level panic inside `create_root` (opens and closes its own round).
    let top_cleaned = Rc::new(Cell::new(false));
    let tc = top_cleaned.clone();
    let before_top_slots = graph().slots().0;
    let top_caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _ = create_root(move || {
            let _s = signal(1);
            cleanup(move || tc.set(true));
            panic!("top-level create_root boom");
        });
    }));
    assert!(top_caught.is_err());
    assert!(top_cleaned.get(), "top-level failed root cleanup ran");
    assert_eq!(graph().slots().0, before_top_slots, "no slots leaked");
    assert_eq!(Owner::current(), Owner::detached());
    assert!(!graph().in_round());

    // Panic inside an effect restores owner and listener and disposes the partial root.
    let cleaned = Rc::new(Cell::new(false));
    let leaked_signal: Rc<Cell<Option<Signal<i32>>>> = Rc::default();
    let runs = Rc::new(RefCell::new(0));
    let (c, ls, r) = (cleaned.clone(), leaked_signal.clone(), runs.clone());
    let watched = outer.run(move || {
        let watched = signal(0);
        let (c, ls, r) = (c.clone(), ls.clone(), r.clone());
        effect(move || {
            let before_owner = Owner::current();
            let before_slots = graph().slots().0;
            let c2 = c.clone();
            let ls2 = ls.clone();
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let _ = create_root(move || {
                    let s = signal(7);
                    ls2.set(Some(s));
                    cleanup(move || c2.set(true));
                    panic!("create_root boom");
                });
            }));
            assert!(caught.is_err());
            assert_eq!(Owner::current(), before_owner);
            assert_eq!(graph().slots().0, before_slots, "failed root left no slots");
            // Listener was restored.
            watched.get();
            *r.borrow_mut() += 1;
        });
        watched
    });
    assert!(!graph().in_round());
    assert!(cleaned.get(), "cleanup of failed root ran");
    assert_eq!(
        leaked_signal.get().expect("signal made").try_get(),
        None,
        "signal in failed root was disposed"
    );
    assert_eq!(*runs.borrow(), 1);
    watched.set(1);
    assert_eq!(*runs.borrow(), 2);
    outer.dispose();
}

#[test]
fn disposed_run_unwinds_cleanly_through_all_guards() {
    #[derive(Clone, Copy)]
    enum Kind {
        Batch,
        Untracked,
        OwnerRun,
        CreateRoot,
    }

    for kind in [
        Kind::Batch,
        Kind::Untracked,
        Kind::OwnerRun,
        Kind::CreateRoot,
    ] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (outer, (trigger, other_owner)) = create_root(|| {
            let trigger = signal(0);
            let (other, ()) = create_root(|| ());
            (trigger, other)
        });
        let owner_cell: Rc<Cell<Option<Owner>>> = Rc::default();
        let root_cleaned = Rc::new(Cell::new(false));
        let still_ran = Rc::new(Cell::new(false));
        let (oc, rc, sr) = (owner_cell.clone(), root_cleaned.clone(), still_ran.clone());
        let (owner, ()) = create_root(move || {
            let sibling = signal(1);
            let (oc, rc, sr) = (oc.clone(), rc.clone(), sr.clone());
            computed(move || {
                let n = trigger.get();
                if n == 1 {
                    let dispose_and_read = || {
                        oc.get().expect("owner").dispose();
                        sibling.get();
                        sr.set(true);
                    };
                    match kind {
                        Kind::Batch => batch(dispose_and_read),
                        Kind::Untracked => untracked(dispose_and_read),
                        Kind::OwnerRun => other_owner.run(dispose_and_read),
                        Kind::CreateRoot => {
                            let rc = rc.clone();
                            let _ = create_root(move || {
                                cleanup(move || rc.set(true));
                                dispose_and_read();
                            });
                        }
                    }
                    sr.set(true);
                }
                n
            });
        });
        owner_cell.set(Some(owner));
        trigger.set(1);
        assert!(!still_ran.get(), "run stopped quietly");
        assert!(
            runtime.take_failures().is_empty(),
            "DisposedRun through guard must not record a failure"
        );
        assert!(!graph().in_round(), "round closed cleanly");
        assert_eq!(graph().listener(), NONE, "listener restored cleanly");
        if matches!(kind, Kind::CreateRoot) {
            assert!(root_cleaned.get(), "partial root disposed on DisposedRun");
        }
        other_owner.dispose();
        outer.dispose();
    }
}

#[test]
fn dropping_replaced_signal_value_that_disposes_owner_skips_notification() {
    struct DisposeOnDrop(Option<Owner>);
    impl Drop for DisposeOnDrop {
        fn drop(&mut self) {
            if let Some(owner) = self.0.take() {
                owner.dispose();
            }
        }
    }

    for held_during_write in [false, true] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let runs = Rc::new(Cell::new(0));
        let r = runs.clone();
        let (owner, sig) = create_root(move || {
            let sig = signal_with(DisposeOnDrop(None), SignalEquals::Never);
            let r = r.clone();
            effect(move || {
                sig.with(|_| ());
                r.set(r.get() + 1);
            });
            sig
        });
        assert_eq!(runs.get(), 1);
        sig.set(DisposeOnDrop(Some(owner)));
        assert_eq!(runs.get(), 2);

        if held_during_write {
            // Forces the boxed-replacement path: `with` keeps the old Rc alive
            // until it returns, so the write notifies first and dropping the
            // reader's handle disposes the owner afterwards.
            sig.with(|_| {
                sig.set(DisposeOnDrop(None));
            });
            assert!(!owner.is_live(), "reader dropping old value disposed owner");
            assert_eq!(runs.get(), 3);
            assert!(!sig.try_set(DisposeOnDrop(None)));
        } else {
            // In-place Rc::get_mut replacement drops the old value before
            // notifying, so the disposed signal must not notify again.
            sig.set(DisposeOnDrop(None));
            assert!(!owner.is_live(), "old value's Drop disposed the owner");
            assert_eq!(runs.get(), 2, "disposed signal must not notify again");
        }
    }
}

/// A handler's batch runs its effects once at its end; `flush` (what a
/// component API read does) runs what it queued so far, and the batch goes
/// on for the writes after it. Outside a handler's batch, or in an effect,
/// `flush` does nothing.
#[test]
fn a_flush_in_a_handler_batch_runs_its_effects_so_far() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    run(
        move || {
            let n = signal(0);
            effect(move || log.borrow_mut().push(n.get()));
            n
        },
        |n| {
            crate::reactive::handler_batch(Rust, || {
                n.set(1);
                n.set(2);
                assert_eq!(*seen.borrow(), [0]);
                crate::reactive::flush(Rust);
                assert_eq!(*seen.borrow(), [0, 2]);
                // Nothing queued: nothing runs.
                crate::reactive::flush(Rust);
                n.set(3);
                assert_eq!(*seen.borrow(), [0, 2]);
            });
            assert_eq!(*seen.borrow(), [0, 2, 3]);
            // A plain batch is not brought forward.
            batch(|| {
                n.set(4);
                crate::reactive::flush(Rust);
                assert_eq!(*seen.borrow(), [0, 2, 3]);
            });
            assert_eq!(*seen.borrow(), [0, 2, 3, 4]);
        },
    );
}

#[test]
fn owner_parent_after_compact_returns_none_without_panicking() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (placeholder, ()) = create_root(|| ());
    let (parent, ()) = create_root(|| ());
    placeholder.dispose();
    let (child, ()) = parent.run(|| create_root(|| ()));
    let parent_id = parent.0.expect("parent handle").id;
    let child_id = child.0.expect("child handle").id;
    assert!(child_id < parent_id, "child reused lower slot");

    parent.dispose();
    graph().compact();
    assert!(
        graph().slots().1 <= parent_id as usize,
        "parent slot was popped by compact()"
    );

    assert!(
        child.parent().is_none(),
        "compacted parent returns None without panicking"
    );
    assert!(boundary_of(child).is_none());

    // Growing the arena back past `parent_id` must not resurrect a stale parent link.
    let (recreated, ()) = create_root(|| ());
    assert_eq!(recreated.0.expect("recreated handle").id, parent_id);
    assert!(
        child.parent().is_none(),
        "reused parent slot with a newer generation still returns None"
    );

    recreated.dispose();
    child.dispose();
}

/// A shared element's resize mode is passed as a value, as other options
/// are (`View::shared_resize(SharedResize::Scale)`).
#[test]
fn a_shared_resize_value_is_static() {
    let r: Reactive<crate::SharedResize> = crate::SharedResize::Scale.into_reactive();
    assert!(matches!(r, Reactive::Static(crate::SharedResize::Scale)));
    let _ = crate::element::view().shared_resize(crate::SharedResize::Clip);
}

/// Debug builds report a signal written inside an effect or a component
/// body, whichever way the Rust code writes it: `set` as much as `update`.
#[cfg(debug_assertions)]
mod write_warnings {
    use std::sync::Once;

    use super::*;

    thread_local! {
        static WARNINGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    struct Capture;

    impl log::Log for Capture {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.target() == "nsh_core::reactive" && metadata.level() == log::Level::Warn
        }

        fn log(&self, record: &log::Record<'_>) {
            if self.enabled(record.metadata()) {
                WARNINGS.with_borrow_mut(|lines| lines.push(record.args().to_string()));
            }
        }

        fn flush(&self) {}
    }

    static CAPTURE: Capture = Capture;

    fn capture() {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| {
            if log::set_logger(&CAPTURE).is_ok() {
                log::set_max_level(log::LevelFilter::Warn);
            }
        });
        WARNINGS.with_borrow_mut(Vec::clear);
    }

    fn take() -> Vec<String> {
        WARNINGS.with_borrow_mut(std::mem::take)
    }

    #[test]
    fn sets_in_effects_are_reported_like_updates() {
        capture();
        run(
            || {
                let source = signal(0);
                let by_set = signal(0);
                let by_try_set = signal(0);
                let by_update = signal(0);
                let made = line!() + 1;
                effect(move || {
                    let value = source.get();
                    by_set.set(value);
                    by_try_set.try_set(value);
                    by_update.update(|n| *n = value);
                });
                (source, by_set, by_try_set, by_update, made)
            },
            |(source, _, _, _, made)| {
                let warnings = take();
                assert_eq!(warnings.len(), 3, "{warnings:?}");
                assert!(
                    warnings.iter().all(|w| w.contains("written in an effect")),
                    "{warnings:?}"
                );
                // Each names the line that wrote and where the effect was made.
                let file = file!();
                for (warning, line) in warnings.iter().zip([made + 2, made + 3, made + 4]) {
                    assert!(
                        warning.contains(&format!(" at {file}:{line}:")),
                        "{warning}"
                    );
                    assert!(
                        warning.contains(&format!("(effect made at {file}:{made}:")),
                        "{warning}"
                    );
                }
                // Once per signal and generation, as `update` already was.
                source.set(1);
                assert!(take().is_empty());
            },
        );
    }

    #[test]
    fn sets_in_component_bodies_are_reported_like_updates() {
        capture();
        run(
            || {
                let outer = signal(0);
                let other = signal(0);
                let owner = create_root(|| {
                    r::component_body(Rust, || {
                        outer.set(1);
                        other.update(|n| *n += 1);
                        // The body's own signal is not reported.
                        let own = signal(0);
                        own.set(1);
                    });
                })
                .0;
                (outer, other, owner)
            },
            |(_, _, owner)| {
                let warnings = take();
                assert_eq!(warnings.len(), 2, "{warnings:?}");
                assert!(
                    warnings
                        .iter()
                        .all(|w| w.contains("written in a component body")),
                    "{warnings:?}"
                );
                owner.dispose();
            },
        );
    }

    #[test]
    fn untracked_sets_are_not_reported() {
        capture();
        run(
            || {
                let target = signal(0);
                effect(move || untracked(|| target.set(1)));
                target
            },
            |target| {
                target.set(2);
                assert!(take().is_empty());
            },
        );
    }
}

/// A cleanup reads what its owner made: before the owner runs again, when
/// it is disposed, and when an owner around it is.
#[test]
fn a_cleanup_reads_and_writes_what_its_owner_made() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let log = Rc::new(RefCell::new(Vec::new()));
    let again = signal(0);
    // Outlives the owner and reads its signal: a cleanup's write does not
    // wake it, as the signal goes right after.
    let shown: Rc<Cell<Option<Signal<i32>>>> = Rc::default();
    let (outer, handles) = create_root(|| {
        let (seen, shown) = (log.clone(), shown.clone());
        let handles = Rc::new(RefCell::new(Vec::new()));
        let made = handles.clone();
        effect(move || {
            let run = again.get();
            let count = signal(run);
            let twice = computed(move || count.get() * 2);
            let kept = stored(vec![run]);
            // What the owner made goes before its own cleanups, the last
            // made first.
            for child in ["first", "last"] {
                let seen = seen.clone();
                effect(move || {
                    let (seen, read) = (seen.clone(), count.get());
                    cleanup(move || seen.borrow_mut().push(format!("{child} {read}")));
                });
            }
            made.borrow_mut().push((count, twice, kept));
            shown.set(Some(count));
            let seen = seen.clone();
            cleanup(move || {
                let read = (count.get(), twice.get(), kept.with(|k| k.clone()));
                seen.borrow_mut().push(format!("own {read:?}"));
                count.set(-1);
                kept.with(|k| k.push(7));
                let read = (count.get_untracked(), kept.with(|k| k.len()));
                seen.borrow_mut().push(format!("written {read:?}"));
            });
        });
        handles
    });
    let taken = || std::mem::take(&mut *log.borrow_mut());
    again.set(5);
    assert_eq!(
        taken(),
        ["last 0", "first 0", "own (0, 0, [0])", "written (-1, 2)"]
    );
    let watched = Rc::new(RefCell::new(Vec::new()));
    let (watcher, ()) = create_root(|| {
        let (count, watched) = (shown.get().unwrap(), watched.clone());
        effect(move || watched.borrow_mut().push(count.get()));
    });
    outer.dispose();
    assert_eq!(
        taken(),
        ["last 5", "first 5", "own (5, 10, [5])", "written (-1, 2)"]
    );
    assert_eq!(*watched.borrow(), [5]);
    // Once the cleanups ran they are gone, their slots with them.
    for (count, twice, kept) in handles.borrow().iter() {
        assert_eq!((count.try_get(), twice.try_get()), (None, None));
        assert_eq!(kept.try_with(|_| ()), None);
    }
    watcher.dispose();
    let (used, _) = graph().slots();
    assert_eq!(used, 1, "only `again` is left");
}

#[test]
fn a_cleanup_that_disposes_its_owner_leaves_no_value_behind() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let again = signal(0);
    let root: Rc<Cell<Option<Owner>>> = Rc::default();
    let read = Rc::new(Cell::new(None));
    let (outer, ()) = create_root(|| {
        let (root, read) = (root.clone(), read.clone());
        effect(move || {
            let count = signal(again.get());
            let twice = computed(move || count.get() + 1);
            let (root, read) = (root.clone(), read.clone());
            cleanup(move || {
                if let Some(root) = root.take() {
                    root.dispose();
                    read.set(twice.try_get());
                }
            });
        });
    });
    root.set(Some(outer));
    again.set(5);
    assert_eq!(read.get(), Some(1));
    let (used, _) = graph().slots();
    assert_eq!(used, 1, "only `again` is left");
}

/// In a round, as every event handler is, what a write wakes runs once the
/// owner's values are gone: a cleanup's write to one wakes nothing outside,
/// which would read it then and panic.
#[test]
fn a_cleanup_writing_its_owners_signal_wakes_no_reader_outside() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let made: Rc<Cell<Option<Signal<i32>>>> = Rc::default();
    let set = made.clone();
    let (owner, ()) = create_root(|| {
        let count = signal(1);
        set.set(Some(count));
        cleanup(move || assert!(count.try_set(-1)));
    });
    let seen = Rc::new(RefCell::new(Vec::new()));
    let (count, log) = (made.get().unwrap(), seen.clone());
    let (reader, ()) = create_root(|| effect(move || log.borrow_mut().push(count.get())));
    batch(|| owner.dispose());
    assert_eq!(*seen.borrow(), [1]);
    assert!(graph().data.failures.is_empty(), "the reader panicked");
    reader.dispose();
}

/// A memo that never had a value reads as gone in a cleanup, not as a
/// panic that ends the cleanup.
#[test]
fn a_cleanup_finds_a_failed_memo_gone() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let read = Rc::new(Cell::new(None));
    let set = read.clone();
    let (owner, ()) = create_root(|| {
        let failed: Memo<i32> = computed(|| panic!("no value"));
        cleanup(move || set.set(Some(failed.try_get())));
    });
    owner.dispose();
    assert_eq!(read.get(), Some(None));
}

/// What a cleanup finds of the values of an owner around it: a signal it
/// writes, a memo and a stored value.
#[derive(Clone, Copy)]
struct Around(Signal<i32>, Memo<i32>, Stored<i32>);

/// What the cleanups read of the three, in the order they ran.
type Reads = Rc<RefCell<Vec<(i32, i32, i32)>>>;

impl Around {
    fn new() -> Self {
        let count = signal(1);
        Self(count, computed(move || count.get() * 2), stored(3))
    }

    /// Adds a cleanup to the current owner that logs what it reads of the
    /// values in `around` when it runs.
    fn log_in_cleanup(around: &Rc<Cell<Option<Self>>>, log: &Reads) {
        let (around, log) = (around.clone(), log.clone());
        cleanup(move || {
            let Self(count, twice, kept) = around.get().unwrap();
            count.update(|c| *c += 10);
            let read = (
                count.get_untracked(),
                twice.get_untracked() % 10,
                kept.get(),
            );
            log.borrow_mut().push(read);
        });
    }
}

/// The cleanups of what an owner made still find the owner's values, made
/// before or after it, whether or not the owner has a cleanup itself.
#[test]
fn a_cleanup_inside_an_owner_finds_its_values() {
    type Child = fn(Rc<Cell<Option<Around>>>, Reads);
    let children: [(&str, Child); 4] = [
        ("an effect", |around, log| {
            effect(move || Around::log_in_cleanup(&around, &log));
        }),
        ("an effect in an effect", |around, log| {
            effect(move || {
                let (around, log) = (around.clone(), log.clone());
                effect(move || Around::log_in_cleanup(&around, &log));
            });
        }),
        ("a root a cleanup disposes", |around, log| {
            effect(move || {
                let (root, ()) = create_root(|| Around::log_in_cleanup(&around, &log));
                cleanup(move || root.dispose());
            });
        }),
        ("a root that goes with an effect", |around, log| {
            effect(move || {
                let at = Owner::current();
                let (root, ()) = create_root(|| ());
                root.dispose_with(at);
                // Added once the root goes with the effect.
                root.scope(|| Around::log_in_cleanup(&around, &log));
            });
        }),
    ];
    for (name, child) in children {
        for (values_first, own_cleanup) in
            [(true, false), (true, true), (false, true), (false, false)]
        {
            let runtime = Runtime::default();
            let _entered = runtime.enter();
            let log = Rc::new(RefCell::new(Vec::new()));
            let around: Rc<Cell<Option<Around>>> = Rc::default();
            let (outer, ()) = create_root(|| {
                if values_first {
                    around.set(Some(Around::new()));
                }
                child(around.clone(), log.clone());
                if own_cleanup {
                    cleanup(|| ());
                }
                if !values_first {
                    around.set(Some(Around::new()));
                }
            });
            outer.dispose();
            let case = format!("{name}, values first: {values_first}, own cleanup: {own_cleanup}");
            assert_eq!(*log.borrow(), [(11, 2, 3)], "{case}");
            assert!(graph().data.failures.is_empty(), "{case}");
            assert_eq!(graph().slots().0, 0, "{case}: nothing is left");
        }
    }
}

/// What goes with an owner goes before what the owner made: a cleanup in
/// there still finds the values of the one that went, and they are freed once
/// the outermost owner is clean.
#[test]
fn a_cleanup_finds_the_values_of_a_root_that_went_before() {
    for depth in 1..4 {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let log = Rc::new(RefCell::new(Vec::new()));
        let around: Rc<Cell<Option<Around>>> = Rc::default();
        let freed = Rc::new(());
        let shown = signal(true);
        let (outer, ()) = create_root(|| {
            let (around, log, freed) = (around.clone(), log.clone(), freed.clone());
            effect(move || {
                if !shown.get() {
                    return;
                }
                // Roots in roots, the values in the innermost.
                let mut at = Owner::current();
                for _ in 0..depth {
                    let (root, ()) = create_root(|| ());
                    root.dispose_with(at);
                    at = root;
                }
                at.scope(|| {
                    around.set(Some(Around::new()));
                    stored(freed.clone());
                });
                let (around, log) = (around.clone(), log.clone());
                effect(move || {
                    let (root, ()) = create_root(|| Around::log_in_cleanup(&around, &log));
                    root.dispose_with(Owner::current());
                });
            });
        });
        let used = graph().slots().0;
        shown.set(false);
        assert_eq!(log.take(), [(11, 2, 3)], "{depth} deep");
        assert_eq!(Rc::strong_count(&freed), 2, "{depth} deep: freed");
        shown.set(true);
        assert_eq!(graph().slots().0, used, "{depth} deep");
        outer.dispose();
        assert_eq!(log.take(), [(11, 2, 3)], "{depth} deep");
        assert!(graph().data.failures.is_empty(), "{depth} deep");
        assert_eq!(Rc::strong_count(&freed), 1, "{depth} deep: freed");
    }
}

/// What a cleanup makes run again, by a write or a read, does not go with
/// the owner being cleaned: its old values are freed before it makes new
/// ones, as in any other run.
#[test]
fn a_run_a_cleanup_starts_frees_its_old_values_first() {
    struct Lives(Rc<RefCell<Vec<&'static str>>>);
    impl Lives {
        fn new(log: &Rc<RefCell<Vec<&'static str>>>) -> Self {
            log.borrow_mut().push("made");
            Self(log.clone())
        }
    }
    impl Drop for Lives {
        fn drop(&mut self) {
            self.0.borrow_mut().push("freed");
        }
    }
    type Log = Rc<RefCell<Vec<&'static str>>>;
    type Made = fn(Signal<i32>, Log) -> Option<Memo<i32>>;
    let cases: [(&str, Made); 4] = [
        ("an effect", |s, log| {
            effect(move || {
                s.get();
                stored(Lives::new(&log));
            });
            None
        }),
        ("a root an effect replaces", |s, log| {
            let last: Cell<Option<Owner>> = Cell::new(None);
            effect(move || {
                s.get();
                if let Some(last) = last.take() {
                    last.dispose();
                }
                last.set(Some(create_root(|| stored(Lives::new(&log))).0));
            });
            None
        }),
        ("a memo the cleanup reads", |s, log| {
            Some(computed(move || {
                stored(Lives::new(&log));
                s.get()
            }))
        }),
        ("a memo behind it", |s, log| {
            let doubled = computed(move || s.get() * 2);
            Some(computed(move || {
                stored(Lives::new(&log));
                doubled.get()
            }))
        }),
    ];
    for (name, made) in cases {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let log = Log::default();
        let s = signal(0);
        let (_stays, read) = create_root(|| made(s, log.clone()));
        let used = graph().slots();
        for _ in 0..2 {
            log.borrow_mut().clear();
            let (goes, ()) = create_root(|| {
                stored(0);
                cleanup(move || {
                    batch(|| {
                        s.update(|s| *s += 1);
                        if let Some(read) = read {
                            read.get_untracked();
                        }
                    });
                });
            });
            goes.dispose();
            assert_eq!(*log.borrow(), ["freed", "made"], "{name}");
        }
        assert_eq!(graph().slots().0, used.0, "{name}");
        assert!(graph().data.failures.is_empty(), "{name}");
    }
}

/// A value a cleanup makes for the owner being cleaned, which had none, stays
/// for the cleanups still to run.
#[test]
fn a_cleanup_finds_what_one_before_it_made() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let again = signal(0);
    let found = Rc::new(Cell::new(None));
    let seen = found.clone();
    let (outer, ()) = create_root(|| {
        effect(move || {
            again.get();
            let owner = Owner::current();
            let made: Rc<Cell<Option<Signal<i32>>>> = Rc::default();
            let (at, seen) = (made.clone(), seen.clone());
            cleanup(move || seen.set(at.get().and_then(|at| at.try_get())));
            cleanup(move || made.set(Some(owner.scope(|| signal(7)))));
        });
    });
    let used = graph().slots().0;
    again.set(1);
    assert_eq!(found.get(), Some(7));
    assert_eq!(graph().slots().0, used);
    outer.dispose();
}

/// A value that panics as it is dropped ends the disposal, but not the
/// freeing of what goes later.
#[test]
fn values_are_freed_after_one_panicked_as_it_dropped() {
    struct Bad;
    impl Drop for Bad {
        fn drop(&mut self) {
            panic!("dropped");
        }
    }
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (bad, ()) = create_root(|| {
        let bad = Bad;
        effect(move || {
            let _bad = &bad;
        });
        effect(|| cleanup(|| ()));
    });
    let disposed = std::panic::catch_unwind(AssertUnwindSafe(|| bad.dispose()));
    assert!(disposed.is_err());
    let value = Rc::new(());
    let (good, ()) = create_root(|| {
        stored(value.clone());
        effect(|| cleanup(|| ()));
    });
    good.dispose();
    assert_eq!(Rc::strong_count(&value), 1);
}

/// A memo that fails lets go what the run made: the cleanups in there find
/// the values of that run too.
#[test]
fn a_cleanup_in_a_failed_memo_finds_its_values() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let log = Rc::new(RefCell::new(Vec::new()));
    let around: Rc<Cell<Option<Around>>> = Rc::default();
    let (owner, ()) = create_root(|| {
        let (around, log) = (around.clone(), log.clone());
        let _failed: Memo<i32> = computed(move || {
            around.set(Some(Around::new()));
            let (around, log) = (around.clone(), log.clone());
            // Runs at once, before the memo fails.
            render_effect(move || Around::log_in_cleanup(&around, &log));
            panic!("no value")
        });
    });
    assert_eq!(*log.borrow(), [(11, 2, 3)]);
    owner.dispose();
    assert_eq!(graph().slots().0, 0, "nothing is left");
}

/// An owner that goes may wake what it owns, which gets its first cleanup
/// then: that one finds the owner's values too.
#[test]
fn a_cleanup_added_while_its_owner_goes_finds_the_values() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let log = Rc::new(RefCell::new(Vec::new()));
    let around: Rc<Cell<Option<Around>>> = Rc::default();
    let woken = signal(false);
    let (outer, ()) = create_root(|| {
        // Goes before what `outer` made, and wakes the effect below.
        let (first, ()) = create_root(|| cleanup(move || woken.set(true)));
        first.dispose_with(Owner::current());
        let (inside, log) = (around.clone(), log.clone());
        effect(move || {
            if woken.get() {
                Around::log_in_cleanup(&inside, &log);
            }
        });
        around.set(Some(Around::new()));
    });
    outer.dispose();
    assert_eq!(*log.borrow(), [(11, 2, 3)]);
}
