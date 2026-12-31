//! URL schemes on Windows (`EventKind::UrlScheme`, nsh.json `schemes`): the system
//! opens `<scheme>:...` URLs with the app, and the app hears them.
//!
//! - Registration: `HKCU\Software\Classes\<scheme>` marks the scheme a URL
//!   protocol whose `shell\open\command` runs the executable with the URL as
//!   its argument. Written at startup by the release runner ([`start`]) when
//!   the command differs from what is there: the app may have moved. A scheme
//!   other apps open too (`mailto`) keeps its key, which one of them may hold:
//!   the app gets a ProgID, `<app id>.<scheme>`, and lists its capabilities in
//!   `HKCU\Software\RegisteredApplications`, so that Settings offers it under
//!   Default apps ([`register`]). The development host registers nothing. Run
//!   from an MSIX package, these writes stay in the package's own registry; the
//!   package's manifest declares the schemes and file types instead
//!   (`nsh-cli`'s `msix.rs`), and Windows starts the app with the URL or file
//!   as its argument.
//! - Launch: an argument that is a URL of one of the app's schemes goes to
//!   the root surface before its app loads ([`launch`]), whose engine applies
//!   it before the app's code first runs; the core keeps it until JS listens.
//! - One instance: the first instance of an app with schemes owns a named
//!   mutex keyed by the app id and marks its top-level window with a property
//!   ([`attach`]). A later launch with a URL finds that window, hands it the
//!   URL in a `WM_COPYDATA` and exits; the running instance fires the app
//!   root's `reopen` event (the hidden host does not show) and sends the URL,
//!   so the window the app opens or focuses for it comes to the front. A
//!   launch without a URL opens another window.
//! - Files (nsh.json `fileTypes`): `HKCU\Software\Classes\<app id>.<n>` is a
//!   ProgID per file type whose `shell\open\command` runs the executable with
//!   the file, listed under each extension's `OpenWithProgids`, so the app
//!   shows in Open With; written at startup as the schemes are. An argument
//!   that is an existing file of those types goes to the app as a `file://`
//!   URL, as a link does, and a later launch forwards it the same way.
//! - Uninstalling: what these registered goes when it runs this executable
//!   ([`unregister`], and the script of `nsh package`'s installer).
//! - Single instance (nsh.json `singleInstance`): the same mutex, made with
//!   or without schemes. A later launch, with a URL or not, hands the
//!   running instance its arguments and working directory
//!   ([`nsh_core::single_instance::SecondInstance`], JSON in a
//!   `WM_COPYDATA`) and exits before it opens a window; the running instance
//!   fires the app root's `reopen` event (the hidden host stays hidden, and
//!   the window the app opens or focuses for it comes to the front), reports
//!   the launch (`EventKind::SecondInstance`) and sends the URLs among the
//!   arguments.

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use nsh_core::{
    EventKind, EventPayload, PayloadValue, ROOT_ID, file_type::FileType,
    url_scheme::is_shared_scheme,
};
use nsh_engine::EngineControl;
use windows::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, TRUE, WPARAM,
        },
        System::{
            DataExchange::COPYDATASTRUCT,
            Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ, RRF_RT_REG_SZ, RegCloseKey,
                RegDeleteKeyValueW, RegDeleteKeyW, RegDeleteTreeW, RegGetValueW, RegOpenKeyExW,
                RegQueryInfoKeyW, RegSetKeyValueW,
            },
        },
        UI::{
            Shell::{
                DefSubclassProc, RemoveWindowSubclass, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
                SHChangeNotify, SetWindowSubclass,
            },
            WindowsAndMessaging::{
                AllowSetForegroundWindow, EnumWindows, GA_ROOT, GetAncestor, GetPropW,
                GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetPropW,
                WM_COPYDATA, WM_NCDESTROY,
            },
        },
    },
    core::{BOOL, HSTRING, PCWSTR, Result},
};

use crate::surface::Surface;

// Declared here: the `windows` crate's binding needs its `Win32_Security`
// feature for the attributes, which are always null here.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attributes: *const std::ffi::c_void, owner: BOOL, name: PCWSTR) -> HANDLE;
}

/// `COPYDATASTRUCT::dwData` of a forwarded URL ("NSHL").
const COPY_LINK: usize = 0x4E53_484C;
/// `COPYDATASTRUCT::dwData` of a forwarded launch ("NSHI"): UTF-8 JSON.
const COPY_INSTANCE: usize = 0x4E53_4849;
/// The subclass id of the window that hears forwarded URLs.
const SUBCLASS: usize = 0x4E53_484C;
/// How long a second launch looks for the first one's window, which may still
/// be opening, in steps of [`WAIT_STEP_MS`].
const WAIT_STEPS: u32 = 50;
const WAIT_STEP_MS: u64 = 100;

thread_local! {
    /// The URLs the process was started with, until the root surface exists.
    static LAUNCH: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The property that marks this app's window ([`property`]).
    static PROPERTY: RefCell<Option<HSTRING>> = const { RefCell::new(None) };
    /// The surface forwarded URLs go to.
    static SURFACE: RefCell<Option<Weak<Surface>>> = const { RefCell::new(None) };
    /// The app's schemes, which a forwarded launch's URLs are of.
    static SCHEMES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The file types the app opens, which a forwarded launch's files are of.
    static FILE_TYPES: RefCell<Vec<FileType>> = const { RefCell::new(Vec::new()) };
}

/// What [`start`] decided.
pub(crate) enum Start {
    /// This process runs the app.
    Run,
    /// The URL went to the running instance: this process exits.
    Forwarded,
}

/// Registers `schemes` and `file_types` for the app `id` named `name`,
/// reads the launch's URLs and files and, when an instance of the app
/// already runs, forwards them to it, or with `single_instance` the whole
/// launch. On the UI thread, before the window opens. Does nothing without
/// schemes, file types or `single_instance`.
pub(crate) fn start(
    id: &str,
    name: &str,
    schemes: &[String],
    file_types: &[FileType],
    single_instance: bool,
) -> Start {
    // Before the early return: an app that dropped its file types removes
    // the folder verb an earlier version wrote.
    if !cfg!(feature = "dev")
        && let Err(err) = register_folders(id, name, file_types)
    {
        log::warn!("links: cannot register the app for folders: {err}");
    }
    if schemes.is_empty() && file_types.is_empty() && !single_instance {
        return Start::Run;
    }
    SCHEMES.with(|s| *s.borrow_mut() = schemes.to_vec());
    FILE_TYPES.with(|t| *t.borrow_mut() = file_types.to_vec());
    if !cfg!(feature = "dev") {
        for scheme in schemes {
            if let Err(err) = register(id, name, scheme) {
                log::warn!("links: cannot register the scheme {scheme}: {err}");
            }
        }
        if let Err(err) = register_file_types(id, file_types) {
            log::warn!("links: cannot register the app's file types: {err}");
        }
    }
    let cwd = std::env::current_dir().ok();
    let urls: Vec<String> = std::env::args()
        .skip(1)
        .filter_map(|arg| launch_url(&arg, cwd.as_deref(), schemes, file_types))
        .collect();
    let property = property(id);
    PROPERTY.with(|p| *p.borrow_mut() = Some(property.clone()));
    let mutex = HSTRING::from(format!("Local\\nsh-app-{}", sanitize(id)));
    // SAFETY: default security, not owned, a valid name. The handle is
    // kept for the process's life (the system closes it at exit), so the
    // mutex marks the running instance.
    let first = unsafe {
        let handle = CreateMutexW(std::ptr::null(), BOOL(0), PCWSTR(mutex.as_ptr()));
        handle.is_invalid() || GetLastError() != ERROR_ALREADY_EXISTS
    };
    if !first && single_instance {
        let launch = nsh_core::single_instance::SecondInstance::current();
        let data = launch.to_json().to_string().into_bytes();
        if forward(&property, COPY_INSTANCE, &data) {
            return Start::Forwarded;
        }
        log::warn!("single instance: the running instance did not answer; opening another");
    } else if !first && !urls.is_empty() {
        let all = urls.iter().all(|url| {
            let data: Vec<u8> = url.encode_utf16().flat_map(u16::to_le_bytes).collect();
            forward(&property, COPY_LINK, &data)
        });
        if all {
            return Start::Forwarded;
        }
        log::warn!("links: the running instance did not answer; opening another");
    }
    LAUNCH.with(|l| *l.borrow_mut() = urls);
    Start::Run
}

/// The URL `arg` hands the app: a URL of one of `schemes`, or the
/// `file://` URL of an existing file of one of `file_types` or, when one of
/// them is folders, of a folder (relative to `cwd`).
fn launch_url(
    arg: &str,
    cwd: Option<&std::path::Path>,
    schemes: &[String],
    file_types: &[FileType],
) -> Option<String> {
    if matches(arg, schemes) {
        return Some(arg.to_owned());
    }
    if file_types.is_empty() || arg.starts_with('-') {
        return None;
    }
    let path = std::path::Path::new(arg);
    let path = match cwd {
        Some(cwd) if path.is_relative() => cwd.join(path),
        _ => path.to_path_buf(),
    };
    if !nsh_core::file_type::opens_path(file_types, &path) {
        return None;
    }
    url::Url::from_file_path(&path).ok().map(String::from)
}

/// Hands the URL the process was started with to `surface`, whose engine
/// applies it as it starts. Before the app is loaded.
pub(crate) fn launch(surface: &Surface) {
    let urls = LAUNCH.with(|l| std::mem::take(&mut *l.borrow_mut()));
    if !urls.is_empty() {
        surface.set_launch_links(urls);
    }
}

/// Marks `surface`'s top-level window as the app's and hears URLs forwarded
/// to it. After the app is loaded.
pub(crate) fn attach(surface: &Rc<Surface>) {
    let Some(property) = PROPERTY.with(|p| p.borrow().clone()) else {
        return;
    };
    SURFACE.with(|s| *s.borrow_mut() = Some(Rc::downgrade(surface)));
    // SAFETY: plain calls on the app's live window; the subclass removes
    // itself at `WM_NCDESTROY`.
    unsafe {
        let window = GetAncestor(surface.hwnd(), GA_ROOT);
        if SetWindowSubclass(window, Some(link_proc), SUBCLASS, 0).as_bool()
            && SetPropW(window, &property, Some(HANDLE(std::ptr::dangling_mut()))).is_err()
        {
            let _ = RemoveWindowSubclass(window, Some(link_proc), SUBCLASS);
        }
    }
}

fn send(surface: &Surface, url: String) {
    surface.control(|control| dispatch(control, url));
}

/// Reports `url` as a link the system opened the app with.
pub(crate) fn dispatch(control: &EngineControl, url: String) {
    control.dispatch_event(
        ROOT_ID,
        EventKind::UrlScheme,
        EventPayload::Map(vec![(nsh_core::url_scheme::URL, PayloadValue::Str(url))]),
    );
}

/// The app's window's messages: URLs from later launches.
unsafe extern "system" fn link_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    match msg {
        WM_COPYDATA => {
            // SAFETY: for `WM_COPYDATA`, `lparam` is a COPYDATASTRUCT the
            // sender keeps valid for the call. Any process of the desktop
            // can send one, so it may also be null.
            let Some(data) = (unsafe { (lparam.0 as *const COPYDATASTRUCT).as_ref() }) else {
                return LRESULT(0);
            };
            if data.dwData == COPY_LINK && !data.lpData.is_null() {
                // SAFETY: `cbData` bytes at `lpData`: UTF-16, as `forward`
                // sends it, but read as bytes since another sender's may
                // not be aligned.
                let bytes = unsafe {
                    std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize)
                };
                let (units, _) = bytes.as_chunks::<2>();
                let units: Vec<u16> = units.iter().map(|&u| u16::from_ne_bytes(u)).collect();
                let url = String::from_utf16_lossy(&units);
                received(hwnd, |surface| send(surface, url));
                return LRESULT(1);
            }
            if data.dwData == COPY_INSTANCE && !data.lpData.is_null() {
                // SAFETY: `cbData` bytes at `lpData`, as `forward` sends them.
                let bytes = unsafe {
                    std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize)
                };
                let launch = serde_json::from_slice(bytes)
                    .ok()
                    .and_then(|json| nsh_core::single_instance::SecondInstance::from_json(&json));
                if let Some(launch) = launch {
                    received(hwnd, |surface| relaunched(surface, launch));
                    return LRESULT(1);
                }
            }
        }
        WM_NCDESTROY => {
            // SAFETY: removes the subclass `attach` installed.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(link_proc), id);
            }
        }
        _ => {}
    }
    // SAFETY: default handling of the subclassed window.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// A later launch of a single-instance app: reports it, then sends the URLs
/// of the app's schemes and the files of its types among its arguments.
fn relaunched(surface: &Surface, launch: nsh_core::single_instance::SecondInstance) {
    let cwd = (!launch.cwd.is_empty()).then(|| std::path::PathBuf::from(&launch.cwd));
    let urls: Vec<String> = SCHEMES.with(|schemes| {
        FILE_TYPES.with(|types| {
            let (schemes, types) = (schemes.borrow(), types.borrow());
            launch
                .args
                .iter()
                .filter_map(|arg| launch_url(arg, cwd.as_deref(), &schemes, &types))
                .collect()
        })
    });
    let payload = launch.to_payload();
    surface.control(|control| {
        control.dispatch_event(ROOT_ID, EventKind::SecondInstance, payload);
    });
    for url in urls {
        send(surface, url);
    }
}

/// A URL or a launch from a later launch: lets the window the app opens for it
/// come to the front ([`crate::notifications::user_called`]), fires the app
/// root's `reopen` (the host stays hidden; the app opens or focuses the window
/// it wants) and hands `deliver` the surface.
fn received(_window: HWND, deliver: impl FnOnce(&Surface)) {
    let surface = SURFACE.with(|s| s.borrow().as_ref().and_then(Weak::upgrade));
    // The host is not a user window: the app root's `reopen` listeners
    // decide which window to open or focus.
    match surface {
        Some(surface) => {
            crate::notifications::user_called();
            surface.control(|control| {
                control.dispatch_event(
                    ROOT_ID,
                    EventKind::Window,
                    nsh_core::EventPayload::Window(Box::new(
                        nsh_core::desktop::WindowEvent::Reopen,
                    )),
                );
            });
            deliver(&surface)
        }
        None => log::warn!("links: a launch arrived without a window to take it"),
    }
}

/// Sends `data` of the `kind` to the window marked with `property`, waiting
/// for it while the running instance may still be opening it. `true` when
/// it took it.
fn forward(property: &HSTRING, kind: usize, data: &[u8]) -> bool {
    for step in 0..WAIT_STEPS {
        if let Some(window) = find(property) {
            let copy = COPYDATASTRUCT {
                dwData: kind,
                cbData: data.len() as u32,
                lpData: data.as_ptr() as *mut _,
            };
            let mut result = 0usize;
            // SAFETY: plain calls; `copy` and `data` outlive the synchronous
            // send.
            let sent = unsafe {
                let mut pid = 0u32;
                GetWindowThreadProcessId(window, Some(&mut pid as *mut u32));
                let _ = AllowSetForegroundWindow(pid);
                SendMessageTimeoutW(
                    window,
                    WM_COPYDATA,
                    WPARAM(0),
                    LPARAM(&copy as *const COPYDATASTRUCT as isize),
                    SMTO_ABORTIFHUNG,
                    5000,
                    Some(&mut result as *mut usize),
                )
            };
            return sent.0 != 0 && result == 1;
        }
        if step + 1 < WAIT_STEPS {
            std::thread::sleep(std::time::Duration::from_millis(WAIT_STEP_MS));
        }
    }
    false
}

/// The top-level window with `property`, if any.
fn find(property: &HSTRING) -> Option<HWND> {
    struct Search<'a> {
        property: &'a HSTRING,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(window: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` is the `Search` below, alive during the call.
        let search = unsafe { &mut *(lparam.0 as *mut Search<'_>) };
        // SAFETY: a plain read of a window's property.
        if !unsafe { GetPropW(window, search.property) }.is_invalid() {
            search.found = Some(window);
            return BOOL(0);
        }
        TRUE
    }
    let mut search = Search {
        property,
        found: None,
    };
    // SAFETY: `each` only uses `search`, which outlives the enumeration.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut search as *mut Search<'_> as isize)) };
    search.found
}

/// The window property naming the app `id`.
fn property(id: &str) -> HSTRING {
    HSTRING::from(format!("nsh.app.{}", sanitize(id)))
}

/// `id` with only characters safe in kernel object, property and registry
/// key names. The uninstaller `nsh package` makes names the same keys
/// (`registry_name` in `nsh-cli`'s `windows.rs`).
fn sanitize(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Whether `arg` is a URL of one of `schemes` (compared ignoring case, as
/// schemes are).
fn matches(arg: &str, schemes: &[String]) -> bool {
    let Some((scheme, _)) = arg.split_once(':') else {
        return false;
    };
    let valid = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid && schemes.iter().any(|s| s.eq_ignore_ascii_case(scheme))
}

/// The key of `Software\Classes` whose command opens the links of `scheme`:
/// the scheme's own, or, for one other apps open too, a ProgID of the app
/// `id`. The uninstaller `nsh package` makes names the same (`nsh-cli`'s
/// `windows.rs`).
fn link_class(id: &str, scheme: &str) -> String {
    if is_shared_scheme(scheme) {
        format!("{}.{scheme}", sanitize(id))
    } else {
        scheme.to_owned()
    }
}

/// The key that lists the apps the user can choose from in Settings, under
/// Default apps: a value per app, named by its id, with the path of its
/// capabilities. `ms-settings:defaultapps?registeredAppUser=<value>` opens
/// the app's page.
const REGISTERED_APPLICATIONS: &str = "Software\\RegisteredApplications";

/// Registers `scheme` for this executable under the current user, when its
/// command is not this executable's already. Of a scheme other apps open
/// too, the app `id` becomes one the user can choose.
fn register(id: &str, name: &str, scheme: &str) -> Result<()> {
    let exe = std::env::current_exe().map_err(|_| windows::core::Error::from_thread())?;
    let class = link_class(id, scheme);
    let key = format!("Software\\Classes\\{class}");
    let command_key = format!("{key}\\shell\\open\\command");
    let command = format!("\"{}\" \"%1\"", exe.display());
    if read_value(&command_key, None).as_deref() == Some(command.as_str()) {
        return Ok(());
    }
    let icon = format!("{},0", exe.display());
    let shared = is_shared_scheme(scheme);
    set_value(&key, None, &format!("URL:{name}"))?;
    set_value(&key, Some("URL Protocol"), "")?;
    set_value(&format!("{key}\\DefaultIcon"), None, &icon)?;
    if shared {
        let capabilities = format!("{key}\\Capabilities");
        let associations = format!("{capabilities}\\UrlAssociations");
        set_value(&capabilities, Some("ApplicationName"), name)?;
        // Windows leaves out an app without one.
        set_value(&capabilities, Some("ApplicationDescription"), name)?;
        set_value(&capabilities, Some("ApplicationIcon"), &icon)?;
        set_value(&associations, Some(scheme), &class)?;
        set_value(REGISTERED_APPLICATIONS, Some(&sanitize(id)), &capabilities)?;
    }
    set_value(&command_key, None, &command)?;
    if shared {
        // SAFETY: the event takes no items.
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
    Ok(())
}

/// Registers each of `file_types` as a ProgID of the app `id`
/// (`<id>.<n>`), opened by this executable, and lists it under its
/// extensions' `OpenWithProgids`; the ProgID is written again when its
/// command is not this executable's.
fn register_file_types(id: &str, file_types: &[FileType]) -> Result<()> {
    if file_types.is_empty() {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|_| windows::core::Error::from_thread())?;
    let command = format!("\"{}\" \"%1\"", exe.display());
    for (n, file_type) in file_types.iter().enumerate() {
        let prog_id = format!("{}.{}", sanitize(id), n + 1);
        let key = format!("Software\\Classes\\{prog_id}");
        let command_key = format!("{key}\\shell\\open\\command");
        // Cheap and idempotent: an extension added since is listed too.
        for extension in &file_type.extensions {
            set_value(
                &format!("Software\\Classes\\.{extension}\\OpenWithProgids"),
                Some(&prog_id),
                "",
            )?;
        }
        if read_value(&command_key, None).as_deref() == Some(command.as_str()) {
            continue;
        }
        set_value(&key, None, &file_type.name)?;
        set_value(
            &format!("{key}\\DefaultIcon"),
            None,
            &format!("{},0", exe.display()),
        )?;
        set_value(&command_key, None, &command)?;
    }
    Ok(())
}

/// The key of the app `id`'s verb on folders' context menu.
fn folder_verb_key(id: &str) -> String {
    format!("Software\\Classes\\Directory\\shell\\{}", sanitize(id))
}

/// Adds "Open with <name>" to folders' context menu in Explorer
/// (`Directory\shell\<id>`), running this executable with the folder, when
/// one of `file_types` is folders ([`FileType::is_folder`]); written again
/// when its command is not this executable's. Without a folder type, removes
/// the verb when this executable wrote it, so an app that stops opening
/// folders leaves no entry that does nothing.
fn register_folders(id: &str, name: &str, file_types: &[FileType]) -> Result<()> {
    let exe = std::env::current_exe().map_err(|_| windows::core::Error::from_thread())?;
    let command = format!("\"{}\" \"%1\"", exe.display());
    let key = folder_verb_key(id);
    let command_key = format!("{key}\\command");
    let current = read_value(&command_key, None);
    if !file_types.iter().any(FileType::is_folder) {
        if current.as_deref() == Some(command.as_str()) {
            // SAFETY: a valid key name under the current user's hive.
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) }.ok()?;
        }
        return Ok(());
    }
    if current.as_deref() == Some(command.as_str()) {
        return Ok(());
    }
    set_value(&key, None, &format!("Open with {name}"))?;
    set_value(&key, Some("Icon"), &format!("{},0", exe.display()))?;
    set_value(&command_key, None, &command)
}

/// Removes what [`register`], [`register_file_types`] and
/// [`register_folders`] wrote for the app `id`, where the command runs this
/// executable: another copy of the app, or an app that has taken over a
/// scheme, keeps its own. `run_app` does it for
/// [`UNREGISTER_ARG`](nsh_core::notifications::windows_registry::UNREGISTER_ARG).
/// The installer `nsh package` makes removes the same keys (`nsh-cli`'s
/// `windows.rs`).
pub(crate) fn unregister(id: &str, schemes: &[String], file_types: &[FileType]) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let command = format!("\"{}\" \"%1\"", exe.display());
    // Whether `key` was this executable's, and is gone.
    let forget = |key: &str, verb: &str| {
        let ours = read_value(&format!("{key}{verb}"), None)
            .is_some_and(|current| current.eq_ignore_ascii_case(&command));
        if ours {
            // SAFETY: a valid key name under the current user's hive.
            let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
            if status.is_err() {
                log::warn!("links: cannot remove {key}: {status:?}");
            }
        }
        ours
    };
    for scheme in schemes {
        let class = link_class(id, scheme);
        let removed = forget(
            &format!("Software\\Classes\\{class}"),
            "\\shell\\open\\command",
        );
        if removed && is_shared_scheme(scheme) {
            // SAFETY: valid names; a value already gone is fine.
            let _ = unsafe {
                RegDeleteKeyValueW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(REGISTERED_APPLICATIONS),
                    &HSTRING::from(sanitize(id)),
                )
            };
        }
    }
    for (n, file_type) in file_types.iter().enumerate() {
        let prog_id = format!("{}.{}", sanitize(id), n + 1);
        if !forget(
            &format!("Software\\Classes\\{prog_id}"),
            "\\shell\\open\\command",
        ) {
            continue;
        }
        for extension in &file_type.extensions {
            let key = format!("Software\\Classes\\.{extension}");
            let list = format!("{key}\\OpenWithProgids");
            // SAFETY: valid names; a value already gone is fine.
            let _ = unsafe {
                RegDeleteKeyValueW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(&list),
                    &HSTRING::from(&prog_id),
                )
            };
            // Other apps' ProgIDs, and what else the extension has, stay.
            remove_empty_key(&list);
            remove_empty_key(&key);
        }
    }
    forget(&folder_verb_key(id), "\\command");
}

/// Removes `key` under `HKEY_CURRENT_USER` when it holds no value and no key.
fn remove_empty_key(key: &str) {
    let name = HSTRING::from(key);
    let mut opened = HKEY::default();
    // SAFETY: a valid name; the key opened is closed below.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &name, None, KEY_READ, &mut opened) }.is_err() {
        return;
    }
    let (mut keys, mut values) = (0u32, 0u32);
    // SAFETY: the key is open, and the counts outlive the call.
    let counted = unsafe {
        RegQueryInfoKeyW(
            opened,
            None,
            None,
            None,
            Some(&mut keys),
            None,
            None,
            Some(&mut values),
            None,
            None,
            None,
            None,
        )
    };
    // SAFETY: opened above, closed once.
    let _ = unsafe { RegCloseKey(opened) };
    if counted.is_ok() && keys == 0 && values == 0 {
        // SAFETY: a valid name.
        let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, &name) };
    }
}

/// The string value `name` (`None`: the default one) of `key` under
/// `HKEY_CURRENT_USER`.
fn read_value(key: &str, name: Option<&str>) -> Option<String> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name.unwrap_or_default()));
    let mut size = 0u32;
    // SAFETY: asks for the size only.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let mut data = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: `data` holds `size` bytes.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            RRF_RT_REG_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let len = data.iter().position(|&u| u == 0).unwrap_or(data.len());
    Some(String::from_utf16_lossy(&data[..len]))
}

/// Sets a string under `HKEY_CURRENT_USER`, making the key when missing.
fn set_value(key: &str, name: Option<&str>, value: &str) -> Result<()> {
    let data: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let name = name.map(HSTRING::from);
    // SAFETY: valid strings, and `data` with its length in bytes.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            name.as_ref()
                .map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr())),
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
    }
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_of_the_apps_schemes_match() {
        let schemes = ["myapp".to_owned()];
        assert!(matches("myapp://open?x=1", &schemes));
        assert!(matches("MyApp:item/2", &schemes));
        assert!(!matches("other://x", &schemes));
        assert!(!matches("-ToastActivated", &schemes));
        assert!(!matches("C:\\path", &schemes));
    }

    #[test]
    fn files_of_the_apps_types_are_file_urls() {
        let dir = std::env::temp_dir().join(format!("nsh-links-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("clip.mp4"), b"").unwrap();
        std::fs::write(dir.join("notes.txt"), b"").unwrap();
        let types = nsh_core::file_type::file_types_from_json(
            &serde_json::json!([{ "name": "Video", "extensions": ["mp4"] }]),
        );
        let url = launch_url("clip.mp4", Some(&dir), &[], &types).unwrap();
        assert!(
            url.starts_with("file:///") && url.ends_with("/clip.mp4"),
            "{url}"
        );
        assert_eq!(launch_url("notes.txt", Some(&dir), &[], &types), None);
        assert_eq!(launch_url("missing.mp4", Some(&dir), &[], &types), None);
        assert_eq!(launch_url("clip.mp4", Some(&dir), &[], &[]), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn folders_are_file_urls_only_when_declared() {
        let dir = std::env::temp_dir().join(format!("nsh-links-dir-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("project")).unwrap();
        let video = nsh_core::file_type::file_types_from_json(
            &serde_json::json!([{ "name": "Video", "extensions": ["mp4"] }]),
        );
        let folders = nsh_core::file_type::file_types_from_json(&serde_json::json!([
            { "name": "Video", "extensions": ["mp4"] },
            { "name": "Folder", "contentTypes": ["public.folder"], "mimeTypes": ["inode/directory"] },
        ]));
        assert_eq!(launch_url("project", Some(&dir), &[], &video), None);
        let url = launch_url("project", Some(&dir), &[], &folders).unwrap();
        assert!(
            url.starts_with("file:///") && url.ends_with("/project"),
            "{url}"
        );
        assert_eq!(
            folder_verb_key("com.example app"),
            "Software\\Classes\\Directory\\shell\\com.example_app"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unregistering_removes_only_what_runs_this_executable() {
        let id = format!("com.example.nsh test {}", std::process::id());
        let name = format!("nsh-test-{}", std::process::id());
        let taken = format!("{name}-taken");
        let (note, shared) = (format!("{name}-note"), format!("{name}-shared"));
        let types = nsh_core::file_type::file_types_from_json(&serde_json::json!([
            { "name": "Note", "extensions": [note, shared] },
            { "name": "Folder", "contentTypes": ["public.folder"] },
        ]));
        let schemes = [name.clone(), taken.clone()];
        for scheme in &schemes {
            register(&id, "Test", scheme).unwrap();
        }
        register_file_types(&id, &types).unwrap();
        register_folders(&id, "Test", &types).unwrap();
        let class = |key: &str| format!("Software\\Classes\\{key}");
        let command = class(&format!("{taken}\\shell\\open\\command"));
        let other = "\"C:\\other.exe\" \"%1\"";
        set_value(&command, None, other).unwrap();
        let list = class(&format!(".{shared}\\OpenWithProgids"));
        set_value(&list, Some("other.1"), "").unwrap();

        unregister(&id, &schemes, &types);

        let exists = |key: &str| {
            let mut opened = HKEY::default();
            // SAFETY: a valid name; the key opened is closed.
            unsafe {
                let found = RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(key),
                    None,
                    KEY_READ,
                    &mut opened,
                )
                .is_ok();
                if found {
                    let _ = RegCloseKey(opened);
                }
                found
            }
        };
        let gone = [
            class(&name),
            class(&format!("{}.1", sanitize(&id))),
            class(&format!("{}.2", sanitize(&id))),
            class(&format!(".{note}")),
            folder_verb_key(&id),
        ];
        let left: Vec<_> = gone.iter().filter(|key| exists(key)).cloned().collect();
        let kept = read_value(&command, None);
        let listed = exists(&list);
        for key in gone
            .into_iter()
            .chain([class(&taken), class(&format!(".{shared}"))])
        {
            // SAFETY: the test's own keys.
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
        }
        assert!(left.is_empty(), "left {left:?}");
        assert_eq!(kept.as_deref(), Some(other));
        assert!(listed);
    }

    #[test]
    fn a_shared_scheme_makes_the_app_one_to_choose_from() {
        let id = format!("com.example.nsh test {}", std::process::id());
        let app = sanitize(&id);
        let command_key = |class: &str| format!("Software\\Classes\\{class}\\shell\\open\\command");
        // The app that opens the links now, if any.
        let current = || {
            let key = "Software\\Classes\\mailto";
            (
                read_value(key, None),
                read_value(&command_key("mailto"), None),
            )
        };
        let before = current();
        register(&id, "Post", "mailto").unwrap();
        let after = current();
        let capabilities = read_value(REGISTERED_APPLICATIONS, Some(&app)).unwrap_or_default();
        let description = read_value(&capabilities, Some("ApplicationDescription"));
        let class = read_value(&format!("{capabilities}\\UrlAssociations"), Some("mailto"));
        let command = class
            .as_deref()
            .and_then(|c| read_value(&command_key(c), None));
        unregister(&id, &["mailto".to_owned()], &[]);

        let exe = std::env::current_exe().unwrap();
        assert_eq!(after, before);
        assert_eq!(description.as_deref(), Some("Post"));
        assert_eq!(class, Some(format!("{app}.mailto")));
        assert_eq!(command, Some(format!("\"{}\" \"%1\"", exe.display())));
        assert_eq!(read_value(REGISTERED_APPLICATIONS, Some(&app)), None);
        assert_eq!(
            read_value(&command_key(&format!("{app}.mailto")), None),
            None
        );
        assert_eq!(read_value(&capabilities, Some("ApplicationName")), None);
    }

    #[test]
    fn names_are_sanitized() {
        assert_eq!(sanitize("com.example.app"), "com.example.app");
        assert_eq!(sanitize("a\\b c"), "a_b_c");
    }

    struct AttachedHost {
        view: Rc<crate::app::AppView>,
    }

    impl AttachedHost {
        fn new(id: &str) -> Self {
            let view = crate::app::AppView::new(
                None,
                crate::AppOptions {
                    skip_taskbar: true,
                    ..Default::default()
                },
            )
            .unwrap();
            PROPERTY.with(|p| *p.borrow_mut() = Some(property(id)));
            attach(view.surface());
            Self { view }
        }

        fn hwnd(&self) -> HWND {
            self.view.hwnd()
        }

        fn surface(&self) -> &Rc<Surface> {
            self.view.surface()
        }
    }

    impl Drop for AttachedHost {
        fn drop(&mut self) {
            crate::app_window::close_all(self.view.surface());
            // SAFETY: destroys the test's own window, whose `WM_NCDESTROY`
            // removes the subclass installed by `attach`.
            let _ =
                unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.view.hwnd()) };
            PROPERTY.with(|p| *p.borrow_mut() = None);
            SURFACE.with(|s| *s.borrow_mut() = None);
            SCHEMES.with(|s| s.borrow_mut().clear());
            FILE_TYPES.with(|t| t.borrow_mut().clear());
            LAUNCH.with(|l| l.borrow_mut().clear());
            let _ = crate::notifications::take_front(std::time::Instant::now());
        }
    }

    fn send_copy_data(hwnd: HWND, copy: Option<&COPYDATASTRUCT>) -> LRESULT {
        let lparam = copy.map_or(LPARAM(0), |c| LPARAM(c as *const COPYDATASTRUCT as isize));
        // SAFETY: synchronous `WM_COPYDATA` to the test's own subclassed
        // window; `copy` outlives the call.
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                hwnd,
                WM_COPYDATA,
                Some(WPARAM(0)),
                Some(lparam),
            )
        }
    }

    fn instance_payload(args: Vec<String>) -> Vec<u8> {
        nsh_core::single_instance::SecondInstance::new(args, "")
            .to_json()
            .to_string()
            .into_bytes()
    }

    fn link_payload(url: &str) -> Vec<u8> {
        url.encode_utf16().flat_map(u16::to_ne_bytes).collect()
    }

    fn has_visible_style(hwnd: HWND) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongPtrW, WS_VISIBLE};
        // SAFETY: plain style query on the live test window.
        unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0 }
    }

    /// Another process has the keyboard when a second launch or URL is
    /// forwarded: the window the app opens for it takes the front, once and
    /// only soon after; invalid `WM_COPYDATA` messages grant nothing.
    #[test]
    fn a_forwarded_launch_brings_the_next_window_to_the_front_once() {
        use std::time::Instant;

        use crate::notifications::{CALLED_LIFETIME, take_front};

        std::thread::spawn(|| {
            let host = AttachedHost::new("com.example.nsh.forwarded.token");
            let hwnd = host.hwnd();

            assert!(!take_front(Instant::now()));

            // Null `COPYDATASTRUCT`, unknown tag, null buffer and invalid
            // `COPY_INSTANCE` payloads must not grant the foreground token.
            assert_eq!(send_copy_data(hwnd, None), LRESULT(0));
            assert!(!take_front(Instant::now()));

            let payload = instance_payload(vec!["--open".into()]);
            let unknown = COPYDATASTRUCT {
                dwData: 0x1234_5678,
                cbData: payload.len() as u32,
                lpData: payload.as_ptr() as *mut _,
            };
            assert_eq!(send_copy_data(hwnd, Some(&unknown)), LRESULT(0));
            assert!(!take_front(Instant::now()));

            for kind in [COPY_LINK, COPY_INSTANCE] {
                let empty = COPYDATASTRUCT {
                    dwData: kind,
                    cbData: 0,
                    lpData: std::ptr::null_mut(),
                };
                assert_eq!(send_copy_data(hwnd, Some(&empty)), LRESULT(0));
                assert!(!take_front(Instant::now()));
            }

            for bad in [b"".as_slice(), b"not json".as_slice()] {
                let invalid = COPYDATASTRUCT {
                    dwData: COPY_INSTANCE,
                    cbData: bad.len() as u32,
                    lpData: bad.as_ptr() as *mut _,
                };
                assert_eq!(send_copy_data(hwnd, Some(&invalid)), LRESULT(0));
                assert!(!take_front(Instant::now()));
            }

            // A valid forwarded URL grants the token once.
            let link = link_payload("myapp://open?x=1");
            let copy = COPYDATASTRUCT {
                dwData: COPY_LINK,
                cbData: link.len() as u32,
                lpData: link.as_ptr() as *mut _,
            };
            assert_eq!(send_copy_data(hwnd, Some(&copy)), LRESULT(1));
            assert!(take_front(Instant::now()));
            assert!(!take_front(Instant::now()));

            // A valid forwarded single-instance launch grants the token once.
            let copy = COPYDATASTRUCT {
                dwData: COPY_INSTANCE,
                cbData: payload.len() as u32,
                lpData: payload.as_ptr() as *mut _,
            };
            assert_eq!(send_copy_data(hwnd, Some(&copy)), LRESULT(1));
            assert!(take_front(Instant::now()));
            assert!(!take_front(Instant::now()));

            // The token expires if no window opens for the forwarded launch.
            assert_eq!(send_copy_data(hwnd, Some(&copy)), LRESULT(1));
            assert!(!take_front(Instant::now() + CALLED_LIFETIME * 2));
            assert!(!take_front(Instant::now()));

            // Without a live surface, `received` grants no token.
            SURFACE.with(|s| *s.borrow_mut() = None);
            received(hwnd, |_| unreachable!("no surface"));
            assert!(!take_front(Instant::now()));
        })
        .join()
        .unwrap();
    }

    /// A window opened or re-shown in response to a forwarded launch consumes
    /// the foreground token in normal mode.
    #[test]
    fn a_window_opened_or_reshown_after_a_forwarded_launch_consumes_the_front_token() {
        use std::time::Instant;

        use nsh_core::desktop::{DesktopCommand, WindowRequest};
        use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

        use crate::notifications::take_front;

        std::thread::spawn(|| {
            let host = AttachedHost::new("com.example.nsh.forwarded.show");
            let surface = host.surface();

            // 1. Opening a new AppWindow after a forwarded launch consumes the
            // foreground token on `first_show`.
            let payload = instance_payload(vec![]);
            let copy = COPYDATASTRUCT {
                dwData: COPY_INSTANCE,
                cbData: payload.len() as u32,
                lpData: payload.as_ptr() as *mut _,
            };
            assert_eq!(send_copy_data(host.hwnd(), Some(&copy)), LRESULT(1));

            let hwnd = crate::app_window::tests::open_test_window(surface, 7, None);
            // SAFETY: delivers the test window's own first-show message.
            unsafe { SendMessageW(hwnd, crate::window::WM_NSH_SHOW, None, None) };
            assert!(has_visible_style(hwnd));
            assert!(
                !take_front(Instant::now()),
                "opening an AppWindow must consume the foreground token"
            );

            // 2. Re-showing a hidden AppWindow after another forwarded launch
            // also consumes the foreground token.
            crate::app_window::command(
                surface,
                7,
                None,
                &DesktopCommand::Request(WindowRequest::Hide),
            );
            assert!(!has_visible_style(hwnd));

            let link = link_payload("myapp://reopen");
            let copy = COPYDATASTRUCT {
                dwData: COPY_LINK,
                cbData: link.len() as u32,
                lpData: link.as_ptr() as *mut _,
            };
            assert_eq!(send_copy_data(host.hwnd(), Some(&copy)), LRESULT(1));

            crate::app_window::command(
                surface,
                7,
                None,
                &DesktopCommand::Request(WindowRequest::Show),
            );
            assert!(has_visible_style(hwnd));
            assert!(
                !take_front(Instant::now()),
                "re-showing a hidden AppWindow must consume the foreground token"
            );
        })
        .join()
        .unwrap();
    }

    /// Under background mode (`--background` / `--headless`), a forwarded
    /// launch must still keep opened or re-shown windows from stealing the
    /// system foreground.
    #[test]
    fn a_forwarded_launch_in_background_mode_keeps_windows_in_the_background() {
        use nsh_core::desktop::{DesktopCommand, WindowRequest};
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SendMessageW};

        // Run on a dedicated thread so `run_in_background()` isolates
        // thread-local focus state from other unit tests.
        std::thread::spawn(|| {
            crate::window::run_in_background();
            let host = AttachedHost::new("com.example.nsh.forwarded.background");
            let surface = host.surface();

            let payload = instance_payload(vec![]);
            let copy = COPYDATASTRUCT {
                dwData: COPY_INSTANCE,
                cbData: payload.len() as u32,
                lpData: payload.as_ptr() as *mut _,
            };
            assert_eq!(send_copy_data(host.hwnd(), Some(&copy)), LRESULT(1));

            let hwnd = crate::app_window::tests::open_test_window(surface, 7, None);
            // SAFETY: delivers the test window's own first-show message.
            unsafe { SendMessageW(hwnd, crate::window::WM_NSH_SHOW, None, None) };
            assert!(has_visible_style(hwnd));
            assert_eq!(crate::window::background_key(), Some(hwnd));
            // SAFETY: plain query.
            assert_ne!(
                unsafe { GetForegroundWindow() },
                hwnd,
                "opening a window on a forwarded launch in background mode must not steal focus"
            );

            crate::app_window::command(
                surface,
                7,
                None,
                &DesktopCommand::Request(WindowRequest::Hide),
            );
            assert!(!has_visible_style(hwnd));
            assert_eq!(send_copy_data(host.hwnd(), Some(&copy)), LRESULT(1));

            crate::app_window::command(
                surface,
                7,
                None,
                &DesktopCommand::Request(WindowRequest::Show),
            );
            assert!(has_visible_style(hwnd));
            assert_eq!(crate::window::background_key(), Some(hwnd));
            // SAFETY: plain query.
            assert_ne!(
                unsafe { GetForegroundWindow() },
                hwnd,
                "re-showing a window on a forwarded launch in background mode must not steal focus"
            );
        })
        .join()
        .unwrap();
    }
}
