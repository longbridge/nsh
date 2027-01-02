//! Local paths ([`nsh_core::file_dialog`]): an open or save panel
//! (`NSOpenPanel`, `NSSavePanel`), opening a file in its app (`NSWorkspace
//! openURL:`), showing it selected in Finder
//! (`activateFileViewerSelectingURLs:`) and the trash (`NSFileManager
//! trashItemAtURL:resultingItemURL:error:`, which says where the item
//! went). The panels answer as a root `FileRequest` event when they close,
//! the rest at once.
//!
//! A panel is a sheet of the surface's window while the user sees that
//! window. One hidden (a tray app's main window, `defaultVisible: false`),
//! minimized or kept off every screen would keep the sheet out of sight,
//! so the panel then shows in a window of its own, the app activated first
//! ([`crate::window::panel_window`]). `Picker.pickFiles` shows the same
//! open panel; `Picker.pickImages` (`picker.rs`) shows one of its own the
//! same way.

use std::{path::PathBuf, rc::Rc};

use block2::RcBlock;
use nsh_core::{
    EventKind, EventPayload, ROOT_ID,
    file_dialog::{self, FileFilter, FileRequest, OpenDialog, SaveDialog},
    picker::{FilePickRequest, read_picked_files},
};
use nsh_engine::EngineControl;
use objc2::{
    Message, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSError, NSString, NSURL};

use crate::surface::Surface;

/// Carries out request `id`.
pub(crate) fn request(surface: &Rc<Surface>, id: u32, request: &FileRequest) {
    let answer = match request {
        FileRequest::OpenDialog(dialog) => return pick_paths(surface, id, dialog),
        FileRequest::SaveDialog(dialog) => return save_file(surface, id, dialog),
        FileRequest::OpenPath(path) => {
            if NSWorkspace::sharedWorkspace().openURL(&file_url(path)) {
                EventPayload::file_answer(id, Vec::new())
            } else {
                EventPayload::file_failed(id, format!("no app opened `{}`", path.display()))
            }
        }
        FileRequest::RevealPath(path) => {
            // Finder reports nothing back: an item that is not there is
            // the only failure known here.
            if path.exists() {
                let urls = NSArray::from_retained_slice(&[file_url(path)]);
                NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls);
                EventPayload::file_answer(id, Vec::new())
            } else {
                EventPayload::file_failed(id, format!("`{}` does not exist", path.display()))
            }
        }
        FileRequest::MoveToTrash(path) => match trash(path) {
            Ok(went) => EventPayload::file_answer(id, went.into_iter().collect()),
            Err(error) => EventPayload::file_failed(id, error),
        },
        other => {
            log::debug!("macos: file request {other:?} is not supported");
            EventPayload::file_failed(id, "not supported")
        }
    };
    surface.event(ROOT_ID, EventKind::FileRequest, answer);
}

fn file_url(path: &std::path::Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

fn url_path(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|p| PathBuf::from(p.to_string()))
}

/// Moves `path` to the trash: where it went.
fn trash(path: &std::path::Path) -> Result<Option<PathBuf>, String> {
    let class = AnyClass::get(c"NSFileManager").ok_or("no NSFileManager")?;
    let url = file_url(path);
    let mut went: Option<Retained<NSURL>> = None;
    // SAFETY: Foundation's documented NSFileManager API; `went` is the
    // nullable out-parameter of the item's new URL.
    let result: Result<(), Retained<NSError>> = unsafe {
        let manager: Retained<AnyObject> = msg_send![class, defaultManager];
        msg_send![&manager, trashItemAtURL: &*url, resultingItemURL: Some(&mut went), error: _]
    };
    match result {
        Ok(()) => Ok(went.as_deref().and_then(url_path)),
        Err(error) => Err(error.localizedDescription().to_string()),
    }
}

fn control(surface: &Surface) -> Option<EngineControl> {
    let mut control = None;
    surface.control(|c| control = Some(c.clone()));
    control
}

/// Sets what the open and save panels share.
///
/// # Safety
///
/// `panel` is an `NSSavePanel` (or an `NSOpenPanel`), on the main thread.
unsafe fn configure(
    panel: &AnyObject,
    title: Option<&str>,
    button_label: Option<&str>,
    directory: Option<&PathBuf>,
    filters: &[FileFilter],
) {
    // SAFETY: AppKit's documented NSSavePanel API, as the caller promises.
    unsafe {
        // Sheets show no title bar: the message is what the user reads.
        if let Some(title) = title {
            let _: () = msg_send![panel, setMessage: &*NSString::from_str(title)];
        }
        if let Some(label) = button_label {
            let _: () = msg_send![panel, setPrompt: &*NSString::from_str(label)];
        }
        if let Some(directory) = directory {
            let _: () = msg_send![panel, setDirectoryURL: &*file_url(directory)];
        }
        // The panels show no filter names: they take every extension.
        let extensions = file_dialog::extensions(filters);
        if !extensions.is_empty() {
            let types: Vec<Retained<NSString>> =
                extensions.iter().map(|e| NSString::from_str(e)).collect();
            let types = NSArray::from_retained_slice(&types);
            // `allowedContentTypes` needs UniformTypeIdentifiers; the
            // extensions say the same.
            let _: () = msg_send![panel, setAllowedFileTypes: &*types];
        }
    }
}

/// Shows `panel` as a sheet of the surface's window while the user sees it,
/// else in a window of its own ([`crate::window::panel_window`]);
/// `handler` gets the panel's response, unless the app stopped first
/// ([`crate::panels`]).
///
/// # Safety
///
/// `panel` is an `NSSavePanel` (or an `NSOpenPanel`), on the main thread.
pub(crate) unsafe fn begin(
    surface: &Surface,
    panel: &AnyObject,
    handler: impl Fn(isize) + 'static,
) {
    let shown = panel.retain();
    // SAFETY: as the caller promises.
    unsafe {
        present(surface, panel, move |response| {
            // Closed with the app: no one is left to answer.
            if crate::panels::finished(&shown) {
                handler(response);
            }
        });
    }
}

/// Shows `panel` as [`begin`] does; `handler` gets every response, the one
/// [`crate::panels::close`] ends it with included.
///
/// # Safety
///
/// `panel` is an `NSSavePanel` (or an `NSOpenPanel`), on the main thread.
unsafe fn present(surface: &Surface, panel: &AnyObject, handler: impl Fn(isize) + 'static) {
    let handler = RcBlock::new(handler);
    crate::panels::track(surface, panel);
    let key = surface.key();
    let panel = panel.retain();
    crate::surface::after_batch(move || {
        // Closed with the app before it began: ended, as if cancelled
        // (`NSModalResponseCancel`), for a handler that hears every end.
        let surface = Surface::with_key(key).filter(|_| crate::panels::tracked(&panel));
        let Some(surface) = surface else {
            handler.call((0,));
            return;
        };
        // SAFETY: AppKit's documented NSSavePanel API, as the caller promises.
        unsafe {
            match crate::window::panel_window(&surface) {
                Some(window) => {
                    let _: () = msg_send![&*panel, beginSheetModalForWindow: &*window, completionHandler: &*handler];
                }
                None => {
                    let _: () = msg_send![&*panel, beginWithCompletionHandler: &*handler];
                }
            }
        }
    });
}

fn pick_paths(surface: &Rc<Surface>, id: u32, request: &OpenDialog) {
    let Some(control) = control(surface) else {
        return;
    };
    let answer = control.clone();
    let shown = open_panel(surface, request, move |paths| {
        answer.dispatch_event(
            ROOT_ID,
            EventKind::FileRequest,
            EventPayload::file_answer(id, paths),
        );
    });
    if !shown {
        control.dispatch_event(
            ROOT_ID,
            EventKind::FileRequest,
            EventPayload::file_failed(id, "no NSOpenPanel"),
        );
    }
}

/// `Picker.pickFiles`: the open panel for `request`
/// ([`FilePickRequest::dialog`]); the files picked are read on a thread of
/// their own and answer pick
/// `id` as a root `Pick` event.
pub(crate) fn pick_files(surface: &Rc<Surface>, id: u32, request: &FilePickRequest) {
    let Some(control) = control(surface) else {
        return;
    };
    let answer = move |control: EngineControl, files| {
        control.dispatch_event(ROOT_ID, EventKind::Pick, EventPayload::Picked { id, files });
    };
    let picked = control.clone();
    let asked = request.clone();
    let shown = open_panel(surface, &request.dialog(), move |paths| {
        let control = picked.clone();
        let asked = asked.clone();
        let spawned = std::thread::Builder::new()
            .name("nsh-picker".into())
            .spawn(move || answer(control, read_picked_files(&paths, &asked)));
        if let Err(e) = spawned {
            log::warn!("cannot read the picked files: {e}");
        }
    });
    if !shown {
        answer(control, Vec::new());
    }
}

/// Creates an `NSOpenPanel`, logging when AppKit returns `nil` (for example
/// when `com.apple.appkit.xpc.openAndSavePanelService` fails after an
/// in-place bundle update).
pub(crate) fn new_open_panel() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"NSOpenPanel")?;
    // SAFETY: AppKit's documented `+[NSOpenPanel openPanel]`, on the main
    // thread. Despite its nonnull header annotation, AppKit returns `nil` when
    // the XPC panel service cannot be created.
    let panel: Option<Retained<AnyObject>> = unsafe { msg_send![class, openPanel] };
    if panel.is_none() {
        log::warn!("macos: +[NSOpenPanel openPanel] returned nil");
    }
    panel
}

/// Creates an `NSSavePanel`, logging when AppKit returns `nil`.
fn new_save_panel() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"NSSavePanel")?;
    // SAFETY: AppKit's documented `+[NSSavePanel savePanel]`, on the main
    // thread. Despite its nonnull header annotation, AppKit returns `nil` when
    // the XPC panel service cannot be created.
    let panel: Option<Retained<AnyObject>> = unsafe { msg_send![class, savePanel] };
    if panel.is_none() {
        log::warn!("macos: +[NSSavePanel savePanel] returned nil");
    }
    panel
}

/// Reads `-[NSOpenPanel URLs]` as nullable to avoid panicking across an ObjC
/// completion block if AppKit returns `nil`.
///
/// # Safety
///
/// `panel` is an `NSOpenPanel` (or an object responding to `URLs` with an
/// `NSArray<NSURL> *`), on the main thread.
pub(crate) unsafe fn panel_urls(panel: &AnyObject) -> Option<Retained<NSArray<NSURL>>> {
    // SAFETY: as the caller promises.
    unsafe { msg_send![panel, URLs] }
}

/// Shows the open panel `request` says; `picked` gets the paths chosen (none
/// when cancelled). `false` when AppKit has no panel to show.
fn open_panel(
    surface: &Rc<Surface>,
    request: &OpenDialog,
    picked: impl Fn(Vec<PathBuf>) + 'static,
) -> bool {
    let Some(panel) = new_open_panel() else {
        return false;
    };
    let folders = request.kind == nsh_core::file_dialog::OpenDialogKind::Folders;
    let filters: &[FileFilter] = if folders { &[] } else { &request.filters };
    // SAFETY: AppKit's documented NSOpenPanel API, on the main thread.
    unsafe {
        let _: () = msg_send![&panel, setCanChooseFiles: !folders];
        let _: () = msg_send![&panel, setCanChooseDirectories: folders];
        let _: () = msg_send![&panel, setCanCreateDirectories: folders];
        let _: () = msg_send![&panel, setAllowsMultipleSelection: request.multiple];
        configure(
            &panel,
            request.title.as_deref(),
            request.button_label.as_deref(),
            request.directory.as_ref(),
            filters,
        );
        let chosen = panel.clone();
        begin(surface, &panel, move |response| {
            // NSModalResponseOK = 1.
            let paths = if response == 1 {
                panel_urls(&chosen)
                    .map(|urls| urls.iter().filter_map(|url| url_path(&url)).collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            picked(paths);
        });
    }
    true
}

fn save_file(surface: &Rc<Surface>, id: u32, request: &SaveDialog) {
    let Some(control) = control(surface) else {
        return;
    };
    let Some(panel) = new_save_panel() else {
        control.dispatch_event(
            ROOT_ID,
            EventKind::FileRequest,
            EventPayload::file_failed(id, "no NSSavePanel"),
        );
        return;
    };
    // SAFETY: AppKit's documented NSSavePanel API, on the main thread.
    unsafe {
        let _: () = msg_send![&panel, setCanCreateDirectories: true];
        if let Some(name) = &request.file_name {
            let _: () = msg_send![&panel, setNameFieldStringValue: &*NSString::from_str(name)];
        }
        configure(
            &panel,
            request.title.as_deref(),
            request.button_label.as_deref(),
            request.directory.as_ref(),
            &request.filters,
        );
        let chosen = panel.clone();
        begin(surface, &panel, move |response| {
            let path = if response == 1 {
                let url: Option<Retained<NSURL>> = msg_send![&chosen, URL];
                url.as_deref().and_then(url_path)
            } else {
                None
            };
            control.dispatch_event(
                ROOT_ID,
                EventKind::FileRequest,
                EventPayload::file_answer(id, path.into_iter().collect()),
            );
        });
    }
}

/// A web page's `<input type="file">` (WKUIDelegate
/// `webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:`):
/// the open panel, as a sheet of the web view's window. WebKit gets the
/// files the user chose (nil when cancelled) and hands them to the page
/// that asked, as a `FileList`: the page reads only those.
///
/// WebKit wants `complete` called exactly once: a panel the app's stop
/// closes ([`crate::panels::close`]), one that has no surface to show for,
/// or one AppKit fails to create answers nil.
pub(crate) fn web_open_panel(
    surface: Option<Rc<Surface>>,
    multiple: bool,
    folders: bool,
    complete: RcBlock<dyn Fn(*mut NSArray<NSURL>)>,
) {
    let Some((surface, panel)) = surface.and_then(|surface| Some((surface, new_open_panel()?)))
    else {
        complete.call((std::ptr::null_mut(),));
        return;
    };
    // SAFETY: AppKit's documented NSOpenPanel API, on the main thread (the
    // web view's UI delegate runs there).
    unsafe {
        let _: () = msg_send![&panel, setCanChooseFiles: true];
        let _: () = msg_send![&panel, setCanChooseDirectories: folders];
        let _: () = msg_send![&panel, setCanCreateDirectories: false];
        let _: () = msg_send![&panel, setAllowsMultipleSelection: multiple];
        let chosen = panel.clone();
        present(&surface, &panel, move |response| {
            // Closed with the app (no longer tracked): nil, the page gets
            // nothing. NSModalResponseOK = 1.
            let ours = crate::panels::finished(&chosen);
            let urls = if ours && response == 1 {
                panel_urls(&chosen)
            } else {
                None
            };
            let urls = urls
                .as_ref()
                .map_or(std::ptr::null_mut(), |u| Retained::as_ptr(u).cast_mut());
            complete.call((urls,));
        });
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, path::Path};

    use objc2::{
        AnyThread, DeclaredClass, define_class,
        runtime::{Imp, Method, Sel},
        sel,
    };
    use objc2_foundation::NSObject;

    use super::*;

    extern "C-unwind" fn nil_panel(_: &AnyClass, _: Sel) -> *mut AnyObject {
        std::ptr::null_mut()
    }

    struct NilPanels([(&'static Method, Imp); 2]);

    impl NilPanels {
        fn install() -> Self {
            let open = AnyClass::get(c"NSOpenPanel")
                .expect("NSOpenPanel")
                .class_method(sel!(openPanel))
                .expect("+[NSOpenPanel openPanel]");
            let save = AnyClass::get(c"NSSavePanel")
                .expect("NSSavePanel")
                .class_method(sel!(savePanel))
                .expect("+[NSSavePanel savePanel]");
            // SAFETY: `nil_panel` matches the class factory signature and the
            // test holds `test_appkit::lock()`, so no other test calls AppKit
            // while the implementations are replaced.
            unsafe {
                let imp: Imp = std::mem::transmute(
                    nil_panel as extern "C-unwind" fn(&AnyClass, Sel) -> *mut AnyObject,
                );
                Self([
                    (open, open.set_implementation(imp)),
                    (save, save.set_implementation(imp)),
                ])
            }
        }
    }

    impl Drop for NilPanels {
        fn drop(&mut self) {
            for (method, imp) in self.0 {
                // SAFETY: Restores the method's original implementation.
                unsafe { method.set_implementation(imp) };
            }
        }
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "NshTestPanelUrls"]
        #[ivars = Option<Retained<NSArray<NSURL>>>]
        struct PanelUrlsProbe;

        impl PanelUrlsProbe {
            #[unsafe(method(URLs))]
            fn urls(&self) -> *mut NSArray<NSURL> {
                self.ivars()
                    .as_ref()
                    .map_or(std::ptr::null_mut(), |urls| {
                        Retained::as_ptr(urls).cast_mut()
                    })
            }
        }
    );

    #[test]
    fn nil_open_and_save_panels_return_none() {
        let _appkit = crate::test_appkit::lock();
        let _nil = NilPanels::install();
        assert!(new_open_panel().is_none());
        assert!(new_save_panel().is_none());
    }

    #[test]
    fn panel_urls_handles_nil_and_non_nil() {
        let _appkit = crate::test_appkit::lock();
        let nil_probe = PanelUrlsProbe::alloc().set_ivars(None);
        // SAFETY: NSObject's designated initializer.
        let nil_probe: Retained<PanelUrlsProbe> = unsafe { msg_send![super(nil_probe), init] };
        // SAFETY: `nil_probe` responds to `URLs` on the locked AppKit thread.
        assert!(unsafe { panel_urls(nil_probe.as_ref()) }.is_none());

        let expected = NSArray::from_retained_slice(&[file_url(Path::new("/tmp/a.txt"))]);
        let some_probe = PanelUrlsProbe::alloc().set_ivars(Some(expected));
        // SAFETY: NSObject's designated initializer.
        let some_probe: Retained<PanelUrlsProbe> = unsafe { msg_send![super(some_probe), init] };
        // SAFETY: `some_probe` responds to `URLs` on the locked AppKit thread.
        let urls = unsafe { panel_urls(some_probe.as_ref()) }.expect("expected URLs array");
        let paths: Vec<_> = urls.iter().filter_map(|url| url_path(&url)).collect();
        assert_eq!(paths, vec![PathBuf::from("/tmp/a.txt")]);
    }

    #[test]
    fn web_open_panel_without_surface_calls_complete_once_with_null() {
        let calls = Rc::new(Cell::new(0usize));
        let got_null = Rc::new(Cell::new(false));
        let calls_in_block = calls.clone();
        let got_null_in_block = got_null.clone();
        let complete = RcBlock::new(move |urls: *mut NSArray<NSURL>| {
            calls_in_block.set(calls_in_block.get() + 1);
            got_null_in_block.set(urls.is_null());
        });
        web_open_panel(None, false, false, complete);
        assert_eq!(calls.get(), 1);
        assert!(got_null.get());
    }
}
