//! The status bar's settings, layered as UIKit's view controllers decide
//! it: the app's default (`nsh.json` `statusBar`, or a module's
//! `set_status_bar`) at the bottom, the `statusBar` of each page and dialog
//! over it, the most recently added winning field by field (a pushed page
//! or a presented dialog is over the pages below it; popping or closing
//! removes it). A page's or dialog's `systemBarsHidden` is one more such
//! field, which hides every system bar. The core sends the merged result
//! once per commit, when it changed.

use crate::{StatusBarConfig, StatusBarSetting};

/// A page's or dialog's settings ([`StatusBars::add`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct StatusBarEntry(u64);

#[derive(Debug, Default)]
pub(crate) struct StatusBars {
    base: StatusBarSetting,
    /// Each page's and dialog's `statusBar` and `systemBarsHidden`, bottom
    /// to top.
    stack: Vec<(u64, StatusBarSetting, Option<bool>)>,
    next: u64,
    /// Changed since the last commit.
    dirty: bool,
    shown: Option<StatusBarConfig>,
}

impl StatusBars {
    /// Patches the base (fields `patch` sets).
    pub(crate) fn set_base(&mut self, patch: StatusBarSetting) {
        self.base = patch.over(self.base);
        self.dirty = true;
    }

    /// Adds `setting`, and whether the system bars are hidden
    /// (`system_bars_hidden`, `None`: as below), over the others.
    pub(crate) fn add(
        &mut self,
        setting: StatusBarSetting,
        system_bars_hidden: Option<bool>,
    ) -> StatusBarEntry {
        self.next += 1;
        self.stack.push((self.next, setting, system_bars_hidden));
        self.dirty = true;
        StatusBarEntry(self.next)
    }

    /// Changes `entry` in place (it keeps its place).
    pub(crate) fn set(
        &mut self,
        entry: StatusBarEntry,
        setting: StatusBarSetting,
        system_bars_hidden: Option<bool>,
    ) {
        if let Some((_, s, hidden)) = self.stack.iter_mut().find(|(id, ..)| *id == entry.0) {
            *s = setting;
            *hidden = system_bars_hidden;
            self.dirty = true;
        }
    }

    pub(crate) fn remove(&mut self, entry: StatusBarEntry) {
        self.stack.retain(|(id, ..)| *id != entry.0);
        self.dirty = true;
    }

    /// The merged config, when it changed since the last call (once per
    /// commit).
    pub(crate) fn take_changed(&mut self) -> Option<StatusBarConfig> {
        if !std::mem::take(&mut self.dirty) {
            return None;
        }
        let merged = self
            .stack
            .iter()
            .fold(self.base, |below, (_, s, _)| s.over(below));
        // The topmost that says, as a field of `statusBar`.
        let full_screen = self
            .stack
            .iter()
            .rev()
            .find_map(|(.., hidden)| *hidden)
            .unwrap_or(false);
        let config = StatusBarConfig {
            style: merged.style.unwrap_or_default(),
            hidden: full_screen || merged.hidden.unwrap_or(false),
            animated: merged.animated.unwrap_or(false),
            full_screen,
        };
        (self.shown != Some(config)).then(|| {
            self.shown = Some(config);
            config
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StatusBarStyle;

    #[test]
    fn the_last_entry_wins_field_by_field_over_the_base() {
        let mut bars = StatusBars::default();
        let shown = |bars: &mut StatusBars| bars.take_changed().map(|c| (c.style, c.hidden));
        assert_eq!(bars.take_changed(), None, "nothing set");
        bars.set_base(StatusBarSetting::default().foreground(StatusBarStyle::Dark));
        assert_eq!(shown(&mut bars), Some((StatusBarStyle::Dark, false)));
        let first = bars.add(
            StatusBarSetting::default().foreground(StatusBarStyle::Light),
            None,
        );
        let second = bars.add(StatusBarSetting::default().hidden(true), None);
        // Both in one commit.
        assert_eq!(shown(&mut bars), Some((StatusBarStyle::Light, true)));
        bars.set(second, StatusBarSetting::default().hidden(true), None);
        assert_eq!(shown(&mut bars), None, "unchanged");
        bars.remove(first);
        assert_eq!(shown(&mut bars), Some((StatusBarStyle::Dark, true)));
    }

    /// `systemBarsHidden` is the topmost page's or dialog's that says it, as
    /// a field of `statusBar`, and the bars come back with what hid them.
    #[test]
    fn the_topmost_that_says_hides_the_system_bars() {
        let mut bars = StatusBars::default();
        let shown = |bars: &mut StatusBars| bars.take_changed().map(|c| (c.hidden, c.full_screen));
        let page = bars.add(StatusBarSetting::default().hidden(false), Some(true));
        assert_eq!(
            shown(&mut bars),
            Some((true, true)),
            "over its own `statusBar`"
        );
        // A dialog that does not say keeps them hidden.
        let dialog = bars.add(StatusBarSetting::default(), None);
        assert_eq!(shown(&mut bars), None);
        // One that says `false` shows them, and they hide again as it goes.
        bars.set(dialog, StatusBarSetting::default(), Some(false));
        assert_eq!(shown(&mut bars), Some((false, false)));
        bars.remove(dialog);
        assert_eq!(shown(&mut bars), Some((true, true)));
        // The page goes: they come back.
        bars.remove(page);
        assert_eq!(shown(&mut bars), Some((false, false)));
    }
}
