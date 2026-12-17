//! Static dependency graph for `nsh test --changed`: traces every file a
//! test file can reach through static imports, re-exports, static `import()`,
//! and `open(...)` calls from `"nsh/test"`.
//!
//! Uses `oxc` for parsing and `oxc_resolver` with the app's `nsh.json`
//! `"resolve"` setup (aliases, conditions, and `nsh.lock` nshm exports) so
//! resolution matches the bundler without running a full Rolldown build per
//! test file. Anything that cannot be statically proven complete (syntax
//! errors, dynamic `import(expr)`, dynamic `open(expr)`, or unresolved
//! specifiers) sets [`TestDeps::opaque`] so callers fall back conservatively.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};

use oxc::{
    allocator::Allocator,
    ast::ast::{
        BindingPattern, CallExpression, ExportAllDeclaration, ExportFromDeclaration, Expression,
        ImportDeclaration, ImportDeclarationSpecifier, ImportExpression, ModuleExportName,
        VariableDeclarationKind, VariableDeclarator,
    },
    ast_visit::{Visit, walk},
    parser::Parser,
    span::SourceType,
};
use oxc_resolver::{AliasValue, ResolveError, ResolveOptions, Resolver};

use crate::{BundleError, ResolveSetup};

/// What files a single test file depends on.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct TestDeps {
    /// Canonical paths of every file this test file can reach: itself,
    /// transitive module/asset imports, and apps opened via `open(...)`.
    pub files: BTreeSet<PathBuf>,
    /// Set when the dependency set cannot be proven complete (dynamic
    /// `import()`, dynamic `open()`, parse failure, or unresolved path).
    pub opaque: Option<String>,
}

/// Traces the dependency closure of each test file in `test_files` for the
/// app rooted at `app_dir`.
///
/// `native_specifiers` lists any additional native module specifiers served
/// by the app's own Rust UI sets so they are not flagged as unresolved
/// imports.
pub fn trace_test_files(
    app_dir: &Path,
    test_files: &[PathBuf],
    native_specifiers: &[String],
) -> Result<BTreeMap<PathBuf, TestDeps>, BundleError> {
    let app_dir = dunce::canonicalize(app_dir).unwrap_or_else(|_| app_dir.to_path_buf());
    let setup = ResolveSetup::read(&app_dir)?.with_nshm(&app_dir)?;
    let resolver = build_resolver(&setup);

    let aliased: HashSet<String> = setup.alias.iter().map(|(from, _)| from.clone()).collect();
    let mut natives: HashSet<String> = native_specifiers.iter().cloned().collect();
    for spec in nsh_core::js::NATIVE_MODULES {
        natives.insert((*spec).to_owned());
    }
    for spec in nsh_core::js::STANDARD_MODULES {
        natives.insert((*spec).to_owned());
    }
    for registry in nsh_core::runtime::registries() {
        if let Some(spec) = registry.specifier() {
            natives.insert(spec.to_owned());
        }
    }
    for (_, specifier) in &setup.nshm_modules {
        natives.insert(specifier.clone());
    }

    let mut scan_cache: HashMap<PathBuf, FileScan> = HashMap::new();
    let mut out = BTreeMap::new();

    for test_file in test_files {
        let canonical = dunce::canonicalize(test_file).unwrap_or_else(|_| test_file.clone());
        let test_dir = canonical
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let mut deps = TestDeps::default();
        let mut queue = VecDeque::new();
        let mut visited = HashSet::new();
        queue.push_back(canonical.clone());
        visited.insert(canonical.clone());

        while let Some(file) = queue.pop_front() {
            deps.files.insert(file.clone());
            // Do not crawl inside `node_modules`: package/lockfile changes
            // trigger a full fallback, and skipping internal package graphs
            // keeps tracing fast.
            if in_node_modules(&file) {
                continue;
            }
            if !is_js_or_ts(&file) {
                add_density_variants(&file, &mut deps.files);
                continue;
            }

            let scan = scan_cache
                .entry(file.clone())
                .or_insert_with(|| scan_file(&file))
                .clone();

            if let Some(reason) = scan.opaque {
                deps.opaque.get_or_insert(reason);
            }

            let file_dir = file.parent().unwrap_or_else(|| Path::new("."));
            for raw_spec in &scan.imports {
                let spec = strip_query_and_hash(raw_spec);
                if spec.is_empty() {
                    continue;
                }
                if !aliased.contains(spec) && is_native_specifier(spec, &natives) {
                    continue;
                }
                match resolver.resolve(file_dir, spec) {
                    Ok(resolution) => {
                        let resolved = dunce::canonicalize(resolution.path())
                            .unwrap_or_else(|_| resolution.path().to_path_buf());
                        if visited.insert(resolved.clone()) {
                            queue.push_back(resolved);
                        }
                    }
                    Err(ResolveError::Ignored(_)) => {}
                    Err(_) => {
                        deps.opaque.get_or_insert_with(|| {
                            format!("unresolved import {raw_spec:?} in {}", display_name(&file))
                        });
                    }
                }
            }

            for entry in &scan.open_entries {
                match resolve_open_entry(&test_dir, entry) {
                    Some(opened) => {
                        if visited.insert(opened.clone()) {
                            queue.push_back(opened);
                        }
                    }
                    None => {
                        deps.opaque.get_or_insert_with(|| {
                            format!("unresolved open({entry:?}) in {}", display_name(&file))
                        });
                    }
                }
            }
        }

        out.insert(test_file.clone(), deps);
    }

    Ok(out)
}

/// Returns the app-wide implicit files (theme file and locale files) that
/// affect every test run of `app_dir` without being imported in JS/TS.
pub fn app_implicit_files(app_dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(Some(text)) = crate::app_dir::read_optional(&app_dir.join(crate::app_dir::CONFIG))
        && let Ok(config) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(theme) = config.get("theme").and_then(|v| v.as_str())
        && let Ok(path) = dunce::canonicalize(app_dir.join(theme))
    {
        files.push(path);
    }
    for locale in nsh_i18n::locale_files(app_dir) {
        if let Ok(path) = dunce::canonicalize(&locale) {
            files.push(path);
        }
    }
    files
}

fn build_resolver(setup: &ResolveSetup) -> Resolver {
    let browser = setup
        .conditions
        .as_ref()
        .is_none_or(|c| c.iter().any(|c| c == "browser"));
    let condition_names = match &setup.conditions {
        Some(custom) => {
            let mut names = custom.clone();
            for extra in ["import", "module", "default"] {
                if !names.iter().any(|n| n == extra) {
                    names.push(extra.to_owned());
                }
            }
            names
        }
        None => vec![
            "browser".into(),
            "import".into(),
            "module".into(),
            "default".into(),
        ],
    };
    let main_fields = if browser {
        vec!["browser".into(), "module".into(), "main".into()]
    } else {
        vec!["module".into(), "main".into()]
    };
    let alias = setup
        .alias
        .iter()
        .map(|(from, targets)| {
            let values = targets
                .iter()
                .map(|target| match target {
                    Some(path) => AliasValue::Path(path.clone()),
                    None => AliasValue::Ignore,
                })
                .collect();
            (from.clone(), values)
        })
        .collect();

    Resolver::new(ResolveOptions {
        extensions: vec![
            ".tsx".into(),
            ".ts".into(),
            ".jsx".into(),
            ".js".into(),
            ".mjs".into(),
            ".cjs".into(),
            ".mts".into(),
            ".cts".into(),
            ".json".into(),
        ],
        extension_alias: vec![
            (
                ".js".into(),
                vec![".ts".into(), ".tsx".into(), ".js".into(), ".jsx".into()],
            ),
            (".jsx".into(), vec![".tsx".into(), ".jsx".into()]),
            (".mjs".into(), vec![".mts".into(), ".mjs".into()]),
            (".cjs".into(), vec![".cts".into(), ".cjs".into()]),
        ],
        condition_names,
        main_fields,
        alias,
        tsconfig: None,
        ..ResolveOptions::default()
    })
}

fn is_native_specifier(spec: &str, natives: &HashSet<String>) -> bool {
    spec == "nsh" || spec.starts_with("nsh/") || spec.starts_with("nsh:") || natives.contains(spec)
}

fn strip_query_and_hash(spec: &str) -> &str {
    let spec = spec.split('#').next().unwrap_or(spec);
    spec.split('?').next().unwrap_or(spec)
}

fn in_node_modules(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, std::path::Component::Normal(name) if name == "node_modules"))
}

fn is_js_or_ts(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts")
    )
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Resolves an `open(entry)` path the same way `nsh-testing`'s `Session::open`
/// does: relative to the test file's directory, with directories resolving to
/// their `nsh.json` `"entry"` or `App.tsx`.
fn resolve_open_entry(test_dir: &Path, entry: &str) -> Option<PathBuf> {
    let joined = test_dir.join(entry);
    let canonical = dunce::canonicalize(&joined).ok()?;
    if canonical.is_file() {
        return Some(canonical);
    }
    if canonical.is_dir() {
        if let Ok(Some(configured)) = crate::app_dir::config_entry(&canonical) {
            return dunce::canonicalize(configured).ok();
        }
        return dunce::canonicalize(canonical.join(crate::app_dir::ENTRY)).ok();
    }
    None
}

/// Image assets in NSH automatically load `@2x` / `@3x` sibling files when
/// present; include them in the dependency set so editing a density variant
/// re-runs tests that import the base image.
fn add_density_variants(path: &Path, files: &mut BTreeSet<PathBuf>) {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return;
    };
    if !matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif"
    ) {
        return;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    for scale in ["@2x", "@3x"] {
        let candidate = parent.join(format!("{stem}{scale}.{ext}"));
        if let Ok(canonical) = dunce::canonicalize(&candidate) {
            files.insert(canonical);
        }
    }
}

#[derive(Debug, Clone, Default)]
struct FileScan {
    imports: Vec<String>,
    open_entries: Vec<String>,
    opaque: Option<String>,
}

fn scan_file(path: &Path) -> FileScan {
    let source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(err) => {
            return FileScan {
                opaque: Some(format!("could not read {}: {err}", display_name(path))),
                ..FileScan::default()
            };
        }
    };
    let source_type = match SourceType::from_path(path) {
        Ok(st) => st,
        Err(_) => SourceType::tsx(),
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, &source, source_type).parse();
    if !parsed.diagnostics.is_empty() {
        return FileScan {
            opaque: Some(format!("could not parse {}", display_name(path))),
            ..FileScan::default()
        };
    }

    // First pass: collect unambiguous `const` string bindings and `"nsh/test"`
    // `open` bindings so `const FIXTURE = "./fixtures/a.tsx"; open(FIXTURE)`
    // resolves statically.
    let mut consts = ConstCollector::default();
    consts.visit_program(&parsed.program);

    let mut visitor = DepVisitor {
        file_name: display_name(path),
        consts: consts.bindings,
        open_idents: consts.open_idents,
        open_namespaces: consts.open_namespaces,
        scan: FileScan::default(),
    };
    visitor.visit_program(&parsed.program);
    visitor.scan
}

#[derive(Default)]
struct ConstCollector {
    /// `Some(value)` if bound once as a `const` string literal, `None` if
    /// bound multiple times or to a non-string value (ambiguous).
    bindings: HashMap<String, Option<String>>,
    open_idents: HashSet<String>,
    open_namespaces: HashSet<String>,
}

impl<'a> Visit<'a> for ConstCollector {
    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        if it.source.value.as_str() == "nsh/test"
            && let Some(specifiers) = &it.specifiers
        {
            for spec in specifiers {
                match spec {
                    ImportDeclarationSpecifier::ImportSpecifier(named) => {
                        let imported = match &named.imported {
                            ModuleExportName::IdentifierName(id) => id.name.as_str(),
                            ModuleExportName::IdentifierReference(id) => id.name.as_str(),
                            ModuleExportName::StringLiteral(lit) => lit.value.as_str(),
                        };
                        if imported == "open" {
                            self.open_idents
                                .insert(named.local.name.as_str().to_owned());
                        }
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                        self.open_namespaces
                            .insert(ns.local.name.as_str().to_owned());
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {}
                }
            }
        }
        walk::walk_import_declaration(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &oxc::ast::ast::VariableDeclaration<'a>) {
        let is_const = it.kind == VariableDeclarationKind::Const;
        for decl in &it.declarations {
            self.record_declarator(decl, is_const);
        }
        walk::walk_variable_declaration(self, it);
    }
}

impl ConstCollector {
    fn record_declarator(&mut self, decl: &VariableDeclarator<'_>, is_const: bool) {
        let BindingPattern::BindingIdentifier(id) = &decl.id else {
            return;
        };
        let name = id.name.as_str().to_owned();
        let value = if is_const {
            decl.init.as_ref().and_then(static_string_expr)
        } else {
            None
        };
        self.bindings
            .entry(name)
            .and_modify(|existing| *existing = None)
            .or_insert(value);
    }
}

struct DepVisitor {
    file_name: String,
    consts: HashMap<String, Option<String>>,
    open_idents: HashSet<String>,
    open_namespaces: HashSet<String>,
    scan: FileScan,
}

impl<'a> Visit<'a> for DepVisitor {
    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        self.scan.imports.push(it.source.value.as_str().to_owned());
        walk::walk_import_declaration(self, it);
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        self.scan.imports.push(it.source.value.as_str().to_owned());
        walk::walk_export_from_declaration(self, it);
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        self.scan.imports.push(it.source.value.as_str().to_owned());
        walk::walk_export_all_declaration(self, it);
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        if let Some(spec) = self.eval_string(&it.source) {
            self.scan.imports.push(spec);
        } else {
            self.scan
                .opaque
                .get_or_insert_with(|| format!("dynamic import() in {}", self.file_name));
        }
        walk::walk_import_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if self.is_open_callee(&it.callee) {
            let entry = it
                .arguments
                .first()
                .and_then(|arg| arg.as_expression())
                .and_then(|expr| self.eval_string(expr));
            if let Some(entry) = entry {
                self.scan.open_entries.push(entry);
            } else {
                self.scan
                    .opaque
                    .get_or_insert_with(|| format!("dynamic open() call in {}", self.file_name));
            }
        }
        walk::walk_call_expression(self, it);
    }
}

impl DepVisitor {
    fn is_open_callee(&self, callee: &Expression<'_>) -> bool {
        match unwrap_expr(callee) {
            Expression::Identifier(id) => self.open_idents.contains(id.name.as_str()),
            Expression::StaticMemberExpression(member) => {
                member.property.name.as_str() == "open"
                    && matches!(
                        unwrap_expr(&member.object),
                        Expression::Identifier(id) if self.open_namespaces.contains(id.name.as_str())
                    )
            }
            Expression::ComputedMemberExpression(member) => {
                static_string_expr(&member.expression).as_deref() == Some("open")
                    && matches!(
                        unwrap_expr(&member.object),
                        Expression::Identifier(id) if self.open_namespaces.contains(id.name.as_str())
                    )
            }
            _ => false,
        }
    }

    fn eval_string(&self, expr: &Expression<'_>) -> Option<String> {
        let expr = unwrap_expr(expr);
        if let Some(s) = static_string_expr(expr) {
            return Some(s);
        }
        if let Expression::Identifier(id) = expr {
            return self.consts.get(id.name.as_str()).cloned().flatten();
        }
        None
    }
}

fn unwrap_expr<'a>(mut expr: &'a Expression<'a>) -> &'a Expression<'a> {
    loop {
        match expr {
            Expression::ParenthesizedExpression(p) => expr = &p.expression,
            Expression::TSAsExpression(a) => expr = &a.expression,
            Expression::TSSatisfiesExpression(s) => expr = &s.expression,
            Expression::TSNonNullExpression(n) => expr = &n.expression,
            _ => return expr,
        }
    }
}

fn static_string_expr(expr: &Expression<'_>) -> Option<String> {
    match unwrap_expr(expr) {
        Expression::StringLiteral(lit) => Some(lit.value.as_str().to_owned()),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
            let mut out = String::new();
            for quasi in &tpl.quasis {
                if let Some(cooked) = &quasi.value.cooked {
                    out.push_str(cooked.as_str());
                } else {
                    return None;
                }
            }
            Some(out)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("nsh-deps-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dunce::canonicalize(&dir).unwrap()
    }

    fn write(root: &Path, rel: &str, content: &str) -> PathBuf {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        dunce::canonicalize(&path).unwrap()
    }

    #[test]
    fn traces_static_imports_reexports_and_open_entries() {
        let dir = temp_dir("static-and-open");
        write(&dir, "nsh.json", "{}");
        let leaf = write(&dir, "src/leaf.ts", "export const x = 1;\n");
        let barrel = write(&dir, "src/index.ts", "export { x } from './leaf';\n");
        let app = write(
            &dir,
            "App.tsx",
            "import { x } from './src';\nimport { mount, Text } from 'nsh';\nmount(() => <Text>{x}</Text>);\n",
        );
        let fixture = write(
            &dir,
            "tests/fixtures/only.tsx",
            "import { mount, Text } from 'nsh';\nmount(() => <Text>hi</Text>);\n",
        );
        let test_app = write(
            &dir,
            "tests/app.test.tsx",
            "import { open, test } from 'nsh/test';\ntest('a', async () => { await open('../App.tsx'); });\n",
        );
        let test_fix = write(
            &dir,
            "tests/fix.test.tsx",
            "import { open as launch, test } from 'nsh/test';\nconst FIX = './fixtures/only.tsx' as const;\ntest('f', async () => { await launch(FIX); });\n",
        );

        let graph = trace_test_files(&dir, &[test_app.clone(), test_fix.clone()], &[]).unwrap();
        let app_deps = &graph[&test_app];
        assert!(app_deps.opaque.is_none(), "{:?}", app_deps.opaque);
        assert!(app_deps.files.contains(&test_app));
        assert!(app_deps.files.contains(&app));
        assert!(app_deps.files.contains(&barrel));
        assert!(app_deps.files.contains(&leaf));
        assert!(!app_deps.files.contains(&fixture));

        let fix_deps = &graph[&test_fix];
        assert!(fix_deps.opaque.is_none(), "{:?}", fix_deps.opaque);
        assert!(fix_deps.files.contains(&test_fix));
        assert!(fix_deps.files.contains(&fixture));
        assert!(!fix_deps.files.contains(&leaf));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn marks_dynamic_open_and_dynamic_import_opaque() {
        let dir = temp_dir("dynamic");
        write(&dir, "nsh.json", "{}");
        let t_open = write(
            &dir,
            "tests/dyn-open.test.tsx",
            "import { open, test } from 'nsh/test';\nasync function run(p: string) { await open(p); }\ntest('d', () => run('./a.tsx'));\n",
        );
        let t_imp = write(
            &dir,
            "tests/dyn-imp.test.tsx",
            "import { test } from 'nsh/test';\ntest('d', async () => { let p = './x'; await import(p); });\n",
        );

        let graph = trace_test_files(&dir, &[t_open.clone(), t_imp.clone()], &[]).unwrap();
        assert!(
            graph[&t_open]
                .opaque
                .as_deref()
                .is_some_and(|r| r.contains("dynamic open()")),
            "{:?}",
            graph[&t_open].opaque
        );
        assert!(
            graph[&t_imp]
                .opaque
                .as_deref()
                .is_some_and(|r| r.contains("dynamic import()")),
            "{:?}",
            graph[&t_imp].opaque
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn respects_nsh_json_resolve_aliases_and_density_variants() {
        let dir = temp_dir("aliases");
        write(
            &dir,
            "nsh.json",
            r#"{ "resolve": { "alias": { "@shared": "./shared/util.ts" } } }"#,
        );
        let util = write(&dir, "shared/util.ts", "export const v = 42;\n");
        let img = write(&dir, "assets/icon.png", "png");
        let img2x = write(&dir, "assets/icon@2x.png", "png2x");
        let test_file = write(
            &dir,
            "App.test.tsx",
            "import { v } from '@shared';\nimport icon from './assets/icon.png?url';\nconsole.log(v, icon);\n",
        );

        let graph = trace_test_files(&dir, std::slice::from_ref(&test_file), &[]).unwrap();
        let deps = &graph[&test_file];
        assert!(deps.opaque.is_none(), "{:?}", deps.opaque);
        assert!(deps.files.contains(&util));
        assert!(deps.files.contains(&img));
        assert!(deps.files.contains(&img2x));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
