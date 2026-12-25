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
    pub(crate) fn new(sets: &[&Registry]) -> Self {
        let mut by_name = HashMap::new();
        for set in sets.iter().flat_map(|r| r.sets()) {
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
            "methods": spec.methods.iter().map(|m| json!([m.name, m.promises()])).collect::<Vec<_>>(),
            "children": spec.takes_children(),
            "lazy": spec.lazy_children,
            "keys": keys,
        })
        .to_string()
    }

    /// The call of method `method` of the ref of component `name` on `id`
    /// with `args` (a JSON array), or what its arguments throw.
    pub(crate) fn method_call(
        &self,
        id: NodeId,
        name: &str,
        method: &str,
        args: &str,
        handles: &crate::json_host::Handles,
    ) -> Result<nsh_core::element::RustCall, nsh_core::element::Thrown> {
        use nsh_core::element::{RustCall, Thrown};
        let spec = self
            .by_name
            .get(name)
            .ok_or_else(|| Thrown::Type(format!("no component `{name}`")))?;
        let m = spec
            .methods
            .iter()
            .find(|m| m.name == method)
            .ok_or_else(|| Thrown::Type(format!("{}.{method} is not a method", spec.export)))?;
        let args = serde_json::from_str(args).unwrap_or(serde_json::Value::Null);
        let host = JsonHost::for_call(args).with_handles(handles);
        (m.call)(&host)
            .map(|call| RustCall::Method(id, call))
            .map_err(|e| match e {
                Thrown::Type(message) => Thrown::Type(format!("{}.{message}", spec.export)),
                other => other,
            })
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
        handles: &crate::json_host::Handles,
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
            let host = JsonHost::new(value).with_handles(handles);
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
    sets: &[&Registry],
    known: &[(&str, std::collections::HashSet<String>)],
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for set in sets.iter().flat_map(|r| r.sets()) {
        let Some(specifier) = set.specifier() else {
            continue;
        };
        // (`nsh`'s and `nsh/desktop`'s Rust modules go under the runtime's
        // own modules of those names.)
        let public = !matches!(specifier, "nsh" | "nsh/desktop");
        let specifier = if public {
            specifier.to_owned()
        } else {
            format!("{specifier}:rust")
        };
        let specifier = specifier.as_str();
        let decl_name = format!("{specifier}:decl.d.ts");
        let impl_name = format!("{specifier}:impl");
        let dts = with_imports(&nsh_core::element::declarations(set, &[]), known);
        let mut implementation = implementation(set, &dts, &decl_name);
        let mut dts = dts;
        for ext in EXTENSIONS.iter().filter(|e| e.specifier == specifier) {
            let object = format!("export const {0}: {0}Module = {{", ext.export);
            implementation = implementation.replacen(
                &object,
                &format!(
                    "export const {0}: {0}Module & {1} = {{\n  {2},",
                    ext.export, ext.ty, ext.members
                ),
                1,
            );
            implementation = format!("{}\n{implementation}", ext.import);
            dts.push_str(&format!("\n{}\n", ext.types));
        }
        for (spec, exports, types) in HAND_WRITTEN {
            if *spec == specifier {
                implementation.push_str(&format!("\n{exports}\n"));
                dts.push_str(&format!("\n{types}\n"));
            }
        }
        let implemented = crate::stubs::exported_names(&implementation);
        let mut decl = crate::stubs::declarations(&dts, &impl_name, &implemented, IMPORTS);
        // Values the declarations mention without declaring them
        // (`typeof nextTick`): from the implementation.
        let declared = crate::stubs::exported_names(&dts);
        let words = words_of(&dts);
        // (In order: the same text every run, which the cache of the
        // compiled app goes by.)
        let mentioned: Vec<&str> = words
            .iter()
            .filter(|n| !declared.contains(*n) && implemented.contains(*n))
            .map(String::as_str)
            .collect();
        if !mentioned.is_empty() {
            decl = format!(
                "import {{ {} }} from {impl_name:?};\n{decl}",
                mentioned.join(", ")
            );
        }
        if let Some(dir) = std::env::var_os("NSH_TSL_DUMP") {
            let dir = std::path::Path::new(&dir);
            let file = specifier.replace(['/', ':'], "_");
            let _ = std::fs::write(dir.join(format!("{file}.impl.ts")), &implementation);
            let _ = std::fs::write(dir.join(format!("{file}.decl.d.ts")), &decl);
        }
        let has_default = implementation.contains("\nexport default ");
        out.push((impl_name, implementation));
        out.push((decl_name, decl));
        if !public {
            continue;
        }
        out.push((
            specifier.to_owned(),
            format!(
                "export * from \"{specifier}:impl\";\nexport * from \"{specifier}:decl.d.ts\";\n{}",
                if has_default {
                    format!("export {{ default }} from \"{specifier}:impl\";\n")
                } else {
                    String::new()
                }
            ),
        ));
    }
    out
}

/// The modules of `sets` as [`modules`] gives them, by their descriptions:
/// only declarations, to check an app that another engine runs.
pub(crate) fn described(
    sets: &[nsh_core::element::description::SetDescription],
    known: &[(&str, std::collections::HashSet<String>)],
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for set in sets {
        let specifier = &set.specifier;
        let dts = with_imports(&set.declarations, known);
        let mut decl = crate::stubs::declarations(&dts, "", &Default::default(), IMPORTS);
        let declared = crate::stubs::exported_names(&dts);
        let mut navigation = Vec::new();
        for name in set.native_values.iter().map(String::as_str) {
            if declared.contains(name) {
                continue;
            }
            if name == "Input" {
                decl.push_str(INPUT_TYPES);
            } else if NAVIGATION.contains(&name) {
                navigation.push(name);
            } else {
                let _ = writeln!(decl, "export declare const {name}: any;");
            }
        }
        let mut public = format!("export * from \"{specifier}:decl.d.ts\";\n");
        public.push_str(&navigation_exports(&navigation));
        for (kind, names) in [
            ("", &set.reexported_values),
            ("type ", &set.reexported_types),
        ] {
            if !names.is_empty() {
                let _ = writeln!(
                    public,
                    "export {kind}{{ {} }} from \"nsh\";",
                    names.join(", ")
                );
            }
        }
        out.push((format!("{specifier}:decl.d.ts"), decl));
        out.push((specifier.clone(), public));
    }
    out
}

/// Hand-written members of a module object of a registry (nsh-js's
/// `BackHandler.on` over `nsh/mobile`'s `BackHandler`).
struct Extension {
    specifier: &'static str,
    /// The module object (`BackHandler`, of type `BackHandlerModule`).
    export: &'static str,
    /// The type of the members.
    ty: &'static str,
    /// The members, in the object literal.
    members: &'static str,
    /// What the implementation imports for them.
    import: &'static str,
    /// What the declarations export for them.
    types: &'static str,
}

const EXTENSIONS: &[Extension] = &[Extension {
    specifier: "nsh/mobile",
    export: "BackHandler",
    ty: "BackListeners",
    members: "on: backOn",
    import: "import { backOn, type BackListeners } from \"nsh:back\";",
    types: "export type { BackListeners, BackProgressEvent } from \"nsh:back\";",
}];

/// Hand-written exports of a module of a registry, from a runtime module
/// (nsh-js's `platform_modules.rs`): specifier, the implementation's
/// re-export, the declarations' type re-export.
const HAND_WRITTEN: &[(&str, &str, &str)] = &[(
    "nsh/mobile",
    "export { InputAccessoryView, isAvailable } from \"nsh:mobile\";",
    "export type { InputAccessoryViewProps } from \"nsh:mobile\";",
)];

/// `dts` with imports of the names it mentions of the `known` modules
/// (and does not declare itself).
fn with_imports(dts: &str, known: &[(&str, std::collections::HashSet<String>)]) -> String {
    let declared = crate::stubs::exported_names(dts);
    let words = words_of(dts);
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

/// The identifiers in `text`.
pub(crate) fn words_of(text: &str) -> std::collections::BTreeSet<String> {
    let mut words = std::collections::BTreeSet::new();
    let mut word = String::new();
    for c in text.chars().chain([' ']) {
        if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
            word.push(c);
        } else if !word.is_empty() {
            words.insert(std::mem::take(&mut word));
        }
    }
    words
}

/// The specifiers of nsh's declaration files, as ts-lite's modules.
const IMPORTS: &[(&str, &str)] = &[
    ("./types", "nsh:types"),
    ("./index", "nsh"),
    ("./desktop", "nsh/desktop"),
];

/// [`INPUT`] in a declaration file.
const INPUT_TYPES: &str = "\
import type { CommonProps, InputHostProps, InputRef, InputStyle, IOSInputHostProps, IOSProps, JSX as InputJSX, StyleProp } from \"nsh:types\";
export interface IOSInputProps extends IOSProps, IOSInputHostProps {}
export interface InputProps extends CommonProps<InputStyle, InputRef>, InputHostProps {
  style?: StyleProp<InputStyle>;
  ios?: IOSInputProps;
}
export declare const Input: (props: InputProps) => InputJSX.Element;
";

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

/// The re-exports of `names`, of [`NAVIGATION`], and their types.
fn navigation_exports(names: &[&str]) -> String {
    if names.is_empty() {
        return String::new();
    }
    format!(
        "export {{ {} }} from \"nsh:navigation\";\nexport type {{ {} }} from \"nsh:navigation\";\n",
        names.join(", "),
        NAVIGATION_TYPES.join(", ")
    )
}

/// A set's implementation module: its components, typed as declared
/// (`dts`, whose types it imports from `decl`), rendered by their specs.
/// The ref factory of component `spec` for `rustComponent` (`, (node) =>
/// ({ node, write: (data: string): void => …, … })`), when it has methods
/// and the declarations name its ref (`TerminalRef`): an object literal
/// of typed closures calling them (empty otherwise).
fn ref_factory(spec: &ComponentSpec, dts: &str) -> String {
    let ty = format!("{}Ref", spec.export);
    if spec.methods.is_empty() || !dts.contains(&format!("export interface {ty} ")) {
        return String::new();
    }
    let mut members = String::from("node: node");
    for m in &spec.methods {
        let params: Vec<String> = m
            .params
            .iter()
            .map(|(n, t, optional)| format!("{n}{}: {t}", if *optional { "?" } else { "" }))
            .collect();
        let args: Vec<&str> = m.params.iter().map(|(n, _, _)| *n).collect();
        let (ret, call) = match &m.returns {
            Some(r) => (
                format!("Promise<{r}>"),
                format!(
                    "componentAsync<{r}>({:?}, {:?}, node, [{}])",
                    spec.name,
                    m.name,
                    args.join(", ")
                ),
            ),
            None => (
                "void".to_owned(),
                format!(
                    "componentOp({:?}, {:?}, node, [{}])",
                    spec.name,
                    m.name,
                    args.join(", ")
                ),
            ),
        };
        let _ = write!(
            members,
            ", {}: ({}): {ret} => {call}",
            m.name,
            params.join(", ")
        );
    }
    format!(", (node: ViewNode): {ty} => ({{ {members} }})")
}

fn implementation(set: &Registry, dts: &str, decl: &str) -> String {
    let refs: HashMap<String, String> = set
        .specs()
        .iter()
        .map(|s| (s.export.clone(), ref_factory(s, dts)))
        .collect();
    let components: HashMap<String, &'static str> = set
        .specs()
        .iter()
        .map(|s| (s.export.clone(), s.name))
        .collect();
    let mut out = String::from(
        "// Made by nsh-tsl from the set's registry.\n\
         import { rustComponent, hostComponent, rustAsync, rustOp, rustSync, takeWrapped, adopt, registerClass, classNew, classSync, classAsync, classFree, componentOp, componentAsync } from \"nsh:components\";\n\
         import type { ViewNode } from \"nsh:rt\";\n",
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
    // The members of a runtime module's default object (`fs.readFile`).
    let mut default_members = String::new();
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
                    let make = &refs[&name];
                    let _ = writeln!(
                        body,
                        "export const {name}: {ty} = (props: any): JSX.Element => rustComponent({spec:?}, props{make});"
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
                    let make = &refs[&name];
                    let _ = writeln!(
                        body,
                        "export function {name}{sig} {{\n  return rustComponent({spec:?}, {param}{make});\n}}"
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
        } else if *name == "nextTick" && done.insert("nextTick".to_owned()) {
            body.push_str(NEXT_TICK);
            default_members.push_str("  nextTick: nextTick,\n");
        }
    }
    if !navigation.is_empty() {
        body.push_str(&navigation_exports(&navigation));
        done.extend(NAVIGATION_TYPES.iter().map(|t| (*t).to_owned()));
    }
    for m in set.module_specs() {
        if done.contains(m.name) {
            continue;
        }
        if let Some(spec) = components.get(m.name) {
            // A component with functions (`TextView.parse`): a function
            // with properties, of the declared type.
            let Some(ty) = declared_type(dts, m.name) else {
                continue;
            };
            let Some(props) = ty
                .split_once("(props: ")
                .and_then(|(_, r)| r.split_once(") =>"))
                .map(|(p, _)| p.to_owned())
            else {
                continue;
            };
            done.insert(m.name.to_owned());
            let _ = writeln!(
                body,
                "export const {name}: {ty} = ((): {ty} => {{\n  const f = (props: {props}): JSX.Element => rustComponent({spec:?}, props{make});",
                name = m.name,
                make = refs[m.name]
            );
            for f in m.functions.iter().filter(|f| !f.getter && !f.setter) {
                let (params, ret, call) = function_ts(m.name, f);
                let _ = writeln!(body, "  f.{} = ({params}): {ret} => {call};", f.name);
            }
            body.push_str("  return f;\n})();\n");
            continue;
        }
        if m.flat {
            for f in &m.functions {
                let (params, ret, call) = function_ts(m.name, f);
                if f.getter {
                    let _ = writeln!(
                        default_members,
                        "  get {}(): {ret} {{\n    return {call};\n  }},",
                        f.name
                    );
                } else if !f.setter && done.insert(f.name.to_owned()) {
                    overload_lines(
                        &mut body,
                        &format!("export function {}", f.name),
                        &f.overloads,
                        f.promises(),
                    );
                    let _ = writeln!(
                        body,
                        "export function {}({params}): {ret} {{\n  return {call};\n}}",
                        f.name
                    );
                    let _ = writeln!(default_members, "  {0}: {0},", f.name);
                }
            }
            for c in &m.constants {
                if done.insert(c.name.to_owned()) {
                    let _ = writeln!(body, "export const {} = {};", c.name, constant(&c.value));
                    let _ = writeln!(default_members, "  {0}: {0},", c.name);
                }
            }
            continue;
        }
        let module_type = format!("{}Module", m.name);
        if !types.contains(&module_type) {
            continue;
        }
        done.insert(m.name.to_owned());
        let _ = writeln!(body, "export const {}: {module_type} = {{", m.name);
        for c in &m.constants {
            let _ = writeln!(body, "  {}: {},", c.name, constant(&c.value));
        }
        for f in &m.functions {
            let (params, ret, call) = function_ts(m.name, f);
            if f.getter {
                let _ = writeln!(
                    body,
                    "  get {}(): {ret} {{\n    return {call};\n  }},",
                    f.name
                );
            } else if f.setter {
                let _ = writeln!(body, "  set {}({params}) {{\n    {call};\n  }},", f.name);
            } else if !f.overloads.is_empty() {
                // (Overloads: through `any`, converted to the declared
                // type's function by an adapter.)
                let _ = writeln!(
                    body,
                    "  {}: ((...args: any[]): {ret} => {call}) as any,",
                    f.name
                );
            } else {
                let _ = writeln!(
                    body,
                    "  {}({params}): {ret} {{\n    return {call};\n  }},",
                    f.name
                );
            }
        }
        body.push_str("};\n");
    }
    for c in set.class_specs() {
        // An `interface` class's type is its declaration's; its objects
        // are of a class of another name.
        if c.def.interface {
            class_ts(&mut body, &c, &format!("{}$Impl", c.name), false);
        } else if done.insert(c.name.to_owned()) {
            class_ts(&mut body, &c, c.name, true);
        }
    }
    // A runtime module's default object (`import fs from "fs/promises"`),
    // of its declared type (overloaded members as their overloads).
    if let Some((_, rest)) = dts.split_once("declare const defaultExport: ") {
        let ty = rest
            .split_once("\nexport default defaultExport;")
            .map_or("any", |(t, _)| t.trim_end().trim_end_matches(';'));
        let _ = writeln!(
            body,
            "const defaultExport: {ty} = {{\n{default_members}}};\nexport default defaultExport;"
        );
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

/// `process.nextTick`: `f(...args)` as a microtask.
const NEXT_TICK: &str = "\
export function nextTick(f: (...args: any[]) => void, ...args: any[]): void {
  Promise.resolve().then((): void => f(...args));
}
";

/// A module constant's value in TypeScript.
fn constant(value: &nsh_core::element::ConstantValue) -> String {
    match value {
        nsh_core::element::ConstantValue::Undefined => "undefined".to_owned(),
        nsh_core::element::ConstantValue::String(v) => format!("{v:?}"),
        nsh_core::element::ConstantValue::Number(v) => format!("{v}"),
        nsh_core::element::ConstantValue::Bool(v) => format!("{v}"),
    }
}

/// Module function `f` of `module` in TypeScript: its parameters, its
/// result type and the call (through `nsh:components`' `rustSync`,
/// `rustOp` or `rustAsync`, its arguments as JSON).
fn function_ts(module: &str, f: &nsh_core::element::FunctionSpec) -> (String, String, String) {
    use nsh_core::element::FunctionKind;
    if !f.overloads.is_empty() {
        if f.promises() {
            let call = format!("rustAsync<any>({module:?}, {:?}, args)", f.name);
            return ("...args: any[]".to_owned(), "Promise<any>".to_owned(), call);
        }
        let call = format!("rustSync<any>({module:?}, {:?}, args)", f.name);
        return ("...args: any[]".to_owned(), "any".to_owned(), call);
    }
    let params = f
        .params
        .iter()
        .enumerate()
        .map(|(i, (_, ts, optional))| format!("p{i}{}: {ts}", if *optional { "?" } else { "" }))
        .collect::<Vec<_>>()
        .join(", ");
    let args = arguments(&f.params);
    let value = f.returns.clone().unwrap_or_else(|| "void".to_owned());
    let name = f.name;
    if f.promises() {
        let call = format!("rustAsync<{value}>({module:?}, {name:?}, [{args}])");
        return (params, format!("Promise<{value}>"), call);
    }
    let call = match (f.kind, &f.returns) {
        (FunctionKind::Sync, Some(_)) => {
            format!("rustSync<{value}>({module:?}, {name:?}, [{args}])")
        }
        _ => format!("rustOp({module:?}, {name:?}, [{args}])"),
    };
    (params, value, call)
}

/// The arguments of a call with `params` (`p0, p1`; functions among them
/// become handles at run time, `nsh:components`' `encode`).
fn arguments(params: &[(&'static str, String, bool)]) -> String {
    (0..params.len())
        .map(|i| format!("p{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Parameters `params` in TypeScript (`p0: string, p1?: number`).
fn parameters(params: &[(&'static str, String, bool)]) -> String {
    params
        .iter()
        .enumerate()
        .map(|(i, (_, ts, optional))| format!("p{i}{}: {ts}", if *optional { "?" } else { "" }))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The overload signatures of a function or member (`prefix`: `export
/// function name` / `  name` / `  static name`), each ending `;`.
fn overload_lines(
    out: &mut String,
    prefix: &str,
    overloads: &[nsh_core::element::OverloadSpec],
    promises: bool,
) {
    for (params, returns) in overloads {
        let value = returns.clone().unwrap_or_else(|| "void".to_owned());
        let returns = if promises {
            format!("Promise<{value}>")
        } else {
            value
        };
        let _ = writeln!(out, "{prefix}({}): {returns};", parameters(params));
    }
}

/// Class `c` in TypeScript, as class `name` (exported or not): its object
/// holds the instance's id and its members call `nsh:components`'
/// `classSync` / `classAsync` (`registerClass` makes objects of the ids
/// results bring).
fn class_ts(out: &mut String, c: &nsh_core::element::ClassSpec, name: &str, export: bool) {
    use nsh_core::element::MemberKind;
    let class = c.name;
    let _ = writeln!(
        out,
        "{}class {name} {{\n  readonly $instance: number;",
        if export { "export " } else { "" }
    );
    let params_of = |m: &nsh_core::element::MemberSpec| -> (String, String) {
        if !m.overloads.is_empty() {
            return ("...args: any[]".to_owned(), "args".to_owned());
        }
        (parameters(&m.params), format!("[{}]", arguments(&m.params)))
    };
    let ctor = c.members.iter().find(|m| m.kind == MemberKind::Constructor);
    let ctor_params = match ctor {
        Some(m) => {
            let (params, args) = params_of(m);
            let _ = writeln!(
                out,
                "  constructor({params}) {{\n    const w = takeWrapped();\n    this.$instance = w !== 0 ? w : classNew({class:?}, {args});\n    adopt(this.$instance, this);\n  }}"
            );
            if m.overloads.is_empty() {
                m.params.len()
            } else {
                0
            }
        }
        None => {
            let _ = writeln!(
                out,
                "  constructor() {{\n    const w = takeWrapped();\n    if (w === 0) throw new TypeError({:?});\n    this.$instance = w;\n  }}",
                format!("{class} has no constructor")
            );
            0
        }
    };
    for m in &c.members {
        let (params, args) = params_of(m);
        let value = if m.overloads.is_empty() {
            m.returns.clone().unwrap_or_else(|| "void".to_owned())
        } else {
            "any".to_owned()
        };
        // (An overloaded `async` member: a promise of `any`, as its
        // overloads say, `overload_lines`.)
        let (kind, this) = match m.kind {
            MemberKind::Constructor => continue,
            MemberKind::Method => ("method", "this.$instance"),
            MemberKind::Getter => ("get", "this.$instance"),
            MemberKind::Setter => ("set", "this.$instance"),
            MemberKind::Static => ("static", "0"),
        };
        let member = m.name;
        let call = if m.is_async {
            format!("classAsync<{value}>({class:?}, {member:?}, {kind:?}, {this}, {args})")
        } else {
            format!("classSync<{value}>({class:?}, {member:?}, {kind:?}, {this}, {args})")
        };
        let returns = if m.is_async {
            format!("Promise<{value}>")
        } else {
            value
        };
        match m.kind {
            MemberKind::Method => {
                overload_lines(out, &format!("  {member}"), &m.overloads, m.is_async)
            }
            MemberKind::Static => {
                overload_lines(out, &format!("  static {member}"), &m.overloads, m.is_async)
            }
            _ => {}
        }
        let _ = match m.kind {
            MemberKind::Getter => writeln!(
                out,
                "  get {member}(): {returns} {{\n    return {call};\n  }}"
            ),
            MemberKind::Setter => writeln!(out, "  set {member}({params}) {{\n    {call};\n  }}"),
            MemberKind::Static => writeln!(
                out,
                "  static {member}({params}): {returns} {{\n    return {call};\n  }}"
            ),
            _ => writeln!(
                out,
                "  {member}({params}): {returns} {{\n    return {call};\n  }}"
            ),
        };
    }
    out.push_str(
        "  dispose(): void {\n    classFree(this.$instance);\n  }\n  [Symbol.dispose](): void {\n    this.dispose();\n  }\n}\n",
    );
    let fill = vec!["undefined!"; ctor_params].join(", ");
    let _ = writeln!(
        out,
        "registerClass({class:?}, (id: number): object => new {name}({fill}));"
    );
}

/// The type `dts` declares `export declare const name` of, comments left
/// out (it may span lines: `((props: P) => JSX.Element) & { ... }`).
fn declared_type(dts: &str, name: &str) -> Option<String> {
    let head = format!("export declare const {name}: ");
    let mut lines = dts.lines();
    let first = lines.find_map(|l| l.strip_prefix(head.as_str()))?;
    let mut text = String::new();
    let mut depth = 0i32;
    for line in std::iter::once(first).chain(lines) {
        // (Doc comments may hold braces: `{ action, value }`.)
        let code = match (line.find("/*"), line.rfind("*/")) {
            (Some(a), Some(b)) if b > a => format!("{}{}", &line[..a], &line[b + 2..]),
            _ => line.to_owned(),
        };
        let code = code.trim();
        if code.is_empty() {
            continue;
        }
        depth += code.matches('{').count() as i32 - code.matches('}').count() as i32;
        text.push_str(code);
        text.push(' ');
        if depth <= 0 && code.ends_with(';') {
            break;
        }
    }
    Some(text.trim().trim_end_matches(';').to_owned())
}
