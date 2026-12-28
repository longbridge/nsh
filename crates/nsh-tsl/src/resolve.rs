//! Imports that say no path (`import { Api } from "example-app-api"`), as
//! the bundler finds them for QuickJS: `compilerOptions.paths` of the
//! `tsconfig.json` over the importing file, then the packages of the
//! `node_modules` directories over it. Only TypeScript counts, declarations
//! included: a package's JavaScript is nothing ts-lite compiles.
//!
//! NSH's modules and the app's Rust modules are registered and found before
//! these; what `tsconfig.json` says of them (`.nsh/types`) is for editors.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde_json::Value;

/// By importing module, and by what its import says: the module found.
pub(crate) type Found = BTreeMap<String, BTreeMap<String, String>>;

/// The module `specifier` names in the file `importer`, both as ts-lite
/// names them; `None` for a relative one, and for what is not found.
pub(crate) fn find(importer: &str, specifier: &str) -> Option<String> {
    let bare = !specifier.starts_with('.') && !specifier.starts_with('/');
    let builtin = specifier.split(['/', ':']).next() == Some("nsh") || specifier.contains(':');
    if !bare || builtin || !Path::new(importer).is_absolute() {
        return None;
    }
    let dirs = || Path::new(importer).ancestors().skip(1);
    let found = dirs()
        .find(|dir| dir.join("tsconfig.json").is_file())
        .and_then(|dir| mapped(&dir.join("tsconfig.json"), specifier))
        .or_else(|| dirs().find_map(|dir| packaged(&dir.join("node_modules"), specifier)))?;
    Some(name(&found))
}

/// [`find`], for a program whose files are all on disk.
pub(crate) struct OnDisk;

impl ts_lite::Resolve for OnDisk {
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String> {
        find(importer, specifier)
    }
}

/// `path` as ts-lite names it.
fn name(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    let text = path.to_string_lossy().replace('\\', "/");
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

fn packaged(modules: &Path, specifier: &str) -> Option<PathBuf> {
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
        exports
            .into_iter()
            .for_each(|e| conditions(e, &mut targets));
        if rest.is_none() {
            let of = |k: &str| manifest[k].as_str();
            targets.extend(
                ["types", "typings", "module", "main"]
                    .iter()
                    .filter_map(|k| of(k)),
            );
        }
        let found = targets.iter().find_map(|t| typescript(&package.join(t)));
        if found.is_some() {
            return found;
        }
    }
    typescript(&rest.map_or(package.clone(), |r| package.join(r)))
}

/// The files an entry of `exports` names, for an importing TypeScript.
fn conditions<'a>(of: &'a Value, out: &mut Vec<&'a str>) {
    match of {
        Value::String(file) => out.push(file),
        Value::Array(all) => all.iter().for_each(|v| conditions(v, out)),
        Value::Object(by) => ["source", "types", "import", "default"]
            .iter()
            .filter_map(|k| by.get(*k))
            .for_each(|v| conditions(v, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_packages() {
        let dir = std::env::temp_dir().join(format!("nsh-tsl-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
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
        let importer = name(&dir.join("app/src/Main.tsx"));
        let of = |specifier: &str| {
            let found = find(&importer, specifier)?;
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
        let _ = std::fs::remove_dir_all(dir);
    }
}
