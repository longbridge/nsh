use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime},
};

use super::*;
use crate::element::{
    CallCx, JsError, JsObject, ParentElement as _, System, component, module, text, view,
};

/// A value of the app's engine in these tests.
#[derive(Clone, Debug, PartialEq)]
enum Node {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Bytes(Vec<u8>),
    Date(f64),
    Array(Vec<Rc<Node>>),
    Object(Vec<(String, Rc<Node>)>),
}

/// The app's host in these tests: its values are [`Node`]s, which live as
/// long as it does. It counts the ones to be freed, as an engine would.
#[derive(Default)]
struct NodeHost {
    values: RefCell<Vec<Rc<Node>>>,
    args: usize,
    owned: Cell<isize>,
}

impl NodeHost {
    /// The host of a call of `args`.
    fn with_args(args: Vec<Node>) -> NodeHost {
        NodeHost {
            args: args.len(),
            values: RefCell::new(args.into_iter().map(Rc::new).collect()),
            owned: Cell::new(0),
        }
    }

    fn put(&self, node: Node) -> JsRaw {
        self.hold(Rc::new(node))
    }

    fn hold(&self, node: Rc<Node>) -> JsRaw {
        self.count(&node, 1);
        let mut values = self.values.borrow_mut();
        values.push(node);
        JsRaw([values.len() as u64 - 1, 0])
    }

    fn count(&self, node: &Node, by: isize) {
        if !matches!(
            node,
            Node::Undefined | Node::Null | Node::Bool(_) | Node::Number(_)
        ) {
            self.owned.set(self.owned.get() + by);
        }
    }

    fn at(&self, v: JsRaw) -> Rc<Node> {
        assert_eq!(v.0[1], 0, "a value of this host");
        self.values.borrow()[v.0[0] as usize].clone()
    }

    fn taken(&self, v: JsRaw) -> Rc<Node> {
        let node = self.at(v);
        self.count(&node, -1);
        node
    }
}

impl Lend for NodeHost {}

impl JsHost for NodeHost {
    fn kind(&self, v: JsRaw) -> JsKind {
        match &*self.at(v) {
            Node::Undefined => JsKind::Undefined,
            Node::Null => JsKind::Null,
            Node::Bool(_) => JsKind::Bool,
            Node::Number(_) => JsKind::Number,
            Node::String(_) => JsKind::String,
            Node::Array(_) => JsKind::Array,
            Node::Object(_) | Node::Bytes(_) | Node::Date(_) => JsKind::Object,
        }
    }

    fn bool(&self, v: JsRaw) -> Option<bool> {
        match &*self.at(v) {
            Node::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn number(&self, v: JsRaw) -> Option<f64> {
        match &*self.at(v) {
            Node::Number(n) => Some(*n),
            _ => None,
        }
    }

    fn string(&self, v: JsRaw) -> Option<String> {
        match &*self.at(v) {
            Node::String(s) => Some(s.clone()),
            _ => None,
        }
    }

    fn bytes(&self, v: JsRaw) -> Option<Vec<u8>> {
        match &*self.at(v) {
            Node::Bytes(bytes) => Some(bytes.clone()),
            _ => None,
        }
    }

    /// Of a date too, unlike its bytes.
    fn buffer(&self, v: JsRaw) -> Option<Vec<u8>> {
        match &*self.at(v) {
            Node::Date(millis) => Some(millis.to_le_bytes().to_vec()),
            _ => self.bytes(v),
        }
    }

    fn date(&self, v: JsRaw) -> Option<f64> {
        match &*self.at(v) {
            Node::Date(millis) => Some(*millis),
            _ => None,
        }
    }

    fn class(&self, v: JsRaw) -> Option<JsClass> {
        match &*self.at(v) {
            Node::Object(fields) if fields.is_empty() => Some(JsClass::ArrayBuffer),
            Node::Object(_) => Some(JsClass::Map),
            Node::Bytes(_) => Some(JsClass::View("Uint8Array")),
            _ => None,
        }
    }

    fn same_value(&self, a: JsRaw, b: JsRaw) -> bool {
        let (a, b) = (self.at(a), self.at(b));
        // Values that refer to nothing are the same by what they are.
        let plain = !matches!(*a, Node::Array(_) | Node::Object(_));
        Rc::ptr_eq(&a, &b) || plain && a == b
    }

    fn len(&self, v: JsRaw) -> Result<Option<usize>, PropError> {
        Ok(match &*self.at(v) {
            Node::Array(items) => Some(items.len()),
            _ => None,
        })
    }

    fn index(&self, v: JsRaw, i: usize) -> Result<JsRaw, PropError> {
        Ok(match &*self.at(v) {
            Node::Array(items) if i < items.len() => self.hold(items[i].clone()),
            _ => self.undefined(),
        })
    }

    fn field(&self, v: JsRaw, key: &str) -> Result<JsRaw, PropError> {
        if key == "thrower" {
            return Err(PropError("the getter threw".to_owned()));
        }
        Ok(match &*self.at(v) {
            Node::Object(fields) => match fields.iter().find(|(k, _)| k == key) {
                Some((_, value)) => self.hold(value.clone()),
                None => self.undefined(),
            },
            _ => self.undefined(),
        })
    }

    fn keys(&self, v: JsRaw) -> Result<Vec<String>, PropError> {
        Ok(match &*self.at(v) {
            Node::Object(fields) => fields.iter().map(|(key, _)| key.clone()).collect(),
            _ => Vec::new(),
        })
    }

    /// Calls of anything give its arguments.
    fn invoke(&self, _: JsRaw, name: &str, args: &[JsRaw]) -> Result<JsRaw, PropError> {
        let args = args.iter().map(|arg| self.at(*arg)).collect();
        let called = vec![(name.to_owned(), Rc::new(Node::Array(args)))];
        Ok(self.put(Node::Object(called)))
    }

    fn to_json(&self, v: JsRaw) -> Result<JsonValue, PropError> {
        fn json(node: &Node) -> JsonValue {
            match node {
                Node::Bool(b) => JsonValue::from(*b),
                Node::Number(n) if n.fract() == 0.0 => JsonValue::from(*n as i64),
                Node::Number(n) => JsonValue::from(*n),
                Node::String(s) => JsonValue::from(s.clone()),
                Node::Array(items) => items.iter().map(|item| json(item)).collect(),
                Node::Object(fields) => {
                    let fields = fields.iter().map(|(key, value)| (key.clone(), json(value)));
                    JsonValue::Object(fields.collect())
                }
                _ => JsonValue::Null,
            }
        }
        Ok(json(&self.at(v)))
    }

    fn describe(&self, v: JsRaw) -> String {
        format!("{:?}", self.at(v))
    }

    fn style(&self, _: JsRaw) -> Result<crate::StylePatch, PropError> {
        unreachable!("no style crosses")
    }

    fn node(&self, _: JsRaw) -> Option<NodeId> {
        None
    }

    fn node_value(&self, _: NodeId) -> JsRaw {
        self.null()
    }

    fn instance(&self, _: JsRaw) -> Option<Rc<dyn ClassInstance>> {
        None
    }

    fn callback(&self, _: JsRaw) -> Option<Rc<dyn CallbackHandle>> {
        None
    }

    fn free(&self, v: JsRaw) {
        self.taken(v);
    }

    fn undefined(&self) -> JsRaw {
        self.put(Node::Undefined)
    }

    fn null(&self) -> JsRaw {
        self.put(Node::Null)
    }

    fn new_bool(&self, b: bool) -> JsRaw {
        self.put(Node::Bool(b))
    }

    fn new_number(&self, n: f64) -> JsRaw {
        self.put(Node::Number(n))
    }

    fn new_string(&self, s: &str) -> Result<JsRaw, PropError> {
        Ok(self.put(string(s)))
    }

    fn new_bytes(&self, bytes: &[u8]) -> Result<JsRaw, PropError> {
        Ok(self.put(Node::Bytes(bytes.to_owned())))
    }

    fn new_date(&self, millis: f64) -> Result<JsRaw, PropError> {
        Ok(self.put(Node::Date(millis)))
    }

    fn new_array(&self, items: Vec<JsRaw>) -> Result<JsRaw, PropError> {
        let items = items.into_iter().map(|item| self.taken(item)).collect();
        Ok(self.put(Node::Array(items)))
    }

    fn new_object(&self) -> Result<JsRaw, PropError> {
        Ok(self.put(Node::Object(Vec::new())))
    }

    fn set_field(&self, obj: JsRaw, key: &str, value: JsRaw) -> Result<(), PropError> {
        let value = self.taken(value);
        if let Node::Object(fields) = Rc::make_mut(&mut self.values.borrow_mut()[obj.0[0] as usize])
        {
            fields.push((key.to_owned(), value));
        }
        Ok(())
    }

    fn json(&self, _: &JsonValue) -> Result<JsRaw, PropError> {
        unreachable!("a library makes JSON value by value")
    }

    fn wrap(&self, _: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        unreachable!("no instance crosses")
    }

    fn arg(&self, i: usize) -> JsRaw {
        if i < self.args {
            return JsRaw([i as u64, 0]);
        }
        self.undefined()
    }

    fn this(&self) -> JsRaw {
        self.undefined()
    }

    fn construct(&self, _: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        unreachable!("no instance crosses")
    }
}

/// A row.
#[derive(Clone, Debug, PartialEq, JsObject)]
struct Row {
    /// Its name.
    name: String,
    /// How many.
    count: Option<u32>,
}

/// What a conversion of the nshm's own reads of a value.
struct Look(Vec<String>);

impl crate::element::JsValue for Look {
    fn from_js(value: crate::element::JsIn<'_>) -> Result<Self, PropError> {
        let mut found = vec![
            format!("{:?} {:?}", value.kind(), value.class()),
            format!("{:?} {:?}", value.as_bytes(), value.as_buffer()),
            format!("{} {}", value.same_value(value), value.describe()),
        ];
        let called = value.invoke("call", &[value])?;
        let args = called.get().field("call")?;
        for arg in args.get().iterate()?.unwrap_or_default() {
            found.push(format!("{}", arg.get().same_value(value)));
        }
        if let Err(e) = value.field("thrower") {
            found.push(e.0);
        }
        Ok(Look(found))
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        self.0.to_js(host)
    }

    fn ts_type(_: &mut crate::element::TsTypes) -> String {
        "unknown".to_owned()
    }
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

    /// What it is, by every question a value answers.
    pub(crate) fn looks(given: Look) -> Look {
        given
    }

    /// The same value.
    pub(crate) async fn given_later(value: JsonValue) -> JsonValue {
        value
    }

    /// Nested deeper than anything that is encoded.
    pub(crate) fn nested() -> JsonValue {
        (0..2 * MAX_DEPTH).fold(JsonValue::Null, |inner, _| JsonValue::Array(vec![inner]))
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

fn called_in(set: &Registry, name: &str, args: Vec<Node>) -> Result<Node, Thrown> {
    let host = NodeHost::with_args(args);
    let called = (|| {
        let f = function(set, name);
        let raw = if f.is_async() {
            let start = f.task(&host)?;
            let runtime = tokio::runtime::Builder::new_current_thread().build();
            let value = runtime.unwrap().block_on(start())?;
            value.to_js_value(&host)?.into_raw()
        } else {
            f.value(&host)?
        };
        Ok(Node::clone(&host.taken(raw)))
    })();
    assert_eq!(host.owned.get(), 0, "`{name}` frees what it reads");
    called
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
        let host = NodeHost::default();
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
        Node::clone(&host.taken(raw))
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
        let host = NodeHost::with_args(args);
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
    let asked = |question| of_this_app(question).unwrap();
    loaded();
    clock.advance_to(clock.now() + Duration::from_millis(250));
    assert_eq!(asked(Question::ClockElapsed).told.value.0[0], 250_000_000);
    assert_eq!(asked(Question::ClockUnix).told.number, 5250.0);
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
    let mut told = Told::EMPTY;
    let how = ask(1000, &raw mut told);
    let app = &THIS_APP;
    let reply = Reply { app, how, told };
    assert_eq!(reply.how, ERROR);
    assert!(reply.text().contains("does not know"));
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

/// A conversion written by hand asks as it does from source.
#[test]
fn a_value_answers_every_question() {
    for given in [
        fields(vec![("a", Node::Null)]),
        fields(vec![]),
        Node::Bytes(vec![1, 2]),
        Node::Date(1.0),
        Node::Bool(true),
        string("a"),
    ] {
        assert_eq!(called("looks", vec![given.clone()]), Ok(looked(given)));
    }
}

/// A result is made in the app's engine, as deep and as late as from source.
#[test]
fn a_result_is_the_apps_value() {
    let mut nested = called("nested", vec![]).unwrap();
    for _ in 0..2 * MAX_DEPTH {
        let Node::Array(items) = nested else {
            panic!("not as deep")
        };
        nested = Node::clone(&items[0]);
    }
    assert_eq!(nested, Node::Null);
    let value = fields(vec![("a", Node::Array(vec![Rc::new(Node::Bool(true))]))]);
    assert_eq!(called("givenLater", vec![value.clone()]), Ok(value));
    // One nobody takes goes with its task.
    let host = NodeHost::with_args(vec![string("a")]);
    let Ok(start) = function(&loaded(), "givenLater").task(&host) else {
        panic!("no task")
    };
    let mut cx = Context::from_waker(Waker::noop());
    let mut task = start();
    assert!(matches!(task.as_mut().poll(&mut cx), Poll::Ready(Ok(_))));
    // The library is not asked again about a task it gave away.
    let again = catch_unwind(AssertUnwindSafe(|| {
        drop(task.as_mut().poll(&mut cx));
    }));
    assert!(again.is_err());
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
    let host = NodeHost::default();
    let Ok(start) = function(&loaded(), "never").task(&host) else {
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
        &[9],
        // A string longer than what follows.
        &[4, 255, 255, 255, 255, b'a'],
        // Text that is no UTF-8.
        &[4, 1, 0, 0, 0, 0xff],
        // An array of more items than there are bytes.
        &[5, 255, 255, 255, 255],
        // More after the value.
        &[0, 0],
    ] {
        assert!(decode(bytes).is_err(), "{bytes:?}");
    }
    let deep: Vec<u8> = [5, 1, 0, 0, 0].repeat(MAX_DEPTH + 2);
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

/// What a conversion written by hand finds in `given`, from source.
fn looked(given: Node) -> Node {
    use crate::element::{JsIn, JsValue};
    let host = NodeHost::with_args(vec![given]);
    let own = Look::from_js(JsIn::new(&host, host.arg(0))).unwrap();
    Node::Array(own.0.iter().map(|text| Rc::new(string(text))).collect())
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
        let words = vec![
            string("a"),
            Node::Number(1.5),
            Node::Bool(true),
            string("d"),
            string("e"),
        ];
        assert_eq!(
            called_in(&set, "join", words),
            Ok(string("a 1.5 true d e None"))
        );
        assert_eq!(called("day", Node::Date(1.0)), Ok(Node::Date(86_400_001.0)));
        let json = fields(vec![("a", list(Node::Bool(true))), ("b", Node::Null)]);
        assert_eq!(called("echo", json.clone()), Ok(json.clone()));
        for given in [json, Node::Bytes(vec![1]), Node::Date(1.0), string("a")] {
            assert_eq!(called("look", given.clone()), Ok(looked(given)));
        }
        let named = |a, b| fields(vec![("a", Node::Number(a)), ("b", Node::Number(b))]);
        assert_eq!(called("fields", named(1.0, 2.5)), Ok(named(2.0, 5.0)));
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
        for name in ["refuse", "refuseLater"] {
            let Err(Thrown::Fields(error)) = called(name, string("/a")) else {
                panic!("{name} did not fail with fields")
            };
            assert_eq!(error.class, ErrorClass::Range);
            assert_eq!(error.message, "too far");
            assert_eq!(
                error.fields,
                [("code", json!("EFAR")), ("path", json!("/a"))]
            );
        }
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

    /// An image, whose URL may be one of the app's own.
    pub(crate) fn image(src: crate::element::ImageSrc) {
        drop(src);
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
            "`Needs.image`: `ImageAsset` is no plain data",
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
