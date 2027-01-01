//! `nsh package --target windows`: a directory with the release runner
//! renamed after the app, its icon embedded as the executable's icon
//! resource, and the bundle next to it; and the same as a `.zip`. Needs no
//! tools: the icon is written into the copied executable with Windows'
//! resource update API. The icon also goes next to the bundle as
//! `nsh\icon.ico`, which the runner shows on its windows when the
//! executable has none (packaged off Windows) and registers for its
//! notifications; the development host gets one made the same way
//! ([`host_args`]). An installer, `<stem>-setup.exe`, is compiled from the
//! directory with Inno Setup (`ISCC.exe`) when it is installed, as
//! Longbridge's desktop apps are; its script, `<stem>.iss`, is written
//! either way ([`installer`]).

use std::{
    ffi::OsString,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::Context as _;

mod resources;
#[cfg(all(test, windows, target_env = "msvc"))]
pub(crate) use resources::manifest_res;
use resources::resource_types;
pub(crate) use resources::{ensure_host_manifest, host_manifest_res};

use crate::{
    package::{AppConfig, PackageOptions},
    runtime::{self, Platform},
    ui,
};

/// The id of the icon group resource the runner's window class loads
/// (`LoadIconW(hinstance, 1)` in `nsh-platform-windows`), which Explorer
/// and the taskbar show too (the executable's first icon group).
const ICON_ID: u16 = 1;

// `MAKEINTRESOURCE` types: small integers in place of names.
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;

/// The id of the version resource: Explorer's Details tab, Task Manager's
/// description and `(Get-Item app.exe).VersionInfo` read the first one.
const VERSION_ID: u16 = 1;

/// The id of the manifest resource (`CREATEPROCESS_MANIFEST_RESOURCE_ID`),
/// the one the loader reads for the process.
const MANIFEST_ID: u16 = 1;

/// The manifest of the generated development host and the packaged runner:
/// Common-Controls 6.0 and the per-monitor v2 DPI awareness they also request
/// in code (`SetProcessDpiAwarenessContext`). The standalone host links the
/// same manifest (`crates/nsh-windows-host/windows.manifest`).
const MANIFEST: &str = include_str!("windows.manifest");

/// The sizes of the icon's images: the small and large icons at 100% to
/// 200% scaling, and Explorer's largest view.
const ICON_SIZES: [u32; 7] = [16, 20, 24, 32, 40, 48, 64];

/// The DirectX Shader Compiler and its licences, which the runtime has
/// next to its executables (`xtask dist`).
const DXC_FILES: [&str; 4] = [
    "dxcompiler.dll",
    "dxcompiler.LICENSE-LLVM.txt",
    "dxcompiler.LICENSE-MIT.txt",
    "dxcompiler.LICENSE-MS.txt",
];

/// WebView2's loader and its licence, which the runtime has next to its
/// executables (`xtask dist`).
const WEBVIEW2_LOADER_FILES: [&str; 2] = ["WebView2Loader.dll", "WebView2Loader.LICENSE.txt"];

/// The entry point a runner looks up in `WebView2Loader.dll`
/// (`nsh-platform-windows`' `native/web.rs`). Only a runner built without
/// MSVC names it, such as the prebuilt x86_64 one. With MSVC the loader is
/// linked in.
const WEBVIEW2_LOADER_ENTRY: &[u8] = b"CreateCoreWebView2EnvironmentWithOptions\0";

/// Whether `runner` starts web views through a `WebView2Loader.dll`.
fn loads_webview2_loader(runner: &[u8]) -> bool {
    runner
        .windows(WEBVIEW2_LOADER_ENTRY.len())
        .any(|w| w == WEBVIEW2_LOADER_ENTRY)
}

/// Whether the app's release runner has the `shader` feature. A Rust app
/// has no bundle to read: its runner has what Cargo built it with.
pub(crate) fn keeps_shader(
    app: Option<&crate::rust_app::RustApp>,
    config: &AppConfig,
    built: &crate::build::Built,
) -> bool {
    if let Some(app) = app
        && built.rust_root
    {
        return app.windows_runner_links_shaders();
    }
    let rust = app.map(crate::rust_app::rust_code_use).unwrap_or_default();
    crate::native_features::choose(built.native_use.as_ref(), &config.features, rust)
        .into_iter()
        .any(|c| c.feature == "shader" && c.keep)
}

/// The runtime's `dxcompiler.dll` when the app keeps the `shader` feature
/// ([`keeps_shader`]): wgpu compiles a shader view's pipeline with it, next
/// to the executable, about ten times faster than with Windows' own FXC
/// (#4763). An app without shader views is packaged without it (22 MB). `None` also when
/// the runtime has none (a checkout's, an older one): the app then
/// compiles with FXC, as before.
fn shader_compiler(
    config: &AppConfig,
    built: &crate::build::Built,
    runner: &Path,
) -> Option<std::path::PathBuf> {
    if !keeps_shader(crate::rust_app::current().as_ref(), config, built) {
        ui::debug("leave out `dxcompiler.dll`: the runner has no `shader`");
        return None;
    }
    let found = runtime_file(runner, DXC_FILES[0]);
    if found.is_none() {
        ui::debug("the runtime has no dxcompiler.dll: shader views compile with FXC");
    }
    found
}

/// The runtime's file `name`: next to `runner`, or in the runtime of
/// `NSH_RUNTIME` or of this command (a Rust app's runner is in its own
/// target directory).
fn runtime_file(runner: &Path, name: &str) -> Option<PathBuf> {
    let runtime_dir = |root: PathBuf| root.join(Platform::Windows.dir());
    [
        runner.parent().map(Path::to_path_buf),
        std::env::var_os("NSH_RUNTIME").map(|root| runtime_dir(root.into())),
        runtime::cli_exe()
            .ok()
            .and_then(|exe| Some(runtime_dir(exe.parent()?.join("../runtime")))),
    ]
    .into_iter()
    .flatten()
    .map(|dir| dir.join(name))
    .find(|file| file.is_file())
}

/// Copies `files` that are next to `first`, the first of them, into `dir`.
fn copy_beside(first: &Path, files: &[&str], dir: &Path) -> anyhow::Result<()> {
    for name in files {
        let from = first.with_file_name(name);
        if from.exists() {
            fs::copy(&from, dir.join(name)).with_context(|| format!("copy {}", from.display()))?;
        }
    }
    Ok(())
}

/// Copies `loader`, the runtime's `WebView2Loader.dll`, and its licence next
/// to the packaged executable `exe` when that needs it for its web views: it
/// loads the DLL, and the app may show one (`web_view`). Without the DLL its
/// web views are placeholders, so a runtime that lacks it is warned about.
fn add_webview2_loader(exe: &Path, web_view: bool, loader: Option<&Path>) -> anyhow::Result<()> {
    if !web_view {
        ui::debug("leave out `WebView2Loader.dll`: the app shows no web view");
        return Ok(());
    }
    let runner = fs::read(exe).with_context(|| format!("read {}", exe.display()))?;
    if !loads_webview2_loader(&runner) {
        return Ok(());
    }
    match loader {
        Some(dll) => copy_beside(
            dll,
            &WEBVIEW2_LOADER_FILES,
            exe.parent().unwrap_or(Path::new("")),
        ),
        None => {
            ui::warn(format!(
                "the runtime has no {name}: web views show a placeholder until {name} is next to the app's executable",
                name = WEBVIEW2_LOADER_FILES[0]
            ));
            Ok(())
        }
    }
}

/// The output paths of a package under `out`, all named by its
/// Windows-safe stem.
struct OutputPaths {
    stem: String,
    dir: PathBuf,
    exe: PathBuf,
    zip: PathBuf,
    zip_root: String,
    installer_script: PathBuf,
    installer: PathBuf,
    msix: PathBuf,
}

fn output_paths(out: &Path, name: &str) -> OutputPaths {
    let stem = crate::package::output_stem(name);
    let dir = out.join(&stem);
    OutputPaths {
        exe: dir.join(format!("{stem}.exe")),
        zip: out.join(format!("{stem}.zip")),
        zip_root: stem.clone(),
        installer_script: out.join(format!("{stem}.iss")),
        installer: out.join(format!("{stem}-setup.exe")),
        msix: out.join(format!("{stem}.msix")),
        stem,
        dir,
    }
}

/// A directory `<out>/<stem>`: the release runner as `<stem>.exe` (the
/// app's icon embedded), the bundle and assets in `nsh\` (where the runner
/// looks, next to itself), `nsh\app.json` (the window's title, the app's
/// id and appearance, which the window opens in, and the main window's
/// options); then the same as `<stem>.zip`.
pub(crate) fn package(
    options: &PackageOptions<'_>,
    config: &AppConfig,
    name: &str,
    id: &str,
    built: &crate::build::Built,
) -> anyhow::Result<()> {
    let mut runner = runtime::file(Platform::Windows, true)?;
    let shader_compiler = shader_compiler(config, built, &runner);
    let webview2_loader = runtime_file(&runner, WEBVIEW2_LOADER_FILES[0]);
    // A prebuilt runner with a link kit is linked again with only the
    // parts the app imports; a failure leaves the prebuilt one, with all.
    if crate::rust_app::current().is_none()
        && let Some(uses) = built.native_use.as_ref()
        && let Some(kit) = crate::runner_link::kit_for(&runner)
    {
        let mut gates = crate::native_features::part_gates(
            Some(uses),
            &config.features,
            Default::default(),
            crate::package::PackageTarget::Windows,
        );
        gates.extend(crate::rust_app::extra_link_gates());
        if let Err(e) = crate::runner_link::ensure_linker(crate::runner_link::Os::Windows, &kit) {
            ui::warn(format!("could not add the runner's linker: {e:#}"));
        }
        fs::create_dir_all(options.out)?;
        let linked = crate::runner_link::output(options.out, "nsh-windows-app.linked.exe")?;
        let step = ui::Step::start("linking the runner with the parts the app imports");
        match crate::runner_link::link(crate::runner_link::Os::Windows, &kit, &gates, &linked) {
            Ok(left_out) => {
                step.done(format!(
                    "linked the runner without {} parts",
                    left_out.len()
                ));
                ui::debug(format!("left out: {}", left_out.join(", ")));
                runner = linked;
            }
            Err(e) => {
                step.done("kept the prebuilt runner");
                ui::warn(format!(
                    "the app's own runner did not link, so it has the prebuilt one, with every part: {e:#}"
                ));
            }
        }
    }
    // A runner built for another system would package fine and then not
    // start on Windows ("not a valid application").
    let mut magic = [0; 2];
    let is_pe = fs::File::open(&runner)
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut magic))
        .is_ok_and(|()| magic == *b"MZ");
    anyhow::ensure!(is_pe, "{} is not a Windows executable", ui::path(&runner));
    let paths = output_paths(options.out, name);
    let dir = &paths.dir;
    let exe = &paths.exe;
    let step = ui::Step::start(format!("packaging {}", ui::path(dir)));
    crate::output_dir::remove(options.out, dir)?;
    let resources = dir.join("nsh");
    fs::create_dir_all(&resources)?;
    fs::copy(&runner, exe).with_context(|| format!("copy {}", runner.display()))?;
    if runner.starts_with(options.out) {
        let _ = fs::remove_file(&runner);
    }
    if let Some(dll) = &shader_compiler {
        copy_beside(dll, &DXC_FILES, dir)?;
    }
    // An app with Rust code has a runner of its own, built with web views
    // only when it may show one.
    let web_view =
        crate::rust_app::current().is_some() || crate::package::web_view_may_come(built, config);
    add_webview2_loader(exe, web_view, webview2_loader.as_deref())?;
    // A Rust app has no bundle: the runner mounts its root.
    if !built.rust_root {
        fs::write(resources.join("bundle.nshc"), &built.bytecode)?;
    }
    if let Some(json) = built.capabilities_json() {
        fs::write(resources.join("capabilities.json"), json)?;
    }
    let target = options.target.asset_target();
    crate::app_assets::copy(built.assets_for(target), &resources.join("assets"), target)?;
    let version = config.version.as_deref().unwrap_or("1.0.0");
    let info = crate::package::desktop_app_json(config, name, id, version);
    fs::write(resources.join("app.json"), info.to_string())?;
    let mut embedded = vec![(
        RT_VERSION,
        VERSION_ID,
        version_info(
            name,
            &exe_file_name(exe),
            version,
            config.build.unwrap_or(1),
        ),
    )];
    // A manifest the app linked (a `build.rs` resource script) stays.
    let has_manifest = fs::read(exe)
        .ok()
        .and_then(|bytes| resource_types(&bytes))
        .is_some_and(|types| types.contains(&RT_MANIFEST));
    if !has_manifest {
        embedded.push((RT_MANIFEST, MANIFEST_ID, MANIFEST.as_bytes().to_vec()));
    }
    if let Some(icon) = config.icon(crate::package::PackageTarget::Windows) {
        let images = icon_images(icon)?;
        fs::write(resources.join("icon.ico"), icon_file(&images))?;
        embedded.extend(
            images
                .iter()
                .enumerate()
                .map(|(index, image)| (RT_ICON, index as u16 + 1, image.data.clone())),
        );
        embedded.push((RT_GROUP_ICON, ICON_ID, icon_group(&images)));
    }
    set_resources(exe, &embedded)
        .with_context(|| format!("embed the icon and version in {}", exe.display()))?;
    let archive = &paths.zip;
    zip_dir(dir, &paths.zip_root, options.out, archive)
        .with_context(|| format!("create {}", archive.display()))?;
    crate::updater::copy_archive(config, name, &update_platform(), archive, options.out)?;
    step.done(format!(
        "packaged {} and {}",
        ui::path(dir),
        ui::path(archive)
    ));
    installer(options.out, config, name, id, version, &paths)?;
    if options.format == crate::android::Format::Msix {
        let msix = &paths.msix;
        let step = ui::Step::start(format!("packaging {}", ui::path(msix)));
        let executable = exe.file_name().unwrap().to_string_lossy().into_owned();
        let identity =
            crate::msix::Identity::new(config, name, id, executable, crate::msix::arch(exe)?)?;
        crate::msix::write(
            dir,
            &identity,
            config.icon(crate::package::PackageTarget::Windows),
            msix,
            options.sign.map(Path::new),
        )?;
        step.done(format!(
            "packaged {} ({} {})",
            ui::path(msix),
            identity.name,
            identity.version
        ));
    }
    if options.run {
        Command::new(exe)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("launch {}", exe.display()))?;
        ui::done(format!("launched {name}"));
    }
    Ok(())
}

/// Writes `<out>/<stem>.iss`, an Inno Setup script installing `dir`, and
/// compiles it to `<out>/<stem>-setup.exe` with `ISCC.exe` when Inno Setup
/// is installed (a warning says how otherwise).
///
/// The installer speaks the user's language, where that Inno Setup has it,
/// and installs for the current user, without elevation, in
/// `%LOCALAPPDATA%\Programs\<stem>`, with a Start menu shortcut (carrying
/// the app id as its AppUserModelID, which the taskbar and notifications
/// use) and an entry in Installed apps that uninstalls it. Its AppId is the
/// app's id, so a newer version installs over the older one: the upgrade
/// closes the running app, replaces the files and keeps the app's data
/// (`%APPDATA%`, `%LOCALAPPDATA%\<id>`), which the uninstaller leaves too.
/// The uninstaller removes the app's login item (`Application.setLoginItem`:
/// the value of the user's `Run` key named by the app's id) when it starts
/// this installation's executable, and the app's notification registration
/// (its AppUserModelID and toast activator keys), its links, file types and
/// folders (`schemes`, `fileTypes`) that open with this installation's
/// executable, and what `nsh.json` `windows.removeOnUninstall` names of the
/// app's data directory ([`uninstall_removes`]). It closes the running app
/// first, as the installer does.
fn installer(
    out: &Path,
    config: &AppConfig,
    name: &str,
    id: &str,
    version: &str,
    paths: &OutputPaths,
) -> anyhow::Result<()> {
    let stem = &paths.stem;
    let script_path = &paths.installer_script;
    let exe_name = exe_file_name(&paths.exe);
    let icon = paths.dir.join("nsh").join("icon.ico");
    let icon_rel = Path::new(stem.as_str()).join("nsh").join("icon.ico");
    let arch = crate::msix::arch(&paths.exe).unwrap_or("x64");
    let script = inno_script(&InnoApp {
        name,
        publisher: config
            .windows
            .publisher_display_name
            .as_deref()
            .unwrap_or(name),
        id,
        version,
        // Relative to the script, which Inno Setup resolves from its own
        // directory: the script also compiles where the package was copied,
        // packaged off Windows.
        source: stem,
        exe: &exe_name,
        setup: &format!("{stem}-setup"),
        icon: icon
            .is_file()
            .then(|| icon_rel.to_string_lossy().replace('/', "\\")),
        arch,
        removes: uninstall_removes(config, id),
        schemes: config.app_links().schemes().to_vec(),
        file_types: config.file_types(),
    })?;
    crate::output_dir::write(out, script_path, script)?;
    let Some(iscc) = find_iscc() else {
        ui::warn(format!(
            "wrote {} but not the installer: install Inno Setup (https://jrsoftware.org/isinfo.php, or `winget install JRSoftware.InnoSetup.7`) and package again, or run ISCC.exe on it",
            ui::path(script_path)
        ));
        return Ok(());
    };
    let setup = &paths.installer;
    crate::output_dir::check(out, setup)?;
    let step = ui::Step::start(format!("compiling {}", ui::path(setup)));
    let output = Command::new(&iscc)
        .arg("/Q")
        .arg(format!("/O{}", out.display()))
        .arg(script_path)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("run {}", iscc.display()))?;
    anyhow::ensure!(
        output.status.success(),
        "Inno Setup failed on {}:\n{}{}",
        script_path.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    step.done(format!("built the installer {}", ui::path(setup)));
    Ok(())
}

/// `ISCC.exe`, Inno Setup's compiler: on `PATH`, else where its installer
/// (and winget's, per user) puts it. 7 goes before 6, as it has more
/// languages (Chinese).
fn find_iscc() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for file in ["ISCC.exe", "iscc.exe", "iscc"] {
                let candidate = dir.join(file);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    for version in ["Inno Setup 7", "Inno Setup 6"] {
        for base in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
            let Some(base) = std::env::var_os(base).map(PathBuf::from) else {
                continue;
            };
            for dir in [base.join("Programs"), base] {
                let candidate = dir.join(version).join("ISCC.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// The paths `nsh.json` `windows.removeOnUninstall` names in the app's data
/// directory, as the uninstaller finds them: in `{userappdata}\<id>` (the
/// runner's `%APPDATA%\<id>`), or in `"dataDir"` (`${homeDir}` is
/// `{%USERPROFILE}`, as the runner reads it). Each is a relative path of
/// names; one that could reach outside the data directory, or that Inno
/// Setup would read as a wildcard, is left out with a warning, as a value
/// of `nsh.json` that cannot be read is (docs/dev/compatibility.md).
fn uninstall_removes(config: &AppConfig, id: &str) -> Vec<String> {
    let entries = &config.windows.remove_on_uninstall;
    if entries.is_empty() {
        return Vec::new();
    }
    // `read_config` has dropped a `"dataDir"` the runner would refuse, so
    // the runner then keeps its data where this default puts it too.
    let base = match &config.data_dir {
        None => format!(
            "{{userappdata}}\\{}",
            esc(nsh_engine::app_dir_name(Some(id)))
        ),
        Some(dir) => match dir.strip_prefix("${homeDir}") {
            Some(rest) => format!(
                "{{%USERPROFILE}}{}",
                esc(&rest.replace('/', "\\")).trim_end_matches('\\')
            ),
            None => esc(&dir.replace('/', "\\"))
                .trim_end_matches('\\')
                .to_owned(),
        },
    };
    entries
        .iter()
        .filter_map(|entry| {
            let names: Vec<&str> = entry.split(['/', '\\']).collect();
            let inside = names.iter().all(|n| {
                !n.is_empty()
                    && !n.ends_with(['.', ' '])
                    && !n.contains([':', '*', '?', '\0'])
            });
            if !inside {
                ui::warn(format!(
                    "nsh.json windows.removeOnUninstall: left out `{entry}`, which is not a path of names inside the app's data directory (no `..`, `.`, empty names, names ending in `.` or a space, drives, `*` or `?`)"
                ));
                return None;
            }
            Some(format!("{base}\\{}", esc(&names.join("\\"))))
        })
        .collect()
}

/// `value` in an Inno Setup directive value or section parameter, where
/// `{` starts a constant and `"` ends a quoted string.
fn esc(value: &str) -> String {
    value.replace('{', "{{").replace('"', "\"\"")
}

/// What the installer script is made of.
struct InnoApp<'a> {
    name: &'a str,
    /// Who publishes the app, as Settings › Apps shows it.
    publisher: &'a str,
    id: &'a str,
    version: &'a str,
    /// The packaged directory, relative to the script, installed as is.
    source: &'a str,
    /// The executable's file name in it.
    exe: &'a str,
    /// The installer's file name, without `.exe`.
    setup: &'a str,
    /// The app's `.ico`, the installer's icon too.
    icon: Option<String>,
    /// Target architecture (`"x64"` or `"arm64"`).
    arch: &'a str,
    /// What the uninstaller deletes besides the installation, as Inno
    /// Setup names it ([`uninstall_removes`]): written as is.
    removes: Vec<String>,
    /// The URL schemes the app registers (`"schemes"`, checked).
    schemes: Vec<String>,
    /// The file types the app registers (`"fileTypes"`, checked), in the
    /// order that numbers their ProgIDs.
    file_types: Vec<nsh_core::file_type::FileType>,
}

/// The app `id` in the names of its ProgIDs and folder verb: as `sanitize`
/// of `nsh-platform-windows`' `linking.rs` writes them.
fn registry_name(id: &str) -> String {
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

/// The Inno Setup script of `app`. Its values are each part of one line, so
/// one with a control character is an error.
fn inno_script(app: &InnoApp<'_>) -> anyhow::Result<String> {
    use crate::package::check_one_line;
    for (key, value) in [
        ("the app's name", app.name),
        ("the app's publisher", app.publisher),
        ("the app's id", app.id),
        ("the app's version", app.version),
        ("the package directory", app.source),
        ("the executable's name", app.exe),
        ("the installer's name", app.setup),
        ("the icon's path", app.icon.as_deref().unwrap_or_default()),
    ] {
        check_one_line(key, value)?;
    }
    for path in &app.removes {
        check_one_line(
            "a path of nsh.json windows.removeOnUninstall in the app's dataDir",
            path,
        )?;
    }
    let name = esc(app.name);
    let dir_name = esc(&crate::package::output_stem(app.name));
    let id = esc(app.id);
    let exe = esc(app.exe);
    let mut s = String::new();
    s.push_str(
        "; Made by `nsh package --target windows`; compile with Inno Setup 6 or 7 (ISCC.exe).\n",
    );
    s.push_str("[Setup]\n");
    s.push_str(&format!("AppId={id}\n"));
    s.push_str(&format!("AppName={name}\n"));
    s.push_str(&format!("AppVersion={}\n", esc(app.version)));
    s.push_str(&format!("AppVerName={name} {}\n", esc(app.version)));
    // Company names have quotes (`ООО "Ромашка"`). A directive keeps those in
    // its value as they are and loses only a pair around the whole.
    s.push_str(&format!(
        "AppPublisher=\"{}\"\n",
        app.publisher.replace('{', "{{")
    ));
    s.push_str(&format!("DefaultDirName={{autopf}}\\{dir_name}\n"));
    s.push_str(&format!("DefaultGroupName={dir_name}\n"));
    s.push_str("DisableProgramGroupPage=yes\n");
    s.push_str("DisableDirPage=auto\n");
    s.push_str("PrivilegesRequired=lowest\n");
    let inno_arch = match app.arch {
        "arm64" => "arm64",
        _ => "x64compatible",
    };
    s.push_str(&format!("ArchitecturesAllowed={inno_arch}\n"));
    s.push_str(&format!("ArchitecturesInstallIn64BitMode={inno_arch}\n"));
    s.push_str("MinVersion=10.0.17763\n");
    s.push_str(&format!("OutputBaseFilename={}\n", esc(app.setup)));
    s.push_str("Compression=lzma2\nSolidCompression=yes\nWizardStyle=modern\n");
    s.push_str("CloseApplications=force\n");
    // The language Windows is in, asked anew by each version's installer.
    s.push_str("ShowLanguageDialog=no\nUsePreviousLanguage=no\n");
    s.push_str(&format!("UninstallDisplayIcon={{app}}\\{exe}\n"));
    s.push_str(&format!("UninstallDisplayName={name}\n"));
    if let Some(icon) = &app.icon {
        s.push_str(&format!("SetupIconFile={}\n", esc(icon)));
    }
    // English and what this Inno Setup has in its `Languages` folder. Before
    // 6.7.1 it did not list them itself, and the installer is in English.
    s.push_str("\n#if Ver >= EncodeVer(6, 7, 1)\n#expr EmitLanguagesSection\n#endif\n");
    s.push_str("\n[Tasks]\n");
    s.push_str("Name: \"desktopicon\"; Description: \"{cm:CreateDesktopIcon}\"; GroupDescription: \"{cm:AdditionalIcons}\"; Flags: unchecked\n");
    // What a version has besides its executable: the bundle and assets, and
    // next to the executable the optional DirectX Shader Compiler and
    // WebView2 loader.
    let mut version = String::from("Type: filesandordirs; Name: \"{app}\\nsh\"\n");
    for file in DXC_FILES.iter().chain(&WEBVIEW2_LOADER_FILES) {
        version.push_str(&format!("Type: files; Name: \"{{app}}\\{file}\"\n"));
    }
    // The previous version's go: a file it had and this one has not must not
    // stay.
    s.push_str("\n[InstallDelete]\n");
    s.push_str(&version);
    s.push_str("\n[Files]\n");
    s.push_str(&format!(
        "Source: \"{}\\*\"; DestDir: \"{{app}}\"; Flags: ignoreversion recursesubdirs createallsubdirs\n",
        esc(app.source)
    ));
    s.push_str("\n[Icons]\n");
    s.push_str(&format!(
        "Name: \"{{autoprograms}}\\{dir_name}\"; Filename: \"{{app}}\\{exe}\"; AppUserModelID: \"{id}\"\n"
    ));
    s.push_str(&format!(
        "Name: \"{{autodesktop}}\\{dir_name}\"; Filename: \"{{app}}\\{exe}\"; AppUserModelID: \"{id}\"; Tasks: desktopicon\n"
    ));
    // The uninstaller removes by itself only what an installer put there. An
    // update (`nsh-updater`) can bring more, and may leave what it replaced,
    // in use until the app quit, for the next start.
    s.push_str("\n[UninstallDelete]\n");
    s.push_str(&version);
    s.push_str("Type: filesandordirs; Name: \"{app}\\.nsh-updater-*\"\n");
    for path in &app.removes {
        s.push_str(&format!("Type: filesandordirs; Name: \"{path}\"\n"));
    }
    s.push_str("\n[Run]\n");
    s.push_str(&format!(
        "Filename: \"{{app}}\\{exe}\"; Description: \"{{cm:LaunchProgram,{}}}\"; Flags: nowait postinstall skipifsilent\n",
        // Inside a constant, `%` escapes: `%2c` a comma, `%7b` `%7d` braces.
        app.name
            .replace('%', "%25")
            .replace(',', "%2c")
            .replace('{', "%7b")
            .replace('}', "%7d")
            .replace('"', "\"\"")
    ));
    // The login item goes with the app (`nsh-platform-windows`'
    // `login_item.rs` writes it): only when it starts this installation's
    // executable, a copy elsewhere keeping its own. Its program is read as
    // the app's `names` reads it: quoted or up to the first space or tab, `/`
    // a `\`, a verbatim `\\?\` or `\\?\UNC\` prefix dropped, case aside.
    // Pascal strings double `'`; the executable's name is outside
    // `ExpandConstant`, where `{` would start a constant.
    fn pascal(value: &str) -> String {
        value.replace('\'', "''")
    }
    let run = r"Software\Microsoft\Windows\CurrentVersion\Run";
    let (id, exe) = (pascal(app.id), pascal(app.exe));
    s.push_str("\n[Code]\n");
    s.push_str(concat!(
        "function NshExpandEnvironmentStrings(Source: String; Target: String; Size: DWORD): DWORD;\n",
        "  external 'ExpandEnvironmentStringsW@kernel32.dll stdcall';\n\n",
        "function NshExpand(const Value: String): String;\n",
        "var\n  Buffer: String;\n  Size: DWORD;\nbegin\n",
        "  Result := Value;\n",
        "  Size := NshExpandEnvironmentStrings(Value, #0, 0);\n",
        "  if Size = 0 then\n    Exit;\n",
        "  SetLength(Buffer, Size);\n",
        "  if NshExpandEnvironmentStrings(Value, Buffer, Size) > 0 then\n",
        "    Result := Copy(Buffer, 1, Size - 1);\n",
        "end;\n\n",
    ));
    // An app may put a folder with a program it comes with on the user's
    // `PATH`. Once the installation is gone, its folders lead nowhere.
    s.push_str(concat!(
        "procedure NshForgetPath(const App: String);\n",
        "var\n  Path, Kept, Folder: String;\n  Start, Size: Integer;\nbegin\n",
        "  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path) then\n    Exit;\n",
        "  Kept := Path + ';';\n",
        "  Start := 1;\n",
        "  while Start <= Length(Kept) do\n  begin\n",
        "    Size := Pos(';', Copy(Kept, Start, Length(Kept)));\n",
        "    Folder := RemoveQuotes(NshExpand(Copy(Kept, Start, Size - 1)));\n",
        // A variable may stand for several folders: never the app's alone.
        "    if (CompareText(Copy(AddBackslash(Folder), 1, Length(App)), App) = 0) and (Pos(';', Folder) = 0)\n",
        "      and not DirExists(Folder) then\n",
        "      Delete(Kept, Start, Size)\n",
        "    else\n      Start := Start + Size;\n",
        "  end;\n",
        "  Delete(Kept, Length(Kept), 1);\n",
        "  if Kept <> Path then\n",
        "    RegWriteExpandStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Kept);\n",
        "end;\n\n",
    ));
    s.push_str(concat!(
        "function NshProgram(Command: String): String;\n",
        "var\n  Quote: Integer;\nbegin\n",
        "  StringChangeEx(Command, #9, ' ', True);\n",
        "  Result := TrimLeft(Command);\n",
        "  if Copy(Result, 1, 1) = '\"' then\n  begin\n",
        "    Delete(Result, 1, 1);\n",
        "    Quote := Pos('\"', Result);\n",
        "    if Quote > 0 then\n      Result := Copy(Result, 1, Quote - 1);\n",
        "  end\n  else if Pos(' ', Result) > 0 then\n",
        "    Result := Copy(Result, 1, Pos(' ', Result) - 1);\n",
        "  StringChangeEx(Result, '/', '\\', True);\n",
        "  if CompareText(Copy(Result, 1, 8), '\\\\?\\UNC\\') = 0 then\n",
        "    Result := '\\' + Copy(Result, 8, Length(Result))\n",
        "  else if Copy(Result, 1, 4) = '\\\\?\\' then\n",
        "    Delete(Result, 1, 4);\n",
        "end;\n\n",
    ));
    // `CloseApplications` is Setup's: the uninstaller asks the Restart
    // Manager itself. `RmForceShutdown` (1), as `CloseApplications=force`:
    // an app that does not answer is ended. False when an app stays, as one
    // running as administrator does.
    s.push_str(concat!(
        "function NshRmStart(var Session: DWORD; Flags: DWORD; Key: String): DWORD;\n",
        "  external 'RmStartSession@rstrtmgr.dll stdcall uninstallonly';\n",
        "function NshRmRegister(Session: DWORD; Files: UINT; var Names: String; Apps: UINT; App: DWORD; Services: UINT; Service: DWORD): DWORD;\n",
        "  external 'RmRegisterResources@rstrtmgr.dll stdcall uninstallonly';\n",
        "function NshRmShutdown(Session: DWORD; Flags: DWORD; Status: DWORD): DWORD;\n",
        "  external 'RmShutdown@rstrtmgr.dll stdcall uninstallonly';\n",
        "function NshRmEnd(Session: DWORD): DWORD;\n",
        "  external 'RmEndSession@rstrtmgr.dll stdcall uninstallonly';\n\n",
        "function NshClose(Exe: String): Boolean;\n",
        "var\n  Session: DWORD;\n  Key: String;\nbegin\n",
        "  Result := False;\n",
        // CCH_RM_SESSION_KEY and the terminating null.
        "  SetLength(Key, 33);\n",
        "  if NshRmStart(Session, 0, Key) <> 0 then\n    Exit;\n",
        "  if NshRmRegister(Session, 1, Exe, 0, 0, 0, 0) = 0 then\n",
        "    Result := NshRmShutdown(Session, 1, 0) = 0;\n",
        "  NshRmEnd(Session);\n",
        "end;\n\n",
        // Windows does not open a running executable for writing.
        "function NshRuns(const Exe: String): Boolean;\n",
        "begin\n",
        "  Result := FileExists(Exe);\n",
        "  if Result then\n  try\n",
        "    TFileStream.Create(Exe, fmOpenReadWrite or fmShareDenyNone).Free;\n",
        "    Result := False;\n",
        "  except\n  end;\n",
        "end;\n\n",
    ));
    // The links, file types and folders the app registers when it starts
    // (`nsh-platform-windows`' `linking.rs`): a key goes when its command
    // starts this installation's executable; another copy of the app, or
    // another app that took the scheme, keeps its own.
    let links = !app.schemes.is_empty() || !app.file_types.is_empty();
    if links {
        s.push_str(concat!(
            "function NshForget(Key, Verb, Exe: String): Boolean;\n",
            "var\n  Command: String;\nbegin\n",
            "  Key := 'Software\\Classes\\' + Key;\n",
            "  Result := RegQueryStringValue(HKEY_CURRENT_USER, Key + Verb, '', Command)\n",
            "    and (CompareText(NshProgram(Command), Exe) = 0);\n",
            "  if Result then\n",
            "    RegDeleteKeyIncludingSubkeys(HKEY_CURRENT_USER, Key);\n",
            "end;\n\n",
            // Other apps' ProgIDs, and what else the extension's key has, stay.
            "procedure NshForgetExtension(Key, ProgId: String);\n",
            "begin\n",
            "  Key := 'Software\\Classes\\' + Key;\n",
            "  RegDeleteValue(HKEY_CURRENT_USER, Key + '\\OpenWithProgids', ProgId);\n",
            "  RegDeleteKeyIfEmpty(HKEY_CURRENT_USER, Key + '\\OpenWithProgids');\n",
            "  RegDeleteKeyIfEmpty(HKEY_CURRENT_USER, Key);\n",
            "end;\n\n",
        ));
    }
    s.push_str("procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);\n");
    s.push_str("var\n  Command, Exe: String;\nbegin\n");
    s.push_str("  if CurUninstallStep = usPostUninstall then\n    NshForgetPath(AddBackslash(ExpandConstant('{app}')));\n");
    s.push_str("  if CurUninstallStep <> usUninstall then\n    Exit;\n");
    s.push_str(&format!(
        "  Exe := ExpandConstant('{{app}}') + '\\{exe}';\n"
    ));
    // Before anything is removed: an uninstall the user cancels here leaves
    // the app installed whole.
    s.push_str(&format!(
        concat!(
            "  while not NshClose(Exe) and NshRuns(Exe) do\n",
            "    if SuppressibleMsgBox(FmtMessage(SetupMessage(msgUninstallAppRunningError), ['{}']), mbError, MB_OKCANCEL, IDCANCEL) <> IDOK then\n",
            "      Abort;\n",
        ),
        pascal(app.name)
    ));
    // The notification registration goes too (`nsh-platform-windows`'
    // `notifications.rs` writes it, `--nsh-unregister` removes the same
    // keys): otherwise Settings keeps listing the app and pressing an old
    // toast starts the removed executable.
    {
        use nsh_core::notifications::windows_registry;
        for key in [
            windows_registry::app_key(app.id),
            windows_registry::class_registry_key(app.id),
        ] {
            s.push_str(&format!(
                "  RegDeleteKeyIncludingSubkeys(HKEY_CURRENT_USER, '{}');\n",
                pascal(&key)
            ));
        }
    }
    // Schemes and extensions are checked: no `'` in them.
    let class = registry_name(app.id);
    for scheme in &app.schemes {
        if nsh_core::url_scheme::is_shared_scheme(scheme) {
            // The app's own ProgID, and the app among the default apps.
            s.push_str(&format!(
                concat!(
                    "  if NshForget('{class}.{scheme}', '\\shell\\open\\command', Exe) then\n",
                    "    RegDeleteValue(HKEY_CURRENT_USER, 'Software\\RegisteredApplications', '{class}');\n",
                ),
                class = class,
                scheme = scheme,
            ));
            continue;
        }
        s.push_str(&format!(
            "  NshForget('{scheme}', '\\shell\\open\\command', Exe);\n"
        ));
    }
    for (n, file_type) in app.file_types.iter().enumerate() {
        let prog_id = format!("{class}.{}", n + 1);
        let forget = format!("NshForget('{prog_id}', '\\shell\\open\\command', Exe)");
        if file_type.extensions.is_empty() {
            s.push_str(&format!("  {forget};\n"));
            continue;
        }
        s.push_str(&format!("  if {forget} then\n  begin\n"));
        for extension in &file_type.extensions {
            s.push_str(&format!(
                "    NshForgetExtension('.{extension}', '{prog_id}');\n"
            ));
        }
        s.push_str("  end;\n");
    }
    if app.file_types.iter().any(|t| t.is_folder()) {
        s.push_str(&format!(
            "  NshForget('Directory\\shell\\{class}', '\\command', Exe);\n"
        ));
    }
    s.push_str(&format!(
        "  if not RegQueryStringValue(HKEY_CURRENT_USER, '{run}', '{id}', Command) then\n    Exit;\n"
    ));
    // The value as written or expanded names it: `RegQueryStringValue` does
    // not say whether it read a `REG_SZ` value, which the app reads as
    // written (and writes), or a `REG_EXPAND_SZ` one, which the app expands.
    // So a value of either type is removed when either reading names this
    // installation; the app itself tells the two apart.
    s.push_str(concat!(
        "  if (CompareText(NshProgram(Command), Exe) = 0)\n",
        "    or (CompareText(NshProgram(NshExpand(Command)), Exe) = 0) then\n",
    ));
    s.push_str(&format!(
        "    RegDeleteValue(HKEY_CURRENT_USER, '{run}', '{id}');\nend;\n"
    ));
    // Inno Setup's preprocessor runs what is between `{#` and `}` anywhere
    // in a line, `{{#` and strings included, before the compiler reads it.
    // The script has no such expression of its own: one of a value is
    // written as an expression that gives its `{`.
    Ok(s.replace("{#", "{#\"{\"}#"))
}

/// The development host's arguments for the app `entry`: its name
/// (`--name`) and its icon (`--icon`), `nsh.json` `"icon"` made an `.ico`
/// in `work` (`.nsh`). A broken icon
/// warns and leaves the host's.
pub(crate) fn host_args(entry: &Path, work: &Path) -> anyhow::Result<Vec<OsString>> {
    let config = crate::package::read_config_or_default_on_parse_error(entry)?;
    let (name, _) = crate::package::name_and_id(entry, &config);
    let mut args = vec!["--name".into(), name.into()];
    let icon = config.icon_file(crate::package::PackageTarget::Windows, work);
    match icon {
        Err(err) => ui::warn(format!("the app's icon: {err:#}")),
        Ok(None) => {}
        Ok(Some(icon)) => {
            let ico = work.join("windows").join("icon.ico");
            match host_icon(&icon, &ico) {
                Ok(()) => args.extend(["--icon".into(), ico.into_os_string()]),
                Err(err) => ui::warn(format!("the app's icon: {err:#}")),
            }
        }
    }
    Ok(args)
}

/// Writes the app's icon (`nsh.json` `"icon"`) as `icon.ico` in a Rust
/// app's run bundle `dir`, which the runner reads as a package's
/// `nsh\icon.ico`. A broken icon warns and leaves the runner's.
/// An SVG icon is drawn as a PNG in `work` (`.nsh`) first.
pub(crate) fn write_run_icon(config: &crate::package::AppConfig, dir: &Path, work: &Path) {
    let result = config
        .icon_file(crate::package::PackageTarget::Windows, work)
        .and_then(|icon| match icon {
            Some(icon) => host_icon(&icon, &dir.join("icon.ico")),
            None => Ok(()),
        });
    if let Err(err) = result {
        ui::warn(format!("the app's icon: {err:#}"));
    }
}

/// Writes the currently selected `icon` as the `.ico` file `ico`.
fn host_icon(icon: &Path, ico: &Path) -> anyhow::Result<()> {
    // Source timestamps cannot identify the selected image: switching to an
    // older file (or restoring one) must also update the host's icon.
    let images = icon_images(icon)?;
    if let Some(dir) = ico.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(ico, icon_file(&images)).with_context(|| format!("write {}", ico.display()))
}

/// One image of an icon: its size and its data as an `RT_ICON` resource
/// and an `.ico` file hold it (a DIB, or a PNG for 256 pixels).
struct IconImage {
    size: u32,
    data: Vec<u8>,
}

/// The images of the app's icon, from its PNG: DIBs in [`ICON_SIZES`],
/// which every version of Windows reads, and a 256-pixel PNG.
fn icon_images(icon: &Path) -> anyhow::Result<Vec<IconImage>> {
    let source = image::open(icon).with_context(|| format!("read {}", icon.display()))?;
    let mut images = Vec::with_capacity(ICON_SIZES.len() + 1);
    for size in ICON_SIZES {
        let rgba = crate::icon_resize::resize_exact(&source, size, size);
        images.push(IconImage {
            size,
            data: dib(&rgba),
        });
    }
    let large = crate::icon_resize::resize_exact(&source, 256, 256);
    let mut png = Vec::new();
    large
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .context("encode the icon")?;
    images.push(IconImage {
        size: 256,
        data: png,
    });
    Ok(images)
}

/// An icon image as a DIB: a `BITMAPINFOHEADER` of twice the height (the
/// color image and the mask), the 32-bit BGRA rows bottom up, then the
/// 1-bit mask, all zeros (with 32 bits, the alpha channel decides).
fn dib(rgba: &image::RgbaImage) -> Vec<u8> {
    let (width, height) = rgba.dimensions();
    let mask_row = width.div_ceil(32) * 4;
    let mut data = Vec::with_capacity((40 + width * height * 4 + mask_row * height) as usize);
    data.extend_from_slice(&40u32.to_le_bytes());
    data.extend_from_slice(&(width as i32).to_le_bytes());
    data.extend_from_slice(&(height as i32 * 2).to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes()); // planes
    data.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
    data.extend_from_slice(&[0; 24]); // BI_RGB, sizes, resolutions, palette
    for y in (0..height).rev() {
        for x in 0..width {
            let [r, g, b, a] = rgba.get_pixel(x, y).0;
            data.extend_from_slice(&[b, g, r, a]);
        }
    }
    data.resize(data.len() + (mask_row * height) as usize, 0);
    data
}

/// An `.ico` file of `images`: an `ICONDIR`, an `ICONDIRENTRY` per image
/// (the group resource's entries, with the image's offset in the file in
/// place of its resource id), then the images.
fn icon_file(images: &[IconImage]) -> Vec<u8> {
    let header = 6 + 16 * images.len();
    let size = header + images.iter().map(|i| i.data.len()).sum::<usize>();
    let mut file = Vec::with_capacity(size);
    file.extend_from_slice(&0u16.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes()); // icons
    file.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = header;
    for image in images {
        // 0 stands for 256.
        let side = if image.size >= 256 {
            0
        } else {
            image.size as u8
        };
        file.extend_from_slice(&[side, side, 0, 0]);
        file.extend_from_slice(&1u16.to_le_bytes()); // planes
        file.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        file.extend_from_slice(&(image.data.len() as u32).to_le_bytes());
        file.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += image.data.len();
    }
    for image in images {
        file.extend_from_slice(&image.data);
    }
    file
}

/// The `RT_GROUP_ICON` resource of `images`, whose `RT_ICON` resources
/// have ids 1, 2, ...: a `GRPICONDIR` and a `GRPICONDIRENTRY` per image.
fn icon_group(images: &[IconImage]) -> Vec<u8> {
    let mut group = Vec::with_capacity(6 + 14 * images.len());
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes()); // icons
    group.extend_from_slice(&(images.len() as u16).to_le_bytes());
    for (index, image) in images.iter().enumerate() {
        // 0 stands for 256.
        let side = if image.size >= 256 {
            0
        } else {
            image.size as u8
        };
        group.extend_from_slice(&[side, side, 0, 0]);
        group.extend_from_slice(&1u16.to_le_bytes()); // planes
        group.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        group.extend_from_slice(&(image.data.len() as u32).to_le_bytes());
        group.extend_from_slice(&(index as u16 + 1).to_le_bytes());
    }
    group
}

/// The executable's file name, `App.exe`.
fn exe_file_name(exe: &Path) -> String {
    exe.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The numbers of `version` (`1.2.3`, a pre-release or build suffix
/// dropped), three of them, each up to 65535; missing or unreadable ones 0.
fn version_numbers(version: &str) -> [u16; 3] {
    let core = version.split(['-', '+']).next().unwrap_or_default();
    let mut numbers = [0; 3];
    for (slot, part) in numbers.iter_mut().zip(core.split('.')) {
        *slot = part.trim().parse().unwrap_or(0);
    }
    numbers
}

/// The `RT_VERSION` resource (`VS_VERSIONINFO`) of an app: the product
/// version is `version` as written in `nsh.json`, the file version
/// `version.build` (`0.1.1` and build 2 give `0.1.1.2`); the description
/// and product name are the app's name, which Task Manager shows.
fn version_info(name: &str, file_name: &str, version: &str, build: u32) -> Vec<u8> {
    let [major, minor, patch] = version_numbers(version);
    let file_version = format!("{major}.{minor}.{patch}.{build}");
    // The fixed fields hold 16-bit numbers; the strings keep the build.
    let build16 = build.min(u32::from(u16::MAX)) as u16;
    let pack = |a: u16, b: u16| (u32::from(a) << 16) | u32::from(b);

    let mut fixed = Vec::with_capacity(52);
    for value in [
        0xFEEF_04BD_u32,      // dwSignature
        0x0001_0000,          // dwStrucVersion
        pack(major, minor),   // dwFileVersionMS
        pack(patch, build16), // dwFileVersionLS
        pack(major, minor),   // dwProductVersionMS
        pack(patch, 0),       // dwProductVersionLS
        0x3F,                 // dwFileFlagsMask
        0,                    // dwFileFlags
        0x0004_0004,          // dwFileOS: VOS_NT_WINDOWS32
        1,                    // dwFileType: VFT_APP
        0,                    // dwFileSubtype
        0,                    // dwFileDateMS
        0,                    // dwFileDateLS
    ] {
        fixed.extend_from_slice(&value.to_le_bytes());
    }

    let strings: Vec<Vec<u8>> = [
        ("FileDescription", name),
        ("FileVersion", file_version.as_str()),
        ("InternalName", name),
        ("OriginalFilename", file_name),
        ("ProductName", name),
        ("ProductVersion", version),
    ]
    .into_iter()
    .map(|(key, value)| {
        let mut text = wide(value);
        text.extend_from_slice(&[0, 0]);
        // A string's value length counts UTF-16 units, its NUL included.
        version_block(key, (text.len() / 2) as u16, 1, &text, &[])
    })
    .collect();
    // U.S. English, Unicode: the table every reader looks up first.
    let table = version_block("040904B0", 0, 1, &[], &strings);
    let string_info = version_block("StringFileInfo", 0, 1, &[], &[table]);
    let translation = [0x0409u16, 1200]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect::<Vec<_>>();
    let var = version_block("Translation", 4, 0, &translation, &[]);
    let var_info = version_block("VarFileInfo", 0, 1, &[], &[var]);
    version_block("VS_VERSION_INFO", 52, 0, &fixed, &[string_info, var_info])
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

/// One node of a version resource: its length, value length and type
/// (1 for text), its NUL-terminated UTF-16 key, then the value and the
/// children, each aligned to 32 bits.
fn version_block(
    key: &str,
    value_len: u16,
    kind: u16,
    value: &[u8],
    children: &[Vec<u8>],
) -> Vec<u8> {
    let pad = |block: &mut Vec<u8>| {
        while !block.len().is_multiple_of(4) {
            block.push(0);
        }
    };
    let mut block = vec![0; 6];
    block[2..4].copy_from_slice(&value_len.to_le_bytes());
    block[4..6].copy_from_slice(&kind.to_le_bytes());
    block.extend(wide(key));
    block.extend_from_slice(&[0, 0]);
    pad(&mut block);
    block.extend_from_slice(value);
    for child in children {
        pad(&mut block);
        block.extend_from_slice(child);
    }
    let len = block.len() as u16;
    block[0..2].copy_from_slice(&len.to_le_bytes());
    block
}

/// Writes `resources` (type, id, data) into the executable `exe`.
#[cfg(windows)]
fn set_resources(exe: &Path, resources: &[(u16, u16, Vec<u8>)]) -> anyhow::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;

    use windows_sys::Win32::{
        Foundation::{FALSE, TRUE},
        System::LibraryLoader::{BeginUpdateResourceW, EndUpdateResourceW, UpdateResourceW},
    };

    // LANG_NEUTRAL, SUBLANG_NEUTRAL: the one the loader falls back to.
    const LANGUAGE: u16 = 0;

    let path: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `path` is a NUL-terminated wide string; the handle is ended
    // below on every path.
    let update = unsafe { BeginUpdateResourceW(path.as_ptr(), FALSE) };
    if update.is_null() {
        return Err(std::io::Error::last_os_error()).context("BeginUpdateResourceW");
    }
    let resource = |kind: u16, id: u16, data: &[u8]| {
        // SAFETY: integer resource types and names (`MAKEINTRESOURCE`), and
        // `data` alive for the call, which copies it.
        let ok = unsafe {
            UpdateResourceW(
                update,
                kind as usize as *const u16,
                id as usize as *const u16,
                LANGUAGE,
                data.as_ptr().cast(),
                data.len() as u32,
            )
        };
        if ok == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    };
    let mut result = Ok(());
    for (kind, id, data) in resources {
        result = result.and_then(|()| resource(*kind, *id, data));
    }
    let discard = if result.is_ok() { FALSE } else { TRUE };
    // SAFETY: the handle from `BeginUpdateResourceW`, ended once.
    let ended = unsafe { EndUpdateResourceW(update, discard) } != 0;
    result.context("UpdateResourceW")?;
    if !ended {
        return Err(std::io::Error::last_os_error()).context("EndUpdateResourceW");
    }
    Ok(())
}

/// Off Windows there is no API to write the resources: Explorer shows the
/// executable with the default icon and no version, and its windows show
/// `nsh\icon.ico`.
#[cfg(not(windows))]
fn set_resources(exe: &Path, resources: &[(u16, u16, Vec<u8>)]) -> anyhow::Result<()> {
    // nsh can only write resources on Windows; the app may still have linked
    // its own (a `build.rs` resource script), so warn only about what is missing.
    let present = fs::read(exe)
        .ok()
        .and_then(|bytes| resource_types(&bytes))
        .unwrap_or_default();
    let missing =
        |kind: u16| resources.iter().any(|(t, ..)| *t == kind) && !present.contains(&kind);
    let icon = missing(RT_GROUP_ICON);
    let version = missing(RT_VERSION);
    let what = match (icon, version) {
        (true, true) => "has the default icon and no version",
        (true, false) => "has the default icon",
        (false, true) => "has no version",
        (false, false) => return Ok(()),
    };
    ui::warn(format!(
        "{} {what} in Explorer: they are embedded when packaging on Windows (its windows and notifications show the app's icon)",
        ui::path(exe)
    ));
    Ok(())
}

/// Zips `dir` into `archive` in the output directory `out`, its entries
/// under `<root>/`.
fn zip_dir(dir: &Path, root: &str, out: &Path, archive: &Path) -> anyhow::Result<()> {
    crate::output_dir::write_with(out, archive, |file| zip_into(dir, root, file))
}

fn zip_into(dir: &Path, root: &str, archive: &mut fs::File) -> anyhow::Result<()> {
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    let mut zip = ZipWriter::new(archive);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut pending = vec![(dir.to_path_buf(), root.to_owned())];
    while let Some((dir, prefix)) = pending.pop() {
        zip.add_directory(format!("{prefix}/"), options)?;
        let mut entries: Vec<_> = fs::read_dir(&dir)?.collect::<Result<_, _>>()?;
        // The same archive for the same files.
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = format!("{prefix}/{}", entry.file_name().to_string_lossy());
            if entry.file_type()?.is_dir() {
                pending.push((entry.path(), name));
            } else {
                zip.start_file(name, options)?;
                zip.write_all(&fs::read(entry.path())?)?;
            }
        }
    }
    zip.finish()?;
    Ok(())
}

/// The updater's name of the platform a Windows package runs on: the runner
/// is built for this machine on Windows, else cross-compiled for
/// `x86_64-pc-windows-msvc`, whose archive must not be named after the
/// machine that built it.
fn update_platform() -> String {
    if cfg!(windows) {
        nsh_updater::platform()
    } else {
        "windows-x86_64".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `nsh run` / `nsh test --target windows` give the host an SVG icon
    /// as an `.ico`, drawn from the PNG rasterized into `.nsh`.
    #[test]
    fn the_host_gets_an_svg_icon() {
        let dir = std::env::temp_dir().join(format!("nsh-windows-svg-icon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("App.tsx");
        std::fs::write(&entry, "").unwrap();
        std::fs::write(
            dir.join("logo.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="red"/></svg>"#,
        )
        .unwrap();
        std::fs::write(dir.join("nsh.json"), r#"{ "icon": "logo.svg" }"#).unwrap();
        let work = dir.join(".nsh");
        let args = host_args(&entry, &work).unwrap();
        let ico = work.join("windows").join("icon.ico");
        assert_eq!(args[2..], [OsString::from("--icon"), ico.clone().into()]);
        assert_eq!(&std::fs::read(&ico).unwrap()[..4], [0, 0, 1, 0]);
        // A second run overwrites the rasterized PNG instead of failing on it.
        assert!(
            host_args(&entry, &work)
                .unwrap()
                .contains(&OsString::from("--icon"))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn invalid_json_syntax_gives_the_host_default_arguments() {
        let dir = std::env::temp_dir().join(format!("nsh-windows-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("App.tsx");
        std::fs::write(&entry, "").unwrap();
        std::fs::write(dir.join("nsh.json"), "{ broken").unwrap();
        let args = host_args(&entry, &dir.join(".nsh")).unwrap();
        assert_eq!(args.first().and_then(|a| a.to_str()), Some("--name"));
        std::fs::write(dir.join("nsh.json"), b"{ \"name\": \"Caf\xe9\" }").unwrap();
        let error = host_args(&entry, &dir.join(".nsh")).unwrap_err();
        assert!(format!("{error:#}").contains("nsh.json"), "{error:#}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rust_run_bundle_gets_the_apps_icon() {
        let dir = std::env::temp_dir().join(format!("nsh-run-icon-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        image::RgbaImage::from_pixel(64, 64, image::Rgba([255, 0, 0, 255]))
            .save(dir.join("icon.png"))
            .unwrap();
        let entry = dir.join("App.tsx");
        fs::write(&entry, "").unwrap();
        let bundle = dir.join(".nsh").join("rust").join("run").join("nsh");
        for nsh_json in [
            r#"{ "icon": "icon.png" }"#,
            r#"{ "icon": { "windows": "icon.png" } }"#,
        ] {
            fs::write(dir.join("nsh.json"), nsh_json).unwrap();
            let _ = fs::remove_dir_all(&bundle);
            fs::create_dir_all(&bundle).unwrap();
            let config = crate::package::read_config(&entry).unwrap();
            write_run_icon(&config, &bundle, &dir.join(".nsh"));
            let ico = fs::read(bundle.join("icon.ico")).unwrap();
            // An ICONDIR: reserved 0, type 1 (icon).
            assert_eq!(&ico[..4], &[0, 0, 1, 0], "{nsh_json}");
        }
        // No icon: no file, the runner keeps its own.
        fs::write(dir.join("nsh.json"), "{}").unwrap();
        fs::remove_dir_all(&bundle).unwrap();
        fs::create_dir_all(&bundle).unwrap();
        write_run_icon(
            &crate::package::read_config(&entry).unwrap(),
            &bundle,
            &dir.join(".nsh"),
        );
        assert!(!bundle.join("icon.ico").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A minimal PE32+ image with one `.rsrc` section whose root directory
    /// lists `types`.
    fn pe_with_resources(types: &[u16]) -> Vec<u8> {
        let mut bytes = vec![0u8; 0xa00];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        let file_header = 0x84;
        bytes[file_header + 2..file_header + 4].copy_from_slice(&1u16.to_le_bytes());
        bytes[file_header + 16..file_header + 18].copy_from_slice(&240u16.to_le_bytes());
        let optional = file_header + 20;
        bytes[optional..optional + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        let resource_directory = optional + 112 + 16;
        bytes[resource_directory..resource_directory + 4].copy_from_slice(&0x1000u32.to_le_bytes());
        bytes[resource_directory + 4..resource_directory + 8]
            .copy_from_slice(&0x800u32.to_le_bytes());
        let section = optional + 240;
        bytes[section..section + 5].copy_from_slice(b".rsrc");
        bytes[section + 8..section + 12].copy_from_slice(&0x800u32.to_le_bytes());
        bytes[section + 12..section + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        bytes[section + 16..section + 20].copy_from_slice(&0x800u32.to_le_bytes());
        bytes[section + 20..section + 24].copy_from_slice(&0x200u32.to_le_bytes());
        let root = 0x200;
        bytes[root + 14..root + 16].copy_from_slice(&(types.len() as u16).to_le_bytes());
        for (index, kind) in types.iter().enumerate() {
            let entry = root + 16 + index * 8;
            bytes[entry..entry + 4].copy_from_slice(&u32::from(*kind).to_le_bytes());
        }
        bytes
    }

    /// An executable that linked its own icon and version (a `build.rs`
    /// resource script) is not reported as missing them (#5175).
    #[test]
    fn reads_resource_types_of_an_executable() {
        assert_eq!(
            resource_types(&pe_with_resources(&[RT_ICON, RT_GROUP_ICON, RT_VERSION])),
            Some(vec![RT_ICON, RT_GROUP_ICON, RT_VERSION])
        );
        assert_eq!(resource_types(&pe_with_resources(&[])), Some(vec![]));
        assert_eq!(resource_types(b"not an executable"), None);
    }

    #[test]
    fn the_generated_windows_host_links_a_named_neutral_manifest() {
        let res = host_manifest_res();
        let entry = &res[32..]; // Skip the empty .res header.
        let header = u32::from_le_bytes(entry[4..8].try_into().unwrap()) as usize;
        assert_eq!(&entry[8..12], &[0xff, 0xff, 24, 0]);
        let name: Vec<_> = resources::FALLBACK_NAME
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(&entry[12..12 + name.len()], name);
        assert_eq!(header, (12 + name.len()).next_multiple_of(4) + 16);
        assert_eq!(&entry[header - 10..header - 8], &[0, 0]);
        assert_eq!(&entry[header..header + MANIFEST.len()], MANIFEST.as_bytes());
    }

    fn manifest_entry(name: u32, languages: u32) -> [u8; 8] {
        let mut entry = [0; 8];
        entry[..4].copy_from_slice(&name.to_le_bytes());
        entry[4..].copy_from_slice(&(0x80000000 | languages).to_le_bytes());
        entry
    }

    fn pe_with_fallback() -> Vec<u8> {
        let mut image = pe_with_resources(&[RT_MANIFEST]);
        // Type -> one named manifest -> neutral language -> data at RVA 0x1400.
        image[0x214..0x218].copy_from_slice(&0x80000020u32.to_le_bytes());
        image[0x22c..0x22e].copy_from_slice(&1u16.to_le_bytes());
        image[0x230..0x238].copy_from_slice(&manifest_entry(0x80000100, 0x180));
        let name = resources::FALLBACK_NAME;
        image[0x300..0x302].copy_from_slice(&(name.len() as u16).to_le_bytes());
        let (words, _) = image[0x302..].as_chunks_mut::<2>();
        for (word, dst) in name.encode_utf16().zip(words) {
            *dst = word.to_le_bytes();
        }
        image[0x38e..0x390].copy_from_slice(&1u16.to_le_bytes());
        image[0x394..0x398].copy_from_slice(&0x1a0u32.to_le_bytes());
        image[0x3a0..0x3a4].copy_from_slice(&0x1400u32.to_le_bytes());
        image[0x3a4..0x3a8].copy_from_slice(&(MANIFEST.len() as u32).to_le_bytes());
        image[0x600..0x600 + MANIFEST.len()].copy_from_slice(MANIFEST.as_bytes());
        image
    }

    #[test]
    fn the_generated_windows_host_promotes_only_the_fallback_in_place() {
        let dir = std::env::temp_dir().join(format!("nsh-pe-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("host.exe");
        let link = dir.join("cargo.exe");
        let mut image = pe_with_fallback();
        fs::write(&exe, &image).unwrap();
        fs::hard_link(&exe, &link).unwrap();
        ensure_host_manifest(&exe).unwrap();
        image[0x22c..0x230].copy_from_slice(&[0, 0, 1, 0]);
        image[0x230..0x234].copy_from_slice(&1u32.to_le_bytes());
        assert!(fs::read(&link).unwrap() == image);
        let modified = fs::metadata(&exe).unwrap().modified().unwrap();
        ensure_host_manifest(&exe).unwrap();
        assert_eq!(fs::metadata(&exe).unwrap().modified().unwrap(), modified);
        assert!(fs::read(&exe).unwrap() == image);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_generated_windows_host_respects_other_resource_ids() {
        let dir = std::env::temp_dir().join(format!("nsh-pe-ids-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("host.exe");
        let mut image = pe_with_fallback();
        image[0x22e..0x230].copy_from_slice(&1u16.to_le_bytes());
        image[0x238..0x240].copy_from_slice(&manifest_entry(1, 0x80));
        fs::write(&exe, &image).unwrap();
        {
            // The running app may still hold the executable open.
            #[cfg(windows)]
            let _held = {
                use std::os::windows::fs::OpenOptionsExt as _;
                fs::File::options()
                    .read(true)
                    .share_mode(1)
                    .open(&exe)
                    .unwrap()
            };
            ensure_host_manifest(&exe).unwrap();
            assert!(fs::read(&exe).unwrap() == image);
        }
        // Other names and IDs stay sorted and keep their language directories.
        image[0x2e0..0x2e4].copy_from_slice(&[1, 0, b'A', 0]);
        image[0x360..0x364].copy_from_slice(&[1, 0, b'Z', 0]);
        let a = manifest_entry(0x800000e0, 0x80);
        let z = manifest_entry(0x80000160, 0x90);
        let zero = manifest_entry(0, 0xa0);
        let two = manifest_entry(2, 0xb0);
        let app = manifest_entry(1000, 0xc0);
        let fallback = manifest_entry(0x80000100, 0x180);
        image[0x22c..0x230].copy_from_slice(&[3, 0, 3, 0]);
        image[0x230..0x260].copy_from_slice(&[a, fallback, z, zero, two, app].concat());
        fs::write(&exe, &image).unwrap();
        ensure_host_manifest(&exe).unwrap();
        image[0x22c..0x230].copy_from_slice(&[2, 0, 4, 0]);
        image[0x230..0x260]
            .copy_from_slice(&[a, z, zero, manifest_entry(1, 0x180), two, app].concat());
        assert!(fs::read(&exe).unwrap() == image);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_generated_windows_host_rejects_ambiguous_or_invalid_fallbacks_without_writing() {
        let dir = std::env::temp_dir().join(format!("nsh-pe-invalid-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("host.exe");
        for (offset, value) in [
            (0x22c, 2),        // second named entry with no name pointer
            (0x214, u32::MAX), // invalid directory offset
            (0x230, u32::MAX), // invalid name offset
            (0x302, 0),        // different name
            (0x38e, 2),        // more than one language
            (0x390, 1033),     // non-neutral language
            (0x394, u32::MAX), // directory instead of data
            (0x3a0, 0xfff),    // RVA before the resource section
            (0x3a0, 0x17ff),   // data extends past the section
            (0x3a4, 0),        // wrong size
            (0x600, 0),        // wrong contents
        ] {
            let mut image = pe_with_fallback();
            image[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            fs::write(&exe, &image).unwrap();
            assert!(ensure_host_manifest(&exe).is_err(), "{offset:x}");
            assert!(fs::read(&exe).unwrap() == image);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// The runner's manifest asks for the themed common controls and the
    /// DPI awareness the runner sets in code.
    #[test]
    fn the_manifest_asks_for_common_controls_and_per_monitor_dpi() {
        assert!(MANIFEST.contains("Microsoft.Windows.Common-Controls"));
        assert!(MANIFEST.contains("6.0.0.0"));
        assert!(MANIFEST.contains(">PerMonitorV2</dpiAwareness>"));
    }

    /// A package cross-built on Linux or macOS is the update of Windows, not
    /// of the machine that built it.
    #[test]
    fn update_archives_are_named_for_windows() {
        assert!(
            update_platform().starts_with("windows-"),
            "{}",
            update_platform()
        );
    }

    fn assert_output_paths(name: &str, stem: &str) {
        let out = Path::new("out");
        let paths = output_paths(out, name);
        let dir = out.join(stem);
        assert_eq!(paths.stem, stem);
        assert_eq!(paths.dir, dir);
        assert_eq!(paths.exe, dir.join(format!("{stem}.exe")));
        assert_eq!(paths.zip, out.join(format!("{stem}.zip")));
        assert_eq!(paths.zip_root, stem);
        assert_eq!(paths.installer_script, out.join(format!("{stem}.iss")));
        assert_eq!(paths.installer, out.join(format!("{stem}-setup.exe")));
        assert_eq!(paths.msix, out.join(format!("{stem}.msix")));
    }

    #[test]
    fn package_paths_use_the_output_stem() {
        for (name, stem) in [
            ("NUL", "_NUL"),
            ("NUL.txt", "_NUL.txt"),
            ("CON", "_CON"),
            ("My?App", "MyApp"),
            ("App.", "App"),
            ("App ", "App"),
            ("C:escape", "Cescape"),
            ("foo<bar>", "foobar"),
        ] {
            assert_output_paths(name, stem);
        }
    }

    #[test]
    fn package_paths_keep_an_ordinary_name() {
        assert_output_paths("My App", "My App");
    }

    #[test]
    fn installer_scripts_install_per_user_and_upgrade_by_id() {
        let script = inno_script(&InnoApp {
            name: "Hopper {Lab}",
            publisher: r#"Example "Lab" {Inc}"#,
            id: "com.example.hopper",
            version: "1.2.0",
            source: "Hopper {Lab}",
            exe: "Hopper {Lab}.exe",
            setup: "Hopper {Lab}-setup",
            icon: None,
            arch: "x64",
            removes: Vec::new(),
            schemes: Vec::new(),
            file_types: Vec::new(),
        })
        .unwrap();
        assert!(script.contains("AppId=com.example.hopper\n"));
        assert!(script.contains("AppName=Hopper {{Lab}\n"));
        assert!(script.contains("AppPublisher=\"Example \"Lab\" {{Inc}\"\n"));
        assert!(script.contains("PrivilegesRequired=lowest\n"));
        assert!(script.contains("\n#expr EmitLanguagesSection\n"));
        assert!(script.contains(r"DefaultDirName={autopf}\Hopper {{Lab}"));
        assert!(script.contains(r#"Source: "Hopper {{Lab}\*""#));
        assert!(script.contains(r#"AppUserModelID: "com.example.hopper""#));
        assert!(script.contains(r#"Type: filesandordirs; Name: "{app}\nsh""#));
        assert!(script.contains("{cm:LaunchProgram,Hopper %7bLab%7d}"));
        assert!(script.contains("ArchitecturesAllowed=x64compatible\n"));
        assert!(!script.contains("SetupIconFile"));
    }

    #[test]
    fn installer_scripts_take_values_of_one_line() {
        let app = || InnoApp {
            name: "Hopper",
            publisher: "Example",
            id: "com.example.hopper",
            version: "1.0.0",
            source: "Hopper",
            exe: "Hopper.exe",
            setup: "Hopper-setup",
            icon: Some(r"Hopper\nsh\icon.ico".into()),
            arch: "x64",
            removes: vec![r"{userappdata}\com.example.hopper\cache".into()],
            schemes: Vec::new(),
            file_types: Vec::new(),
        };
        inno_script(&app()).unwrap();
        for end in ["\n", "\r", "\r\n", "\0"] {
            let value = format!("x{end}[Run]");
            let value = value.as_str();
            let edits: [(&str, InnoApp<'_>); 9] = [
                (
                    "name",
                    InnoApp {
                        name: value,
                        ..app()
                    },
                ),
                (
                    "publisher",
                    InnoApp {
                        publisher: value,
                        ..app()
                    },
                ),
                ("id", InnoApp { id: value, ..app() }),
                (
                    "version",
                    InnoApp {
                        version: value,
                        ..app()
                    },
                ),
                (
                    "directory",
                    InnoApp {
                        source: value,
                        ..app()
                    },
                ),
                (
                    "executable",
                    InnoApp {
                        exe: value,
                        ..app()
                    },
                ),
                (
                    "installer",
                    InnoApp {
                        setup: value,
                        ..app()
                    },
                ),
                (
                    "icon",
                    InnoApp {
                        icon: Some(value.into()),
                        ..app()
                    },
                ),
                (
                    "removeOnUninstall",
                    InnoApp {
                        removes: vec![value.into()],
                        ..app()
                    },
                ),
            ];
            for (key, app) in edits {
                let error = inno_script(&app).expect_err(key).to_string();
                assert!(
                    error.contains(key) && error.contains("line break"),
                    "{key}: {error}"
                );
            }
        }
    }

    /// Reads `script` as Inno Setup's preprocessor does, for expressions
    /// that are one string.
    fn preprocessed(script: &str) -> String {
        let mut out = String::new();
        let mut rest = script;
        while let Some((before, after)) = rest.split_once("{#") {
            let (expression, after) = after.split_once('}').expect("the expression's end");
            let text = expression
                .strip_prefix('"')
                .and_then(|e| e.strip_suffix('"'))
                .unwrap_or_else(|| panic!("the preprocessor would run `{expression}`"));
            out.push_str(before);
            out.push_str(text);
            rest = after;
        }
        out + rest
    }

    #[test]
    fn installer_scripts_keep_preprocessor_expressions_as_text() {
        let script = inno_script(&InnoApp {
            name: "Hopper {#Lab}",
            publisher: "Example {#Lab}",
            id: "com.example.{#hopper}",
            version: "1.0{#Ver}",
            source: "Hopper {#Lab}",
            exe: "Hopper {#Lab}.exe",
            setup: "Hopper {#Lab}-setup",
            icon: None,
            arch: "x64",
            removes: Vec::new(),
            schemes: Vec::new(),
            file_types: Vec::new(),
        })
        .unwrap();
        let read = preprocessed(&script);
        assert!(read.contains("\nAppName=Hopper {{#Lab}\n"), "{read}");
        let publisher = "\nAppPublisher=\"Example {{#Lab}\"\n";
        assert!(read.contains(publisher), "{read}");
        assert!(read.contains("\nAppId=com.example.{{#hopper}\n"), "{read}");
        assert!(read.contains("\nAppVersion=1.0{{#Ver}\n"), "{read}");
        assert!(read.contains(r"+ '\Hopper {#Lab}.exe';"), "{read}");
    }

    #[test]
    fn installer_scripts_emit_arm64_for_arm64_executables() {
        let script = inno_script(&InnoApp {
            name: "Hopper",
            publisher: "Example",
            id: "com.example.hopper",
            version: "1.0.0",
            source: "Hopper",
            exe: "Hopper.exe",
            setup: "Hopper-arm64-setup",
            icon: None,
            arch: "arm64",
            removes: Vec::new(),
            schemes: Vec::new(),
            file_types: Vec::new(),
        })
        .unwrap();
        assert!(script.contains("ArchitecturesAllowed=arm64\n"));
        assert!(script.contains("ArchitecturesInstallIn64BitMode=arm64\n"));
        assert!(script.contains("MinVersion=10.0.17763\n"));
    }

    #[test]
    fn installer_scripts_keep_the_display_name_and_use_the_output_stem() {
        let script = inno_script(&InnoApp {
            name: "My?App",
            publisher: "Example",
            id: "com.example.myapp",
            version: "1.0.0",
            source: "MyApp",
            exe: "MyApp.exe",
            setup: "MyApp-setup",
            icon: None,
            arch: "x64",
            removes: Vec::new(),
            schemes: Vec::new(),
            file_types: Vec::new(),
        })
        .unwrap();
        assert!(script.contains("AppName=My?App\n"));
        assert!(script.contains("UninstallDisplayName=My?App\n"));
        assert!(script.contains("DefaultGroupName=MyApp\n"));
        assert!(script.contains(r"DefaultDirName={autopf}\MyApp"));
        assert!(script.contains(r#"Source: "MyApp\*""#));
        assert!(script.contains("OutputBaseFilename=MyApp-setup\n"));
    }

    #[test]
    fn a_package_has_the_webview2_loader_its_runner_loads() {
        let root = std::env::temp_dir().join(format!("nsh-webview2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let runtime = root.join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        for name in WEBVIEW2_LOADER_FILES {
            fs::write(runtime.join(name), name).unwrap();
        }
        let gnullvm = runtime.join("nsh-windows-app.exe");
        fs::write(&gnullvm, [b"MZ".as_slice(), WEBVIEW2_LOADER_ENTRY].concat()).unwrap();
        // With MSVC the loader is linked in.
        let msvc = runtime.join("msvc.exe");
        fs::write(&msvc, b"MZ CreateWebViewEnvironmentWithOptionsInternal\0").unwrap();

        let loader = runtime_file(&gnullvm, WEBVIEW2_LOADER_FILES[0]).unwrap();
        assert_eq!(loader, runtime.join("WebView2Loader.dll"));
        let packaged = |name: &str, runner: &Path, web_view, loader: Option<&Path>| {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            let exe = dir.join("App.exe");
            fs::copy(runner, &exe).unwrap();
            add_webview2_loader(&exe, web_view, loader).unwrap();
            WEBVIEW2_LOADER_FILES.map(|name| dir.join(name).is_file())
        };
        let loader = Some(loader.as_path());
        assert_eq!(packaged("web", &gnullvm, true, loader), [true, true]);
        assert_eq!(packaged("no-web", &gnullvm, false, loader), [false; 2]);
        assert_eq!(packaged("msvc", &msvc, true, loader), [false; 2]);
        // An older runtime: a package without it, and a warning.
        assert_eq!(packaged("old", &gnullvm, true, None), [false; 2]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn installer_scripts_delete_the_files_of_other_versions() {
        let script = inno_script(&InnoApp {
            name: "Hopper",
            publisher: "Example",
            id: "com.example.hopper",
            version: "1.0.0",
            source: "Hopper",
            exe: "Hopper.exe",
            setup: "Hopper-setup",
            icon: None,
            arch: "x64",
            removes: Vec::new(),
            schemes: Vec::new(),
            file_types: Vec::new(),
        })
        .unwrap();
        let install_delete_start = script
            .find("\n[InstallDelete]\n")
            .expect("an [InstallDelete] section");
        let files_start = script.find("\n[Files]\n").expect("a [Files] section");
        assert!(
            install_delete_start < files_start,
            "[InstallDelete] must precede [Files]\n{script}"
        );
        let rest = &script[install_delete_start + "\n[InstallDelete]\n".len()..];
        let install_delete = &rest[..rest.find("\n[").unwrap_or(rest.len())];
        for file in DXC_FILES.iter().chain(&WEBVIEW2_LOADER_FILES) {
            let expected = format!("Type: files; Name: \"{{app}}\\{file}\"");
            assert!(
                install_delete.lines().any(|line| line == expected),
                "missing `{expected}` in [InstallDelete]\n{script}"
            );
        }
        // Uninstalling deletes the same, which an update may have brought, and
        // what the update replaced.
        let uninstall_delete = format!(
            "\n[UninstallDelete]\n{install_delete}Type: filesandordirs; Name: \"{{app}}\\.nsh-updater-*\"\n"
        );
        assert!(script.contains(&uninstall_delete), "{script}");
    }

    fn removes(config: serde_json::Value) -> Vec<String> {
        let config: AppConfig = serde_json::from_value(config).unwrap();
        uninstall_removes(&config, "com.example.{hopper}")
    }

    #[test]
    fn uninstalling_removes_what_the_app_names_in_its_data_directory() {
        assert!(removes(serde_json::json!({})).is_empty());
        assert_eq!(
            removes(
                serde_json::json!({ "windows": { "removeOnUninstall": ["engine", "cache/pages"] } })
            ),
            [
                r"{userappdata}\com.example.{{hopper}\engine",
                r"{userappdata}\com.example.{{hopper}\cache\pages",
            ]
        );
        assert_eq!(
            removes(
                serde_json::json!({ "dataDir": "${homeDir}/.hopper/", "windows": { "removeOnUninstall": ["engine"] } })
            ),
            [r"{%USERPROFILE}\.hopper\engine"]
        );
        assert_eq!(
            removes(
                serde_json::json!({ "dataDir": "D:/Hopper data", "windows": { "removeOnUninstall": ["engine"] } })
            ),
            [r"D:\Hopper data\engine"]
        );
        for entry in [
            "",
            "..",
            "a/../b",
            "./a",
            "a//b",
            "/a",
            "C:a",
            "*",
            "a?",
            "\\server\\share",
            "...",
            "a.",
            "a ",
            " ",
            "engine/. ",
        ] {
            assert!(
                removes(
                    serde_json::json!({ "windows": { "removeOnUninstall": [entry, "cache"] } })
                ) == [r"{userappdata}\com.example.{{hopper}\cache"],
                "{entry}"
            );
        }
        let script = inno_script(&InnoApp {
            name: "Hopper",
            publisher: "Example",
            id: "com.example.hopper",
            version: "1.0.0",
            source: "Hopper",
            exe: "Hopper.exe",
            setup: "Hopper-setup",
            icon: None,
            arch: "x64",
            removes: vec![r"{userappdata}\com.example.hopper\engine".into()],
            schemes: Vec::new(),
            file_types: Vec::new(),
        })
        .unwrap();
        assert!(script.contains("\nType: filesandordirs; Name: \"{userappdata}\\com.example.hopper\\engine\"\n\n[Run]\n"), "{script}");
    }

    #[test]
    fn uninstalling_removes_the_notification_registration() {
        let script = inno_script(&InnoApp {
            name: "Hopper",
            publisher: "Example",
            id: "com.example.o'hare",
            version: "1.0.0",
            source: "Hopper",
            exe: "Hopper.exe",
            setup: "Hopper-setup",
            icon: None,
            arch: "x64",
            removes: Vec::new(),
            schemes: Vec::new(),
            file_types: Vec::new(),
        })
        .unwrap();
        let code = &script[script.find("\n[Code]\n").expect("a [Code] section")..];
        let class = nsh_core::notifications::windows_registry::class_key("com.example.o'hare");
        for key in [
            r"Software\Classes\AppUserModelId\com.example.o''hare".to_owned(),
            format!(r"Software\Classes\CLSID\{class}"),
        ] {
            assert!(
                code.contains(&format!(
                    "  RegDeleteKeyIncludingSubkeys(HKEY_CURRENT_USER, '{key}');\n"
                )),
                "{key}\n{script}"
            );
        }
    }

    #[test]
    fn uninstalling_removes_the_links_and_file_types_of_this_installation() {
        let app = |file_types, schemes: &[&str]| InnoApp {
            name: "Links",
            publisher: "Example",
            id: "com.example.o'hare app",
            version: "1.0.0",
            source: "Links",
            exe: "Links.exe",
            setup: "Links-setup",
            icon: None,
            arch: "x64",
            removes: Vec::new(),
            schemes: schemes.iter().map(|s| (*s).to_owned()).collect(),
            file_types: nsh_core::file_type::file_types_from_json(&file_types),
        };
        let script = inno_script(&app(
            serde_json::json!([
                { "name": "Note", "extensions": ["nshnote", "tar.gz"] },
                { "name": "Folder", "contentTypes": ["public.folder"] },
            ]),
            &["nsh-links", "links2", "mailto"],
        ))
        .unwrap();
        let step = &script[script
            .find("procedure CurUninstallStepChanged")
            .expect("the uninstall step")..];
        // The names `nsh-platform-windows`' `linking.rs` writes; the
        // extensions only with their type.
        let removes = [
            r"  NshForget('nsh-links', '\shell\open\command', Exe);",
            r"  NshForget('links2', '\shell\open\command', Exe);",
            r"  if NshForget('com.example.o_hare_app.mailto', '\shell\open\command', Exe) then",
            r"    RegDeleteValue(HKEY_CURRENT_USER, 'Software\RegisteredApplications', 'com.example.o_hare_app');",
            r"  if NshForget('com.example.o_hare_app.1', '\shell\open\command', Exe) then",
            "  begin",
            "    NshForgetExtension('.nshnote', 'com.example.o_hare_app.1');",
            "    NshForgetExtension('.tar.gz', 'com.example.o_hare_app.1');",
            "  end;",
            r"  NshForget('com.example.o_hare_app.2', '\shell\open\command', Exe);",
            r"  NshForget('Directory\shell\com.example.o_hare_app', '\command', Exe);",
        ]
        .join("\n");
        let at = step.find(&removes).unwrap_or_else(|| panic!("{step}"));
        // Without a login item the step ends early: after the links.
        assert!(
            at < step
                .find("  if not RegQueryStringValue(")
                .expect("the login item")
        );
        assert!(
            at > step
                .find("  Exe := ExpandConstant")
                .expect("the executable")
        );
        // Only what starts this installation's executable.
        assert!(script.contains("and (CompareText(NshProgram(Command), Exe) = 0);\n  if Result then\n    RegDeleteKeyIncludingSubkeys("));
        assert!(script.contains("RegDeleteKeyIfEmpty(HKEY_CURRENT_USER, Key);"));

        let script = inno_script(&app(serde_json::json!([]), &[])).unwrap();
        // `NshForgetPath` is there for every app.
        for forget in ["NshForget(", "NshForgetExtension("] {
            assert!(!script.contains(forget), "{forget}\n{script}");
        }
    }

    #[test]
    fn registry_names_match_the_ones_the_app_writes() {
        // The cases of `linking.rs`' `names_are_sanitized`.
        assert_eq!(registry_name("com.example.app"), "com.example.app");
        assert_eq!(registry_name("a\\b c"), "a_b_c");
    }

    #[test]
    fn uninstalling_closes_the_app_before_it_removes_anything() {
        let script = inno_script(&InnoApp {
            name: "O'Hare",
            publisher: "Example",
            id: "com.example.ohare",
            version: "1.0.0",
            source: "O'Hare",
            exe: "O'Hare.exe",
            setup: "O'Hare-setup",
            icon: None,
            arch: "x64",
            removes: Vec::new(),
            schemes: Vec::new(),
            file_types: Vec::new(),
        })
        .unwrap();
        let step = &script[script
            .find("procedure CurUninstallStepChanged")
            .expect("the uninstall step")..];
        let close = step
            .find("  while not NshClose(Exe) and NshRuns(Exe) do\n")
            .expect("closes the app");
        assert!(
            close
                > step
                    .find("<> usUninstall then\n    Exit;")
                    .expect("the step")
        );
        assert!(close < step.find("RegDelete").expect("removes keys"));
        assert!(step.contains("msgUninstallAppRunningError), ['O''Hare']), mbError, MB_OKCANCEL, IDCANCEL) <> IDOK then\n      Abort;\n"));
        // The Restart Manager's functions are the uninstaller's only.
        assert_eq!(
            script
                .matches("@rstrtmgr.dll stdcall uninstallonly';")
                .count(),
            4
        );
    }

    #[test]
    fn uninstalling_removes_the_login_item_that_starts_this_installation() {
        let script = inno_script(&InnoApp {
            name: "O'Hare {Lab}",
            publisher: "Example",
            id: "com.example.o'hare",
            version: "1.0.0",
            source: "O'Hare {Lab}",
            exe: "O'Hare {Lab}.exe",
            setup: "O'Hare {Lab}-setup",
            icon: None,
            arch: "x64",
            removes: Vec::new(),
            schemes: Vec::new(),
            file_types: Vec::new(),
        })
        .unwrap();
        let code = &script[script.find("\n[Code]\n").expect("a [Code] section")..];
        let run = r"Software\Microsoft\Windows\CurrentVersion\Run";
        assert!(code.contains("CurUninstallStep <> usUninstall"));
        // The value the app's id names, its `'` doubled.
        assert!(code.contains(&format!(
            "RegQueryStringValue(HKEY_CURRENT_USER, '{run}', 'com.example.o''hare', Command)"
        )));
        // The command's program, read as the app reads it (as written or
        // with its environment variables expanded, quoted or up to a space or
        // tab, `/` a `\`, a verbatim prefix dropped), compared without case;
        // the name outside `ExpandConstant`, its `'` doubled.
        assert!(code.contains("external 'ExpandEnvironmentStringsW@kernel32.dll stdcall';"));
        for line in [
            "  StringChangeEx(Command, #9, ' ', True);",
            r#"  if Copy(Result, 1, 1) = '"' then"#,
            r#"    Quote := Pos('"', Result);"#,
            r"    Result := Copy(Result, 1, Pos(' ', Result) - 1);",
            r"  StringChangeEx(Result, '/', '\', True);",
            r"  if CompareText(Copy(Result, 1, 8), '\\?\UNC\') = 0 then",
            r"    Result := '\' + Copy(Result, 8, Length(Result))",
            r"  else if Copy(Result, 1, 4) = '\\?\' then",
            r"  Exe := ExpandConstant('{app}') + '\O''Hare {Lab}.exe';",
            "  if (CompareText(NshProgram(Command), Exe) = 0)",
            "    or (CompareText(NshProgram(NshExpand(Command)), Exe) = 0) then",
        ] {
            assert!(code.contains(line), "{line}\n{code}");
        }
        assert!(code.contains(&format!(
            "RegDeleteValue(HKEY_CURRENT_USER, '{run}', 'com.example.o''hare');"
        )));
        // Its folders leave the user's `PATH` once they are gone, with a login
        // item or without.
        assert!(code.contains("  if CurUninstallStep = usPostUninstall then\n    NshForgetPath(AddBackslash(ExpandConstant('{app}')));\n  if CurUninstallStep <> usUninstall then\n    Exit;\n"));
        assert!(code.contains("and not DirExists(Folder) then\n      Delete(Kept, Start, Size)\n"));
    }

    #[test]
    fn icon_groups_list_their_images() {
        let images = [
            IconImage {
                size: 16,
                data: vec![0; 10],
            },
            IconImage {
                size: 256,
                data: vec![0; 300],
            },
        ];
        let group = icon_group(&images);
        assert_eq!(group.len(), 6 + 14 * 2);
        assert_eq!(&group[..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(&group[6..10], &[16, 16, 0, 0]);
        assert_eq!(&group[14..18], &10u32.to_le_bytes());
        assert_eq!(&group[18..20], &1u16.to_le_bytes());
        // 256 is written as 0.
        assert_eq!(&group[20..24], &[0, 0, 0, 0]);
        assert_eq!(&group[28..32], &300u32.to_le_bytes());
        assert_eq!(&group[32..34], &2u16.to_le_bytes());
    }

    #[test]
    fn icon_files_point_at_their_images() {
        let images = [
            IconImage {
                size: 16,
                data: vec![1; 10],
            },
            IconImage {
                size: 256,
                data: vec![2; 300],
            },
        ];
        let file = icon_file(&images);
        let header = 6 + 16 * 2;
        assert_eq!(file.len(), header + 10 + 300);
        assert_eq!(&file[..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(&file[6..10], &[16, 16, 0, 0]);
        assert_eq!(&file[14..18], &10u32.to_le_bytes());
        assert_eq!(&file[18..22], &(header as u32).to_le_bytes());
        // 256 is written as 0.
        assert_eq!(&file[22..26], &[0, 0, 0, 0]);
        assert_eq!(&file[34..38], &((header + 10) as u32).to_le_bytes());
        assert_eq!(file[header], 1);
        assert_eq!(file[header + 10], 2);
    }

    #[test]
    fn dibs_hold_the_image_and_its_mask() {
        let image = image::RgbaImage::from_pixel(16, 16, image::Rgba([1, 2, 3, 4]));
        let data = dib(&image);
        // Header, 16×16 BGRA, 16 mask rows of 4 bytes.
        assert_eq!(data.len(), 40 + 16 * 16 * 4 + 16 * 4);
        assert_eq!(&data[8..12], &32i32.to_le_bytes());
        assert_eq!(&data[40..44], &[3, 2, 1, 4]);
    }

    #[test]
    fn host_icon_changes_when_the_config_selects_an_older_file() {
        let dir = std::env::temp_dir().join(format!("nsh-icon-switch-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let red = dir.join("red.png");
        let blue = dir.join("blue.png");
        image::RgbaImage::from_pixel(32, 32, image::Rgba([255, 0, 0, 255]))
            .save(&red)
            .unwrap();
        image::RgbaImage::from_pixel(32, 32, image::Rgba([0, 0, 255, 255]))
            .save(&blue)
            .unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        for source in [&red, &blue] {
            fs::File::options()
                .write(true)
                .open(source)
                .unwrap()
                .set_times(fs::FileTimes::new().set_modified(old))
                .unwrap();
        }
        let ico = dir.join("icon.ico");
        host_icon(&red, &ico).unwrap();
        let first = fs::read(&ico).unwrap();
        host_icon(&blue, &ico).unwrap();
        let second = fs::read(&ico).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(
            first != second,
            "selecting a different existing icon must regenerate the ICO"
        );
    }

    #[test]
    fn version_info_maps_the_version_and_build() {
        assert_eq!(version_numbers("0.1.1"), [0, 1, 1]);
        assert_eq!(version_numbers("2.3"), [2, 3, 0]);
        assert_eq!(version_numbers("1.2.3-beta.1+7"), [1, 2, 3]);

        let info = version_info("Version Probe", "VersionProbe.exe", "0.1.1", 2);
        assert_eq!(
            usize::from(u16::from_le_bytes([info[0], info[1]])),
            info.len()
        );
        assert_eq!(&info[2..4], &52u16.to_le_bytes());
        // The fixed info follows the key, `VS_VERSION_INFO\0`, at offset 40.
        assert_eq!(&info[40..44], &0xFEEF_04BDu32.to_le_bytes());
        let words = |at: usize| u32::from_le_bytes(info[at..at + 4].try_into().unwrap());
        assert_eq!(words(48), 1); // file 0.1
        assert_eq!(words(52), (1 << 16) | 2); // file 1.2
        assert_eq!(words(60), 1 << 16); // product 1.0
        let text = String::from_utf16_lossy(
            &info
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect::<Vec<_>>(),
        );
        // A string's value follows its key after the padding to 32 bits.
        let value = |key: &str| {
            let rest = &text[text.find(&format!("{key}\0")).unwrap() + key.len()..];
            rest.trim_start_matches('\0')
                .split('\0')
                .next()
                .unwrap()
                .to_owned()
        };
        assert_eq!(value("FileVersion"), "0.1.1.2");
        assert_eq!(value("ProductVersion"), "0.1.1");
        assert_eq!(value("OriginalFilename"), "VersionProbe.exe");
        assert_eq!(value("ProductName"), "Version Probe");
    }

    #[test]
    fn zips_hold_the_directory_under_its_name() {
        let dir = std::env::temp_dir().join(format!("nsh-zip-{}", std::process::id()));
        let app = dir.join("Demo");
        fs::create_dir_all(app.join("nsh/assets")).unwrap();
        fs::write(app.join("Demo.exe"), b"binary").unwrap();
        fs::write(app.join("nsh/bundle.nshc"), b"code").unwrap();
        let archive = dir.join("Demo.zip");
        zip_dir(&app, "Demo", &dir, &archive).unwrap();
        let mut zip = zip::ZipArchive::new(fs::File::open(&archive).unwrap()).unwrap();
        let mut names: Vec<String> = zip
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "Demo/",
                "Demo/Demo.exe",
                "Demo/nsh/",
                "Demo/nsh/assets/",
                "Demo/nsh/bundle.nshc"
            ]
        );
        let mut code = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("Demo/nsh/bundle.nshc").unwrap(), &mut code)
            .unwrap();
        assert_eq!(code, "code");
        fs::remove_dir_all(&dir).unwrap();
    }
}
