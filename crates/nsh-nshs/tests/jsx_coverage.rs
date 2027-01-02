//! Modules compiled to count what of them runs ([`Coverage`]).

use std::{cell::RefCell, path::Path, rc::Rc, sync::Arc};

use nsh_nshs::jsx::Coverage;
use nshs::{HostModule, Project, Transforms, Vm};

/// `nsh:coverage`, over the test's counters.
const RUNTIME: &str = r#"
import { cover as __cover, hit as __hit } from "test:counters";
export function cover(module: number, path: string, points: string): void { __cover(module, path, points); }
export function hit(module: number, point: number): void { __hit(module, point); }
"#;

/// What the program at `path` logs (and ends with), and what of the app at
/// `root` it covers: `(path, points, hits)` of each module.
#[allow(clippy::type_complexity)]
fn run(root: Option<&str>, path: &str, source: &str) -> (String, Vec<(String, String, Vec<u32>)>) {
    let mut vm = Vm::new();
    let modules = Rc::new(RefCell::new(Vec::<(u32, String, String)>::new()));
    let hits = Rc::new(RefCell::new(Vec::<(u32, usize)>::new()));
    if let Some(root) = root {
        let root = root.to_owned();
        vm.set_project(Project {
            transforms: Transforms(vec![Arc::new(Coverage { root })]),
            ..Default::default()
        });
        let (m, h) = (modules.clone(), hits.clone());
        vm.register_module(
            HostModule::new("test:counters")
                .func("cover", move |id: f64, path: String, points: String| {
                    m.borrow_mut().push((id as u32, path, points));
                })
                .func("hit", move |id: f64, point: f64| {
                    h.borrow_mut().push((id as u32, point as usize));
                }),
        )
        .unwrap();
        vm.register_ts_module("nsh:coverage", RUNTIME).unwrap();
    }
    let out = Rc::new(RefCell::new(String::new()));
    let sink = out.clone();
    vm.set_console(move |_, line| {
        sink.borrow_mut().push_str(line);
        sink.borrow_mut().push('\n');
    });
    let ended = vm.load(path, source).map_err(|e| e.to_string());
    let ended = ended.and_then(|()| vm.block_on_idle().map_err(|e| e.to_string()));
    if let Err(e) = ended {
        out.borrow_mut().push_str(&e);
    }
    let covered = (modules.borrow().iter())
        .map(|(id, path, points)| {
            let count = |n| {
                let of = hits.borrow();
                of.iter().filter(|(m, p)| m == id && *p == n).count() as u32
            };
            let n = points.matches('[').count() - 1;
            (path.clone(), points.clone(), (0..n).map(count).collect())
        })
        .collect();
    let out = out.borrow().clone();
    (out, covered)
}

#[test]
fn statements_and_functions_are_counted() {
    let source = r#"class Base {
  constructor(readonly n: number) {}
}
class Counter extends Base {
  constructor() {
    super(1);
  }
  twice(): number {
    return this.n * 2;
  }
}
function unused(): void {
  console.log("never");
}
const some = [1, null, 3].filter((x) => x !== null).map((x) => x + 1);
for (const x of some) if (x > 2) console.log(x);
switch (new Counter().twice()) {
  case 2: console.log("two"); break;
  default: console.log("other");
}
"#;
    let (out, covered) = run(Some("/app"), "/app/src/a.ts", source);
    assert_eq!(out, "4\ntwo\n");
    let [(path, points, hits)] = &covered[..] else {
        panic!("{covered:?}");
    };
    assert_eq!(path, "src/a.ts");
    let points: Vec<&str> = points.trim_matches(['[', ']']).split("],[").collect();
    let shown: Vec<String> = (points.iter().zip(hits))
        .map(|(point, hits)| format!("{point} {hits}"))
        .collect();
    let lines = [
        "1,null 1",
        r#"2,"(anonymous:2:14)" 1"#,
        "4,null 1",
        "6,null 1",
        r#"5,"(anonymous:5:14)" 1"#,
        "9,null 1",
        r#"8,"(anonymous:8:8)" 1"#,
        "13,null 0",
        r#"12,"unused" 0"#,
        "15,null 1",
        r#"15,"(anonymous:15:34)" 3"#,
        "15,null 3",
        r#"15,"(anonymous:15:57)" 2"#,
        "15,null 2",
        "16,null 1",
        "16,null 2",
        "16,null 1",
        "17,null 1",
        "18,null 1",
        "18,null 1",
        "19,null 0",
    ];
    assert_eq!(shown, lines);
}

#[test]
fn only_the_apps_own_modules_are_counted() {
    let source = "console.log(1);\n";
    let paths = [
        "/app/App.test.ts",
        "/app/node_modules/a/index.ts",
        "/app/.nsh/test/x.ts",
        "/other/App.ts",
    ];
    for path in paths {
        let (out, covered) = run(Some("/app"), path, source);
        assert_eq!((out.as_str(), covered.len()), ("1\n", 0), "{path}");
    }
}

/// On Windows the app's directory has a prefix modules are named without when
/// its path is long or on a network share.
#[test]
fn modules_below_a_verbatim_directory_are_counted() {
    for (root, path) in [
        (r"\\?\C:\app", "C:/app/src/a.ts"),
        ("//?/UNC/host/share/app", "//host/share/app/src/a.ts"),
    ] {
        let (out, covered) = run(Some(root), path, "console.log(1);\n");
        let paths: Vec<&str> = covered.iter().map(|(path, ..)| path.as_str()).collect();
        assert_eq!((out.as_str(), &paths[..]), ("1\n", &["src/a.ts"][..]));
    }
}

/// Counting changes nothing of what programs do: those of nshs's own tests
/// (its `tests/run`, which its crate leaves out) of statements, functions and
/// classes.
#[test]
fn counted_programs_do_the_same() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/coverage");
    let mut files = Vec::new();
    let mut dirs = vec![dir.canonicalize().unwrap()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            match path.extension().and_then(|e| e.to_str()) {
                None if path.is_dir() => dirs.push(path),
                Some("ts") => files.push(path),
                _ => {}
            }
        }
    }
    assert!(files.len() > 100, "{}", files.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let different = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(1, usize::from) {
            let worker = std::thread::Builder::new().stack_size(64 << 20);
            let work = || loop {
                let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(file) = files.get(n) else {
                    return;
                };
                let path = file.to_string_lossy().replace('\\', "/");
                let source = std::fs::read_to_string(file).unwrap();
                let root = path.rsplit_once('/').unwrap().0;
                let plain = run(None, &path, &source).0;
                let counted = run(Some(root), &path, &source).0;
                if plain != counted {
                    different.lock().unwrap().push((path, plain, counted));
                }
            };
            worker.spawn_scoped(scope, work).unwrap();
        }
    });
    let different = different.into_inner().unwrap();
    for (path, plain, counted) in &different {
        eprintln!("{path}:\n{plain}\ncounted:\n{counted}");
    }
    assert!(different.is_empty(), "{} programs differ", different.len());
}
