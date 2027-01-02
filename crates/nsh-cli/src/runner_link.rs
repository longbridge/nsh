//! An app's own release runner linked from the prebuilt runner's objects
//! (#1644), with no Rust, Visual Studio or Xcode on the machine: the parts
//! of `nsh/base` the app does not import are left out of the executable.
//!
//! The release runner (Windows x86_64, macOS arm64, Linux x86_64) reaches each part but
//! the core only through its gate, `nsh_part_<name>`, which its build
//! resolves to the part (`-alternatename:nsh_part_<name>=nsh_have_<name>`
//! on Windows, `-alias _nsh_have_<name> _nsh_part_<name>` on macOS, see the
//! runners' `build.rs`). Next to the runner, its link kit
//! `<runner>.link/` holds what linking it took: `link.rsp`, the linker's
//! arguments with `${KIT}` for the kit's own directory, and the objects
//! and libraries they name, rustc's metadata taken out (on macOS also
//! `sdk/`, stubs of the system libraries the runner imports, so that no
//! SDK is needed). Linking again with the gates of the parts nothing
//! imports resolved to `nsh_part_none` makes the linker drop those parts'
//! code. The kit's linker (`rust-lld`) is a component of the distribution
//! (`windows-linker`, `macos-linker`, `linux-linker`), added the first time
//! an app is packaged.
//!
//! The Linux runner's gates are `--defsym=nsh_part_<name>=nsh_have_<name>`
//! (`crates/nsh-linux-app/build.rs`), and its kit `nsh-linux-app.link/`
//! is made the same way (`crates/nsh-linux-app/script/link-kit.js`): it
//! holds glibc's start files, `libc_nonshared.a` and stubs of its shared
//! libraries, so that the app needs the glibc of the release and not this
//! machine's, and names the other system libraries by their runtime file
//! (`-l:libgtk-4.so.1`), which the link finds in this machine's library
//! directories, so no `-dev` package is needed. Its linker,
//! `linker/bin/ld.lld` with the LLVM library it loads, is the component
//! `linux-linker`; without it, a system `ld.lld` will do.
//!
//! Android's release library has a kit per ABI, `runtime/android/release/link/<abi>/`
//! (the component `android-link-kit`), made by
//! `crates/nsh-platform-android/script/link-kit.js` with the same `--defsym`
//! gates (`crates/nsh-platform-android/build.rs`) and the NDK's stubs of the
//! system's libraries, so packaging needs no NDK. `rust-lld` links for every
//! system, so its linker is this machine's own ([`HOST_LINKER`]).

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::Context as _;

/// The system a link kit links a runner for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Os {
    Windows,
    Macos,
    Ios,
    Linux,
    Android,
}

/// This machine's own linker component, which links Android's library too,
/// and where the distribution has it. `None`: none is published for it.
const HOST_LINKER: Option<(&str, &str)> = if cfg!(all(target_os = "macos", target_arch = "aarch64"))
{
    Some((
        "macos-linker",
        "runtime/macos/nsh-macos-app.link/linker/bin/rust-lld",
    ))
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some((
        "linux-linker",
        "runtime/linux/nsh-linux-app.link/linker/bin/ld.lld",
    ))
} else if cfg!(all(windows, target_arch = "x86_64")) {
    Some((
        "windows-linker",
        "runtime/windows/nsh-windows-app.link/bin/ld.lld.exe",
    ))
} else {
    None
};

impl Os {
    /// `rust-lld`'s flavor for the system's linker.
    fn flavor(self) -> &'static str {
        match self {
            Os::Windows => "gnu",
            Os::Macos | Os::Ios => "darwin",
            Os::Linux | Os::Android => "gnu",
        }
    }

    /// The component that holds the kit's linker (`None`: this machine has
    /// none).
    fn component(self) -> Option<&'static str> {
        match self {
            Os::Windows => Some("windows-linker"),
            // iOS link kits run on macOS and share the same Mach-O `rust-lld`.
            Os::Macos | Os::Ios => Some("macos-linker"),
            Os::Linux => Some("linux-linker"),
            Os::Android => HOST_LINKER.map(|(component, _)| component),
        }
    }

    /// The kit's own linker.
    fn own_linker(self, kit: &Path) -> PathBuf {
        match self {
            Os::Windows => kit.join("bin").join("ld.lld.exe"),
            // Next to `lib/libLLVM.dylib`, which it loads.
            Os::Macos | Os::Ios => kit.join("linker/bin/rust-lld"),
            // With the LLVM library it loads, in `linker/lib`.
            Os::Linux | Os::Android => kit.join("linker/bin/ld.lld"),
        }
    }

    /// A Rust toolchain's `rust-lld` for the system, under its sysroot.
    fn toolchain_linker(self) -> String {
        let host = match self {
            Os::Windows => "x86_64-pc-windows-msvc".to_owned(),
            Os::Macos | Os::Ios => "aarch64-apple-darwin".to_owned(),
            Os::Linux => "x86_64-unknown-linux-gnu".to_owned(),
            Os::Android => {
                let arch = std::env::consts::ARCH;
                if cfg!(windows) {
                    format!("{arch}-pc-windows-msvc")
                } else if cfg!(target_os = "macos") {
                    format!("{arch}-apple-darwin")
                } else {
                    format!("{arch}-unknown-linux-gnu")
                }
            }
        };
        let exe = if host.contains("windows") { ".exe" } else { "" };
        format!("lib/rustlib/{host}/bin/rust-lld{exe}")
    }
}

/// The arguments' file of a link kit.
const ARGS: &str = "link.rsp";

/// The link kit of `runner`, when it has one.
pub(crate) fn kit_for(runner: &Path) -> Option<PathBuf> {
    let stem = runner.file_stem()?;
    let kit = runner.with_file_name(format!("{}.link", stem.to_string_lossy()));
    kit.join(ARGS).is_file().then_some(kit)
}

/// Whether `kit`'s `link.rsp` defines every gate in `required` (for example,
/// `nsh_part_extra_speech` for a Link Kit built with `nsh-extra` gates).
pub(crate) fn kit_has_gates(kit: &Path, required: &[String]) -> bool {
    if required.is_empty() {
        return true;
    }
    let Ok(template) = fs::read_to_string(kit.join(ARGS)) else {
        return false;
    };
    template_has_gates(&template, required)
}

fn template_has_gates(template: &str, required: &[String]) -> bool {
    let lines: Vec<String> = template
        .lines()
        .map(|line| unquote(line.trim()))
        .filter(|line| !line.is_empty())
        .collect();
    let mut present = std::collections::HashSet::new();
    for i in 0..lines.len() {
        if let Some((gate, _, _, _)) = gate_of_arg(&lines[i]) {
            present.insert(gate.to_owned());
            continue;
        }
        if lines[i] == "-alias"
            && let Some(target) = lines.get(i + 2)
            && let Some(source) = lines.get(i + 1)
        {
            if let Some(part) = target.strip_prefix("_nsh_part_")
                && source == &format!("_nsh_have_{part}")
            {
                present.insert(format!("nsh_part_{part}"));
            } else if let Some(std_mod) = target.strip_prefix("_nsh_std_")
                && source == &format!("_nsh_have_std_{std_mod}")
            {
                present.insert(format!("nsh_std_{std_mod}"));
            } else if let Some(feature) = target.strip_prefix("_nsh_feature_")
                && source == &format!("_nsh_have_feature_{feature}")
            {
                present.insert(format!("nsh_feature_{feature}"));
            }
        }
    }
    required.iter().all(|g| present.contains(g))
}

/// The file `name` in the output directory `out`, to [`link`] a runner to:
/// neither it nor the linker's arguments beside it may be a symbolic link.
pub(crate) fn output(out: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let linked = out.join(name);
    for file in [&linked, &arguments(&linked)] {
        crate::output_dir::check(out, file)?;
    }
    Ok(linked)
}

/// Where [`link`] writes the linker's arguments for `out`.
fn arguments(out: &Path) -> PathBuf {
    out.with_extension("rsp")
}

/// Links `kit`'s runner to `out` ([`output`]) with the parts whose gates are in `gates`
/// ([`crate::web::linked_gates`]) and none of the others.
pub(crate) fn link(
    os: Os,
    kit: &Path,
    gates: &[String],
    out: &Path,
) -> anyhow::Result<Vec<String>> {
    let template = read_template(kit)?;
    let (mut args, left_out) = args(&template, &slashes(kit), gates, &slashes(out));
    if matches!(os, Os::Macos | Os::Ios) && !args.iter().any(|a| a == "-dead_strip_dylibs") {
        // Drop unused system frameworks (e.g. CoreLocation, Speech, PhotosUI,
        // Metal) once dead-stripping removes all symbol references to them.
        args.push("-dead_strip_dylibs".to_owned());
    }
    run(os, kit, &args, out)?;
    Ok(left_out)
}

/// Whether this machine can have a linker for Android's library: its own
/// component, `NSH_LLD`, an NDK or a Rust toolchain.
pub(crate) fn links_android() -> bool {
    HOST_LINKER.is_some() || linker(Os::Android, Path::new("")).is_ok()
}

/// Links Android's library from `kit` as [`link`] does, stripped to `out`
/// and with its symbol table to `symbols`, for the stacks of native crashes.
/// Both carry one build ID, by which crash tools match them.
pub(crate) fn link_android(
    kit: &Path,
    gates: &[String],
    out: &Path,
    symbols: &Path,
) -> anyhow::Result<Vec<String>> {
    let template = read_template(kit)?;
    let (stripped, left_out) = android_args(&template, &slashes(kit), gates, &slashes(out), true);
    let (whole, _) = android_args(&template, &slashes(kit), gates, &slashes(symbols), false);
    std::thread::scope(|scope| {
        let whole = scope.spawn(|| run(Os::Android, kit, &whole, symbols));
        run(Os::Android, kit, &stripped, out)?;
        whole
            .join()
            .map_err(|_| anyhow::anyhow!("linking the library with its symbols panicked"))?
    })?;
    Ok(left_out)
}

/// [`args`] of Android's library, stripped or not. The linker would take the
/// build ID from what it writes, which differs between the two, so it is
/// named here: by this build of nsh, the kit's ABI and the parts left out.
fn android_args(
    template: &str,
    kit: &str,
    gates: &[String],
    out: &str,
    strip: bool,
) -> (Vec<String>, Vec<String>) {
    use sha2::Digest as _;
    let (mut args, left_out) = args(template, kit, gates, out);
    let mut hash = sha2::Sha256::new();
    for part in [env!("CARGO_PKG_VERSION"), env!("NSH_GIT_SHA"), template]
        .into_iter()
        .chain(left_out.iter().map(String::as_str))
    {
        hash.update(part);
        hash.update([0]);
    }
    let id: String = hash.finalize()[..20]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    args.retain(|a| !a.starts_with("--build-id") && (strip || a != "--strip-all"));
    args.push(format!("--build-id=0x{id}"));
    (args, left_out)
}

fn read_template(kit: &Path) -> anyhow::Result<String> {
    let path = kit.join(ARGS);
    fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))
}

/// Runs `kit`'s linker with `args`, which write `out`.
fn run(os: Os, kit: &Path, args: &[String], out: &Path) -> anyhow::Result<()> {
    let rsp = arguments(out);
    crate::output_dir::write(
        out.parent().context("runner directory")?,
        &rsp,
        args.iter().map(|a| quote(a)).collect::<Vec<_>>().join("\n"),
    )?;
    let lld = linker(os, kit)?;
    let mut command = Command::new(&lld);
    command.args(["-flavor", os.flavor()]);
    if os == Os::Linux {
        for dir in system_library_dirs() {
            command.arg(format!("-L{dir}"));
        }
    }
    let output = command
        .arg(format!("@{}", rsp.display()))
        .output()
        .with_context(|| format!("run {}", lld.display()))?;
    let _ = fs::remove_file(&rsp);
    anyhow::ensure!(
        output.status.success(),
        "linking the runner failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// The linker's arguments from `template` (one per line), for the kit in
/// `kit` and the executable `out`; and the parts left out, those whose
/// gate is not in `gates`.
fn args(template: &str, kit: &str, gates: &[String], out: &str) -> (Vec<String>, Vec<String>) {
    let kept = |gate: &str| gates.iter().any(|g| g == gate);
    let mut left_out = Vec::new();
    let mut args: Vec<String> = template
        .lines()
        .map(|line| unquote(line.trim()))
        .filter(|line| !line.is_empty())
        .map(|line| line.replace("${KIT}", kit))
        .collect();
    for i in 0..args.len() {
        // Windows: `...alternatename:nsh_part_<part>=nsh_have_<part>` (or
        // `nsh_std_<name>=nsh_have_std_<name>`), Linux: `--defsym=...`.
        if let Some((gate, name, have, none)) = gate_of_arg(&args[i]) {
            let (gate, name, have, none) =
                (gate.to_owned(), name.to_owned(), have.to_owned(), none);
            if !kept(&gate) {
                args[i] = args[i].replace(&format!("={have}"), &format!("={none}"));
                left_out.push(name);
            }
            continue;
        }
        // macOS / iOS: `-alias _nsh_have_<part> _nsh_part_<part>`,
        // `-alias _nsh_have_std_<name> _nsh_std_<name>`, or
        // `-alias _nsh_have_feature_<name> _nsh_feature_<name>`.
        if args[i] == "-alias"
            && let Some(target) = args.get(i + 2).cloned()
            && let Some(source) = args.get(i + 1)
        {
            if let Some(part) = target.strip_prefix("_nsh_part_")
                && source == &format!("_nsh_have_{part}")
                && !kept(&format!("nsh_part_{part}"))
            {
                args[i + 1] = "_nsh_part_none".to_owned();
                left_out.push(part.to_owned());
            } else if let Some(std_mod) = target.strip_prefix("_nsh_std_")
                && source == &format!("_nsh_have_std_{std_mod}")
                && !kept(&format!("nsh_std_{std_mod}"))
            {
                args[i + 1] = "_nsh_std_none".to_owned();
                left_out.push(std_mod.to_owned());
            } else if let Some(feature) = target.strip_prefix("_nsh_feature_")
                && source == &format!("_nsh_have_feature_{feature}")
                && !kept(&format!("nsh_feature_{feature}"))
            {
                args[i + 1] = format!("_{}", feature_none(feature));
                left_out.push(feature.to_owned());
            }
        }
    }
    args.extend(["-o".to_owned(), out.to_owned()]);
    (args, left_out)
}

/// The directories of this machine's shared libraries, where the Linux
/// kit's `-l:<runtime file>` are found (none elsewhere: the Windows and
/// macOS kits have their own libraries and stubs).
fn system_library_dirs() -> Vec<String> {
    if !cfg!(target_os = "linux") {
        return Vec::new();
    }
    [
        "/lib/x86_64-linux-gnu",
        "/usr/lib/x86_64-linux-gnu",
        "/lib64",
        "/usr/lib64",
        "/lib",
        "/usr/lib",
    ]
    .into_iter()
    .filter(|dir| Path::new(dir).is_dir())
    .map(str::to_owned)
    .collect()
}

/// What the gate of `feature` resolves to in an app without it: an empty
/// function, for the updater the table of what stands in for it
/// (`runtime::updater` of nsh-core).
fn feature_none(feature: &str) -> &'static str {
    match feature {
        "updater" => "nsh_feature_none_updater",
        _ => "nsh_feature_none",
    }
}

/// The gate (`(gate_name, short_name, have_symbol, none_symbol)`) that the
/// argument resolves on Windows (`alternatename:<gate>=<have>`) or Linux
/// (`--defsym=<gate>=<have>`), covering both `nsh_part_<part>` and
/// `nsh_std_<name>`.
fn gate_of_arg(arg: &str) -> Option<(&str, &str, &str, &'static str)> {
    let (_, alias) = arg
        .split_once("alternatename:")
        .or_else(|| arg.split_once("--defsym="))?;
    let (gate, have) = alias.split_once('=')?;
    if let Some(part) = gate.strip_prefix("nsh_part_") {
        return (have == format!("nsh_have_{part}")).then_some((gate, part, have, "nsh_part_none"));
    }
    if let Some(std_mod) = gate.strip_prefix("nsh_std_") {
        return (have == format!("nsh_have_std_{std_mod}")).then_some((
            gate,
            std_mod,
            have,
            "nsh_std_none",
        ));
    }
    if let Some(feature) = gate.strip_prefix("nsh_feature_") {
        return (have == format!("nsh_have_feature_{feature}")).then_some((
            gate,
            feature,
            have,
            feature_none(feature),
        ));
    }
    None
}

/// The distribution's linker for a kit that has none of its own: iOS kits
/// reuse the macOS kit's, Android's this machine's.
fn shared_linker(os: Os, kit: &Path) -> Option<PathBuf> {
    let path = match os {
        Os::Ios => "runtime/macos/nsh-macos-app.link/linker/bin/rust-lld",
        Os::Android => HOST_LINKER?.1,
        Os::Windows | Os::Macos | Os::Linux => return None,
    };
    Some(crate::component::distribution_of(kit)?.join(path))
}

/// Adds the kit's linker, the component `windows-linker`, `macos-linker`
/// or `linux-linker`, when `kit` is an installed distribution's and has no
/// linker yet: the linker (`rust-lld`) comes with the first app packaged,
/// not with nsh.
pub(crate) fn ensure_linker(os: Os, kit: &Path) -> anyhow::Result<()> {
    let own = os.own_linker(kit);
    if own.is_file() || std::env::var_os("NSH_LLD").is_some() {
        return Ok(());
    }
    let Some(component) = os.component() else {
        return Ok(());
    };
    let Some(root) = crate::component::distribution_of(kit) else {
        return Ok(());
    };
    let linker = shared_linker(os, kit).unwrap_or(own);
    if linker.is_file() {
        return Ok(());
    }
    crate::component::ensure_optional(&root, component, &linker)
}

/// The linker: the kit's own, else a shared distribution linker (iOS reuses
/// `macos-linker`, Android this machine's), else `NSH_LLD`, else for Android
/// the NDK's, else the `rust-lld` of a Rust toolchain.
fn linker(os: Os, kit: &Path) -> anyhow::Result<PathBuf> {
    let own = os.own_linker(kit);
    if own.is_file() {
        return Ok(own);
    }
    if let Some(shared) = shared_linker(os, kit)
        && shared.is_file()
    {
        return Ok(shared);
    }
    if let Some(lld) = std::env::var_os("NSH_LLD") {
        return Ok(lld.into());
    }
    if os == Os::Android
        && let Some(lld) = crate::android::Sdk::find()
            .ok()
            .and_then(|sdk| sdk.ndk_linker())
    {
        return Ok(lld);
    }
    if os == Os::Linux
        && let Some(lld) = std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join("ld.lld"))
                .find(|lld| lld.is_file())
        })
    {
        return Ok(lld);
    }
    let sysroot = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .context("no linker in the runner's link kit, and no Rust toolchain for rust-lld")?;
    let sysroot = String::from_utf8_lossy(&sysroot.stdout).trim().to_owned();
    let lld = Path::new(&sysroot).join(os.toolchain_linker());
    anyhow::ensure!(lld.is_file(), "no rust-lld in {sysroot}");
    Ok(lld)
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn quote(arg: &str) -> String {
    format!("\"{}\"", arg.replace('"', "\\\""))
}

fn unquote(arg: &str) -> String {
    arg.strip_prefix('"')
        .and_then(|a| a.strip_suffix('"'))
        .map_or_else(|| arg.to_owned(), |a| a.replace("\\\"", "\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: &str = "\"-m\"\n\"i386pep\"\n\"${KIT}/lib/libnsh_base.a\"\n\
        \"-Xlink=-alternatename:nsh_part_editor=nsh_have_editor\"\n\
        \"-Xlink=-alternatename:nsh_part_plot=nsh_have_plot\"\n";

    #[cfg(unix)]
    #[test]
    fn a_runner_is_linked_to_no_link() {
        let dir = crate::temp::dir("runner-output").unwrap();
        let name = "nsh-macos-app.linked";
        assert_eq!(output(&dir, name).unwrap(), dir.join(name));
        for link in [name, "nsh-macos-app.rsp"] {
            std::os::unix::fs::symlink("elsewhere", dir.join(link)).unwrap();
            assert!(output(&dir, name).is_err(), "{link}");
            fs::remove_file(dir.join(link)).unwrap();
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_gates_of_parts_not_imported_resolve_to_none() {
        let gates = ["nsh_part_core".to_owned(), "nsh_part_plot".to_owned()];
        let (args, left_out) = args(TEMPLATE, "C:/kit", &gates, "C:/out/App.exe");
        assert_eq!(
            args,
            [
                "-m",
                "i386pep",
                "C:/kit/lib/libnsh_base.a",
                "-Xlink=-alternatename:nsh_part_editor=nsh_part_none",
                "-Xlink=-alternatename:nsh_part_plot=nsh_have_plot",
                "-o",
                "C:/out/App.exe",
            ]
        );
        assert_eq!(left_out, ["editor"]);
    }

    #[test]
    fn the_linux_gates_of_parts_not_imported_resolve_to_none() {
        let template = "\"${KIT}/lib/Scrt1.o\"\n\"--defsym=nsh_part_editor=nsh_have_editor\"\n\
            \"--defsym=nsh_part_plot=nsh_have_plot\"\n\"-l:libgtk-4.so.1\"\n";
        let gates = ["nsh_part_plot".to_owned()];
        let (args, left_out) = args(template, "/kit", &gates, "/out/app");
        assert_eq!(
            args,
            [
                "/kit/lib/Scrt1.o",
                "--defsym=nsh_part_editor=nsh_part_none",
                "--defsym=nsh_part_plot=nsh_have_plot",
                "-l:libgtk-4.so.1",
                "-o",
                "/out/app",
            ]
        );
        assert_eq!(left_out, ["editor"]);
    }

    #[test]
    fn the_aliases_of_parts_not_imported_resolve_to_none() {
        let template = "\"-syslibroot\"\n\"${KIT}/sdk\"\n\"${KIT}/lib/libnsh_base.a\"\n\
            \"-alias\"\n\"_nsh_have_editor\"\n\"_nsh_part_editor\"\n\
            \"-alias\"\n\"_nsh_have_plot\"\n\"_nsh_part_plot\"\n\
            \"-alias\"\n\"_main_alias\"\n\"_other\"\n";
        let gates = ["nsh_part_core".to_owned(), "nsh_part_plot".to_owned()];
        let (args, left_out) = args(template, "/kit", &gates, "/out/App");
        assert_eq!(
            args,
            [
                "-syslibroot",
                "/kit/sdk",
                "/kit/lib/libnsh_base.a",
                "-alias",
                "_nsh_part_none",
                "_nsh_part_editor",
                "-alias",
                "_nsh_have_plot",
                "_nsh_part_plot",
                "-alias",
                "_main_alias",
                "_other",
                "-o",
                "/out/App",
            ]
        );
        assert_eq!(left_out, ["editor"]);
    }

    #[test]
    fn a_kit_is_found_next_to_its_runner() {
        let dir = std::env::temp_dir().join(format!("nsh-link-kit-{}", std::process::id()));
        let kit = dir.join("nsh-windows-app.link");
        fs::create_dir_all(&kit).unwrap();
        let runner = dir.join("nsh-windows-app.exe");
        assert_eq!(kit_for(&runner), None);
        fs::write(kit.join(ARGS), TEMPLATE).unwrap();
        assert_eq!(kit_for(&runner), Some(kit));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ios_link_kit_uses_darwin_flavor_and_macos_linker() {
        assert_eq!(Os::Ios.flavor(), "darwin");
        assert_eq!(Os::Ios.component(), Some("macos-linker"));
        let dir = std::env::temp_dir().join(format!("nsh-ios-link-kit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let kit = dir.join("nsh-ios-app.link");
        fs::create_dir_all(&kit).unwrap();
        let runner = dir.join("nsh-ios-app");
        fs::write(
            kit.join(ARGS),
            "-alias\n_nsh_have_editor\n_nsh_part_editor\n",
        )
        .unwrap();
        assert_eq!(kit_for(&runner), Some(kit));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn this_machines_linker_is_in_the_component_named_for_it() {
        let Some((name, path)) = HOST_LINKER else {
            assert_eq!(Os::Android.component(), None);
            return;
        };
        assert_eq!(Os::Android.component(), Some(name));
        let component = crate::component::Component::named(name).unwrap();
        assert!(component.holds(path), "{name} does not hold {path}");
    }

    /// Android's gates: each named for its part in `build.rs` and in
    /// `src/gates.rs`, and the parts those of the Linux runner.
    #[test]
    fn android_has_the_gates_of_the_other_runners() {
        let read = |path: &str| {
            let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
            fs::read_to_string(crates.join(path)).unwrap()
        };
        // The entries of `const PARTS`, features and order included.
        let parts = |path: &str| -> Vec<String> {
            read(path)
                .lines()
                .skip_while(|line| !line.starts_with("const PARTS"))
                .skip(1)
                .take_while(|line| *line != "];")
                .map(|line| line.trim().to_owned())
                .collect()
        };
        let android = parts("nsh-platform-android/build.rs");
        assert!(android.len() > 10, "{android:?}");
        assert_eq!(android, parts("nsh-linux-app/build.rs"));
        let gates = read("nsh-platform-android/src/gates.rs");
        let declared = gates.matches(" => nsh_part_").count();
        assert_eq!(declared, android.len());
        for entry in &android {
            let part = entry.split('"').nth(1).unwrap();
            let gate = format!("{part} => nsh_part_{part} / nsh_have_{part},");
            assert!(gates.contains(&gate), "no `{gate}` in gates.rs");
        }
    }

    #[test]
    fn an_android_library_and_its_symbols_share_a_build_id() {
        let template = "\"-shared\"\n\"--build-id=sha1\"\n\
            \"--defsym=nsh_part_editor=nsh_have_editor\"\n\
            \"--defsym=nsh_feature_shader=nsh_have_feature_shader\"\n\"--strip-all\"\n";
        let id = |args: &[String]| {
            let ids: Vec<_> = args
                .iter()
                .filter(|a| a.starts_with("--build-id"))
                .cloned()
                .collect();
            assert_eq!(ids.len(), 1);
            ids[0].clone()
        };
        let keep = ["nsh_part_editor".to_owned()];
        let (stripped, left_out) = android_args(template, "/kit", &keep, "/out/libnsh.so", true);
        let (whole, _) = android_args(template, "/kit", &keep, "/symbols/libnsh.so", false);
        assert_eq!(left_out, ["shader"]);
        assert!(stripped.iter().any(|a| a == "--strip-all"));
        assert!(!whole.iter().any(|a| a == "--strip-all"));
        assert_eq!(id(&stripped), id(&whole));
        // `0x` and 20 bytes, as a SHA-1 one.
        assert_eq!(id(&whole).len(), "--build-id=0x".len() + 40);
        // Another set of parts is another library.
        let (other, _) = android_args(template, "/kit", &[], "/out/libnsh.so", true);
        assert_ne!(id(&stripped), id(&other));
    }

    #[test]
    fn standard_module_gates_resolve_to_none_across_all_linkers() {
        let keep_zlib = ["nsh_std_zlib".to_owned()];
        // macOS / iOS Mach-O aliases
        let darwin = "\"-alias\"\n\"_nsh_have_std_zlib\"\n\"_nsh_std_zlib\"\n\
            \"-alias\"\n\"_nsh_have_std_crypto\"\n\"_nsh_std_crypto\"\n";
        let (a, left) = args(darwin, "/kit", &keep_zlib, "/out/App");
        assert_eq!(
            a,
            [
                "-alias",
                "_nsh_have_std_zlib",
                "_nsh_std_zlib",
                "-alias",
                "_nsh_std_none",
                "_nsh_std_crypto",
                "-o",
                "/out/App",
            ]
        );
        assert_eq!(left, ["crypto"]);

        // Linux --defsym
        let linux = "\"--defsym=nsh_std_zlib=nsh_have_std_zlib\"\n\
            \"--defsym=nsh_std_crypto=nsh_have_std_crypto\"\n";
        let (a, left) = args(linux, "/kit", &keep_zlib, "/out/app");
        assert_eq!(
            a,
            [
                "--defsym=nsh_std_zlib=nsh_have_std_zlib",
                "--defsym=nsh_std_crypto=nsh_std_none",
                "-o",
                "/out/app",
            ]
        );
        assert_eq!(left, ["crypto"]);

        // Windows -alternatename
        let win = "\"-Xlink=-alternatename:nsh_std_zlib=nsh_have_std_zlib\"\n\
            \"-Xlink=-alternatename:nsh_std_crypto=nsh_have_std_crypto\"\n";
        let (a, left) = args(win, "C:/kit", &keep_zlib, "C:/out/App.exe");
        assert_eq!(
            a,
            [
                "-Xlink=-alternatename:nsh_std_zlib=nsh_have_std_zlib",
                "-Xlink=-alternatename:nsh_std_crypto=nsh_std_none",
                "-o",
                "C:/out/App.exe",
            ]
        );
        assert_eq!(left, ["crypto"]);
    }

    #[test]
    fn feature_gates_resolve_to_none_across_all_linkers() {
        let none: [String; 0] = [];
        let keep_shader = ["nsh_feature_shader".to_owned()];

        let darwin = "\"-alias\"\n\"_nsh_have_feature_shader\"\n\"_nsh_feature_shader\"\n";
        let (a, left) = args(darwin, "/kit", &none, "/out/App");
        assert_eq!(
            a,
            [
                "-alias",
                "_nsh_feature_none",
                "_nsh_feature_shader",
                "-o",
                "/out/App",
            ]
        );
        assert_eq!(left, ["shader"]);
        let (a, left) = args(darwin, "/kit", &keep_shader, "/out/App");
        assert_eq!(a[1], "_nsh_have_feature_shader");
        assert!(left.is_empty());

        let linux = "\"--defsym=nsh_feature_shader=nsh_have_feature_shader\"\n";
        let (a, left) = args(linux, "/kit", &none, "/out/app");
        assert_eq!(
            a,
            [
                "--defsym=nsh_feature_shader=nsh_feature_none",
                "-o",
                "/out/app"
            ]
        );
        assert_eq!(left, ["shader"]);

        let win = "\"-Xlink=-alternatename:nsh_feature_shader=nsh_have_feature_shader\"\n";
        let (a, left) = args(win, "C:/kit", &none, "C:/out/App.exe");
        assert_eq!(
            a,
            [
                "-Xlink=-alternatename:nsh_feature_shader=nsh_feature_none",
                "-o",
                "C:/out/App.exe",
            ]
        );
        assert_eq!(left, ["shader"]);
    }

    #[test]
    fn the_updaters_gate_resolves_to_a_table_of_its_own() {
        for (template, have, none) in [
            (
                "\"-alias\"\n\"_nsh_have_feature_updater\"\n\"_nsh_feature_updater\"\n",
                "_nsh_have_feature_updater",
                "_nsh_feature_none_updater",
            ),
            (
                "\"--defsym=nsh_feature_updater=nsh_have_feature_updater\"\n",
                "--defsym=nsh_feature_updater=nsh_have_feature_updater",
                "--defsym=nsh_feature_updater=nsh_feature_none_updater",
            ),
            (
                "\"-Xlink=-alternatename:nsh_feature_updater=nsh_have_feature_updater\"\n",
                "-Xlink=-alternatename:nsh_feature_updater=nsh_have_feature_updater",
                "-Xlink=-alternatename:nsh_feature_updater=nsh_feature_none_updater",
            ),
        ] {
            let (a, left) = args(template, "/kit", &[], "/out/app");
            assert!(a.iter().any(|a| a == none), "{a:?}");
            assert_eq!(left, ["updater"]);
            let keep = ["nsh_feature_updater".to_owned()];
            let (a, left) = args(template, "/kit", &keep, "/out/app");
            assert!(a.iter().any(|a| a == have), "{a:?}");
            assert!(left.is_empty());
        }
    }

    #[test]
    fn extra_and_websocket_gates_are_detected_and_rewritten() {
        let darwin = "\"-alias\"\n\"_nsh_have_extra_speech\"\n\"_nsh_part_extra_speech\"\n\
            \"-alias\"\n\"_nsh_have_extra_location\"\n\"_nsh_part_extra_location\"\n\
            \"-alias\"\n\"_nsh_have_feature_websocket\"\n\"_nsh_feature_websocket\"\n";
        assert!(template_has_gates(
            darwin,
            &[
                "nsh_part_extra_speech".into(),
                "nsh_feature_websocket".into()
            ]
        ));
        assert!(!template_has_gates(
            darwin,
            &["nsh_part_extra_camera".into()]
        ));
        let keep = ["nsh_part_extra_speech".to_owned()];
        let (a, left) = args(darwin, "/kit", &keep, "/out/App");
        assert_eq!(
            a,
            [
                "-alias",
                "_nsh_have_extra_speech",
                "_nsh_part_extra_speech",
                "-alias",
                "_nsh_part_none",
                "_nsh_part_extra_location",
                "-alias",
                "_nsh_feature_none",
                "_nsh_feature_websocket",
                "-o",
                "/out/App",
            ]
        );
        assert_eq!(left, ["extra_location", "websocket"]);
    }
}
