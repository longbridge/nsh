//! Imports that say no path (`import { Api } from "example-app-api"`), as
//! the bundler finds them for QuickJS: what `nsh.json` (`"resolve"`) and
//! `nsh.lock` say of them, `compilerOptions.paths` of the `tsconfig.json`
//! over the importing file, then the packages of the `node_modules`
//! directories over it. Only TypeScript counts, declarations included: a
//! package's JavaScript is nothing nshs compiles.
//!
//! NSH's modules and the app's Rust modules are registered and found before
//! these; what `tsconfig.json` says of them (`.nsh/types`) is for editors.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// By importing module, and by what its import says: the module found.
pub(crate) type Found = BTreeMap<String, BTreeMap<String, String>>;

/// The module without anything in it, which an import left out names.
pub(crate) const EMPTY: &str = "nsh:empty";

/// What an app says of its imports: `"resolve"` of its `nsh.json`, and the
/// TSX its nshm export (`nsh.lock`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Settings {
    /// The export conditions of packages (`None`: `browser`).
    conditions: Option<Vec<String>>,
    /// What stands in for an import, and for those under it (`from/...`): a
    /// file or another module, `None` for none ([`EMPTY`]).
    alias: Vec<(String, Option<String>)>,
    /// Where the nshm that export TSX are, by package name: what the URLs of
    /// their files are made of (`assets.rs`). Only where the app is compiled.
    #[serde(skip)]
    pub(crate) nshm: Vec<(String, PathBuf)>,
}

impl Settings {
    /// Those of the app in `dir`, whose `nsh.json` is `config`. What cannot
    /// be read of them the bundler tells, which checks them.
    pub(crate) fn read(dir: &Path, config: &Value) -> Self {
        let resolve = &config["resolve"];
        let list = resolve["conditions"].as_array();
        let conditions = list.and_then(|list| {
            let names = list.iter().map(|name| name.as_str().map(str::to_owned));
            names.collect()
        });
        let aliases = resolve["alias"].as_object().into_iter().flatten();
        let mut alias: Vec<_> = aliases
            .filter_map(|(from, to)| {
                let to = match to {
                    Value::Bool(false) => None,
                    Value::String(to) if to.starts_with('.') => Some(name(&dir.join(to))),
                    Value::String(to) => Some(to.clone()),
                    _ => return None,
                };
                Some((from.clone(), to))
            })
            .collect();
        let packages = packages(dir);
        for (specifier, file) in exports(&packages) {
            if !alias.iter().any(|(from, _)| *from == specifier) {
                alias.push((specifier, Some(name(&file))));
            }
        }
        let mut nshm: Vec<_> = packages
            .iter()
            .filter(|(package, _)| package["exports"].is_object())
            .filter_map(|(package, at)| {
                let at = PathBuf::from(name(at));
                Some((package["name"].as_str()?.to_owned(), at))
            })
            .collect();
        // One inside another's directory is found first.
        nshm.sort_by_key(|(_, at)| std::cmp::Reverse(at.components().count()));
        Self {
            conditions,
            alias,
            nshm,
        }
    }

    /// Without what stands in for `modules`, which are there themselves.
    pub(crate) fn without(&self, modules: &[(String, String)]) -> Self {
        let mut out = self.clone();
        out.alias
            .retain(|(from, _)| !modules.iter().any(|(name, _)| name == from));
        out
    }

    /// The module `specifier` names in the file `importer`, both as nshs
    /// names them; `None` for a relative one, and for what is not found.
    pub(crate) fn find(&self, importer: &str, specifier: &str) -> Option<String> {
        let bare = !specifier.starts_with('.') && !specifier.starts_with('/');
        let of_nsh = specifier.split(['/', ':']).next() == Some("nsh");
        if !bare || of_nsh || !Path::new(importer).is_absolute() {
            return None;
        }
        let aliased = self.alias.iter().find_map(|(from, to)| {
            let rest = specifier.strip_prefix(from.as_str())?;
            (rest.is_empty() || rest.starts_with('/')).then_some((to, rest))
        });
        match aliased {
            None => self.installed(importer, specifier),
            Some((None, _)) => Some(EMPTY.to_owned()),
            Some((Some(to), rest)) if Path::new(to).is_absolute() => {
                typescript(Path::new(&format!("{to}{rest}"))).map(|file| name(&file))
            }
            Some((Some(to), rest)) => {
                let to = format!("{to}{rest}");
                Some(self.installed(importer, &to).unwrap_or(to))
            }
        }
    }

    /// [`Settings::find`] in `tsconfig.json` and `node_modules`.
    fn installed(&self, importer: &str, specifier: &str) -> Option<String> {
        if specifier.contains(':') {
            return None;
        }
        let dirs = || Path::new(importer).ancestors().skip(1);
        let packages = || dirs().map(|dir| dir.join("node_modules"));
        let found = dirs()
            .find(|dir| dir.join("tsconfig.json").is_file())
            .and_then(|dir| mapped(&dir.join("tsconfig.json"), specifier))
            .or_else(|| packages().find_map(|dir| self.packaged(&dir, specifier)))?;
        Some(name(&found))
    }
}

/// The nshm of the app in `dir`, each with its directory: what its
/// `nsh.lock` says, as nsh's bundler reads it (`nsh_bundler::nshm`; the
/// CLI installs what the lock names before it builds).
fn packages(dir: &Path) -> Vec<(Value, PathBuf)> {
    let lock = read_json(&dir.join("nsh.lock")).unwrap_or_default();
    let home = || {
        let of = |name: &str| std::env::var_os(name).filter(|dir| !dir.is_empty());
        let user = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        of("NSH_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(of(user)?).join(".nsh")))
    };
    let packages = lock["packages"].as_array().into_iter().flatten();
    let found = packages.filter_map(|package| {
        let at = match package["path"].as_str() {
            Some(path) => dir.join(path),
            None => home()?.join("nshms").join(package["dir"].as_str()?),
        };
        // As the bundler takes it: a link in the app to an nshm outside it
        // names the nshm's files, not the app's.
        let at = dunce::canonicalize(&at).unwrap_or(at);
        Some((package.clone(), at))
    });
    found.collect()
}

/// The files `packages` export to TSX, by specifier.
fn exports(packages: &[(Value, PathBuf)]) -> Vec<(String, PathBuf)> {
    let files = packages.iter().filter_map(|(package, at)| {
        let exports = package["exports"].as_object()?;
        Some(exports.iter().filter_map(move |(specifier, file)| {
            Some((specifier.clone(), at.join(file.as_str()?)))
        }))
    });
    files.flatten().collect()
}

/// For a program whose files are all on disk.
pub(crate) struct OnDisk(pub(crate) Settings);

impl nshs::Resolve for OnDisk {
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String> {
        self.0.find(importer, specifier)
    }
}

/// `path` as nshs names it: without the prefix of a Windows verbatim path
/// (`\\?\C:\app`, `\\?\UNC\server\share\app`), which canonical paths keep
/// that are long or on a network share. nshs finds the imports of a module
/// without it.
pub(crate) fn unprefixed(path: &str) -> Cow<'_, str> {
    let prefix = path
        .strip_prefix("//?/")
        .or_else(|| path.strip_prefix(r"\\?\"));
    let Some(rest) = prefix else {
        return path.into();
    };
    let share = rest
        .strip_prefix("UNC/")
        .or_else(|| rest.strip_prefix(r"UNC\"));
    match share {
        Some(share) => format!("//{share}").into(),
        None if rest.as_bytes().get(1) == Some(&b':') => rest.into(),
        None => path.into(),
    }
}

/// `path` as nshs names it.
fn name(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    let text = path.to_string_lossy().replace('\\', "/");
    // (Only canonical paths of Windows have the prefix.)
    let text = match cfg!(windows) {
        true => unprefixed(&text),
        false => text.into(),
    };
    for part in text.split('/') {
        match part {
            "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part.to_owned()),
        }
    }
    parts.join("/")
}

/// The TypeScript file `path` names as tsc looks for one.
fn typescript(path: &Path) -> Option<PathBuf> {
    let text = path.to_string_lossy();
    let is_ts = [".ts", ".tsx", ".mts", ".cts", ".json"];
    if is_ts.iter().any(|e| text.ends_with(e)) && path.is_file() {
        return Some(path.to_owned());
    }
    let stem = [".mjs", ".cjs", ".js", ".jsx"]
        .iter()
        .find_map(|e| text.strip_suffix(e))
        .unwrap_or(&text);
    [
        ".ts",
        ".tsx",
        ".d.ts",
        "/index.ts",
        "/index.tsx",
        "/index.d.ts",
    ]
    .iter()
    .map(|ext| PathBuf::from(format!("{stem}{ext}")))
    .find(|p| p.is_file())
}

/// A JSON file that may have comments and trailing commas, as tsc reads
/// `tsconfig.json`.
fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if in_string => {
                out.push(c);
                out.extend(chars.next());
            }
            '"' => {
                in_string = !in_string;
                out.push(c);
            }
            '/' if !in_string && chars.peek() == Some(&'/') => {
                while chars.next_if(|c| *c != '\n').is_some() {}
            }
            '/' if !in_string && chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            ']' | '}' if !in_string => {
                let end = out.trim_end().len();
                if out[..end].ends_with(',') {
                    out.truncate(end - 1);
                }
                out.push(c);
            }
            c => out.push(c),
        }
    }
    serde_json::from_str(&out).ok()
}

/// The patterns of `paths` of the `tsconfig.json` at `file` (or of the one it
/// extends), each with the files it names.
fn paths(file: &Path, depth: usize) -> Vec<(String, Vec<PathBuf>)> {
    let Some(config) = read_json(file).filter(|_| depth < 8) else {
        return Vec::new();
    };
    let dir = file.parent().unwrap_or(Path::new(""));
    let options = &config["compilerOptions"];
    let base = options["baseUrl"]
        .as_str()
        .map_or(dir.into(), |b| dir.join(b));
    if let Some(map) = options["paths"].as_object() {
        let targets = |v: &Value| -> Vec<PathBuf> {
            let all = v.as_array().into_iter().flatten();
            all.filter_map(|t| Some(base.join(t.as_str()?))).collect()
        };
        return map.iter().map(|(k, v)| (k.clone(), targets(v))).collect();
    }
    let extends = match &config["extends"] {
        Value::String(one) => vec![one.as_str()],
        Value::Array(all) => all.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    (extends.iter().rev())
        .filter(|e| e.starts_with('.'))
        .map(|e| paths(&dir.join(e), depth + 1))
        .find(|p| !p.is_empty())
        .unwrap_or_default()
}

fn mapped(tsconfig: &Path, specifier: &str) -> Option<PathBuf> {
    let paths = paths(tsconfig, 0);
    // An exact pattern first, else the one with the longest prefix.
    let mut matches: Vec<(usize, &str, &Vec<PathBuf>)> = (paths.iter())
        .filter_map(|(pattern, targets)| match pattern.split_once('*') {
            None => (pattern == specifier).then_some((usize::MAX, "", targets)),
            Some((before, after)) => {
                let rest = specifier.strip_prefix(before)?.strip_suffix(after)?;
                Some((before.len(), rest, targets))
            }
        })
        .collect();
    matches.sort_by_key(|m| std::cmp::Reverse(m.0));
    matches.into_iter().find_map(|(_, rest, targets)| {
        (targets.iter())
            .map(|t| PathBuf::from(t.to_string_lossy().replacen('*', rest, 1)))
            .filter(|t| !t.components().any(|c| c.as_os_str() == ".nsh"))
            .find_map(|t| typescript(&t))
    })
}

impl Settings {
    /// The file of the package `specifier` names in the `node_modules`
    /// directory `modules`.
    fn packaged(&self, modules: &Path, specifier: &str) -> Option<PathBuf> {
        if !modules.is_dir() {
            return None;
        }
        let names = if specifier.starts_with('@') { 2 } else { 1 };
        let mut parts = specifier.splitn(names + 1, '/');
        let package: Vec<&str> = parts.by_ref().take(names).collect();
        let (package, rest) = (modules.join(package.join("/")), parts.next());
        if let Some(manifest) = read_json(&package.join("package.json")) {
            let key = rest.map_or(".".to_owned(), |r| format!("./{r}"));
            let exports = match &manifest["exports"] {
                Value::Object(map) if map.keys().any(|k| k.starts_with('.')) => map.get(&key),
                Value::Null => None,
                whole => rest.is_none().then_some(whole),
            };
            let mut targets = Vec::new();
            (exports.into_iter()).for_each(|e| self.exported(e, &mut targets));
            if rest.is_none() {
                let fields = ["types", "typings", "module", "main"];
                targets.extend(fields.iter().filter_map(|k| manifest[*k].as_str()));
            }
            let found = targets.iter().find_map(|t| typescript(&package.join(t)));
            if found.is_some() {
                return found;
            }
        }
        typescript(&rest.map_or(package.clone(), |r| package.join(r)))
    }

    /// The files an entry of `exports` names, for an importing TypeScript.
    fn exported<'a>(&self, of: &'a Value, out: &mut Vec<&'a str>) {
        match of {
            Value::String(file) => out.push(file),
            Value::Array(all) => all.iter().for_each(|v| self.exported(v, out)),
            Value::Object(by) => {
                let own = self.conditions.iter().flatten().map(String::as_str);
                let browser = self.conditions.is_none().then_some("browser");
                (["source", "types"].into_iter().chain(own).chain(browser))
                    .chain(["import", "module", "default"])
                    .filter_map(|k| by.get(k))
                    .for_each(|v| self.exported(v, out));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_paths_are_named_as_their_imports() {
        for (path, named) in [
            ("//?/C:/app/App.tsx", "C:/app/App.tsx"),
            ("//?/UNC/host/share/App.tsx", "//host/share/App.tsx"),
            (r"\\?\C:\app\App.tsx", r"C:\app\App.tsx"),
            (r"\\?\UNC\host\share\App.tsx", r"//host\share\App.tsx"),
            ("//?/Volume{1}/App.tsx", "//?/Volume{1}/App.tsx"),
            ("C:/app/App.tsx", "C:/app/App.tsx"),
            ("//host/share/App.tsx", "//host/share/App.tsx"),
            ("/app/App.tsx", "/app/App.tsx"),
        ] {
            assert_eq!(unprefixed(path), named);
            #[cfg(windows)]
            assert_eq!(name(Path::new(path)), named.replace('\\', "/"));
        }
    }

    #[test]
    fn paths_and_packages() {
        let dir = std::env::temp_dir().join(format!("nsh-nshs-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dunce::canonicalize(dir).unwrap();
        let write = |path: &str, text: &str| {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        write(
            "app/tsconfig.json",
            "{ // for editors\n \"extends\": [\"../base.json\"], /* \"a\": */ \"include\": [\"**/*\",], }",
        );
        write(
            "base.json",
            r#"{ "compilerOptions": { "baseUrl": "./app", "paths": {
                "nsh": [".nsh/types/nsh.d.ts"], "ui": [".nsh/types/ui.d.ts"],
                "@/*": ["src/*"], "@/api": ["types/api.d.ts"] } } }"#,
        );
        write("app/.nsh/types/ui.d.ts", "");
        write("app/src/a/index.tsx", "");
        write("app/types/api.d.ts", "");
        write(
            "node_modules/@x/kit/package.json",
            r#"{ "exports": { ".": { "import": "./dist/a.js", "types": "./a.d.ts" }, "./b": "./b.js" } }"#,
        );
        write("node_modules/@x/kit/a.d.ts", "");
        write("node_modules/@x/kit/b.ts", "");
        write("node_modules/plain/index.ts", "");
        write("node_modules/js/package.json", r#"{ "main": "index.js" }"#);
        write("node_modules/js/index.js", "");
        write(
            "node_modules/two/package.json",
            r#"{ "exports": { "worker": "./worker.js", "browser": "./browser.js" } }"#,
        );
        write("node_modules/two/worker.ts", "");
        write("node_modules/two/browser.ts", "");
        write("app/shims/a.ts", "");
        write("nshm/index.tsx", "");
        write("nshm/own.tsx", "");
        write(
            "app/nsh.lock",
            r#"{ "packages": [{ "name": "kit", "path": "../nshm",
                "exports": { "kit": "index.tsx", "own": "own.tsx" } }] }"#,
        );
        let of_app = |config: &str| {
            let config = serde_json::from_str(config).unwrap();
            Settings::read(&dir.join("app"), &config)
        };
        let settings = of_app("{}");
        let importer = name(&dir.join("app/src/Main.tsx"));
        let of = |specifier: &str| {
            let found = settings.find(&importer, specifier)?;
            Some(found.strip_prefix(&name(&dir))?.to_owned())
        };
        assert_eq!(of("@/a").as_deref(), Some("/app/src/a/index.tsx"));
        assert_eq!(of("@/api").as_deref(), Some("/app/types/api.d.ts"));
        assert_eq!(of("@x/kit").as_deref(), Some("/node_modules/@x/kit/a.d.ts"));
        assert_eq!(of("@x/kit/b").as_deref(), Some("/node_modules/@x/kit/b.ts"));
        assert_eq!(of("plain").as_deref(), Some("/node_modules/plain/index.ts"));
        for none in ["ui", "nsh", "nsh/base", "./a", "js", "none"] {
            assert_eq!(of(none), None, "{none}");
        }
        assert_eq!(of("two").as_deref(), Some("/node_modules/two/browser.ts"));
        assert_eq!(of("kit").as_deref(), Some("/nshm/index.tsx"));

        let settings = of_app(
            r#"{ "resolve": { "conditions": ["worker"], "alias": {
                "own": "./shims/a.ts", "node:fs": "./shims/a", "src": "./src",
                "other": "plain", "buf": "buffer", "none": false, "bad": 1 } } }"#,
        );
        let of = |specifier: &str| settings.find(&importer, specifier);
        let file = |path: &str| Some(name(&dir.join(path)));
        assert_eq!(of("two"), file("node_modules/two/worker.ts"));
        assert_eq!(of("own"), file("app/shims/a.ts"));
        assert_eq!(of("node:fs"), file("app/shims/a.ts"));
        assert_eq!(of("src/a"), file("app/src/a/index.tsx"));
        assert_eq!(of("other"), file("node_modules/plain/index.ts"));
        assert_eq!(of("buf").as_deref(), Some("buffer"));
        assert_eq!(of("none").as_deref(), Some(EMPTY));
        assert_eq!(of("bad"), None);
        assert_eq!(of("ownership"), None);
        let linked = [("own".to_owned(), String::new())];
        assert_eq!(settings.without(&linked).find(&importer, "own"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
