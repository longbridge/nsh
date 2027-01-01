//! The window of NSH's built-in update prompt (`promptForUpdate` of
//! `nsh/updater`), as macOS apps' Sparkle shows it: the new version and its
//! notes, Skip This Version, Remind Me Later and Install Update, then the
//! download's progress and Install and Relaunch or Install on Quit. Its look
//! is fixed, in the theme's colors. The core asks through it
//! ([`set_update_presenter`]) on the desktops; elsewhere the system's alert
//! asks.

use std::{cell::Cell, future::Future, rc::Rc};

use nsh_core::{
    desktop::{SizeToContent, TitleBarOptions, TitleBarStyle, WindowAttributes},
    element::desktop::{current_window, open_window, window},
    prelude::*,
    runtime::{UpdatePrompt, set_update_presenter},
};

use crate::{TextViewClasses, button, checkbox, progress, text_view, theme::theme, title_bar};

/// Installs the window as the engine's update prompt.
pub(crate) fn install() {
    set_update_presenter(present);
}

/// Where the prompt is.
#[derive(Debug, Clone, PartialEq)]
enum Stage {
    /// Asking whether to install.
    Ask,
    /// Downloading: bytes received and the total, when known.
    Downloading(u64, Option<u64>),
    /// Downloaded, waiting for Install and Relaunch or Install on Quit.
    Ready,
    /// Installing.
    Installing,
    /// Something failed: why.
    Failed(String),
}

/// Opens the prompt's window; `false` where it cannot open.
fn present(prompt: &UpdatePrompt) -> bool {
    let prompt = prompt.clone();
    let mut attributes = WindowAttributes::default();
    attributes.resizable = Some(false);
    attributes.minimizable = Some(false);
    attributes.maximizable = Some(false);
    // The app draws the bar in the theme's colors: the system's follows the
    // OS appearance, a light bar over a dark theme's prompt.
    let mut bar = TitleBarOptions::default();
    bar.style = TitleBarStyle::Hidden;
    attributes.title_bar = Some(bar);
    // Without notes there is nothing to fill: the window is as tall as what
    // it says, not a fixed height with an empty middle.
    let has_notes = prompt.notes.as_ref().is_some_and(|n| !n.trim().is_empty());
    if !has_notes {
        attributes.size_to_content = Some(SizeToContent::Height);
    }
    // With notes, most of the window is theirs: they are what one reads
    // before deciding.
    let height = if has_notes { 540.0 } else { 200.0 };
    open_window(
        window()
            .id("nsh-updater")
            .title("Software Update")
            .default_size(size(px(560.0), px(height)))
            .attributes(attributes)
            .content(move || prompt_view(prompt.clone())),
    )
    .is_some()
}

/// `bytes` in megabytes, as the download's progress says it.
fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

/// What the progress says: "3.2 MB of 18.4 MB".
fn progress_label(received: u64, total: Option<u64>) -> String {
    match total {
        Some(total) => format!("{} of {}", megabytes(received), megabytes(total)),
        None => megabytes(received),
    }
}

/// A push button: the primary one in the theme's primary color.
fn action(label: &'static str, primary: bool, on_press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(28.0))
        .px(px(14.0))
        .rounded(move || Length::from(theme().radius))
        // A secondary button has an edge: in dark themes its fill is close to
        // the window's background and would read as a dark hole.
        .border_1()
        .border_color(move || {
            if primary {
                theme().primary
            } else {
                theme().border
            }
        })
        .bg(move || {
            if primary {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if primary {
                        theme().primary_foreground
                    } else {
                        theme().secondary_foreground
                    }
                }),
        )
}

/// The notes' headings in the prompt's scale: a document's 27 pt title
/// would take a third of the box.
fn notes_classes() -> TextViewClasses {
    TextViewClasses {
        heading1: Some("text-base font-semibold".into()),
        heading2: Some("text-sm font-semibold".into()),
        heading3: Some("text-sm font-semibold".into()),
        ..Default::default()
    }
}

/// Tracks the prompt's active download task under the prompt's [`Owner`] so
/// repeated Install presses are ignored and Cancel aborts the spawned task
/// before closing the window.
#[derive(Clone)]
struct PromptDownload {
    owner: Owner,
    stage: Signal<Stage>,
    task: Rc<Cell<Option<Spawned<()>>>>,
}

impl PromptDownload {
    fn new(owner: Owner, stage: Signal<Stage>) -> Self {
        Self {
            owner,
            stage,
            task: Rc::new(Cell::new(None)),
        }
    }

    /// Starts a download when the prompt is in [`Stage::Ask`]; ignores presses
    /// in any later stage. Returns `true` when a download starts.
    fn start<F>(&self, download: impl FnOnce(Box<dyn Fn(u64, Option<u64>)>) -> F) -> bool
    where
        F: Future<Output = Result<(), String>> + 'static,
    {
        if self.stage.get_untracked() != Stage::Ask {
            return false;
        }
        let stage = self.stage;
        stage.set(Stage::Downloading(0, None));
        let downloaded = download(Box::new(move |received, total| {
            stage.set(Stage::Downloading(received, total));
        }));
        let active = self.task.clone();
        let task = self.owner.run(|| {
            spawn(async move {
                let result = downloaded.await;
                active.set(None);
                match result {
                    Ok(()) => stage.set(Stage::Ready),
                    Err(e) => stage.set(Stage::Failed(e)),
                }
            })
        });
        self.task.set(Some(task));
        true
    }

    /// Cancels any active download task synchronously and invokes `close`.
    fn cancel(&self, close: impl FnOnce()) {
        if let Some(task) = self.task.take() {
            task.cancel();
        }
        close();
    }
}

/// Runs the prompt's install actions under its [`Owner`] so repeated presses
/// while staging are ignored, and an install-and-relaunch that handed off to
/// `quitRequest` returns the prompt to [`Stage::Ready`] instead of leaving it
/// stuck disabled.
#[derive(Clone, Copy)]
struct PromptInstall {
    owner: Owner,
    stage: Signal<Stage>,
}

impl PromptInstall {
    fn new(owner: Owner, stage: Signal<Stage>) -> Self {
        Self { owner, stage }
    }

    fn start<F>(&self, install: impl FnOnce() -> F, on_ok: impl FnOnce() + 'static) -> bool
    where
        F: Future<Output = Result<(), String>> + 'static,
    {
        if self.stage.get_untracked() != Stage::Ready {
            return false;
        }
        let stage = self.stage;
        stage.set(Stage::Installing);
        let installed = install();
        self.owner.run(|| {
            spawn(async move {
                match installed.await {
                    Ok(()) => on_ok(),
                    Err(e) => stage.set(Stage::Failed(e)),
                }
            });
        });
        true
    }

    fn relaunch<F>(&self, install: impl FnOnce() -> F) -> bool
    where
        F: Future<Output = Result<(), String>> + 'static,
    {
        let stage = self.stage;
        self.start(install, move || stage.set(Stage::Ready))
    }

    fn on_quit<F>(&self, install: impl FnOnce() -> F, close: impl FnOnce() + 'static) -> bool
    where
        F: Future<Output = Result<(), String>> + 'static,
    {
        self.start(install, close)
    }
}

fn prompt_view(prompt: UpdatePrompt) -> impl IntoElement {
    let window = current_window();
    // The footer's branches go as the stage changes, and a task spawned
    // under one would end with it: downloads and installs run under the
    // whole prompt's owner instead.
    let owner = Owner::current();
    let stage = signal(Stage::Ask);
    let automatic = signal(prompt.automatic);
    let downloads = PromptDownload::new(owner, stage);
    let installs = PromptInstall::new(owner, stage);
    {
        let prompt = prompt.clone();
        cleanup(move || prompt.cancel_relaunch());
    }
    let close = {
        let window = window.clone();
        move || window.close()
    };
    let title = format!("A new version of {} is available", prompt.app_name);
    let versions = format!(
        "{} {} is now available\u{2014}you have {}.",
        prompt.app_name, prompt.version, prompt.current_version
    );
    // The question only while it is one: once the download started it reads
    // as a statement.
    let subtitle = move || match stage.get() {
        Stage::Ask => format!("{versions} Would you like to download it now?"),
        _ => versions.clone(),
    };
    let notes = prompt.notes.clone().filter(|n| !n.trim().is_empty());

    let install = {
        let prompt = prompt.clone();
        let close = close.clone();
        let downloads = downloads.clone();
        move || {
            if !prompt.can_install {
                let opened = prompt.open_url();
                let close = close.clone();
                spawn(async move {
                    opened.await;
                    close();
                });
                return;
            }
            downloads.start(|on_progress| prompt.download(on_progress));
        }
    };
    let cancel_download = {
        let downloads = downloads.clone();
        let close = close.clone();
        move || downloads.cancel(&close)
    };
    let skip = {
        let prompt = prompt.clone();
        let close = close.clone();
        move || {
            prompt.skip();
            close();
        }
    };
    let later = close.clone();
    let footer = {
        let prompt = prompt.clone();
        let close = close.clone();
        move || match stage.get() {
            Stage::Ask => view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(action("Skip This Version", false, skip.clone()))
                .child(view().flex_1())
                .child(action("Remind Me Later", false, later.clone()))
                .child(action("Install Update", true, install.clone()))
                .into_element(),
            Stage::Downloading(received, total) => {
                let value = total
                    .filter(|t| *t > 0)
                    .map(|t| received as f32 / t as f32 * 100.0);
                view()
                    .gap_2()
                    .child(
                        text("Downloading update\u{2026}")
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || theme().foreground),
                    )
                    .child(
                        progress()
                            .value(value.unwrap_or(0.0))
                            .indeterminate(value.is_none())
                            .track_style(|s| s.h(px(6.0)).rounded_full().overflow_hidden())
                            // Unknown size (before the first response): an empty track, not
                            // Progress's full-width indicator.
                            .indicator_style(move |s| match value {
                                Some(_) => s.h_full().rounded_full(),
                                None => s.h_full().rounded_full().w(px(0.0)),
                            })
                            // The border's tone: `muted` is the background's in a light
                            // theme and near black in a dark one.
                            .track_class("bg-border")
                            .indicator_class("bg-primary"),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .child(
                                text(progress_label(received, total))
                                    .flex_1()
                                    // Digits of one width: the label does not jitter as bytes arrive.
                                    .tabular_nums()
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground),
                            )
                            .child(action("Cancel", false, cancel_download.clone())),
                    )
                    .into_element()
            }
            Stage::Ready | Stage::Installing => {
                let installing = stage.get_untracked() == Stage::Installing;
                let relaunch = {
                    let prompt = prompt.clone();
                    move || {
                        installs.relaunch(|| prompt.install_and_restart());
                    }
                };
                let on_quit = {
                    let prompt = prompt.clone();
                    let close = close.clone();
                    move || {
                        let close = close.clone();
                        installs.on_quit(|| prompt.install_on_quit(), close);
                    }
                };
                view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        text(if installing {
                            "Installing update\u{2026}"
                        } else {
                            "Ready to install"
                        })
                        .flex_1()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                    )
                    .child(action("Install on Quit", false, on_quit))
                    .child(action("Install and Relaunch", true, relaunch))
                    .style_when(installing, |s| {
                        s.opacity(0.5).pointer_events(PointerEvents::None)
                    })
                    .into_element()
            }
            Stage::Failed(e) => view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    text(format!("The update failed: {e}"))
                        .flex_1()
                        .text_sm()
                        .text_color(move || theme().destructive),
                )
                .child(action("Close", true, close.clone()))
                .into_element(),
        }
    };

    let has_notes = notes.is_some();
    let can_install = prompt.can_install;
    view()
        .w_full()
        // Sized to its content without notes: a full-height root would ask the
        // window for its own height.
        .style_when(has_notes, |s| s.h_full())
        .bg(move || theme().background)
        .child(
            // The title is centered on the whole window, as a system bar's
            // is: laid out in the bar's row it would center in what the
            // traffic lights' inset leaves, off to the right.
            title_bar().h(px(32.0)).relative().child(
                view()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .pointer_events(PointerEvents::None)
                    .child(
                        text("Software Update")
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || theme().muted_foreground),
                    ),
            ),
        )
        .child(
            view()
                .style_when(has_notes, |s| s.flex_1().min_h(px(0.0)))
                .px(px(20.0))
                .pt(px(2.0))
                .pb(px(16.0))
                .gap_3()
                .child(
                    view()
                        .gap(px(2.0))
                        .child(
                            // Secondary, as the line under it: the bar
                            // already says what the window is, and a bold
                            // headline in full contrast outshouts the notes.
                            text(title)
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(
                            text(subtitle)
                                .text_sm()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                // The notes take what the rest leaves, under no label of
                // their own: the box says what it is. Without notes nothing
                // stands in their place, not even an empty row in the gaps.
                .children(notes.map(|notes| {
                    scroll()
                        .flex_1()
                        .min_h(px(0.0))
                        .border_1()
                        .border_color(move || theme().border)
                        .rounded(move || Length::from(theme().radius))
                        .bg(move || theme().card)
                        .child(
                            text_view()
                                .markdown(move || Some(SharedString::from(notes.clone())))
                                .classes(notes_classes())
                                .selectable(true)
                                .px(px(14.0))
                                .py(px(12.0))
                                .gap_2()
                                .text_sm()
                                .text_color(move || theme().card_foreground),
                        )
                }))
                // A choice for the next updates: asked with this one, not
                // while it downloads or installs.
                .child(when(move || can_install && stage.get() == Stage::Ask, {
                    let prompt = prompt.clone();
                    move || {
                        let prompt = prompt.clone();
                        checkbox()
                            .checked(automatic)
                            .on_change(move |next: &bool| {
                                automatic.set(*next);
                                prompt.set_automatic(*next);
                            })
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .indicator_style(|s| {
                                s.size(px(16.0))
                                    .rounded(px(4.0))
                                    .border_1()
                                    .items_center()
                                    .justify_center()
                            })
                            .indicator_class(
                                "border-input checked:bg-primary checked:border-primary",
                            )
                            .indicator(
                                text("\u{2713}")
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(move || theme().primary_foreground)
                                    .style_when(move || !automatic.get(), |s| s.opacity(0.0)),
                            )
                            .child(
                                text("Automatically download and install updates in the future")
                                    .text_sm()
                                    .text_color(move || theme().foreground),
                            )
                    }
                }))
                .child(dynamic(footer)),
        )
}

#[cfg(test)]
mod tests {
    use nsh_core::{Size, element::Root};
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;

    use super::*;

    #[test]
    fn the_progress_reads_in_megabytes() {
        assert_eq!(
            progress_label(3_200_000, Some(18_400_000)),
            "3.2 MB of 18.4 MB"
        );
        assert_eq!(progress_label(512_000, None), "0.5 MB");
    }

    struct DropFlag(Rc<Cell<bool>>);

    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    #[component]
    fn PromptHarness() -> impl IntoElement {
        let stage = signal(Stage::Ask);
        let starts = signal(0usize);
        let closes = signal(0usize);
        let dropped_before_close = signal(false);
        let dropped = Rc::new(Cell::new(false));
        let downloads = PromptDownload::new(Owner::current(), stage);

        let install = {
            let downloads = downloads.clone();
            let dropped = dropped.clone();
            move || {
                downloads.start(|on_progress| {
                    starts.set(starts.get_untracked() + 1);
                    on_progress(512_000, Some(1_000_000));
                    let flag = DropFlag(dropped.clone());
                    async move {
                        let _flag = flag;
                        std::future::pending::<Result<(), String>>().await
                    }
                });
            }
        };
        let cancel = {
            let downloads = downloads.clone();
            let dropped = dropped.clone();
            move || {
                downloads.cancel(|| {
                    dropped_before_close.set(dropped.get());
                    closes.set(closes.get_untracked() + 1);
                });
            }
        };
        let status = move || {
            let label = match stage.get() {
                Stage::Ask => "ask".to_owned(),
                Stage::Downloading(r, t) => format!("downloading:{r}:{t:?}"),
                Stage::Ready => "ready".to_owned(),
                Stage::Installing => "installing".to_owned(),
                Stage::Failed(e) => format!("failed:{e}"),
            };
            format!(
                "{label}|starts={}|dropped_before_close={}|closes={}",
                starts.get(),
                dropped_before_close.get(),
                closes.get()
            )
        };

        view()
            .flex_col()
            .gap_2()
            .child(
                button()
                    .test_id("install")
                    .child(text("Install Update"))
                    .on_press(install),
            )
            .child(
                button()
                    .test_id("cancel")
                    .child(text("Cancel"))
                    .on_press(cancel),
            )
            .child(text(status).test_id("status"))
    }

    #[test]
    fn install_ignores_duplicate_presses_and_cancel_aborts_download_before_close() {
        let config = EngineConfig {
            viewport: Size::new(px(400.0), px(300.0)),
            ..EngineConfig::new(Root::of::<PromptHarness>())
        };
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();
        assert!(
            app.screen()
                .shows("ask|starts=0|dropped_before_close=false|closes=0")
        );

        // First press starts the download and updates progress.
        app.press("id:install").unwrap();
        assert!(app.screen().shows(
            "downloading:512000:Some(1000000)|starts=1|dropped_before_close=false|closes=0"
        ));

        // Second press while not in `Stage::Ask` is ignored.
        app.press("id:install").unwrap();
        assert!(app.screen().shows(
            "downloading:512000:Some(1000000)|starts=1|dropped_before_close=false|closes=0"
        ));

        // Pressing Cancel cancels the spawned download synchronously (dropping
        // the download future) before invoking `close()`.
        app.press("id:cancel").unwrap();
        assert!(
            app.screen().shows(
                "downloading:512000:Some(1000000)|starts=1|dropped_before_close=true|closes=1"
            )
        );
    }

    #[component]
    fn InstallHarness() -> impl IntoElement {
        let stage = signal(Stage::Ready);
        let relaunches = signal(0usize);
        let on_quits = signal(0usize);
        let closes = signal(0usize);
        let installs = PromptInstall::new(Owner::current(), stage);

        let relaunch_deferred = move || {
            installs.relaunch(|| {
                relaunches.set(relaunches.get_untracked() + 1);
                async { Ok(()) }
            });
        };
        let relaunch_direct = move || {
            installs.relaunch(|| {
                relaunches.set(relaunches.get_untracked() + 1);
                std::future::pending::<Result<(), String>>()
            });
        };
        let relaunch_fail = move || {
            installs.relaunch(|| async { Err("disk full".into()) });
        };
        let on_quit = move || {
            installs.on_quit(
                || {
                    on_quits.set(on_quits.get_untracked() + 1);
                    async { Ok(()) }
                },
                move || closes.set(closes.get_untracked() + 1),
            );
        };
        let status = move || {
            let label = match stage.get() {
                Stage::Ask => "ask".to_owned(),
                Stage::Downloading(r, t) => format!("downloading:{r}:{t:?}"),
                Stage::Ready => "ready".to_owned(),
                Stage::Installing => "installing".to_owned(),
                Stage::Failed(e) => format!("failed:{e}"),
            };
            format!(
                "{label}|relaunches={}|on_quits={}|closes={}",
                relaunches.get(),
                on_quits.get(),
                closes.get()
            )
        };

        view()
            .flex_col()
            .gap_2()
            .child(
                button()
                    .test_id("relaunch-deferred")
                    .child(text("Install and Relaunch (deferred)"))
                    .on_press(relaunch_deferred),
            )
            .child(
                button()
                    .test_id("relaunch-direct")
                    .child(text("Install and Relaunch (direct)"))
                    .on_press(relaunch_direct),
            )
            .child(
                button()
                    .test_id("relaunch-fail")
                    .child(text("Install and Relaunch (fail)"))
                    .on_press(relaunch_fail),
            )
            .child(
                button()
                    .test_id("on-quit")
                    .child(text("Install on Quit"))
                    .on_press(on_quit),
            )
            .child(text(status).test_id("status"))
    }

    #[test]
    fn deferred_relaunch_returns_to_ready_and_remains_retryable_and_cancelable() {
        let config = EngineConfig {
            viewport: Size::new(px(400.0), px(300.0)),
            ..EngineConfig::new(Root::of::<InstallHarness>())
        };
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();
        assert!(app.screen().shows("ready|relaunches=0|on_quits=0|closes=0"));

        // Deferred/unanswered `quitRequest` resolves `Ok(())`, returning the
        // prompt to `Ready` instead of leaving it stuck in `Installing`.
        app.press("id:relaunch-deferred").unwrap();
        assert!(app.screen().shows("ready|relaunches=1|on_quits=0|closes=0"));

        // Prompt stays usable: user can retry Install and Relaunch.
        app.press("id:relaunch-deferred").unwrap();
        assert!(app.screen().shows("ready|relaunches=2|on_quits=0|closes=0"));

        // User can also switch to Install on Quit, which closes the prompt.
        app.press("id:on-quit").unwrap();
        assert!(
            app.screen()
                .shows("installing|relaunches=2|on_quits=1|closes=1")
        );
    }

    #[test]
    fn direct_relaunch_stays_installing_and_ignores_duplicate_presses() {
        let config = EngineConfig {
            viewport: Size::new(px(400.0), px(300.0)),
            ..EngineConfig::new(Root::of::<InstallHarness>())
        };
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();

        // Direct path (no `quitRequest` listener) stays in `Installing` while
        // the app exits and restarts, ignoring repeated presses.
        app.press("id:relaunch-direct").unwrap();
        assert!(
            app.screen()
                .shows("installing|relaunches=1|on_quits=0|closes=0")
        );
        app.press("id:relaunch-direct").unwrap();
        app.press("id:on-quit").unwrap();
        assert!(
            app.screen()
                .shows("installing|relaunches=1|on_quits=0|closes=0")
        );
    }

    #[test]
    fn failed_relaunch_transitions_to_failed_stage() {
        let config = EngineConfig {
            viewport: Size::new(px(400.0), px(300.0)),
            ..EngineConfig::new(Root::of::<InstallHarness>())
        };
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();

        app.press("id:relaunch-fail").unwrap();
        assert!(
            app.screen()
                .shows("failed:disk full|relaunches=0|on_quits=0|closes=0")
        );
    }
}
