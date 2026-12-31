//! When a development session acts on file changes: once they pause, not at
//! each one.
//!
//! One save is several file events, and a branch switch, a formatter or an
//! agent changes many files in a row. Building at the first event would build
//! the same code again for each one that follows.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// How long the app's TSX, assets and configuration stay unchanged before
/// they are built. A rebuild takes tens of milliseconds and is seen at once,
/// so this only spans the files one command writes.
const SOURCE_QUIET: Duration = Duration::from_millis(200);

/// The same for the app's Rust code. Its build takes seconds and may restart
/// the app, so it also spans a formatter that runs after the save. It need not
/// span edits further apart: those made during a build join in the next one.
const RUST_QUIET: Duration = Duration::from_millis(500);

/// Changes that never pause are built this long after the first of them.
const MAX_WAIT: Duration = Duration::from_secs(2);

/// How long the watch loops wait before they look at their app and Ctrl-C.
pub(crate) const POLL: Duration = Duration::from_millis(200);

/// What a session does about changes that paused.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Build the TSX; the files that changed.
    Source(Vec<PathBuf>),
    /// Build the app's Rust code.
    Rust,
}

/// Changes seen and not acted on yet.
#[derive(Default)]
pub(crate) struct Changes {
    /// When the first and the last of them were seen.
    seen: Option<(Instant, Instant)>,
    /// Whether one changes the app's Rust code.
    rust: bool,
    source: Vec<PathBuf>,
}

impl Changes {
    pub(crate) fn rust(&mut self, now: Instant) {
        self.rust = true;
        self.see(now);
    }

    pub(crate) fn source(&mut self, paths: Vec<PathBuf>, now: Instant) {
        for path in paths {
            if !self.source.contains(&path) {
                self.source.push(path);
            }
        }
        self.see(now);
    }

    fn see(&mut self, now: Instant) {
        let first = self.seen.map_or(now, |(first, _)| first);
        self.seen = Some((first, now));
    }

    /// When the changes are acted on if no other comes.
    fn due(&self) -> Option<Instant> {
        let (first, last) = self.seen?;
        let quiet = if self.rust { RUST_QUIET } else { SOURCE_QUIET };
        Some((last + quiet).min(first + MAX_WAIT))
    }

    /// How long to wait for the next file event: [`POLL`], or less when the
    /// changes are due before.
    pub(crate) fn wait(&self, now: Instant) -> Duration {
        self.due()
            .map_or(POLL, |due| due.saturating_duration_since(now).min(POLL))
    }

    /// What to do now, once the changes are due. Rust code goes first and
    /// takes the TSX changed with it along: the session that runs the new
    /// Rust code builds the TSX too, where building it now would check its
    /// imports against the old UI sets. Until then the TSX files are kept for
    /// the next [`Action::Source`], or [`Self::rust_failed`].
    pub(crate) fn take_due(&mut self, now: Instant) -> Option<Action> {
        if self.due()? > now {
            return None;
        }
        self.seen = None;
        Some(if std::mem::take(&mut self.rust) {
            Action::Rust
        } else {
            Action::Source(std::mem::take(&mut self.source))
        })
    }

    /// The Rust code did not build, so no new session comes for the TSX
    /// changed with it: the running app takes that TSX.
    pub(crate) fn rust_failed(&mut self, now: Instant) {
        if !self.source.is_empty() {
            self.see(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn a_burst_of_rust_changes_builds_once() {
        let start = Instant::now();
        let mut changes = Changes::default();
        assert_eq!(changes.take_due(start), None);
        assert_eq!(changes.wait(start), POLL);
        // Fifteen files, 100 ms apart.
        let mut now = start;
        for i in 0..15 {
            now = start + ms(100) * i;
            assert_eq!(changes.take_due(now), None);
            changes.rust(now);
        }
        assert_eq!(changes.take_due(now + RUST_QUIET - ms(1)), None);
        assert_eq!(changes.take_due(now + RUST_QUIET), Some(Action::Rust));
        assert_eq!(changes.take_due(now + RUST_QUIET * 60), None);
    }

    #[test]
    fn changes_queued_during_a_build_build_once_more() {
        let start = Instant::now();
        let mut changes = Changes::default();
        changes.rust(start);
        assert_eq!(changes.take_due(start + RUST_QUIET), Some(Action::Rust));
        // The build took 20 s; the watch loop then reads what came meanwhile.
        let built = start + RUST_QUIET + ms(20_000);
        for _ in 0..8 {
            changes.rust(built);
        }
        assert_eq!(changes.take_due(built), None);
        assert_eq!(changes.take_due(built + RUST_QUIET), Some(Action::Rust));
        assert_eq!(changes.take_due(built + RUST_QUIET * 60), None);
    }

    #[test]
    fn tsx_changes_build_together_and_sooner_than_rust() {
        let start = Instant::now();
        let mut changes = Changes::default();
        changes.source(vec!["/app/App.tsx".into()], start);
        changes.source(vec!["/app/view.tsx".into()], start + ms(150));
        changes.source(vec!["/app/App.tsx".into()], start + ms(160));
        assert_eq!(changes.take_due(start + SOURCE_QUIET), None);
        assert_eq!(changes.wait(start + ms(300)), ms(60));
        assert_eq!(
            changes.take_due(start + ms(160) + SOURCE_QUIET),
            Some(Action::Source(vec![
                "/app/App.tsx".into(),
                "/app/view.tsx".into()
            ]))
        );
    }

    #[test]
    fn a_rust_change_right_after_a_tsx_change_is_not_lost() {
        let start = Instant::now();
        let mut changes = Changes::default();
        changes.source(vec!["/app/App.tsx".into()], start);
        changes.rust(start + ms(20));
        assert_eq!(changes.take_due(start + ms(20) + SOURCE_QUIET), None);
        let built = start + ms(20) + RUST_QUIET;
        assert_eq!(changes.take_due(built), Some(Action::Rust));
        assert_eq!(changes.take_due(built + RUST_QUIET), None);
        // The app still runs: its next TSX build knows both files.
        changes.source(vec!["/app/view.tsx".into()], built);
        assert_eq!(
            changes.take_due(built + SOURCE_QUIET),
            Some(Action::Source(vec![
                "/app/App.tsx".into(),
                "/app/view.tsx".into()
            ]))
        );
    }

    #[test]
    fn tsx_changed_with_rust_that_fails_is_built() {
        let start = Instant::now();
        let mut changes = Changes::default();
        changes.rust(start);
        changes.source(vec!["/app/App.tsx".into()], start + ms(300));
        let built = start + ms(300) + RUST_QUIET;
        assert_eq!(changes.take_due(built), Some(Action::Rust));
        changes.rust_failed(built);
        assert_eq!(
            changes.take_due(built + SOURCE_QUIET),
            Some(Action::Source(vec!["/app/App.tsx".into()]))
        );
        // Rust alone that fails leaves nothing to build.
        changes.rust(built + ms(500));
        let built = built + ms(500) + RUST_QUIET;
        assert_eq!(changes.take_due(built), Some(Action::Rust));
        changes.rust_failed(built);
        assert_eq!(changes.take_due(built + RUST_QUIET), None);
    }

    #[test]
    fn changes_that_never_pause_still_build() {
        let start = Instant::now();
        let built = |change: fn(&mut Changes, Instant)| {
            let mut changes = Changes::default();
            (0..)
                .map(|i| start + ms(100) * i)
                .find(|&now| {
                    change(&mut changes, now);
                    changes.take_due(now).is_some()
                })
                .unwrap()
        };
        assert_eq!(built(Changes::rust) - start, MAX_WAIT);
        let source = |changes: &mut Changes, now| changes.source(vec!["/app/App.tsx".into()], now);
        assert_eq!(built(source) - start, MAX_WAIT);
    }
}
