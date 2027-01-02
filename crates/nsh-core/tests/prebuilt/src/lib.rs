//! The nshm of the prebuilt libraries kept in this directory, one for each
//! release that changed how they are called: every later nsh runs them.
use std::{
    collections::BTreeMap,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
    time::{Duration, SystemTime},
};

use nsh_core::{
    JsonValue,
    element::{
        JsHost, JsIn, JsOwned, JsValue, PropError, TsTypes, access, background, blocking, log_file,
    },
    prelude::*,
};

/// An entry.
#[derive(Clone, JsObject)]
pub struct Entry {
    /// Its name.
    name: String,
    /// Its size, if known.
    size: Option<f64>,
}

/// One function of each kind.
#[module]
pub struct Abi;

#[module]
impl Abi {
    /// The most.
    pub const MOST: f64 = 3.0;

    /// Twice the sizes.
    pub fn double(entries: Vec<Entry>) -> Vec<Entry> {
        let double = |e: Entry| Entry {
            size: e.size.map(|n| n * 2.0),
            ..e
        };
        entries.into_iter().map(double).collect()
    }
    /// The words, one after the other: more than cross with the call.
    pub fn join(a: String, b: f64, c: bool, d: String, e: String, f: Option<f64>) -> String {
        format!("{a} {b} {c} {d} {e} {f:?}")
    }
    /// Each byte plus one.
    pub fn next(bytes: Vec<u8>) -> Vec<u8> {
        bytes.iter().map(|b| b.wrapping_add(1)).collect()
    }
    /// A day later.
    pub fn day(date: SystemTime) -> SystemTime {
        date + Duration::from_secs(86_400)
    }
    /// The same value.
    pub fn echo(value: JsonValue) -> JsonValue {
        value
    }
    /// The same fields, each twice its number.
    pub fn fields(all: BTreeMap<String, f64>) -> BTreeMap<String, f64> {
        all.into_iter().map(|(name, n)| (name, n * 2.0)).collect()
    }
    /// What it is, by every question a value answers.
    pub fn look(given: Look) -> Look {
        given
    }
    /// Fails.
    pub fn refuse(path: String) -> Result<(), JsError> {
        Err(JsError::Range("too far".to_owned())
            .with_code("EFAR")
            .with("path", path))
    }
    /// Fails later.
    pub async fn refuse_later(path: String) -> Result<(), JsError> {
        Self::refuse(path)
    }
    /// Panics.
    pub fn boom() {
        panic!("boom")
    }
    /// Asks the app what it may do: refused.
    pub fn allowed() -> bool {
        !access().is_some_and(|access| !access.allows_speech())
    }
    /// Where the app keeps its files: read in the call, then on another
    /// thread.
    pub async fn directories() -> Vec<Option<String>> {
        let read = || [nsh_core::data_dir(), nsh_core::cache_dir(), log_file()];
        let mut found = read().to_vec();
        found.extend(blocking(read).await.unwrap());
        let text = |dir: std::path::PathBuf| dir.display().to_string();
        found.into_iter().map(|dir| dir.map(text)).collect()
    }
    /// Logs a line.
    pub fn log(line: String) {
        log::warn!("{line}");
    }
    /// The time, in milliseconds since the Unix epoch.
    pub fn time() -> f64 {
        nsh_core::time::unix_ms()
    }
    /// Waits for work on the runtime's threads.
    pub async fn works() -> u32 {
        background(async { 42 }).await.unwrap()
    }
    /// Waits for another thread.
    pub async fn later(text: String) -> Result<String, String> {
        if text.is_empty() {
            return Err("nothing to say".to_owned());
        }
        Thread::start(text).await;
        Ok("later".to_owned())
    }
}

/// What a conversion of the nshm's own reads of a value.
pub struct Look(Vec<String>);

impl JsValue for Look {
    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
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

    fn ts_type(_: &mut TsTypes) -> String {
        "unknown".to_owned()
    }
}

struct Thread(Arc<Mutex<(bool, Option<Waker>)>>);

impl Thread {
    fn start(text: String) -> Self {
        let state = Arc::new(Mutex::new((text.is_empty(), None::<Waker>)));
        let there = state.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            let mut state = there.lock().unwrap();
            state.0 = true;
            if let Some(waker) = state.1.take() {
                waker.wake();
            }
        });
        Thread(state)
    }
}

impl Future for Thread {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut state = self.0.lock().unwrap();
        if state.0 {
            return Poll::Ready(());
        }
        state.1 = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[native_module("acme-abi")]
fn native(registry: &mut Registry) {
    registry.module::<Abi>();
}
