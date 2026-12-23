//! UI sets (`nsh/base`, ...) on ts-lite: each set's module is TypeScript
//! made from its registry when the app starts. A component is a function
//! rendering through `nsh:components` with its spec's name; its props are
//! decoded by the spec's decoders ([`set_rust_prop`]).
//!
//! The set's other values (modules, classes, functions) are its
//! declarations (nsh-core's `declarations` feature): `undefined`, or
//! throwing when called (`docs/nsh-integration.md`).

use std::{
    collections::HashMap,
    fmt::Write as _,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use nsh_core::{
    NodeId, Op, Prop,
    element::{ComponentSpec, JsIn, PropKind, Registry},
};
use serde_json::json;

use crate::json_host::JsonHost;

/// The components of the sets the app is served, by spec name.
#[derive(Default)]
pub(crate) struct Specs {
    by_name: HashMap<String, Arc<ComponentSpec>>,
}

impl Specs {
    pub(crate) fn new(sets: &[Registry]) -> Self {
        let mut by_name = HashMap::new();
        for set in sets.iter().flat_map(Registry::sets) {
            for spec in set.specs() {
                by_name.insert(spec.name.to_owned(), spec);
            }
        }
        Self { by_name }
    }

    /// What `nsh:components` reads of spec `name`, as JSON (empty: no such
    /// component).
    pub(crate) fn describe(&self, name: &str) -> String {
        let Some(spec) = self.by_name.get(name) else {
            return String::new();
        };
        let keys: Vec<_> = spec
            .props
            .iter()
            .filter(|p| p.kind == PropKind::Value)
            .map(|p| json!([p.name, p.decode.is_some()]))
            .chain(spec.host_props().map(|h| json!([h, false])))
            .collect();
        json!({
            "name": spec.name,
            "export": spec.export,
            "slots": spec.slots().collect::<Vec<_>>(),
            "items": spec.items(),
            "events": spec.events.iter().map(|e| e.name).collect::<Vec<_>>(),
            "methods": spec.methods.iter().map(|m| m.name).collect::<Vec<_>>(),
            "children": spec.takes_children(),
            "lazy": spec.lazy_children,
            "keys": keys,
        })
        .to_string()
    }

    /// The op setting prop `key` of component `name` on `id` to `value`
    /// (JSON text; empty: `undefined`, the prop's default), or what went
    /// wrong.
    pub(crate) fn set_rust_prop(
        &self,
        id: NodeId,
        name: &str,
        key: &str,
        value: &str,
    ) -> Result<Option<Op>, String> {
        let Some(spec) = self.by_name.get(name) else {
            return Err(format!("no component `{name}`"));
        };
        let Some(prop) = spec.props.iter().find(|p| p.name == key) else {
            return Err(format!("{}: no prop `{key}`", spec.export));
        };
        let Some(decode) = prop.decode else {
            return Ok(None);
        };
        let decoded = if value.is_empty() {
            None
        } else {
            let value: serde_json::Value =
                serde_json::from_str(value).map_err(|e| format!("{}.{key}: {e}", spec.export))?;
            let host = JsonHost::new(value);
            let decoded = catch_unwind(AssertUnwindSafe(|| {
                nsh_core::element::__decoding_props_of(id, || decode(JsIn::new(&host, host.root())))
            }))
            .map_err(|_| format!("{}.{key}: the decoder panicked", spec.export))?;
            Some(decoded.map_err(|e| format!("{}.{key}: {e}", spec.export))?)
        };
        Ok(Some(Op::SetProp {
            id,
            prop: Prop::RustProp(prop.name, decoded),
        }))
    }
}

/// The TypeScript modules of `sets` and their submodules: (specifier,
/// source). Each set is three: `{set}:impl`, its components (rendered by
/// their specs) and native values; `{set}:decl.d.ts`, the rest of its
/// declarations ([`crate::stubs`]); and `{set}`, both.
///
/// `known`: the modules a set's declarations may use names of, and the
/// names each exports (`nsh:types`, `nsh`): the declarations import the
/// ones they mention (as nsh-js's `.nsh/types` do).
pub(crate) fn modules(
    sets: &[Registry],
    known: &[(&str, std::collections::HashSet<String>)],
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for set in sets.iter().flat_map(Registry::sets) {
        let Some(specifier) = set.specifier() else {
            continue;
        };
        let decl_name = format!("{specifier}:decl.d.ts");
        let impl_name = format!("{specifier}:impl");
        let dts = with_imports(&nsh_core::element::declarations(set, &[]), known);
        let implementation = implementation(set, &dts, &decl_name);
        let implemented = crate::stubs::exported_names(&implementation);
        let decl = crate::stubs::declarations(&dts, &impl_name, &implemented, IMPORTS);
        out.push((impl_name, implementation));
        out.push((decl_name, decl));
        out.push((
            specifier.to_owned(),
            format!(
                "export * from \"{specifier}:impl\";\nexport * from \"{specifier}:decl.d.ts\";\n"
            ),
        ));
    }
    out
}

/// `dts` with imports of the names it mentions of the `known` modules
/// (and does not declare itself).
fn with_imports(dts: &str, known: &[(&str, std::collections::HashSet<String>)]) -> String {
    let declared = crate::stubs::exported_names(dts);
    let mut words = std::collections::BTreeSet::new();
    let mut word = String::new();
    for c in dts.chars().chain([' ']) {
        if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
            word.push(c);
        } else if !word.is_empty() {
            words.insert(std::mem::take(&mut word));
        }
    }
    let mut out = String::new();
    let mut taken = std::collections::HashSet::new();
    for (module, names) in known {
        let names: Vec<&str> = words
            .iter()
            .filter(|w| names.contains(*w) && !declared.contains(*w) && taken.insert((*w).clone()))
            .map(String::as_str)
            .collect();
        if !names.is_empty() {
            let _ = writeln!(
                out,
                "import type {{ {} }} from {module:?};",
                names.join(", ")
            );
        }
    }
    out + dts
}

/// The specifiers of nsh's declaration files, as ts-lite's modules.
const IMPORTS: &[(&str, &str)] = &[
    ("./types", "nsh:types"),
    ("./index", "nsh"),
    ("./desktop", "nsh/desktop"),
];

/// `Input`, the input host element, with its props.
const INPUT: &str = "\
export interface IOSInputProps extends IOSProps, IOSInputHostProps {}
export interface InputProps extends CommonProps<InputStyle, InputRef>, InputHostProps {
  style?: StyleProp<InputStyle>;
  ios?: IOSInputProps;
}
export const Input = hostComponent<InputProps>(\"input\", true);
";

/// The native values `runtime/navigation.ts` implements (nsh-js's
/// `navigation::EXPORTS`).
const NAVIGATION: &[&str] = &["createNavStack", "NavStack", "NavPage", "Dialog"];

/// The types of [`NAVIGATION`] (nsh-js's `navigation::TYPES`).
const NAVIGATION_TYPES: &[&str] = &[
    "NavStackState",
    "NavStackProps",
    "NavStackChangeEvent",
    "StatusBarForeground",
    "StatusBar",
    "HeaderStyle",
    "NavPageProps",
    "DialogChangeReason",
    "DialogProps",
];

/// A set's implementation module: its components, typed as declared
/// (`dts`, whose types it imports from `decl`), rendered by their specs.
fn implementation(set: &Registry, dts: &str, decl: &str) -> String {
    let components: HashMap<String, &'static str> = set
        .specs()
        .iter()
        .map(|s| (s.export.clone(), s.name))
        .collect();
    let mut out = String::from(
        "// Made by nsh-tsl from the set's registry.\n\
         import { rustComponent, hostComponent } from \"nsh:components\";\n",
    );
    // What `INPUT` and the components need of `nsh:types`, and what the
    // declarations import of it.
    let mut core_types: std::collections::BTreeSet<String> = [
        "CommonProps",
        "InputHostProps",
        "InputRef",
        "InputStyle",
        "IOSInputHostProps",
        "IOSProps",
        "JSX",
        "StyleProp",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    // The declarations' imports and types, for the components' types.
    let mut body = String::new();
    let mut types = Vec::new();
    let mut done = std::collections::HashSet::new();
    for line in dts.lines() {
        if line.starts_with("import ") {
            let mut line = line.to_owned();
            for (from, to) in IMPORTS {
                line = line.replace(&format!("from \"{from}\""), &format!("from \"{to}\""));
            }
            if line.contains("\"nsh:types\"") {
                let names = line.split_once('{').and_then(|(_, r)| r.split_once('}'));
                for name in names.map(|(n, _)| n).unwrap_or("").split(',') {
                    if !name.trim().is_empty() {
                        core_types.insert(name.trim().to_owned());
                    }
                }
            } else {
                out.push_str(&line);
                out.push('\n');
            }
            continue;
        }
        let Some(rest) = line.strip_prefix("export ") else {
            continue;
        };
        let rest = rest.strip_prefix("declare ").unwrap_or(rest);
        let (kind, rest) = rest.split_once(' ').unwrap_or((rest, ""));
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
            .collect();
        if name.is_empty() {
            continue;
        }
        match kind {
            "interface" | "type" | "class" | "enum" => types.push(name),
            "const" => {
                let Some(spec) = components.get(&name) else {
                    continue;
                };
                // `export declare const Button: ((props: ButtonProps) => JSX.Element);`
                let Some(ty) = rest[name.len()..]
                    .strip_prefix(": ")
                    .and_then(|t| t.strip_suffix(';'))
                else {
                    continue;
                };
                if done.insert(name.clone()) {
                    let _ = writeln!(
                        body,
                        "export const {name}: {ty} = (props: any): JSX.Element => rustComponent({spec:?}, props);"
                    );
                }
            }
            "function" => {
                let Some(spec) = components.get(&name) else {
                    continue;
                };
                // `export declare function Dialog(props: DialogProps): JSX.Element;`
                let Some(sig) = rest[name.len()..].strip_suffix(';') else {
                    continue;
                };
                let param = sig
                    .split_once('(')
                    .map(|(_, p)| p.split([':', ')']).next().unwrap_or("").trim())
                    .unwrap_or("");
                if !param.is_empty() && done.insert(name.clone()) {
                    let _ = writeln!(
                        body,
                        "export function {name}{sig} {{\n  return rustComponent({spec:?}, {param});\n}}"
                    );
                }
            }
            _ => {}
        }
    }
    // Values `nsh-js` makes for the set: `Input` is a host element, the
    // navigation is `nsh:navigation`'s (with its types).
    let mut navigation = Vec::new();
    for name in set.native_value_names() {
        if *name == "Input" && done.insert("Input".to_owned()) {
            body.push_str(INPUT);
            done.insert("InputProps".to_owned());
            done.insert("IOSInputProps".to_owned());
        } else if NAVIGATION.contains(name) && done.insert((*name).to_owned()) {
            navigation.push(*name);
        }
    }
    if !navigation.is_empty() {
        let _ = writeln!(
            body,
            "export {{ {} }} from \"nsh:navigation\";\nexport type {{ {} }} from \"nsh:navigation\";",
            navigation.join(", "),
            NAVIGATION_TYPES.join(", ")
        );
        done.extend(NAVIGATION_TYPES.iter().map(|t| (*t).to_owned()));
    }
    let core_types: Vec<_> = core_types.into_iter().collect();
    let _ = writeln!(
        out,
        "import type {{ {} }} from \"nsh:types\";",
        core_types.join(", ")
    );
    let types: Vec<_> = types.into_iter().filter(|t| !done.contains(t)).collect();
    if !types.is_empty() {
        let _ = writeln!(out, "import type {{ {} }} from {decl:?};", types.join(", "));
    }
    out + &body
}
