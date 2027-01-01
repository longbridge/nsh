//! The nshm of the prebuilt libraries kept in this directory, one for each
//! release that changed how they are called: every later nsh runs them.
use std::{
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

use nsh_core::{
    element::{access, background, blocking, log_file},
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
    /// Each byte plus one.
    pub fn next(bytes: Vec<u8>) -> Vec<u8> {
        bytes.iter().map(|b| b.wrapping_add(1)).collect()
    }
    /// Fails.
    pub fn refuse(path: String) -> Result<(), JsError> {
        Err(JsError::Range("too far".to_owned())
            .with_code("EFAR")
            .with("path", path))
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

struct Thread(Arc<Mutex<(bool, Option<Waker>)>>);

impl Thread {
    fn start(text: String) -> Self {
        let state = Arc::new(Mutex::new((text.is_empty(), None::<Waker>)));
        let there = state.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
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
