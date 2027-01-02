//! The copies of nsh's declarations apps are checked against on nshs
//! (`runtime/decl/*.d.ts`) say what nsh-js generates.

use std::path::Path;

/// The declarations in `dts`, line by line, without their documentation.
fn declarations(dts: &str) -> Vec<&str> {
    dts.lines()
        .filter(|line| {
            let line = line.trim_start();
            !line.is_empty() && !line.starts_with("/*") && !line.starts_with('*')
        })
        .collect()
}

/// An export, a prop or a type that changes in nsh changes here too, or
/// apps that use it do not compile on nshs. What the runtime does with it
/// (`runtime/*.ts`) is for its own tests.
///
/// `NSH_UPDATE_NSHS_DECLARATIONS=1` writes the copies.
#[test]
fn the_copied_declarations_are_the_generated_ones() {
    let generated = nsh_js::type_definitions(&[]);
    let copies = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/decl");
    let mut differences = Vec::new();
    for file in ["index.d.ts", "desktop.d.ts"] {
        let (_, now) = generated
            .iter()
            .find(|(path, _)| *path == format!("nsh/{file}"))
            .expect("nsh-js generates it");
        let copy = copies.join(file);
        if std::env::var_os("NSH_UPDATE_NSHS_DECLARATIONS").is_some() {
            std::fs::write(&copy, now).unwrap();
        }
        let copied = std::fs::read_to_string(&copy).unwrap();
        let (copied, now) = (declarations(&copied), declarations(now));
        assert!(now.len() > 100, "{file}: {} lines", now.len());
        if copied == now {
            continue;
        }
        let only = |sign: char, these: &[&str], those: &[&str]| -> Vec<String> {
            let those: std::collections::HashSet<&str> = those.iter().copied().collect();
            (these.iter())
                .filter(|line| !those.contains(*line))
                .map(|line| format!("{file}: {sign}{line}"))
                .collect()
        };
        differences.push(format!("{file} differs"));
        differences.extend(only('-', &copied, &now));
        differences.extend(only('+', &now, &copied));
    }
    assert!(
        differences.is_empty(),
        "run with NSH_UPDATE_NSHS_DECLARATIONS=1 to write the copies, and serve what is new \
         in runtime/*.ts: {differences:#?}"
    );
}
