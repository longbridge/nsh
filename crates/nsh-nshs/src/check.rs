//! Checking an app's TypeScript with nshs for an engine that runs
//! JavaScript: `nsh build --nshs --target web`. What only nshs's
//! language has is made TypeScript; the bundler does the rest.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
};

use nsh_core::element::{Registry, description::SetDescription};
use nshs::{JsOptions, Vm};

use crate::{
    Error, Shared,
    manifest::Manifest,
    sources::{self, RUNTIME_MODULES},
    ui_sets, vm,
};

/// The specifier the sources import [`RUNTIME`] by, those that need it.
pub const RUNTIME_SPECIFIER: &str = "nshs/runtime";

/// The JavaScript behind what nshs's language has and JavaScript lacks.
pub const RUNTIME: &str = nshs::JS_RUNTIME;

/// What [`check`] found.
#[derive(Debug, Clone, Default)]
pub struct Checked {
    /// The app's modules, those with nothing to bundle too (types).
    pub files: Vec<PathBuf>,
    /// Those that are not TypeScript as they are written.
    pub sources: Vec<Source>,
}

/// A module of an app that is not TypeScript as it is written.
#[derive(Debug, Clone)]
pub struct Source {
    /// Its file.
    pub path: PathBuf,
    /// Its TypeScript (or TSX), every line where it was.
    pub code: String,
    /// The source map (JSON) to the file.
    pub map: String,
}

/// Type-checks the app whose entry module is `entry`, which is served the UI
/// sets `sets`.
pub fn check(entry: &Path, sets: &[SetDescription]) -> Result<Checked, Error> {
    let path = entry.to_string_lossy();
    let source = std::fs::read_to_string(entry).map_err(|e| Error(format!("{path}: {e}")))?;
    let shared = Rc::new(RefCell::new(Shared::default()));
    let runtime: Vec<&Registry> = nsh_core::runtime::registries()
        .iter()
        .filter(|r| r.specifier().is_some_and(|s| RUNTIME_MODULES.contains(&s)))
        .collect();
    let manifest = Manifest::read(&path);
    let mut vm: Vm = vm::new(&shared, &manifest)?;
    sources::add(&mut vm, &manifest, None, |known| {
        let mut modules = ui_sets::modules(&runtime, known);
        let sets = ui_sets::described(sets, known);
        // (`nsh/base` stands in where the app is given no such set.)
        modules.retain(|(name, _)| !sets.iter().any(|(set, _)| set == name));
        modules.extend(sets);
        modules
    })?;
    let options = JsOptions {
        runtime: RUNTIME_SPECIFIER.into(),
        keep_types: true,
        ..JsOptions::default()
    };
    let program = vm
        .compile_js(&path, &source, &options)
        .map_err(|e| Error(e.to_string()))?;
    let mut out = Checked::default();
    for m in program.modules {
        // (Assets have modules too, which the bundler makes itself.)
        if !m.path.ends_with(".ts") && !m.path.ends_with(".tsx") {
            continue;
        }
        let path = PathBuf::from(m.path);
        if m.changed {
            out.sources.push(Source {
                path: path.clone(),
                code: m.code,
                map: m.map.unwrap_or_default(),
            });
        }
        out.files.push(path);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nsh-nshs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            std::fs::write(dir.join(file), text).unwrap();
        }
        dir.join("App.tsx")
    }

    fn base() -> Vec<SetDescription> {
        nsh_base::registry()
            .sets()
            .into_iter()
            .filter_map(SetDescription::of)
            .collect()
    }

    #[test]
    fn gives_what_is_not_typescript() {
        let entry = app(
            "check",
            &[
                (
                    "App.tsx",
                    "import { View, Text, mount, signal } from \"nsh\";\n\
                     import { Button } from \"nsh/base\";\n\
                     import { double } from \"./double\";\n\
                     const n = signal(1);\n\
                     mount(() => <View><Button onClick={() => n.set(double(n()))}>x</Button><Text>{n()}</Text></View>);\n",
                ),
                (
                    "double.ts",
                    "const names = { a: 1 };\n\
                     export const all = { [K in keyof names]: 2 };\n\
                     export const double = (n: number): number => n * all.a;\n",
                ),
            ],
        );
        let checked = check(&entry, &base()).unwrap();
        assert_eq!(checked.files.len(), 2, "{checked:?}");
        let sources = checked.sources;
        // (The entry is TypeScript as it is.)
        assert_eq!(sources.len(), 1, "{sources:?}");
        assert!(sources[0].path.ends_with("double.ts"));
        assert!(sources[0].code.contains(RUNTIME_SPECIFIER));
        assert!(sources[0].code.contains("(n: number): number"));
    }

    #[test]
    fn says_what_is_wrong() {
        let entry = app(
            "wrong",
            &[(
                "App.tsx",
                "import { Button } from \"nsh/base\";\n\
                 import { mount } from \"nsh\";\n\
                 mount(() => <Button size={1}>x</Button>);\nconst n: number = \"a\";\n",
            )],
        );
        let error = check(&entry, &base()).unwrap_err().to_string();
        assert!(error.contains("App.tsx:4"), "{error}");
    }
}
