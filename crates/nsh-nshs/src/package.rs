//! Compiled apps: as a file, as a development server sends them, and the
//! program that makes them.

use nshs::{CompiledModule, Vm};

use crate::{App, extensions, hot, manifest::Manifest};

/// What a package's bytes begin with.
pub(crate) const PACKAGE_MAGIC: &[u8; 8] = b"NSHSPK04";
/// Of a package sent ([`Package::to_sent`]): the rest is compressed.
pub(crate) const SENT_MAGIC: &[u8; 8] = b"NSHSPKZ4";
/// What the sources of a package begin with ([`Package::is_sources`]).
pub(crate) const SOURCES_MAGIC: &str = "NSHSSRC1";
/// The most a package sent is unpacked to.
pub(crate) const MAX_SENT: usize = 1 << 30;

/// The version of the nshs crate, which does not say it itself. A test
/// holds it to the lockfile.
macro_rules! nshs_version {
    () => {
        "0.0.2"
    };
}

/// What a development server and a host both name when the server's packages
/// ([`Package::to_bytes`]) are the host's to run, as they name QuickJS's
/// bytecode by its version: nshs's version, nsh's (whose runtime is compiled
/// into the app) and the format.
pub const PACKAGE_VERSION: &str = concat!(
    "nshs-",
    nshs_version!(),
    "+nsh-",
    env!("CARGO_PKG_VERSION"),
    "/04"
);

/// The version of nshs that compiles and runs the apps.
pub const NSHS_VERSION: &str = nshs_version!();

/// A compiled app with what it needs of its directory ([`App::package`]).
#[derive(Clone)]
pub struct Package {
    /// Its entry module, as it was named when compiled.
    pub(crate) path: String,
    pub(crate) manifest: Manifest,
    /// The modules that do not run when the app starts with it: old
    /// versions, which a running app needs ([`hot`]).
    pub(crate) without: Vec<String>,
    pub(crate) module: nshs::Bytes,
    /// What the app is compiled from, for one that takes extensions
    /// ([`hot::Builder::extend`]) and one not compiled yet (`module` is
    /// empty: [`Package::from_sources`]).
    pub(crate) state: Option<Vec<u8>>,
}

impl std::fmt::Debug for Package {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Package")
            .field("path", &self.path)
            .field("module", &self.module.len())
            .finish_non_exhaustive()
    }
}

impl Package {
    /// Whether `bytes` begin as a package's do ([`Package::to_bytes`]).
    pub fn is(bytes: &[u8]) -> bool {
        bytes.starts_with(PACKAGE_MAGIC) || bytes.starts_with(SENT_MAGIC)
    }

    /// The package of the release `info` (`appInfo()`), in place of what
    /// `nsh.json` says of a development build.
    pub fn with_app_info(mut self, info: &nsh_core::platform::AppInfo) -> Self {
        self.manifest.app_info = app_info_json(info);
        self
    }

    /// Whether `text` is an app's sources ([`App::publish`]).
    pub fn is_sources(text: &str) -> bool {
        text.starts_with(SOURCES_MAGIC)
    }

    /// The package of the app `text` has the sources of ([`App::publish`]),
    /// which is compiled when it starts; `None` for other text.
    pub fn from_sources(text: &str) -> Option<Self> {
        let (head, state) = text.strip_prefix(SOURCES_MAGIC)?.split_once('\n')?;
        let (path, manifest) = serde_json::from_str(head).ok()?;
        Some(Self {
            path,
            manifest,
            without: Vec::new(),
            module: Vec::new().into(),
            state: Some(state.as_bytes().to_vec()),
        })
    }

    /// The package in one piece, for a file.
    pub fn to_bytes(&self) -> Vec<u8> {
        let state = self.state.as_deref().unwrap_or_default();
        let head = (&self.path, &self.manifest, &self.without, state.len());
        let head = serde_json::to_vec(&head).unwrap_or_default();
        let mut out = PACKAGE_MAGIC.to_vec();
        out.extend((head.len() as u32).to_le_bytes());
        out.extend(head);
        out.extend(state);
        // (Aligned, so that it is used where it is.)
        out.resize(out.len().next_multiple_of(16), 0);
        out.extend_from_slice(&self.module);
        out
    }

    /// [`Package::to_bytes`], compressed: what a development server sends.
    pub fn to_sent(&self) -> Vec<u8> {
        let bytes = self.to_bytes();
        match zstd::bulk::compress(&bytes, 1) {
            Ok(packed) => {
                let mut out = SENT_MAGIC.to_vec();
                out.extend((bytes.len() as u64).to_le_bytes());
                out.extend(packed);
                out
            }
            Err(_) => bytes,
        }
    }

    /// The package [`Package::to_bytes`] or [`Package::to_sent`] wrote;
    /// `None` for other bytes.
    pub fn from_bytes(bytes: impl Into<nshs::Bytes>) -> Option<Self> {
        let bytes = bytes.into();
        if let Some(sent) = bytes.strip_prefix(SENT_MAGIC) {
            let (len, packed) = sent.split_first_chunk::<8>()?;
            let len = usize::try_from(u64::from_le_bytes(*len)).ok()?;
            let bytes = zstd::bulk::decompress(packed, len.min(MAX_SENT)).ok()?;
            return Self::from_bytes(bytes);
        }
        let rest = bytes.strip_prefix(PACKAGE_MAGIC)?;
        let (len, rest) = rest.split_first_chunk::<4>()?;
        let (head, rest) = rest.split_at_checked(u32::from_le_bytes(*len) as usize)?;
        let (path, manifest, without, state) = serde_json::from_slice(head).ok()?;
        let (state, rest) = rest.split_at_checked(state)?;
        let module = (bytes.len() - rest.len()).next_multiple_of(16);
        if module > bytes.len() {
            return None;
        }
        Some(Self {
            path,
            manifest,
            without,
            state: (!state.is_empty()).then(|| state.to_vec()),
            module: bytes.slice(module..bytes.len()),
        })
    }
}

/// What `appInfo()` reports for `info`, as JSON.
pub(crate) fn app_info_json(info: &nsh_core::platform::AppInfo) -> String {
    serde_json::json!({
        "id": info.id,
        "name": info.name,
        "version": info.version,
        "build": info.build,
        "development": info.development,
    })
    .to_string()
}

/// What a hot update's code is on nshs, `package` being its app
/// ([`Package::to_bytes`]): text, as the dev server sends it.
pub fn update_code(package: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(package)
}

/// The package of an update's code ([`update_code`]).
pub fn update_package(code: &str) -> Option<Package> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD.decode(code);
    Package::from_bytes(bytes.ok()?)
}

/// The program that compiles an app with the crates it has of its own
/// (`nsh package --nshs`), whose sets are among `ui_sets`: its arguments
/// are the entry module, the file to write the package to, and what
/// `appInfo()` reports as JSON (else what `nsh.json` says, as a development
/// build). `--hot=<file>` in place of the last: the package is the next
/// build of the one `file` keeps ([`hot::Builder`]); prints whether it is an
/// `update` of it, one to `start` with, or `unchanged`. `--sources=<file>`
/// after the app info writes its sources there too ([`App::publish`]).
/// `--extension=<id>`: the entry is that extension's, and what is written its
/// code ([`extensions::ExtensionCode`]); prints the files it was compiled
/// from.
pub fn package_main(ui_sets: &[nsh_core::element::Registry]) -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [entry, out, info @ ..] = &args[..] else {
        eprintln!("usage: <entry.tsx> <out> [<app info JSON> | --hot=<state>]");
        return std::process::ExitCode::FAILURE;
    };
    if let Some(state) = info.first().and_then(|a| a.strip_prefix("--hot=")) {
        return match hot_build(entry, out, state, ui_sets) {
            Ok(said) => {
                println!("{said}");
                std::process::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    let write = |out: &str, bytes: &[u8]| -> Result<(), String> {
        std::fs::write(out, bytes).map_err(|e| format!("{out}: {e}"))
    };
    if let Some(id) = info.first().and_then(|a| a.strip_prefix("--extension=")) {
        let compiled = extensions::ExtensionCode::compile(entry, id, ui_sets)
            .map_err(|e| e.0)
            .and_then(|(code, files)| write(out, &code.to_bytes()).map(|()| files));
        return match compiled {
            Ok(files) => {
                for file in files {
                    println!("{}", file.display());
                }
                std::process::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    let written = std::fs::read_to_string(entry)
        .map_err(|e| format!("{entry}: {e}"))
        .and_then(|source| {
            let path = entry.replace('\\', "/");
            let release = match info.first() {
                Some(info) => {
                    let info = serde_json::from_str(info).map_err(|e| e.to_string())?;
                    Some(nsh_core::platform::AppInfo::from_json(&info))
                }
                None => None,
            };
            if let Some(file) = info.get(1).and_then(|a| a.strip_prefix("--sources=")) {
                let (package, sources) =
                    App::publish(&path, &source, ui_sets, release.as_ref()).map_err(|e| e.0)?;
                write(file, sources.as_bytes())?;
                return write(out, &package.to_bytes());
            }
            let mut package = App::package(&path, &source, ui_sets, None).map_err(|e| e.0)?;
            if let Some(info) = &release {
                package = package.with_app_info(info);
            }
            write(out, &package.to_bytes())
        });
    match written {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// [`package_main`] with `--hot=<state>`.
pub(crate) fn hot_build(
    entry: &str,
    out: &str,
    state: &str,
    ui_sets: &[nsh_core::element::Registry],
) -> Result<&'static str, String> {
    let mut builder = hot::Builder::new(entry, ui_sets, None);
    if let Ok(before) = std::fs::read(state) {
        builder = builder.with_state(&before);
    }
    let (said, package) = match builder.build().map_err(|e| e.0)? {
        hot::Build::Unchanged => ("unchanged", None),
        hot::Build::Update(package) => ("update", Some(package)),
        hot::Build::Start(package) => ("start", Some(package)),
    };
    let bytes = package.map(|p| p.to_sent()).unwrap_or_default();
    std::fs::write(out, bytes).map_err(|e| format!("{out}: {e}"))?;
    std::fs::write(state, builder.state()).map_err(|e| format!("{state}: {e}"))?;
    Ok(said)
}

/// About how many bytes of native code a package has: all functions of most
/// apps, which then need not compile them while they run.
pub(crate) const NATIVE_BYTES: usize = 8 << 20;

/// Gives `module`, of a release, native code. Without it, which is no error,
/// the app compiles what it uses often, as it does in development.
pub(crate) fn add_native_code(vm: &Vm, module: &mut CompiledModule) {
    if let Err(e) = vm.make_native(module, NATIVE_BYTES, &native_order) {
        log::warn!("the package has no native code: {e}");
    }
}

/// Which files' functions get native code first in a package that has no
/// room for that of all: of what every app does all the time.
pub(crate) fn native_order(file: &str) -> u32 {
    match file {
        "nsh:components" => 2,
        _ if file.starts_with("nsh") => 0,
        _ if file.starts_with("<prelude:") => 1,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn nshs_version_is_the_locked_one() {
        let lock = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock"),
        )
        .unwrap();
        let entry = format!("name = \"nshs\"\nversion = \"{}\"\n", super::NSHS_VERSION);
        assert!(
            lock.replace("\r\n", "\n").contains(&entry),
            "Cargo.lock has another nshs than {}: update nshs_version!",
            super::NSHS_VERSION
        );
    }
}
