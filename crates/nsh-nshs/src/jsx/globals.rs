//! The globals of nsh's apps that modules export ([`Global`]): a module
//! using one gets its `import`, and `globalThis.fetch` names it too.

use std::collections::HashSet;

use nshs::syntax::{ast::*, visit, visit::VisitMut};

use crate::{
    jsx::{scopes::declares, text::quote},
    stubs,
};

/// What `globalThis.name` becomes (the module may declare a `name` itself:
/// `const fetch = globalThis.fetch`).
const OF_GLOBAL_THIS: &str = "_$global_";

/// A global that a module exports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Global {
    /// Its name (`Buffer`), of a value, a type or both.
    pub name: String,
    /// The module a module using it imports (`buffer`).
    pub module: String,
    /// The export of that module it is. When empty, the name is a global
    /// declaration already and needs the module only to have run.
    pub export: String,
}

impl Global {
    /// Global `name`, exported by `module` under the same name.
    pub fn named(name: &str, module: &str) -> Self {
        Self {
            name: name.into(),
            module: module.into(),
            export: name.into(),
        }
    }

    fn import(&self, local: &str) -> String {
        let module = quote(&self.module);
        match self.export.as_str() {
            "" => format!("import {module};\n"),
            export => format!("import {{ {export} as {local} }} from {module};\n"),
        }
    }
}

/// The imports of the `globals` that `module` (whose source is `text`)
/// uses and `declares` not itself; its `globalThis.name`s are changed to
/// what they import.
pub(crate) fn imports(globals: &[Global], text: &str, module: &mut Module) -> String {
    let words = words_of(text);
    let globals: Vec<&Global> = globals
        .iter()
        .filter(|g| words.contains(&*g.name))
        .collect();
    if globals.is_empty() {
        return String::new();
    }
    let mut uses = Uses {
        globals: &globals,
        values: HashSet::new(),
        of_global_this: HashSet::new(),
    };
    uses.visit_module(module);
    let ns = module.module_ns().map(str::to_string);
    let mut out: Vec<String> = Vec::new();
    for g in &globals {
        if uses.of_global_this.contains(&g.name) {
            out.push(g.import(&format!("{OF_GLOBAL_THIS}{}", g.name)));
        }
        let used = uses.values.contains(&g.name) || names_type(text, &g.name);
        if used && !declares(module, ns.as_deref(), &g.name) {
            out.push(g.import(&g.name));
        }
    }
    // (Imports for effect repeat.)
    let mut seen = HashSet::new();
    out.retain(|import| seen.insert(import.clone()));
    out.concat()
}

/// The `import type`s of the `globals` that `text`, a declaration file or
/// module the transform does not see, names in its types and neither declares
/// nor imports.
pub fn type_imports(globals: &[Global], text: &str) -> String {
    let mut code = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, comment)) = rest.split_once("/*") {
        code.push_str(before);
        rest = comment.split_once("*/").map_or("", |(_, after)| after);
    }
    code.push_str(rest);
    // (Most globals are named nowhere.)
    let words = words_of(&code);
    let own = std::cell::LazyCell::new(|| -> HashSet<String> {
        (code.lines())
            .flat_map(|line| match stubs::declared_name(line) {
                Some(name) => vec![name],
                None => stubs::imported_names(line),
            })
            .collect()
    });
    globals
        .iter()
        .filter(|g| !g.export.is_empty() && words.contains(&*g.name))
        .filter(|g| names_type(&code, &g.name))
        .filter(|g| !own.contains(&g.name))
        .map(|g| {
            let module = quote(&g.module);
            let (export, name) = (&g.export, &g.name);
            format!("import type {{ {export} as {name} }} from {module};\n")
        })
        .collect()
}

/// The names of `globals` a module's expressions use.
struct Uses<'a> {
    globals: &'a [&'a Global],
    values: HashSet<String>,
    of_global_this: HashSet<String>,
}

impl Uses<'_> {
    /// What `globalThis.name` at `span` is, if that is one of the globals.
    fn of_global_this(&mut self, name: &str, span: nshs::diagnostics::Span) -> Option<Ident> {
        let of = |g: &&&Global| g.name == name && !g.export.is_empty();
        let g = self.globals.iter().find(of)?;
        self.of_global_this.insert(g.name.clone());
        Some(Ident {
            name: format!("{OF_GLOBAL_THIS}{name}"),
            span,
        })
    }

    /// Notes class `class`, which is named: `Blob` or `globalThis.Blob`.
    fn class(&mut self, class: &mut Ident) {
        let global = class.name.strip_prefix("globalThis.").map(str::to_string);
        match global.and_then(|name| self.of_global_this(&name, class.span)) {
            Some(global) => *class = global,
            None => {
                self.values.insert(class.name.clone());
            }
        }
    }
}

impl VisitMut for Uses<'_> {
    fn visit_expr(&mut self, e: &mut Expr) {
        match &mut e.kind {
            ExprKind::Ident(id) => {
                if self.globals.iter().any(|g| g.name == id.name) {
                    self.values.insert(id.name.clone());
                }
            }
            ExprKind::New { class, .. } | ExprKind::InstanceOf { class, .. } => self.class(class),
            ExprKind::Member {
                object, property, ..
            } if matches!(&object.kind, ExprKind::Ident(o) if o.name == "globalThis") => {
                if let Some(global) = self.of_global_this(&property.name, property.span) {
                    e.kind = ExprKind::Ident(global);
                }
            }
            _ => {}
        }
        visit::walk_expr(self, e);
    }

    fn visit_class(&mut self, c: &mut ClassDecl) {
        if let Some((base, _)) = &mut c.extends {
            self.class(base);
        }
        visit::walk_class(self, c);
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Where `text` has the word `name`.
fn words<'a>(text: &'a str, name: &'a str) -> impl Iterator<Item = usize> + 'a {
    text.match_indices(name).map(|(at, _)| at).filter(|&at| {
        !text[..at].ends_with(is_word) && !text[at + name.len()..].starts_with(is_word)
    })
}

/// The words in `text`.
fn words_of(text: &str) -> HashSet<&str> {
    text.split(|c| !is_word(c)).collect()
}

/// Whether `text` has `name` where a type may be: after what types follow
/// (the syntax tree's visitor does not visit types). A comment or a string
/// may have it there too: the module then imports what it does not use.
fn names_type(text: &str, name: &str) -> bool {
    words(text, name).any(|at| {
        let before = text[..at].trim_end();
        let word = before
            .rsplit(|c: char| !is_word(c))
            .next()
            .unwrap_or_default();
        before.ends_with([':', '<', '|', '&', ',', '(', '[', '=', '?'])
            || before.ends_with("=>")
            || matches!(
                word,
                "extends"
                    | "implements"
                    | "as"
                    | "satisfies"
                    | "keyof"
                    | "typeof"
                    | "is"
                    | "readonly"
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn imports_of(text: &str) -> (String, Module) {
        let globals = [
            Global::named("Blob", "nsh:fetch"),
            Global::named("fetch", "nsh:fetch"),
            Global {
                name: "process".into(),
                module: "process".into(),
                export: "default".into(),
            },
            Global {
                name: "requestAnimationFrame".into(),
                module: "nsh".into(),
                export: String::new(),
            },
        ];
        let (mut module, diags) = nshs::syntax::parse(nshs::diagnostics::FileId(0), text);
        assert!(!diags.has_errors());
        let out = imports(&globals, text, &mut module);
        (out, module)
    }

    #[test]
    fn only_what_a_module_uses_is_imported() {
        assert_eq!(imports_of("const a = 'a Blob';").0, "");
        assert_eq!(
            imports_of("const a = new Blob();").0,
            "import { Blob as Blob } from \"nsh:fetch\";\n"
        );
        assert_eq!(
            imports_of("let a: Blob | null = null;").0,
            "import { Blob as Blob } from \"nsh:fetch\";\n"
        );
        assert_eq!(
            imports_of("process.exit(0); requestAnimationFrame(f);").0,
            "import { default as process } from \"process\";\nimport \"nsh\";\n"
        );
    }

    #[test]
    fn what_a_module_declares_or_imports_is_its_own() {
        let globals = [Global::named("Body", "nsh:fetch")];
        let declared = "export const Body: Of = (p: any): Of => f(\"a::Body\", p);";
        assert_eq!(type_imports(&globals, declared), "");
        assert_eq!(
            type_imports(&globals, "export type Sent = Body | null;"),
            "import type { Body as Body } from \"nsh:fetch\";\n"
        );
        let imported =
            "import type { Body } from \"a:decl.d.ts\";\nexport type Sent = Body | null;";
        assert_eq!(type_imports(&globals, imported), "");
        // (Exporting another module's gives no name to use here.)
        let passed_on = "export type { Body } from \"nsh:fetch\";\nexport type Sent = Body | null;";
        assert!(type_imports(&globals, passed_on).contains("import type"));
    }

    #[test]
    fn members_of_global_this_are_imported() {
        let (out, _) = imports_of("const fetch = globalThis.fetch;");
        assert_eq!(
            out,
            "import { fetch as _$global_fetch } from \"nsh:fetch\";\n"
        );
    }
}
