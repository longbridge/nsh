//! UI sets (`nsh/base`, ...) on ts-lite: each set's module is TypeScript
//! made from its registry when the app starts. A component is a function
//! rendering through `nsh:components` with its spec's name; its props are
//! decoded by the spec's decoders ([`set_rust_prop`]).
//!
//! Temporary (`docs/nsh-integration.md`): the module's types are `any`
//! (named after the set's declarations, which need nsh-core's
//! `declarations` feature), and values that are not components (modules,
//! classes, functions) throw when used.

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
/// source).
pub(crate) fn modules(sets: &[Registry]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for set in sets.iter().flat_map(Registry::sets) {
        let Some(specifier) = set.specifier() else {
            continue;
        };
        out.push((specifier.to_owned(), module_source(set)));
    }
    out
}

/// `Input`, the input host element, with its props.
const INPUT: &str = "\
import type { CommonProps, InputHostProps, InputRef, InputStyle, IOSInputHostProps, IOSProps, StyleProp } from \"nsh:types\";
export interface IOSInputProps extends IOSProps, IOSInputHostProps {}
export interface InputProps extends CommonProps<InputStyle, InputRef>, InputHostProps {
  style?: StyleProp<InputStyle>;
  ios?: IOSInputProps;
}
export const Input = hostComponent<InputProps>(\"input\", true);
";

/// One set's module.
fn module_source(set: &Registry) -> String {
    let components: HashMap<String, &'static str> = set
        .specs()
        .iter()
        .map(|s| (s.export.clone(), s.name))
        .collect();
    let mut out = String::from(
        "// Made by nsh-tsl from the set's registry.\n\
         import { rustComponent, hostComponent, missingValue } from \"nsh:components\";\n",
    );
    let mut values = std::collections::HashSet::new();
    let mut types = std::collections::HashSet::new();
    let text = nsh_core::element::declarations(set, &[]);
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("export ") else {
            continue;
        };
        let rest = rest.strip_prefix("declare ").unwrap_or(rest);
        let (kind, rest) = rest.split_once(' ').unwrap_or((rest, ""));
        let (kind, rest) = if kind == "abstract" {
            ("class", rest.strip_prefix("class ").unwrap_or(rest))
        } else {
            (kind, rest)
        };
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
            .collect();
        if name.is_empty() {
            continue;
        }
        let params = type_params(&rest[name.len()..]);
        match kind {
            "interface" | "type" => {
                if types.insert(name.clone()) {
                    let _ = writeln!(out, "export type {name}{params} = any;");
                }
            }
            "const" | "function" | "class" | "enum" | "namespace" => {
                if !values.insert(name.clone()) {
                    continue;
                }
                match components.get(&name) {
                    Some(spec) => {
                        let _ = writeln!(
                            out,
                            "export const {name} = (props: any): any => rustComponent({spec:?}, props);"
                        );
                    }
                    None => {
                        let _ = writeln!(out, "export const {name}: any = missingValue({name:?});");
                    }
                }
                // A class is a type too.
                if kind == "class" && types.insert(name.clone()) {
                    let _ = writeln!(out, "export type {name}{params} = any;");
                }
            }
            _ => {}
        }
    }
    // Values `nsh-js` makes for the set: `Input` is a host element.
    for name in set.native_value_names() {
        if !values.insert((*name).to_owned()) {
            continue;
        }
        match *name {
            // As nsh-js declares it (`declarations.rs`).
            "Input" => {
                out.push_str(INPUT);
                types.insert("InputProps".to_owned());
                types.insert("IOSInputProps".to_owned());
            }
            name => {
                let _ = writeln!(out, "export const {name}: any = missingValue({name:?});");
            }
        }
        let props = format!("{name}Props");
        if types.insert(props.clone()) {
            let _ = writeln!(out, "export type {props}<A0 = any> = any;");
        }
    }
    out
}

/// `<A0 = any, ...>` for as many type parameters as `after` (what follows
/// a declared name) opens with, or nothing.
fn type_params(after: &str) -> String {
    let Some(inner) = after.strip_prefix('<') else {
        return String::new();
    };
    let (mut depth, mut count, mut prev) = (0usize, 1usize, ' ');
    for c in inner.chars() {
        let arrow = prev == '=';
        prev = c;
        match c {
            // `=>` of a function type.
            '>' if arrow => {}
            '<' | '(' | '[' | '{' => depth += 1,
            '>' if depth == 0 => break,
            '>' | ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => count += 1,
            _ => {}
        }
    }
    let params: Vec<_> = (0..count).map(|i| format!("A{i} = any")).collect();
    format!("<{}>", params.join(", "))
}
