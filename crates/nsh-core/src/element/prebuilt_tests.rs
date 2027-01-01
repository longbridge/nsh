use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime},
};

use super::*;
use crate::element::{
    CallCx, JsError, JsObject, ParentElement as _, System, component, module, text, view,
};

/// A row.
#[derive(Clone, Debug, PartialEq, JsObject)]
struct Row {
    /// Its name.
    name: String,
    /// How many.
    count: Option<u32>,
}

/// Text helpers.
#[module]
struct Format;

static DROPPED: AtomicUsize = AtomicUsize::new(0);

struct Dropped;

impl Drop for Dropped {
    fn drop(&mut self) {
        DROPPED.fetch_add(1, Ordering::SeqCst);
    }
}

#[module]
impl Format {
    /// The most.
    pub(crate) const MOST: f64 = 3.0;

    /// "3 times".
    pub(crate) fn times(count: u32) -> String {
        format!("{count} times")
    }

    /// Nothing.
    pub(crate) fn nothing() {}

    /// Backwards.
    pub(crate) fn reverse(mut bytes: Vec<u8>) -> Vec<u8> {
        bytes.reverse();
        bytes
    }

    /// The rows with one more each.
    pub(crate) fn more(rows: Vec<Row>, by: Option<u32>) -> Vec<Row> {
        rows.into_iter()
            .map(|row| Row {
                count: row.count.map(|n| n + by.unwrap_or(1)),
                ..row
            })
            .collect()
    }

    /// A day later.
    pub(crate) fn tomorrow(day: SystemTime) -> SystemTime {
        day + Duration::from_secs(86_400)
    }

    /// As it came.
    pub(crate) fn echo(value: JsonValue) -> JsonValue {
        value
    }

    /// Fails.
    pub(crate) fn refuse(path: String) -> Result<String, JsError> {
        Err(JsError::Range("too far".to_owned())
            .with_code("EFAR")
            .with("path", path))
    }

    /// Panics.
    pub(crate) fn boom() -> String {
        panic!("boom")
    }

    /// Asks the app.
    pub(crate) fn asks() -> bool {
        crate::element::signal(1).get() == 1
    }

    /// What a module guards itself with: "no app" must not read as "no limit".
    pub(crate) fn allowed() -> bool {
        !crate::element::access().is_some_and(|access| !access.allows_speech())
    }

    /// The same, asking the VM it is called from.
    pub(crate) fn granted(sys: System) -> bool {
        sys.access.allows_speech()
    }

    /// Goes on after the call.
    pub(crate) fn starts(cx: CallCx) {
        cx.start(async {});
    }

    /// Waits for its owner to go.
    pub(crate) fn cleans(cx: CallCx) {
        cx.on_cleanup(|| {});
    }

    /// A map of many keys.
    pub(crate) fn swapped(map: BTreeMap<String, u32>) -> BTreeMap<String, u32> {
        map.into_iter().map(|(k, n)| (k, n + 1)).collect()
    }

    /// Panics holding what asks for the app as it drops.
    pub(crate) fn guarded() {
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = crate::element::engine_id();
            }
        }
        let _guard = Guard;
        panic!("boom")
    }

    /// Which engine calls.
    pub(crate) fn engine() -> bool {
        crate::element::engine_id().is_some()
    }

    /// The system it runs on, or none.
    pub(crate) fn system() -> bool {
        crate::element::try_os().is_some()
    }

    /// The app's files.
    pub(crate) fn directories() -> Vec<Option<String>> {
        [crate::data_dir(), crate::cache_dir()]
            .map(|dir| dir.map(|dir| dir.display().to_string()))
            .into()
    }

    /// The same, in the work it gives away.
    pub(crate) async fn directories_later() -> Vec<Option<String>> {
        crate::element::blocking(Self::directories).await.unwrap()
    }

    /// What a host gives of its own.
    pub(crate) fn hosts() -> Option<u32> {
        crate::element::engine_context::<u32>().map(|n| *n)
    }

    /// The same, in the work it gives away.
    pub(crate) async fn hosts_later() -> Option<u32> {
        crate::element::blocking(Self::hosts).await.unwrap()
    }

    /// nsh's timer, which is the app's.
    pub(crate) async fn sleeps() {
        crate::element::timer(Duration::from_millis(1)).await;
    }

    /// tokio's timer, and work on its threads, which ask for no app.
    pub(crate) async fn works(text: String) -> String {
        tokio::time::sleep(Duration::from_millis(1)).await;
        let there = crate::element::background(async move {
            crate::element::timer(Duration::from_millis(1)).await;
            format!("{text} {:?}", crate::element::try_os())
        });
        there.await.unwrap()
    }

    /// How many.
    pub(crate) fn count(rows: Vec<Row>) -> usize {
        rows.len()
    }

    /// After another thread answers.
    pub(crate) async fn later(text: String) -> Result<String, String> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            let _ = sender.send(text);
        });
        let text = receiver.await.map_err(|e| e.to_string())?;
        if text.is_empty() {
            return Err("nothing to say".to_owned());
        }
        Ok(format!("later {text}"))
    }

    /// Panics in the task.
    pub(crate) async fn boom_later() -> u32 {
        tokio::task::yield_now().await;
        panic!("boom later")
    }

    /// Never answers.
    pub(crate) async fn never() {
        let _held = Dropped;
        std::future::pending::<()>().await;
    }
}

fn set() -> Registry {
    let mut set = Registry::ui_set("acme-format");
    set.defined_by(SetCrate::new("acme-format", "1.2.3"));
    set.module::<Format>();
    set
}

extern "C" fn entry(app: *const App) -> *const Library {
    // SAFETY: what `registry` calls it with.
    unsafe { library(app, set) }
}

fn loaded() -> Registry {
    // SAFETY: an entry of this process.
    unsafe { registry(entry) }.expect("the library loads")
}

fn function(set: &Registry, name: &str) -> &'static LibraryFunction {
    let modules = set.module_specs();
    let f = modules[0].functions.iter().find(|f| f.name == name);
    match f.expect("the function").call {
        FunctionCall::Library(f) => f,
        _ => panic!("not the library's"),
    }
}

/// Calls `name` with `args`, a task polled to its end.
fn called(name: &str, args: Vec<Node>) -> Result<Node, Thrown> {
    called_in(&loaded(), name, args)
}

/// The host of a call of `args`, which are its own values.
fn with_args(args: Vec<Node>) -> LibraryHost {
    LibraryHost {
        args: args.len(),
        values: RefCell::new(
            args.into_iter()
                .map(|arg| Held::Made(Rc::new(arg)))
                .collect(),
        ),
        app: None,
    }
}

fn called_in(set: &Registry, name: &str, args: Vec<Node>) -> Result<Node, Thrown> {
    // The app's side reads values the same way through any host.
    let host = with_args(args);
    let raw = match function(set, name).call(&host)? {
        LibraryAnswer::Value(raw) => raw,
        LibraryAnswer::Task(start) => {
            let runtime = tokio::runtime::Builder::new_current_thread().build();
            let value = runtime.unwrap().block_on(start())?;
            value.to_js_value(&host)?.into_raw()
        }
    };
    Ok(Rc::unwrap_or_clone(host.node_of(raw)))
}

fn string(text: &str) -> Node {
    Node::String(text.to_owned())
}

fn fields(fields: Vec<(&str, Node)>) -> Node {
    Node::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), Rc::new(value)))
            .collect(),
    )
}

#[test]
fn a_library_describes_its_nshm() {
    let read = loaded();
    assert_eq!(read.specifier(), Some("acme-format"));
    let krate = read.defining_crate().unwrap();
    assert_eq!((krate.name, krate.version), ("acme-format", "1.2.3"));
    let (own, read) = (set().module_specs(), read.module_specs());
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].name, "Format");
    assert_eq!(read[0].constants[0].name, "MOST");
    assert_eq!(read[0].constants[0].value, ConstantValue::Number(3.0));
    for (own, read) in own[0].functions.iter().zip(&read[0].functions) {
        assert_eq!(own.name, read.name);
        assert_eq!(own.kind, read.kind, "{}", own.name);
        assert_eq!(own.promises(), read.promises(), "{}", own.name);
        assert_eq!(own.params.len(), read.params.len(), "{}", own.name);
    }
}

#[test]
fn values_cross_both_ways() {
    assert_eq!(
        called("times", vec![Node::Number(3.0)]),
        Ok(string("3 times"))
    );
    assert_eq!(called("nothing", vec![]), Ok(Node::Undefined));
    let bytes = |bytes: &[u8]| Node::Bytes(bytes.to_owned());
    assert_eq!(
        called("reverse", vec![bytes(&[0, 200, 255])]),
        Ok(bytes(&[255, 200, 0]))
    );
    assert_eq!(called("reverse", vec![bytes(&[])]), Ok(bytes(&[])));
    let row = |name: &str, count: Node| fields(vec![("name", string(name)), ("count", count)]);
    let rows = |items: Vec<Node>| Node::Array(items.into_iter().map(Rc::new).collect());
    let given = rows(vec![row("a", Node::Number(1.0)), row("é", Node::Undefined)]);
    let own = {
        let host = LibraryHost::default();
        let made = vec![
            Row {
                name: "a".to_owned(),
                count: Some(2),
            },
            Row {
                name: "é".to_owned(),
                count: None,
            },
        ];
        use crate::element::JsValue;
        let raw = made.to_js(&host).unwrap().into_raw();
        Rc::unwrap_or_clone(host.node_of(raw))
    };
    assert_eq!(called("more", vec![given]), Ok(own));
    assert_eq!(
        called("tomorrow", vec![Node::Date(1_500.0)]),
        Ok(Node::Date(86_401_500.0))
    );
    let json = fields(vec![
        (
            "list",
            rows(vec![Node::Null, Node::Bool(true), Node::Number(0.5)]),
        ),
        ("text", string("\u{1F600}\0")),
    ]);
    assert_eq!(called("echo", vec![json.clone()]), Ok(json));
}

#[test]
fn a_call_throws_as_the_nshms_own_code_does() {
    // What the function throws when the app links its source.
    let own = |name: &str, args: Vec<Node>| {
        let host = with_args(args);
        let modules = set().module_specs();
        let f = modules[0].functions.iter().find(|f| f.name == name);
        let FunctionCall::Sync(f) = f.unwrap().call else {
            panic!("not synchronous")
        };
        f(&host).map(|_| ()).unwrap_err()
    };
    for (name, args) in [
        ("times", vec![string("x")]),
        ("times", vec![]),
        ("reverse", vec![Node::Array(vec![])]),
        ("more", vec![Node::Array(vec![Rc::new(fields(vec![]))])]),
        ("refuse", vec![string("/a")]),
    ] {
        let thrown = called(name, args.clone()).unwrap_err();
        assert_eq!(thrown, own(name, args), "{name}");
    }
    assert_eq!(
        called("boom", vec![]),
        Err(Thrown::Error("boom".to_owned()))
    );
}

/// In its own order and out of it, each key's value is its own.
#[test]
fn a_map_keeps_its_keys() {
    let map = |keys: &mut dyn Iterator<Item = u32>, by: u32| {
        let field = |n: u32| (format!("{n:05}"), Rc::new(Node::Number(f64::from(n + by))));
        Node::Object(keys.map(field).collect())
    };
    let expected = map(&mut (0..2000), 1);
    assert_eq!(
        called("swapped", vec![map(&mut (0..2000), 0)]).unwrap(),
        expected
    );
    let back = map(&mut (0..2000).rev(), 0);
    assert_eq!(called("swapped", vec![back]).unwrap(), expected);
}

#[test]
fn a_function_that_needs_the_app_says_so() {
    for name in [
        "asks", "allowed", "granted", "starts", "cleans", "engine", "system", "hosts", "sleeps",
    ] {
        let Err(Thrown::Error(message)) = called(name, vec![]) else {
            panic!("{name} ran")
        };
        assert!(message.contains("build the nshm from source"), "{message}");
    }
}

/// An nshm keeps its files where the app's are.
#[test]
fn a_function_finds_the_apps_directories() {
    use crate::{app_dirs::AppDirs, element::EngineContext};
    let list = |items: [Node; 2]| Ok(Node::Array(items.map(Rc::new).into()));
    assert_eq!(
        called("directories", vec![]),
        list([Node::Null, Node::Null])
    );
    let _entered = EngineContext::default()
        .with(AppDirs {
            data_dir: Some("/app/data".into()),
            cache_dir: None,
        })
        .enter();
    // What a library asks, whose copy of nsh-core has no context entered.
    let _called = Called::enter();
    let asked = context().unwrap();
    let asked = asked.get::<AppDirs>().unwrap();
    assert_eq!(asked.data_dir.as_deref(), Some("/app/data".as_ref()));
    assert_eq!(asked.cache_dir, None);
}

/// A test's clock is a library's too, while the app calls it.
#[test]
fn a_function_reads_the_apps_clock() {
    use crate::time::{self, Clock};
    let clock = Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(5));
    let _entered = clock.enter();
    let asked = |question| of_this_app(question).map(|reply| reply.1.number);
    loaded();
    clock.advance_to(clock.now() + Duration::from_millis(250));
    assert_eq!(asked(Question::ClockElapsed), Some(250e6));
    assert_eq!(asked(Question::ClockUnix), Some(5250.0));
    let now = {
        let _called = Called::enter();
        assert_eq!(super::unix_ms(), Some(5250.0));
        super::now()
    };
    clock.advance_to(clock.now() + Duration::from_secs(1));
    let _called = Called::enter();
    assert_eq!(super::now() - now, Duration::from_secs(1));
    drop(_called);
    assert_eq!(super::clock_elapsed(), None, "on a thread of its own");
    assert_eq!(time::unix_ms(), 6250.0);
}

/// What this nsh does not know is no "nothing".
#[test]
fn an_unknown_question_is_an_error() {
    let told = ask(std::ptr::null(), 1000, JsRaw([0; 2]), std::ptr::null(), 0);
    let reply = Reply(&THIS_APP, told);
    assert!(
        reply
            .checked()
            .is_err_and(|e| e.0.contains("does not know"))
    );
    for (i, question) in QUESTIONS.into_iter().enumerate() {
        assert_eq!(question as usize, i);
    }
}

/// A guard whose drop asks for the app, as the call is refused: the call
/// throws, and the app goes on.
#[test]
fn a_refusal_while_unwinding_ends_nothing() {
    let Err(Thrown::Error(message)) = called("guarded", vec![]) else {
        panic!("it ran")
    };
    assert_eq!(message, "boom");
}

/// Work a function gives to other threads has what it has from source, or
/// fails.
#[test]
fn work_on_other_threads_runs() {
    let none = Node::Array(vec![Rc::new(Node::Null), Rc::new(Node::Null)]);
    assert_eq!(called("directoriesLater", vec![]), Ok(none));
    assert_eq!(called("works", vec![string("a")]), Ok(string("a None")));
    let refused = called("hostsLater", vec![]).unwrap_err();
    assert!(refused.message().contains("JoinError"), "{refused:?}");
}

/// The arguments stay the app's: a library reads what it asks for, and
/// keeps nothing of them.
#[test]
fn an_argument_is_read_as_it_is_asked_for() {
    let row = |n: u32| {
        let mut row = vec![("name", string("a")), ("count", Node::Number(f64::from(n)))];
        // Not declared, and nested deeper than anything crosses.
        let deep = (0..2 * MAX_DEPTH).fold(Node::Null, |node, _| Node::Array(vec![Rc::new(node)]));
        row.push(("deep", deep));
        Rc::new(fields(row))
    };
    let rows = Node::Array((0..50).map(row).collect());
    assert_eq!(called("count", vec![rows]), Ok(Node::Number(50.0)));
}

#[test]
fn a_task_waits_and_wakes_the_app() {
    assert_eq!(called("later", vec![string("hi")]), Ok(string("later hi")));
    assert_eq!(
        called("later", vec![string("")]),
        Err(Thrown::Error("nothing to say".to_owned()))
    );
    assert_eq!(
        called("boomLater", vec![]),
        Err(Thrown::Error("boom later".to_owned()))
    );
    // A wrong argument is refused in the call, before there is a task.
    assert!(matches!(
        called("later", vec![Node::Null]),
        Err(Thrown::Type(_))
    ));
}

#[test]
fn a_task_the_app_ends_drops_what_it_holds() {
    let host = LibraryHost::default();
    let Ok(LibraryAnswer::Task(start)) = function(&loaded(), "never").call(&host) else {
        panic!("no task")
    };
    let mut future = start();
    let mut cx = Context::from_waker(Waker::noop());
    assert!(future.as_mut().poll(&mut cx).is_pending());
    assert_eq!(DROPPED.load(Ordering::SeqCst), 0);
    drop(future);
    assert_eq!(DROPPED.load(Ordering::SeqCst), 1);
}

#[test]
fn bytes_of_another_build_are_refused() {
    for bytes in [
        &[][..],
        &[99],
        // A string longer than what follows.
        &[5, 255, 255, 255, 255, b'a'],
        // Text that is no UTF-8.
        &[5, 1, 0, 0, 0, 0xff],
        // An array of more items than there are bytes.
        &[8, 255, 255, 255, 255],
        // More after the value.
        &[0, 0],
    ] {
        assert!(decode(bytes).is_err(), "{bytes:?}");
    }
    let deep: Vec<u8> = [8, 1, 0, 0, 0].repeat(MAX_DEPTH + 2);
    assert!(decode(&deep).is_err());
}

#[test]
fn an_unknown_table_is_refused() {
    extern "C" fn later(app: *const App) -> *const Library {
        // SAFETY: `entry`'s table lives as long as the process.
        let known = unsafe { &*entry(app) };
        Box::leak(Box::new(Library {
            abi: ABI + 1,
            ..*known
        }))
    }
    extern "C" fn none(_: *const App) -> *const Library {
        std::ptr::null()
    }
    // SAFETY: entries of this process.
    let error = |entry: Entry| unsafe { registry(entry) }.unwrap_err();
    assert!(error(later).contains("another version of nsh"));
    assert!(error(none).contains("did not start"));
}

/// The library kept in `tests/prebuilt/abi-<abi>`, loaded.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn kept(abi: u32) -> Registry {
    use std::{ffi::CString, os::unix::ffi::OsStrExt as _, process::Command};
    let archive = format!(
        "{}/tests/prebuilt/abi-{abi}/library.o.gz",
        env!("CARGO_MANIFEST_DIR")
    );
    let dir = std::env::temp_dir().join(format!("nsh-kept-{}-{abi}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (object, library) = (dir.join("library.o"), dir.join("library.dylib"));
    let unpacked = Command::new("gunzip").args(["-c", &archive]).output();
    std::fs::write(&object, unpacked.unwrap().stdout).unwrap();
    let linked = Command::new("xcrun")
        .args(["clang", "-dynamiclib", "-undefined", "dynamic_lookup"])
        .args(["--target=arm64-apple-macos13.0", "-o"])
        .args([&library, &object])
        .status();
    assert!(linked.unwrap().success());
    let path = CString::new(library.as_os_str().as_bytes()).unwrap();
    // SAFETY: a library of this repository, never unloaded, whose entry is
    // of this type.
    let entry: Entry = unsafe {
        let loaded = libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        assert!(!loaded.is_null());
        let entry = libc::dlsym(loaded, c"nsh_nshm_acme-abi".as_ptr());
        assert!(!entry.is_null());
        std::mem::transmute::<*mut c_void, Entry>(entry)
    };
    std::fs::remove_dir_all(dir).unwrap();
    // SAFETY: as above.
    unsafe { registry(entry) }.expect("this nsh reads it")
}

/// An app uses the libraries its nshm were published with, whatever nsh it
/// updates to.
#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn libraries_of_earlier_releases_still_run() {
    for abi in OLDEST..=ABI {
        let set = kept(abi);
        assert_eq!(set.specifier(), Some("acme-abi"));
        assert_eq!(
            set.module_specs()[0].constants[0].value,
            ConstantValue::Number(3.0)
        );
        let entry = |size| fields(vec![("name", string("a")), ("size", size)]);
        let list = |entry| Node::Array(vec![Rc::new(entry)]);
        let called = |name, arg| called_in(&set, name, vec![arg]);
        assert_eq!(
            called("double", list(entry(Node::Number(2.0)))),
            Ok(list(entry(Node::Number(4.0))))
        );
        assert_eq!(
            called("next", Node::Bytes(vec![1, 255])),
            Ok(Node::Bytes(vec![2, 0]))
        );
        assert_eq!(called("later", string("a")), Ok(string("later")));
        assert_eq!(called("works", Node::Undefined), Ok(Node::Number(42.0)));
        {
            use crate::{app_dirs::AppDirs, element::EngineContext};
            let _entered = EngineContext::default()
                .with(AppDirs {
                    data_dir: Some("/app/\u{e9}".into()),
                    cache_dir: None,
                })
                .enter();
            let found = [string("/app/\u{e9}"), Node::Null, Node::Null];
            let found = found.into_iter().map(Rc::new);
            assert_eq!(
                called("directories", Node::Undefined),
                Ok(Node::Array(found.clone().chain(found).collect()))
            );
        }
        {
            let start = SystemTime::UNIX_EPOCH + Duration::from_secs(5);
            let _entered = crate::time::Clock::manual(start).enter();
            assert_eq!(called("time", Node::Undefined), Ok(Node::Number(5000.0)));
        }
        #[cfg(debug_assertions)]
        {
            use crate::element::reactive::tests::write_warnings::{capture, take};
            capture();
            assert_eq!(called("log", string("a line")), Ok(Node::Undefined));
            assert_eq!(take(), ["a line"]);
        }
        let refused = |name, arg| called(name, arg).unwrap_err().message().to_owned();
        assert_eq!(refused("later", string("")), "nothing to say");
        assert_eq!(refused("refuse", string("/a")), "too far");
        assert_eq!(refused("boom", Node::Undefined), "boom");
        assert!(refused("next", string("a")).contains("expected"));
        assert!(refused("allowed", Node::Undefined).contains("build the nshm from source"));
    }
}

/// What a library cannot carry.
#[module]
struct Needs;

#[module]
impl Needs {
    /// Data.
    pub(crate) fn data(row: Row, by: std::collections::BTreeMap<String, Vec<Row>>) -> Option<Row> {
        by.is_empty().then_some(row)
    }

    /// A context.
    pub(crate) fn context(cx: &mut crate::element::ModuleCx) {
        cx.dismiss_keyboard();
    }

    /// A callback.
    pub(crate) fn callback(done: crate::element::Callback<String>) {
        drop(done);
    }

    /// A node.
    pub(crate) fn node(at: crate::element::NodeRef) {
        let _ = at;
    }
}

/// A component.
#[component]
fn Label() -> impl crate::element::IntoElement {
    view().child(text("a"))
}

#[test]
fn what_needs_the_source_is_named() {
    if !crate::element::DECLARATIONS {
        return;
    }
    assert_eq!(source_only(&set()), Vec::<String>::new());
    let mut set = Registry::ui_set("acme-needs");
    set.register::<Label>().module::<Needs>().setup(|| {});
    assert_eq!(
        source_only(&set),
        [
            "component `Label`",
            "`Needs.context`: it takes a `ModuleCx`",
            "`Needs.callback`: a function is no plain data",
            "`Needs.node`: `ViewRef` is no plain data",
            "a setup (`Registry::setup`)",
        ]
    );
}

#[test]
fn type_names_skip_properties_strings_and_comments() {
    assert_eq!(
        type_names(
            "interface Row { /** A `Name` */ name?: string; kind: \"Left\" | 'R\\'x' | 12; at: Date }"
        ),
        ["interface", "Row", "string", "Date"]
    );
}
