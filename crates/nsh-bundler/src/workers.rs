//! A build-time check of web workers named by a URL beside their module
//! (`new Worker(new URL("./worker.ts", import.meta.url))`): other bundlers
//! package the worker such a URL names, this one leaves it out, and the page
//! would get a 404 for it. Reported as a warning, not an error: the app may
//! put a file there on its server itself.

use oxc::{
    ast::ast::{Argument, Expression, IdentifierReference, NewExpression, Program},
    ast_visit::{Visit, walk},
    semantic::Scoping,
};

/// A worker the build does not ship.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnshippedWorker {
    /// 1-based line and column of the `new Worker(…)`.
    pub(crate) line: usize,
    pub(crate) column: usize,
    /// The worker's file, as written.
    pub(crate) file: String,
}

impl UnshippedWorker {
    /// What the warning says.
    pub(crate) fn message(&self) -> String {
        format!(
            "the worker `{}` is not in the build: a URL made with `import.meta.url` names a file \
             and does not package it. Bundle the worker into one JavaScript file, import it with \
             `?url` and start it from a `blob:` URL (https://nsh.dev/docs/web#web-workers)",
            self.file
        )
    }
}

/// The workers `program` (`source` its text, `scoping` its scopes) starts
/// from a file beside a module.
pub(crate) fn check(
    program: &Program<'_>,
    source: &str,
    scoping: &Scoping,
) -> Vec<UnshippedWorker> {
    // Most modules have none and are not walked.
    if !source.contains("import.meta") || !source.contains("Worker") {
        return Vec::new();
    }
    let mut finder = Finder {
        source,
        scoping,
        found: Vec::new(),
    };
    finder.visit_program(program);
    finder.found
}

struct Finder<'s> {
    source: &'s str,
    scoping: &'s Scoping,
    found: Vec<UnshippedWorker>,
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_new_expression(&mut self, e: &NewExpression<'a>) {
        if (self.is_global(&e.callee, "Worker") || self.is_global(&e.callee, "SharedWorker"))
            && let Some(file) = self.file_beside_module(e)
        {
            let (line, column) = crate::compile::position(self.source, e.span.start);
            self.found.push(UnshippedWorker { line, column, file });
        }
        walk::walk_new_expression(self, e);
    }
}

impl Finder<'_> {
    /// The file of a `new Worker(new URL("<file>", import.meta.url), …)`.
    fn file_beside_module(&self, worker: &NewExpression<'_>) -> Option<String> {
        let url = match inner(worker.arguments.first()?)? {
            Expression::StaticMemberExpression(m) if m.property.name == "href" => {
                m.object.get_inner_expression()
            }
            url => url,
        };
        let Expression::NewExpression(url) = url else {
            return None;
        };
        let [file, base] = url.arguments.as_slice() else {
            return None;
        };
        if !self.is_global(&url.callee, "URL") || !crate::jsx::is_import_meta_url(inner(base)?) {
            return None;
        }
        let file = match inner(file)? {
            Expression::StringLiteral(s) => s.value.to_string(),
            Expression::TemplateLiteral(t) => t.single_quasi()?.to_string(),
            _ => return None,
        };
        // `/worker.js` and `https:…` name a place on a server, not a file
        // of the app.
        (!file.starts_with('/') && !file.contains(':')).then_some(file)
    }

    /// Whether `e` is the global `name`, by itself or as a member of the
    /// global object.
    fn is_global(&self, e: &Expression<'_>, name: &str) -> bool {
        match e.get_inner_expression() {
            Expression::Identifier(id) => id.name == name && self.is_unbound(id),
            Expression::StaticMemberExpression(m) => {
                m.property.name == name
                    && matches!(
                        m.object.get_inner_expression(),
                        Expression::Identifier(id)
                            if matches!(id.name.as_str(), "globalThis" | "window" | "self")
                                && self.is_unbound(id)
                    )
            }
            _ => false,
        }
    }

    /// Whether no code binds `id`; `declare const Worker: …` only types the
    /// global.
    fn is_unbound(&self, id: &IdentifierReference<'_>) -> bool {
        id.reference_id
            .get()
            .and_then(|r| self.scoping.get_reference(r).symbol_id())
            .is_none_or(|symbol| self.scoping.symbol_flags(symbol).is_ambient())
    }
}

/// The expression an argument is, without parentheses and type assertions.
fn inner<'e, 'a>(argument: &'e Argument<'a>) -> Option<&'e Expression<'a>> {
    Some(argument.as_expression()?.get_inner_expression())
}

#[cfg(test)]
mod tests {
    use oxc::{allocator::Allocator, parser::Parser, semantic::SemanticBuilder, span::SourceType};

    use super::*;

    fn found(source: &str) -> Vec<UnshippedWorker> {
        let allocator = Allocator::default();
        let program = Parser::new(&allocator, source, SourceType::tsx())
            .parse()
            .program;
        let scoping = SemanticBuilder::new()
            .build(&program)
            .semantic
            .into_scoping();
        check(&program, source, &scoping)
    }

    #[test]
    fn workers_named_beside_their_module_are_found() {
        let source = r#"
const a = new Worker(new URL("./worker.ts", import.meta.url), { type: "module" });
function start() { return new SharedWorker(new URL(`../shared.js`, import.meta.url)); }
const b = new globalThis.Worker(new URL("b.js", import.meta.url));
const c = new (globalThis as any).Worker(new URL("./c.js", import.meta.url) as any);
const d = new Worker(new URL("./d.js", import.meta.url).href);
"#;
        let found = found(source);
        let summary: Vec<(usize, &str)> = found.iter().map(|w| (w.line, w.file.as_str())).collect();
        assert_eq!(
            summary,
            [
                (2, "./worker.ts"),
                (3, "../shared.js"),
                (4, "b.js"),
                (5, "./c.js"),
                (6, "./d.js"),
            ]
        );
        assert_eq!(found[0].column, 11);
        assert_eq!(
            found[0].message(),
            "the worker `./worker.ts` is not in the build: a URL made with `import.meta.url` \
             names a file and does not package it. Bundle the worker into one JavaScript file, \
             import it with `?url` and start it from a `blob:` URL \
             (https://nsh.dev/docs/web#web-workers)"
        );
    }

    /// The app's own declaration of the global (nsh's types have none).
    #[test]
    fn a_declared_worker_is_the_global() {
        let source = "declare const Worker: any;\n\
             new Worker(new URL(\"./worker.ts\", import.meta.url));\n";
        assert_eq!(found(source).len(), 1);
    }

    #[test]
    fn other_urls_and_workers_are_left_alone() {
        for source in [
            // A file named beside the module, for something else.
            "const data = new URL(\"./data.json\", import.meta.url); class Worker {}",
            "fetch(new URL(\"./Worker.json\", import.meta.url));",
            // Places on a server, and URLs made when the app runs.
            "new Worker(new URL(\"/worker.js\", import.meta.url));",
            "new Worker(new URL(\"https://example.com/worker.js\", import.meta.url));",
            "new Worker(new URL(name, import.meta.url));",
            "new Worker(new URL(`./${name}.js`, import.meta.url));",
            "new Worker(new URL(\"./worker.js\", document.baseURI)); import.meta.url;",
            "new Worker(url); import.meta.url;",
            // The app's own class.
            "import { Worker } from \"./jobs\"; new Worker(new URL(\"./a.json\", import.meta.url));",
            "class Worker {} new Worker(new URL(\"./a.json\", import.meta.url));",
        ] {
            assert_eq!(found(source), [], "{source}");
        }
    }
}
