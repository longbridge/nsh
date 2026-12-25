//! An app's TypeScript checked before it is bundled, by a compiler the
//! bundler does not know (ts-lite: `nsh_tsl::check`).

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// Type-checks the app of an entry module. It may give sources to bundle in
/// place of its files.
#[derive(Clone)]
pub struct Checker(Arc<Check>);

type Check = dyn Fn(&Path) -> Result<Checked, String> + Send + Sync;

impl Checker {
    /// `check` is given the entry module, and returns what is wrong as text
    /// for people.
    pub fn new(check: impl Fn(&Path) -> Result<Checked, String> + Send + Sync + 'static) -> Self {
        Self(Arc::new(check))
    }

    pub(crate) fn check(&self, entry: &Path) -> Result<Checked, String> {
        (self.0)(entry)
    }
}

impl std::fmt::Debug for Checker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Checker")
    }
}

/// An app a [`Checker`] found nothing wrong with.
#[derive(Debug, Clone, Default)]
pub struct Checked {
    /// The files read, canonical.
    pub files: Vec<PathBuf>,
    /// By file, canonical: what is bundled in its place, those that have
    /// something.
    pub sources: HashMap<PathBuf, CheckedSource>,
    /// By specifier: JavaScript modules only those sources import.
    pub modules: HashMap<String, String>,
}

/// TypeScript bundled in place of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedSource {
    /// Every line is where the file has it.
    pub code: String,
    /// The source map (JSON) to the file.
    pub map: String,
}

impl Checked {
    /// The files bundled otherwise than in `before`.
    pub(crate) fn changed<'a>(&'a self, before: &'a Self) -> impl Iterator<Item = &'a Path> {
        let now = self.sources.iter();
        let now = now.filter(|(path, source)| before.sources.get(*path) != Some(*source));
        let gone = before.sources.keys();
        let gone = gone.filter(|path| !self.sources.contains_key(*path));
        now.map(|(path, _)| path.as_path())
            .chain(gone.map(PathBuf::as_path))
    }
}

/// What the plugin of a bundler serves; a hot bundler's changes with each
/// build.
pub(crate) type Shared = Arc<Mutex<Checked>>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BundleOptions, HotBundler, bundle};

    /// An app whose `n.ts` is JavaScript only once "checked": `@@` in it
    /// becomes a call of the module `check/runtime`.
    fn app(name: &str) -> (PathBuf, Checker) {
        let dir = std::env::temp_dir().join(format!("nsh-checked-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dunce::canonicalize(&dir).unwrap();
        let write = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
        write(
            "App.tsx",
            "import { mount, Text } from \"nsh\";\nimport { n } from \"./n\";\n\
             mount(() => <Text>{n}</Text>);\n",
        );
        write("n.ts", "export const n: string = @@;\n");
        write("types.ts", "export type T = 1;\n");
        let checker = Checker::new(|entry| {
            let dir = entry.parent().unwrap();
            let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap();
            if read("types.ts").contains("wrong") {
                return Err("types.ts: wrong".to_owned());
            }
            let code = "import { made } from \"check/runtime\"; ".to_owned()
                + &read("n.ts").replace("@@", "made()");
            let map = "{\"version\":3,\"names\":[],\"sources\":[\"n.ts\"],\"mappings\":\"AAAA\"}";
            Ok(Checked {
                files: ["App.tsx", "n.ts", "types.ts"].map(|f| dir.join(f)).into(),
                sources: [(
                    dir.join("n.ts"),
                    CheckedSource {
                        code,
                        map: map.to_owned(),
                    },
                )]
                .into(),
                modules: [(
                    "check/runtime".to_owned(),
                    "export const made = () => \"made\";".to_owned(),
                )]
                .into(),
            })
        });
        (dir, checker)
    }

    #[test]
    fn bundles_what_the_checker_gives() {
        let (dir, checker) = app("bundle");
        let options = |checker| BundleOptions {
            entry: dir.join("App.tsx"),
            checker,
            ..Default::default()
        };
        let again = checker.clone();
        let built = bundle(&options(Some(checker))).unwrap();
        assert!(built.code.contains("made()"), "{}", built.code);
        assert!(built.code.contains("\"made\""), "{}", built.code);
        assert!(bundle(&options(None)).is_err());
        std::fs::write(dir.join("types.ts"), "wrong").unwrap();
        let error = bundle(&options(Some(again))).unwrap_err();
        assert_eq!(error.plain, "types.ts: wrong");
    }

    #[test]
    fn hot_builds_check_again() {
        let (dir, checker) = app("hot");
        let mut hot = HotBundler::new(&dir.join("App.tsx"), &[])
            .unwrap()
            .with_checker(checker);
        let first = hot.rebuild().unwrap();
        assert!(first.script().0.contains("made()"));
        // Files of types only are not bundled, but watched.
        let types = dir.join("types.ts");
        assert!(
            first.watch_files.contains(&types),
            "{:?}",
            first.watch_files
        );
        std::fs::write(&types, "wrong").unwrap();
        let error = hot.rebuild_changed(std::slice::from_ref(&types));
        assert_eq!(error.unwrap_err().plain, "types.ts: wrong");
        std::fs::write(&types, "export type T = 2;\n").unwrap();
        hot.rebuild_changed(&[types]).unwrap();
        let n = dir.join("n.ts");
        std::fs::write(&n, "export const n: string = `${@@}!`;\n").unwrap();
        let edited = hot.rebuild_changed(&[n]).unwrap();
        assert!(edited.script().0.contains("${"), "{}", edited.script().0);
        assert!(!edited.script().0.contains("@@"));
    }
}
