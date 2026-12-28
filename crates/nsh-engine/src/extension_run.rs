//! What an engine keeps of the extensions its app runs, whichever VM runs
//! them: their trials, how they stand (`nsh/extensions`' `list()`, the
//! updater's `installedExtensions()`), and what going back from a failed
//! install takes.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use nsh_core::runtime::{ExtensionInfo, ExtensionState};

#[cfg(not(target_arch = "wasm32"))]
use crate::updates::{ExtensionTrial, RuntimeExtensionInstall};
use crate::{AppError, AppErrorKind, Bundle, MountSink, PackageInfo};

/// An extension on trial, from launch or a runtime `Extensions.install`.
struct Entry {
    trial: Arc<dyn crate::Trial>,
    #[cfg(not(target_arch = "wasm32"))]
    runtime_trial: Option<Arc<ExtensionTrial>>,
}

/// A runtime `Extensions.install` awaiting `activate(api)`. Kept apart from
/// the trials so that a failed upgrade rolls back only the candidate's trial
/// and assets, not those of the version running.
#[cfg(not(target_arch = "wasm32"))]
struct Pending {
    info: ExtensionInfo,
    trial: Arc<ExtensionTrial>,
    previous_info: Option<ExtensionInfo>,
    previous_assets: Option<std::path::PathBuf>,
}

/// See the module.
pub(crate) struct ExtensionRun {
    /// Shared with `UpdaterOverNetwork` so `installedExtensions()` stays
    /// in sync with runtime hot-installs, promotions, and removals.
    states: crate::ExtensionStates,
    /// The trials of the active extensions on trial, by id.
    trials: RefCell<HashMap<String, Entry>>,
    /// Runtime install candidates not yet committed by `activate`.
    #[cfg(not(target_arch = "wasm32"))]
    pending: RefCell<HashMap<String, Pending>>,
    /// The working version's info remembered across a failed upgrade until
    /// the VM says it runs again.
    #[cfg(not(target_arch = "wasm32"))]
    restorable: RefCell<HashMap<String, ExtensionInfo>>,
    /// Shared with `DynamicAssets` so hot-installed extension assets resolve
    /// immediately and roll back on failure or uninstall.
    #[cfg(not(target_arch = "wasm32"))]
    assets: crate::ExtensionAssetDirs,
    /// Told when a rollback changes them.
    #[cfg(not(target_arch = "wasm32"))]
    assets_changed: Option<Rc<dyn Fn()>>,
    /// The app's package, named in errors.
    package: Option<Arc<PackageInfo>>,
    sink: Rc<dyn MountSink>,
    /// The engine is shutting down: what that interrupts is no error.
    stop: Arc<AtomicBool>,
}

impl ExtensionRun {
    pub(crate) fn new(
        bundle: &Bundle,
        states: crate::ExtensionStates,
        #[cfg(not(target_arch = "wasm32"))] assets: crate::ExtensionAssetDirs,
        #[cfg(not(target_arch = "wasm32"))] assets_changed: Option<Rc<dyn Fn()>>,
        sink: Rc<dyn MountSink>,
        stop: Arc<AtomicBool>,
    ) -> Rc<Self> {
        let trials = bundle.extensions.iter().filter_map(|e| {
            let entry = Entry {
                trial: e.trial.clone()?,
                #[cfg(not(target_arch = "wasm32"))]
                runtime_trial: None,
            };
            Some((e.id.clone(), entry))
        });
        Rc::new(Self {
            states,
            trials: RefCell::new(trials.collect()),
            #[cfg(not(target_arch = "wasm32"))]
            pending: RefCell::default(),
            #[cfg(not(target_arch = "wasm32"))]
            restorable: RefCell::default(),
            #[cfg(not(target_arch = "wasm32"))]
            assets,
            #[cfg(not(target_arch = "wasm32"))]
            assets_changed,
            package: bundle.package.clone(),
            sink,
            stop,
        })
    }

    /// The run's extensions, for `nsh/extensions`.
    pub(crate) fn list(&self) -> Vec<ExtensionInfo> {
        self.lock().clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<ExtensionInfo>> {
        self.states.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn upsert(&self, info: ExtensionInfo) {
        let mut states = self.lock();
        match states.iter_mut().find(|existing| existing.id == info.id) {
            Some(existing) => *existing = info,
            None => {
                states.push(info);
                states.sort_by(|a, b| a.id.cmp(&b.id));
            }
        }
    }

    /// The trial extension `id` is on.
    pub(crate) fn trial(&self, id: &str) -> Option<Arc<dyn crate::Trial>> {
        self.trials.borrow().get(id).map(|e| e.trial.clone())
    }

    /// The app threw `error` and did not catch it. An extension on trial
    /// that throws out of its own code has not proved it runs; the app's
    /// trial is not told.
    pub(crate) fn uncaught(&self, error: &AppError) {
        let Some(id) = error.extension.as_deref() else {
            return;
        };
        let Some(trial) = self.trial(id) else {
            return;
        };
        trial.failed(error);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(info) = self.lock().iter_mut().find(|info| info.id == id)
            && info.state == ExtensionState::Trial
        {
            info.state = ExtensionState::Failed;
        }
    }

    /// Extension `id` failed to activate with `message`, its stack included:
    /// it is marked failed, its trial told, and the error reported.
    pub(crate) fn failed(&self, id: &str, message: impl FnOnce() -> String) {
        #[cfg(not(target_arch = "wasm32"))]
        let candidate = self.pending.borrow_mut().remove(id).map(|candidate| {
            // Roll back only the candidate install's assets and trial;
            // leave any active working trial untouched.
            crate::set_extension_asset_dir(&self.assets, id, candidate.previous_assets);
            nsh_core::image::loader::loader().clear();
            if let Some(notify) = &self.assets_changed {
                notify();
            }
            let current_working = self.lock().iter().find(|info| info.id == id).cloned();
            if let Some(working) = current_working.or(candidate.previous_info) {
                self.restorable
                    .borrow_mut()
                    .insert(id.to_owned(), working.clone());
                let mut failed_info = working;
                failed_info.state = ExtensionState::Failed;
                self.upsert(failed_info);
            } else {
                self.lock().retain(|info| info.id != id);
            }
            candidate.trial as Arc<dyn crate::Trial>
        });
        #[cfg(target_arch = "wasm32")]
        let candidate: Option<Arc<dyn crate::Trial>> = None;
        if candidate.is_none()
            && let Some(info) = self.lock().iter_mut().find(|info| info.id == id)
        {
            info.state = ExtensionState::Failed;
        }
        if self.stop.load(Ordering::Relaxed) {
            return;
        }
        let message = message();
        log::error!(target: "js", "extension {id} failed to activate: {message}");
        let error = AppError::new(AppErrorKind::Uncaught, &message)
            .with_package(self.package.clone())
            .with_extension(Some(id.to_owned()));
        if let Some(trial) = candidate.or_else(|| self.trial(id)) {
            trial.failed(&error);
        }
        self.sink.report(&error);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ExtensionRun {
    /// `install` is given to the VM, to be activated at once: its assets
    /// are found from now on. Returns whether what is found changed.
    pub(crate) fn installing(&self, install: &RuntimeExtensionInstall) -> bool {
        let id = &install.info.id;
        let previous_assets =
            crate::set_extension_asset_dir(&self.assets, id, install.assets.clone());
        let changed = install.assets.is_some() || previous_assets.is_some();
        let candidate = Pending {
            info: install.info.clone(),
            trial: install.trial.clone(),
            previous_info: install.previous_info.clone(),
            previous_assets,
        };
        if let Some(old) = self.pending.borrow_mut().insert(id.clone(), candidate) {
            old.trial.cancel();
        }
        changed
    }

    /// Commits a hot-installed extension after `activate(api)` succeeded,
    /// cancels any superseded prior trial (including launch trials), and
    /// returns the new trial so the driver can schedule its `TRIAL_PERIOD`.
    pub(crate) fn activated(&self, id: &str) -> Option<Arc<ExtensionTrial>> {
        let pending = self.pending.borrow_mut().remove(id)?;
        self.restorable.borrow_mut().remove(id);
        self.end_trial(id, "superseded by runtime upgrade");
        self.trials.borrow_mut().insert(
            id.to_owned(),
            Entry {
                trial: pending.trial.clone(),
                runtime_trial: Some(pending.trial.clone()),
            },
        );
        self.upsert(pending.info);
        Some(pending.trial)
    }

    /// Restores the previous working version's info after a failed upgrade
    /// preserved or restored it.
    pub(crate) fn restored(&self, id: &str) {
        if let Some(working) = self.restorable.borrow_mut().remove(id) {
            self.upsert(working);
        }
    }

    /// Cancels any active or pending trial for `id` before disk removal.
    pub(crate) fn cancel(&self, id: &str) {
        if let Some(pending) = self.pending.borrow_mut().remove(id) {
            pending.trial.cancel();
        }
        self.end_trial(id, "uninstalled at run time");
        self.restorable.borrow_mut().remove(id);
    }

    fn end_trial(&self, id: &str, why: &str) {
        let Some(entry) = self.trials.borrow_mut().remove(id) else {
            return;
        };
        match entry.runtime_trial {
            Some(trial) => trial.cancel(),
            None => entry.trial.failed(&AppError::new(AppErrorKind::Load, why)),
        }
    }

    /// Finalizes an uninstall after disk removal succeeded: `id` is no
    /// longer listed, its assets no longer found (`true`: they were).
    pub(crate) fn uninstalled(&self, id: &str) -> bool {
        self.lock().retain(|info| info.id != id);
        crate::set_extension_asset_dir(&self.assets, id, None).is_some()
    }

    /// Extension `id` stands so now.
    pub(crate) fn mark(&self, id: &str, state: ExtensionState) {
        if let Some(info) = self.lock().iter_mut().find(|info| info.id == id) {
            info.state = state;
        }
    }
}
