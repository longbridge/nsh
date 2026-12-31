//! The wasm-bindgen release for the host running nsh, not the app's target.
//! Only the version whose glue we test has pinned checksums.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, bail, ensure};
use nsh_updater::sha256;

use super::KNOWN;

pub(super) struct Build<'a> {
    target: &'a str,
    archive: &'a str,
    binary: &'a str,
}

/// SHA-256 of the official release archive and of its wasm-bindgen executable.
/// Linux's static builds work on both glibc and musl.
pub(super) fn build(version: &str, explicit: bool, os: &str, arch: &str) -> Option<Build<'static>> {
    if explicit || version != KNOWN {
        return None;
    }
    Some(match (os, arch) {
        ("windows", "x86_64") => Build {
            target: "x86_64-pc-windows-msvc",
            archive: "79e348c169d0c10c0b287647f1e753d0985353ca96800bc29be8f4261baf13e6",
            binary: "7923ed91d8ece7a2986dc5de9395bff2a8e5cae483330b13d0ec97a955b0e351",
        },
        ("macos", "aarch64") => Build {
            target: "aarch64-apple-darwin",
            archive: "81d4a23d56b3c3eb8187658329116d50e0b228a93b343825fb71f70179051cd1",
            binary: "6ad2f953d8abcb36d6b084df221fb2f0716217854c1b8df938aa2f5678d1b948",
        },
        ("macos", "x86_64") => Build {
            target: "x86_64-apple-darwin",
            archive: "7e028879a68ec53dae14048b55cc5215f6df75b17a9c1426fac8fa086d3202fd",
            binary: "79df2660c5f4d5d4ae79120eb0e8b06344996c9a4723ea6c50724d38d3edd377",
        },
        ("linux", "x86_64") => Build {
            target: "x86_64-unknown-linux-musl",
            archive: "82d12bb940e2d4e72e0d5605387fc1b8ca179044e012b620f0ce4e7440e8320e",
            binary: "fb59da714982a04273e9e4b09a85e523e5dd04de35b1a4a8b1641785ee7a71cf",
        },
        ("linux", "aarch64") => Build {
            target: "aarch64-unknown-linux-musl",
            archive: "2ed4351c35dd9440308bbb02767d47ea278efe851a52465300f3c94f5b6c2a87",
            binary: "3eca0c124bce4a136d451fa0498faac33370bf72b504e63697c847b536ef7c62",
        },
        _ => return None,
    })
}

impl Build<'_> {
    pub(super) fn cached(&self) -> anyhow::Result<PathBuf> {
        self.install(&crate::check::cache()?, |name| {
            let url = format!(
                "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/{KNOWN}/{name}.tar.gz"
            );
            let step = crate::ui::Step::start(format!("downloading wasm-bindgen {KNOWN}"));
            let agent: ureq::Agent = crate::self_update::download_config().build().into();
            let bytes = agent
                .get(&url)
                .call()
                .with_context(|| format!("download {url}"))?
                .into_body()
                .with_config()
                .limit(16 * 1024 * 1024)
                .read_to_vec()?;
            step.done_with(
                format!("downloaded wasm-bindgen {KNOWN}"),
                Some(&crate::ui::bytes(bytes.len())),
            );
            Ok(bytes)
        })
    }

    fn install(
        &self,
        cache: &Path,
        download: impl FnOnce(&str) -> anyhow::Result<Vec<u8>>,
    ) -> anyhow::Result<PathBuf> {
        let name = format!("wasm-bindgen-{KNOWN}-{}", self.target);
        let member = Path::new(&name).join(format!("wasm-bindgen{}", env::consts::EXE_SUFFIX));
        let cli = cache.join(&member);
        let verified = |file: &Path| -> anyhow::Result<bool> {
            Ok(file.is_file() && sha256(&fs::read(file)?) == self.binary)
        };
        if verified(&cli)? {
            return Ok(cli);
        }

        let bytes = download(&name)?;
        ensure!(
            sha256(&bytes) == self.archive,
            "{name}.tar.gz does not match its SHA-256"
        );
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes.as_slice()));
        for entry in archive.entries()? {
            let mut entry = entry?;
            if !entry.header().entry_type().is_file() || entry.path()?.as_ref() != member {
                continue;
            }
            // Never expose a partial executable, even when two builds fetch it at once.
            fs::create_dir_all(cache.join(&name))?;
            let staging = cli.with_extension(format!("partial-{}", std::process::id()));
            let result = (|| {
                entry.unpack(&staging)?;
                ensure!(
                    verified(&staging)?,
                    "{} does not match its SHA-256",
                    member.display()
                );
                if let Err(error) = fs::rename(&staging, &cli)
                    && !verified(&cli)?
                {
                    return Err(error.into());
                }
                Ok(cli)
            })();
            let _ = fs::remove_file(staging);
            return result;
        }
        bail!("{name}.tar.gz has no {}", member.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_only_the_pinned_version_for_known_hosts_without_an_override() {
        assert!(build(KNOWN, false, "windows", "x86_64").is_some());
        assert!(build(KNOWN, true, "windows", "x86_64").is_none());
        assert!(build("0.2.128", false, "linux", "x86_64").is_none());
        assert!(build(KNOWN, false, "windows", "aarch64").is_none());
    }

    #[test]
    fn checks_the_archive_before_unpacking_and_the_cached_cli_before_reuse() {
        let cache = env::temp_dir().join(format!("nsh-bindgen-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&cache);
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        let binary = b"tool";
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o755);
        header.set_size(binary.len() as u64);
        let member = format!(
            "wasm-bindgen-{KNOWN}-test/wasm-bindgen{}",
            env::consts::EXE_SUFFIX
        );
        tar.append_data(&mut header, &member, binary.as_slice())
            .unwrap();
        let archive = tar.into_inner().unwrap().finish().unwrap();
        let build = Build {
            target: "test",
            archive: &sha256(&archive),
            binary: &sha256(binary),
        };
        let error = build.install(&cache, |_| Ok(vec![0])).unwrap_err();
        assert!(error.to_string().contains("SHA-256"));
        assert!(!cache.exists());
        let cli = build.install(&cache, |_| Ok(archive.clone())).unwrap();
        assert_eq!(cli, cache.join(member));
        assert_eq!(build.install(&cache, |_| panic!("cache hit")).unwrap(), cli);
        fs::write(&cli, b"changed").unwrap();
        build.install(&cache, |_| Ok(archive)).unwrap();
        assert_eq!(fs::read(cli).unwrap(), binary);
        fs::remove_dir_all(cache).unwrap();
    }
}
