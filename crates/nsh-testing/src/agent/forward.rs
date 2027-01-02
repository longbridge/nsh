//! The network of a test session's app on a real host: every request goes
//! to the test (`nsh test`'s side, over the dev server), which answers it
//! from its routes, fails it, or lets it through ([`FetchReply::Pass`]):
//! then the host's own network makes it, as it would without a test.

use std::{
    collections::{HashMap, VecDeque, hash_map::Entry},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use nsh_dev::protocol::{FetchReply, WireRequest};
use nsh_engine::{FetchEvent, FetchEvents, FetchTask, HttpBody, HttpHead, HttpRequest, Network};

/// What a host sends the test about its app: its requests, and the
/// batches of a traced app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    /// Request `.0`: answer it (`ClientMessage::Fetch`).
    Fetch(u64, WireRequest),
    /// The app no longer wants the answer to request `.0`.
    Cancel(u64),
    /// The items of a batch the traced app applied, a line each
    /// (`ClientMessage::Trace`).
    Trace(Vec<String>),
}

impl Outgoing {
    /// The message that sends it to the test.
    pub fn into_message(self) -> nsh_dev::protocol::ClientMessage {
        use nsh_dev::protocol::ClientMessage;
        match self {
            Outgoing::Fetch(id, request) => ClientMessage::Fetch { id, request },
            Outgoing::Cancel(id) => ClientMessage::FetchCancel { id },
            Outgoing::Trace(items) => ClientMessage::Trace { items },
        }
    }
}

/// Sends [`Outgoing`] messages to the test (the dev client's, the web
/// page's socket).
pub type Send = Arc<dyn Fn(Outgoing) + std::marker::Send + Sync>;

/// The requests waiting for the test's answer, and what sends them.
pub(crate) struct Forwarder {
    send: Send,
    pending: Mutex<HashMap<u64, Pending>>,
    next: AtomicU64,
}

/// A request the test has not finished answering, or one it let through to
/// the host's network.
enum Pending {
    /// Waiting for the test's answer.
    Test {
        /// Where its events go (`None` while a `Head` or `Data` callback runs
        /// unlocked).
        events: Option<FetchEvents>,
        /// Replies that arrived while `events` was checked out unlocked
        /// (boxed to keep `Pending::Test` compact on the uncontended path).
        #[allow(clippy::box_collection)]
        queued: Option<Box<VecDeque<FetchReply>>>,
        /// The request, for the host's network to make if the test lets it
        /// through.
        request: HttpRequest,
        /// Whether it goes with the cookies the host's network keeps.
        cookies: bool,
        /// The host's network ([`ForwardNetwork::platform`]).
        platform: Option<Arc<dyn Network>>,
        /// Desired pause state to apply if the test lets the request through.
        paused: bool,
    },
    /// Handed to the host's network ([`FetchReply::Pass`]).
    Passed {
        /// The host's network's task (`None` while `network.fetch` or
        /// `task.pause` runs unlocked).
        task: Option<Box<dyn FetchTask>>,
        /// Latest pause state requested by the app.
        paused: bool,
    },
}

/// Next unlocked action for a `Pending::Test` request whose callback is
/// currently checked out.
enum TestStep {
    Deliver(FetchEvent),
    Terminal {
        event: FetchEvent,
        _removed: Pending,
    },
    Pass {
        network: Arc<dyn Network>,
        request: HttpRequest,
        cookies: bool,
    },
    Done,
}

/// Cleans up a checked-out `Pending::Test` entry if its unlocked callback
/// panics.
struct TestCallbackGuard<'a> {
    forwarder: &'a Forwarder,
    id: u64,
    armed: bool,
}

impl Drop for TestCallbackGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let removed = {
            let mut pending = self.forwarder.lock();
            if let Entry::Occupied(entry) = pending.entry(self.id)
                && matches!(entry.get(), Pending::Test { events: None, .. })
            {
                Some(entry.remove())
            } else {
                None
            }
        };
        if removed.is_some() {
            (self.forwarder.send)(Outgoing::Cancel(self.id));
        }
    }
}

/// Removes an unattached `Pending::Passed` entry if `network.fetch` panics.
struct PassGuard<'a> {
    forwarder: &'a Forwarder,
    id: u64,
    armed: bool,
}

impl Drop for PassGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut pending = self.forwarder.lock();
        if let Entry::Occupied(entry) = pending.entry(self.id)
            && matches!(entry.get(), Pending::Passed { task: None, .. })
        {
            entry.remove();
        }
    }
}

/// Re-attaches or cancels a checked-out platform `FetchTask` if `task.pause`
/// panics.
struct TaskGuard<'a> {
    forwarder: &'a Forwarder,
    id: u64,
    task: Option<Box<dyn FetchTask>>,
}

impl Drop for TaskGuard<'_> {
    fn drop(&mut self) {
        let Some(task) = self.task.take() else {
            return;
        };
        let cancel_task = {
            let mut pending = self.forwarder.lock();
            if let Some(Pending::Passed { task: slot, .. }) = pending.get_mut(&self.id) {
                *slot = Some(task);
                None
            } else {
                Some(task)
            }
        };
        if let Some(task) = cancel_task {
            task.cancel();
        }
    }
}

impl Forwarder {
    pub(crate) fn new(send: Send) -> Arc<Self> {
        Arc::new(Forwarder {
            send,
            pending: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Pending>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Forwards `request` (`cookies`: with those the host's network keeps):
    /// the test's answer goes to `events`.
    fn forward(
        &self,
        request: HttpRequest,
        cookies: bool,
        events: FetchEvents,
        platform: Option<Arc<dyn Network>>,
    ) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let wire = WireRequest {
            method: request.method.clone(),
            url: request.url.clone(),
            headers: request.headers.clone(),
            body: request.body.as_bytes().unwrap_or_default().to_vec(),
            follow_redirects: request.follow_redirects,
            cache: match request.cache {
                nsh_engine::HttpCache::Default => String::new(),
                cache => cache.as_str().to_owned(),
            },
        };
        self.lock().insert(
            id,
            Pending::Test {
                events: Some(events),
                queued: None,
                request,
                cookies,
                platform,
                paused: false,
            },
        );
        (self.send)(Outgoing::Fetch(id, wire));
        id
    }

    /// Classifies `reply` for an occupied `Pending::Test` entry whose `events`
    /// callback has already been checked out.
    fn classify_test_reply(
        mut occupied: std::collections::hash_map::OccupiedEntry<'_, u64, Pending>,
        reply: FetchReply,
    ) -> TestStep {
        match reply {
            FetchReply::Head {
                status,
                headers,
                url,
            } => TestStep::Deliver(FetchEvent::Head(HttpHead {
                status,
                status_text: String::new(),
                url,
                redirected: false,
                headers,
            })),
            FetchReply::Data { bytes } => TestStep::Deliver(FetchEvent::Data(bytes)),
            FetchReply::End => TestStep::Terminal {
                event: FetchEvent::End,
                _removed: occupied.remove(),
            },
            FetchReply::Failed { message } => TestStep::Terminal {
                event: FetchEvent::Failed(message),
                _removed: occupied.remove(),
            },
            FetchReply::Pass => {
                let paused = match occupied.get() {
                    Pending::Test {
                        platform: Some(_),
                        paused,
                        ..
                    } => *paused,
                    _ => {
                        return TestStep::Terminal {
                            event: FetchEvent::Failed("the host has no network".into()),
                            _removed: occupied.remove(),
                        };
                    }
                };
                let old =
                    std::mem::replace(occupied.get_mut(), Pending::Passed { task: None, paused });
                match old {
                    Pending::Test {
                        request,
                        cookies,
                        platform: Some(network),
                        ..
                    } => TestStep::Pass {
                        network,
                        request,
                        cookies,
                    },
                    _ => unreachable!(),
                }
            }
        }
    }

    /// The test's `reply` to request `id`.
    pub(crate) fn reply(&self, id: u64, reply: FetchReply) {
        let (mut events, mut step) = {
            let mut pending = self.lock();
            match pending.entry(id) {
                Entry::Occupied(mut occupied) => match occupied.get_mut() {
                    Pending::Test { events, queued, .. } => match events.take() {
                        Some(events) => (events, Self::classify_test_reply(occupied, reply)),
                        None => {
                            queued
                                .get_or_insert_with(|| Box::new(VecDeque::new()))
                                .push_back(reply);
                            return;
                        }
                    },
                    Pending::Passed { .. } => return,
                },
                Entry::Vacant(_) => return,
            }
        };

        loop {
            match step {
                TestStep::Deliver(event) => {
                    let mut guard = TestCallbackGuard {
                        forwarder: self,
                        id,
                        armed: true,
                    };
                    events(event);
                    guard.armed = false;

                    step = {
                        let mut pending = self.lock();
                        match pending.entry(id) {
                            Entry::Occupied(mut occupied) => match occupied.get_mut() {
                                Pending::Test {
                                    events: slot,
                                    queued,
                                    ..
                                } => {
                                    if let Some(next) =
                                        queued.as_deref_mut().and_then(VecDeque::pop_front)
                                    {
                                        Self::classify_test_reply(occupied, next)
                                    } else {
                                        *slot = Some(events);
                                        return;
                                    }
                                }
                                Pending::Passed { .. } => TestStep::Done,
                            },
                            Entry::Vacant(_) => TestStep::Done,
                        }
                    };
                }
                TestStep::Terminal { event, _removed } => {
                    events(event);
                    return;
                }
                TestStep::Pass {
                    network,
                    request,
                    cookies,
                } => {
                    let mut guard = PassGuard {
                        forwarder: self,
                        id,
                        armed: true,
                    };
                    let task = if cookies {
                        network.fetch(request, events)
                    } else {
                        network.fetch_without_cookies(request, events)
                    };
                    guard.armed = false;
                    self.sync_task(id, task, None);
                    return;
                }
                TestStep::Done => {
                    drop(events);
                    return;
                }
            }
        }
    }

    /// Stops request `id` unless its answer already ended: the host's
    /// network stops it, or the test does.
    fn cancel(&self, id: u64) {
        let entry = self.lock().remove(&id);
        match entry {
            Some(Pending::Test { .. }) => (self.send)(Outgoing::Cancel(id)),
            Some(Pending::Passed {
                task: Some(task), ..
            }) => task.cancel(),
            Some(Pending::Passed { task: None, .. }) | None => {}
        }
    }

    /// Records `paused` for request `id` and forwards it to the host's
    /// network task outside `self.pending` when one is attached.
    fn pause(&self, id: u64, paused: bool) {
        let taken = {
            let mut pending = self.lock();
            match pending.get_mut(&id) {
                Some(Pending::Test { paused: slot, .. }) => {
                    *slot = paused;
                    None
                }
                Some(Pending::Passed { task, paused: slot }) => {
                    *slot = paused;
                    task.take()
                }
                None => None,
            }
        };
        if let Some(task) = taken {
            self.sync_task(id, task, Some(paused));
        }
    }

    /// Re-attaches `task` to `id` once its pause state matches `paused`, or
    /// cancels `task` if `id` was removed while unlocked.
    fn sync_task(&self, id: u64, task: Box<dyn FetchTask>, mut initial: Option<bool>) {
        let mut guard = TaskGuard {
            forwarder: self,
            id,
            task: Some(task),
        };
        let mut applied = false;
        loop {
            let next = if let Some(want) = initial.take() {
                Some(want)
            } else {
                let mut pending = self.lock();
                match pending.get_mut(&id) {
                    Some(Pending::Passed { task: slot, paused }) => {
                        if *paused != applied {
                            Some(*paused)
                        } else {
                            *slot = guard.task.take();
                            return;
                        }
                    }
                    _ => None,
                }
            };
            match next {
                Some(want) => {
                    guard.task.as_mut().unwrap().pause(want);
                    applied = want;
                }
                None => {
                    if let Some(task) = guard.task.take() {
                        task.cancel();
                    }
                    return;
                }
            }
        }
    }
}

/// The network a test session's app runs on: its requests go to the test
/// ([`Forwarder`]); those it lets through, to `platform` (the host's).
pub(crate) struct ForwardNetwork {
    pub(crate) forwarder: Arc<Forwarder>,
    pub(crate) platform: Option<Arc<dyn Network>>,
}

impl Network for ForwardNetwork {
    fn fetch(&self, request: HttpRequest, events: FetchEvents) -> Box<dyn FetchTask> {
        self.start(request, true, events)
    }

    fn fetch_without_cookies(
        &self,
        request: HttpRequest,
        events: FetchEvents,
    ) -> Box<dyn FetchTask> {
        self.start(request, false, events)
    }
}

impl ForwardNetwork {
    fn start(
        &self,
        mut request: HttpRequest,
        cookies: bool,
        mut events: FetchEvents,
    ) -> Box<dyn FetchTask> {
        request.body = match std::mem::take(&mut request.body).in_memory() {
            Ok(body) => body,
            Err(e) => {
                events(FetchEvent::Failed(e.to_string()));
                return Box::new(ForwardTask {
                    forwarder: self.forwarder.clone(),
                    platform: self.platform.clone(),
                    state: State::Gone,
                });
            }
        };
        if request.body == HttpBody::Stream {
            // The body first, gathered, as the test answers whole requests.
            events(FetchEvent::BodyWanted);
            return Box::new(ForwardTask {
                forwarder: self.forwarder.clone(),
                platform: self.platform.clone(),
                state: State::Gathering {
                    request,
                    cookies,
                    events,
                    body: Vec::new(),
                },
            });
        }
        let id = self
            .forwarder
            .forward(request, cookies, events, self.platform.clone());
        Box::new(ForwardTask {
            forwarder: self.forwarder.clone(),
            platform: self.platform.clone(),
            state: State::Sent(id),
        })
    }
}

/// A forwarded request in flight.
struct ForwardTask {
    forwarder: Arc<Forwarder>,
    platform: Option<Arc<dyn Network>>,
    state: State,
}

enum State {
    /// JS still streams the body.
    Gathering {
        request: HttpRequest,
        cookies: bool,
        events: FetchEvents,
        body: Vec<u8>,
    },
    /// Sent as request `.0`.
    Sent(u64),
    /// Done with.
    Gone,
}

impl FetchTask for ForwardTask {
    fn send(&mut self, chunk: Vec<u8>) {
        if let State::Gathering { events, body, .. } = &mut self.state {
            body.extend_from_slice(&chunk);
            events(FetchEvent::BodyWanted);
        }
    }

    fn finish(&mut self) {
        if let State::Gathering {
            mut request,
            cookies,
            events,
            body,
        } = std::mem::replace(&mut self.state, State::Gone)
        {
            request.body = HttpBody::Bytes(body);
            let id = self
                .forwarder
                .forward(request, cookies, events, self.platform.clone());
            self.state = State::Sent(id);
        }
    }

    fn pause(&mut self, paused: bool) {
        if let State::Sent(id) = self.state {
            self.forwarder.pause(id, paused);
        }
    }

    /// It stops as it drops.
    fn cancel(self: Box<Self>) {}
}

impl Drop for ForwardTask {
    /// Cancelled, or dropped with its app (a test that ends): the answer
    /// stops where it is made, so a response held open closes.
    fn drop(&mut self) {
        if let State::Sent(id) = self.state {
            self.forwarder.cancel(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        sync::Barrier,
    };

    use super::*;

    type OnFetch = Arc<dyn Fn(&mut FetchEvents) + std::marker::Send + Sync>;
    type OnPause = Arc<dyn Fn(bool) + std::marker::Send + Sync>;

    struct MockNetwork {
        fetch_calls: Arc<AtomicU64>,
        without_cookies_calls: Arc<AtomicU64>,
        pauses: Arc<Mutex<Vec<bool>>>,
        cancelled: Arc<AtomicU64>,
        on_fetch: Option<OnFetch>,
        on_pause: Option<OnPause>,
    }

    impl MockNetwork {
        fn new(pauses: Arc<Mutex<Vec<bool>>>, cancelled: Arc<AtomicU64>) -> Self {
            Self {
                fetch_calls: Arc::new(AtomicU64::new(0)),
                without_cookies_calls: Arc::new(AtomicU64::new(0)),
                pauses,
                cancelled,
                on_fetch: None,
                on_pause: None,
            }
        }

        fn start_mock(&self, mut events: FetchEvents) -> Box<dyn FetchTask> {
            if let Some(on_fetch) = &self.on_fetch {
                on_fetch(&mut events);
            }
            Box::new(MockTask {
                pauses: self.pauses.clone(),
                cancelled: self.cancelled.clone(),
                on_pause: self.on_pause.clone(),
                _events: events,
            })
        }
    }

    impl Network for MockNetwork {
        fn fetch(&self, _request: HttpRequest, events: FetchEvents) -> Box<dyn FetchTask> {
            self.fetch_calls.fetch_add(1, Ordering::SeqCst);
            self.start_mock(events)
        }

        fn fetch_without_cookies(
            &self,
            _request: HttpRequest,
            events: FetchEvents,
        ) -> Box<dyn FetchTask> {
            self.without_cookies_calls.fetch_add(1, Ordering::SeqCst);
            self.start_mock(events)
        }
    }

    struct MockTask {
        pauses: Arc<Mutex<Vec<bool>>>,
        cancelled: Arc<AtomicU64>,
        on_pause: Option<OnPause>,
        _events: FetchEvents,
    }

    impl FetchTask for MockTask {
        fn send(&mut self, _chunk: Vec<u8>) {}

        fn finish(&mut self) {}

        fn pause(&mut self, paused: bool) {
            self.pauses.lock().unwrap().push(paused);
            if let Some(on_pause) = &self.on_pause {
                on_pause(paused);
            }
        }

        fn cancel(self: Box<Self>) {
            self.cancelled.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn cancel_ids(sent: &Mutex<Vec<Outgoing>>) -> Vec<u64> {
        sent.lock()
            .unwrap()
            .iter()
            .filter_map(|m| match m {
                Outgoing::Cancel(id) => Some(*id),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn requests_go_to_the_test_and_answers_come_back() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let forwarder = Forwarder::new(Arc::new(move |m| log.lock().unwrap().push(m)));
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: None,
        };
        let got = Arc::new(Mutex::new(Vec::new()));
        let events = got.clone();
        let _task = network.fetch(
            HttpRequest::get("https://api.test/a"),
            Box::new(move |e| events.lock().unwrap().push(e)),
        );
        let id = match &sent.lock().unwrap()[0] {
            Outgoing::Fetch(id, request) => {
                assert_eq!(request.url, "https://api.test/a");
                *id
            }
            other => panic!("{other:?}"),
        };
        forwarder.reply(
            id,
            FetchReply::Head {
                status: 200,
                headers: Vec::new(),
                url: "https://api.test/a".into(),
            },
        );
        forwarder.reply(
            id,
            FetchReply::Data {
                bytes: b"hi".to_vec(),
            },
        );
        forwarder.reply(id, FetchReply::End);
        let got = got.lock().unwrap();
        assert!(matches!(got[0], FetchEvent::Head(ref h) if h.status == 200));
        assert_eq!(got[1], FetchEvent::Data(b"hi".to_vec()));
        assert_eq!(got[2], FetchEvent::End);
    }

    #[test]
    fn a_request_let_through_fails_without_a_network() {
        let forwarder = Forwarder::new(Arc::new(|_| {}));
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: None,
        };
        let got = Arc::new(Mutex::new(Vec::new()));
        let events = got.clone();
        let _task = network.fetch(
            HttpRequest::get("https://api.test/a"),
            Box::new(move |e| events.lock().unwrap().push(e)),
        );
        forwarder.reply(1, FetchReply::Pass);
        assert!(matches!(got.lock().unwrap()[0], FetchEvent::Failed(_)));
    }

    #[test]
    fn a_request_dropped_with_its_app_is_cancelled_unless_it_ended() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let forwarder = Forwarder::new(Arc::new(move |m| log.lock().unwrap().push(m)));
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: None,
        };
        let open = network.fetch(HttpRequest::get("https://api.test/a"), Box::new(|_| {}));
        let ended = network.fetch(HttpRequest::get("https://api.test/b"), Box::new(|_| {}));
        forwarder.reply(2, FetchReply::End);
        drop(open);
        drop(ended);
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert_eq!(sent[2], Outgoing::Cancel(1));
    }

    #[test]
    fn dropping_task_from_reply_callbacks_does_not_deadlock() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let forwarder = Forwarder::new(Arc::new(move |m| log.lock().unwrap().push(m)));
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: None,
        };

        let start_self_dropping = |url: &str| {
            let slot: Arc<Mutex<Option<Box<dyn FetchTask>>>> = Arc::new(Mutex::new(None));
            let drop_slot = slot.clone();
            let got = Arc::new(Mutex::new(Vec::new()));
            let events = got.clone();
            let task = network.fetch(
                HttpRequest::get(url),
                Box::new(move |event| {
                    events.lock().unwrap().push(event);
                    let task = drop_slot.lock().unwrap().take();
                    drop(task);
                }),
            );
            *slot.lock().unwrap() = Some(task);
            got
        };

        // 1. Head callback drops the task: emits Cancel(1) and does not resurrect on later replies.
        let head_got = start_self_dropping("https://api.test/head");
        forwarder.reply(
            1,
            FetchReply::Head {
                status: 200,
                headers: Vec::new(),
                url: "https://api.test/head".into(),
            },
        );
        forwarder.reply(
            1,
            FetchReply::Data {
                bytes: b"late".to_vec(),
            },
        );
        forwarder.reply(1, FetchReply::End);
        assert_eq!(head_got.lock().unwrap().len(), 1);

        // 2. Data callback drops the task: emits Cancel(2) and ignores subsequent End.
        let data_got = start_self_dropping("https://api.test/data");
        forwarder.reply(
            2,
            FetchReply::Data {
                bytes: b"chunk".to_vec(),
            },
        );
        forwarder.reply(2, FetchReply::End);
        assert_eq!(data_got.lock().unwrap().len(), 1);

        // 3. End callback drops the task: already removed, so no Cancel(3).
        let end_got = start_self_dropping("https://api.test/end");
        forwarder.reply(3, FetchReply::End);
        assert_eq!(end_got.lock().unwrap().as_slice(), &[FetchEvent::End]);

        // 4. Failed callback drops the task: already removed, so no Cancel(4).
        let failed_got = start_self_dropping("https://api.test/failed");
        forwarder.reply(
            4,
            FetchReply::Failed {
                message: "boom".into(),
            },
        );
        assert_eq!(
            failed_got.lock().unwrap().as_slice(),
            &[FetchEvent::Failed("boom".into())]
        );

        // 5. Pass without platform network drops the task: already removed, so no Cancel(5).
        let pass_got = start_self_dropping("https://api.test/pass-none");
        forwarder.reply(5, FetchReply::Pass);
        assert!(matches!(
            pass_got.lock().unwrap().as_slice(),
            [FetchEvent::Failed(_)]
        ));

        assert_eq!(cancel_ids(&sent), vec![1, 2]);
        assert!(forwarder.lock().is_empty());
    }

    #[test]
    fn cancel_during_pass_cancels_platform_task_without_deadlock() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let forwarder = Forwarder::new(Arc::new(move |m| log.lock().unwrap().push(m)));

        let pauses = Arc::new(Mutex::new(Vec::new()));
        let cancelled = Arc::new(AtomicU64::new(0));
        let mut mock = MockNetwork::new(pauses, cancelled.clone());
        mock.on_fetch = Some(Arc::new(|events| {
            events(FetchEvent::Head(HttpHead {
                status: 200,
                status_text: String::new(),
                url: "https://api.test/pass".into(),
                redirected: false,
                headers: Vec::new(),
            }));
        }));
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(Arc::new(mock)),
        };

        let slot: Arc<Mutex<Option<Box<dyn FetchTask>>>> = Arc::new(Mutex::new(None));
        let drop_slot = slot.clone();
        let task = network.fetch(
            HttpRequest::get("https://api.test/pass"),
            Box::new(move |_event| {
                let task = drop_slot.lock().unwrap().take();
                drop(task);
            }),
        );
        *slot.lock().unwrap() = Some(task);

        forwarder.reply(1, FetchReply::Pass);

        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
        assert!(
            cancel_ids(&sent).is_empty(),
            "passed request must not send Cancel"
        );
        assert!(forwarder.lock().is_empty());
    }

    #[test]
    fn pause_before_pass_and_from_callback_reaches_platform_task() {
        let forwarder = Forwarder::new(Arc::new(|_| {}));

        // 1. Pause recorded before Pass is replayed to the platform task, and a
        //    re-entrant pause(false) from inside platform pause(true) converges
        //    without deadlocking.
        let pauses = Arc::new(Mutex::new(Vec::new()));
        let cancelled = Arc::new(AtomicU64::new(0));
        let task_slot: Arc<Mutex<Option<Box<dyn FetchTask>>>> = Arc::new(Mutex::new(None));
        let reentrant_slot = task_slot.clone();
        let mut mock = MockNetwork::new(pauses.clone(), cancelled.clone());
        mock.on_pause = Some(Arc::new(move |paused| {
            if paused && let Some(task) = reentrant_slot.lock().unwrap().as_mut() {
                task.pause(false);
            }
        }));
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(Arc::new(mock)),
        };

        let mut task = network.fetch(HttpRequest::get("https://api.test/pause"), Box::new(|_| {}));
        task.pause(true);
        *task_slot.lock().unwrap() = Some(task);

        forwarder.reply(1, FetchReply::Pass);
        assert_eq!(*pauses.lock().unwrap(), vec![true, false]);

        let task = task_slot.lock().unwrap().take();
        drop(task);
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);

        // 2. Calling pause(true) from a Head callback does not deadlock and
        //    still reaches the platform task when Pass follows.
        let pauses2 = Arc::new(Mutex::new(Vec::new()));
        let cancelled2 = Arc::new(AtomicU64::new(0));
        let network2 = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(Arc::new(MockNetwork::new(
                pauses2.clone(),
                cancelled2.clone(),
            ))),
        };

        let task_slot2: Arc<Mutex<Option<Box<dyn FetchTask>>>> = Arc::new(Mutex::new(None));
        let cb_slot2 = task_slot2.clone();
        let task2 = network2.fetch(
            HttpRequest::get("https://api.test/head-pause"),
            Box::new(move |_event| {
                if let Some(task) = cb_slot2.lock().unwrap().as_mut() {
                    task.pause(true);
                }
            }),
        );
        *task_slot2.lock().unwrap() = Some(task2);

        forwarder.reply(
            2,
            FetchReply::Head {
                status: 200,
                headers: Vec::new(),
                url: "https://api.test/head-pause".into(),
            },
        );
        forwarder.reply(2, FetchReply::Pass);
        assert_eq!(*pauses2.lock().unwrap(), vec![true]);

        let task2 = task_slot2.lock().unwrap().take();
        drop(task2);
        assert_eq!(cancelled2.load(Ordering::SeqCst), 1);
        assert!(forwarder.lock().is_empty());
    }

    #[test]
    fn pause_after_pass_forwards_and_handles_reentrant_pause_and_cancel() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let forwarder = Forwarder::new(Arc::new(move |m| log.lock().unwrap().push(m)));

        // 1. After Pass attaches the platform task, pause(true) forwards unlocked
        //    and converges when on_pause re-entrantly requests pause(false).
        let pauses = Arc::new(Mutex::new(Vec::new()));
        let cancelled = Arc::new(AtomicU64::new(0));
        let reentrant_fwd = forwarder.clone();
        let mut mock = MockNetwork::new(pauses.clone(), cancelled.clone());
        mock.on_pause = Some(Arc::new(move |paused| {
            if paused {
                reentrant_fwd.pause(1, false);
            }
        }));
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(Arc::new(mock)),
        };

        let mut task = network.fetch(
            HttpRequest::get("https://api.test/post-pass-pause"),
            Box::new(|_| {}),
        );
        forwarder.reply(1, FetchReply::Pass);

        task.pause(true);
        assert_eq!(*pauses.lock().unwrap(), vec![true, false]);
        assert_eq!(cancelled.load(Ordering::SeqCst), 0);

        drop(task);
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);

        // 2. Dropping ForwardTask from inside attached task.pause(true) cancels
        //    the platform task without deadlocking or sending Outgoing::Cancel.
        let pauses2 = Arc::new(Mutex::new(Vec::new()));
        let cancelled2 = Arc::new(AtomicU64::new(0));
        let cancel_slot: Arc<Mutex<Option<Box<dyn FetchTask>>>> = Arc::new(Mutex::new(None));
        let drop_slot = cancel_slot.clone();
        let mut mock2 = MockNetwork::new(pauses2.clone(), cancelled2.clone());
        mock2.on_pause = Some(Arc::new(move |_| {
            let task = drop_slot.lock().unwrap().take();
            drop(task);
        }));
        let network2 = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(Arc::new(mock2)),
        };

        let task2 = network2.fetch(
            HttpRequest::get("https://api.test/post-pass-cancel"),
            Box::new(|_| {}),
        );
        *cancel_slot.lock().unwrap() = Some(task2);
        forwarder.reply(2, FetchReply::Pass);

        // Invoke Forwarder::pause directly so on_pause owns and drops the real ForwardTask.
        forwarder.pause(2, true);
        assert_eq!(*pauses2.lock().unwrap(), vec![true]);
        assert_eq!(cancelled2.load(Ordering::SeqCst), 1);
        assert!(cancel_ids(&sent).is_empty());
        assert!(forwarder.lock().is_empty());
    }

    #[test]
    fn pass_with_fetch_without_cookies_uses_cookie_free_platform_fetch() {
        let forwarder = Forwarder::new(Arc::new(|_| {}));
        let pauses = Arc::new(Mutex::new(Vec::new()));
        let cancelled = Arc::new(AtomicU64::new(0));
        let mock = Arc::new(MockNetwork::new(pauses, cancelled.clone()));
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(mock.clone()),
        };

        let task = network.fetch_without_cookies(
            HttpRequest::get("https://api.test/no-cookies"),
            Box::new(|_| {}),
        );
        forwarder.reply(1, FetchReply::Pass);

        assert_eq!(mock.fetch_calls.load(Ordering::SeqCst), 0);
        assert_eq!(mock.without_cookies_calls.load(Ordering::SeqCst), 1);

        drop(task);
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
        assert!(forwarder.lock().is_empty());
    }

    #[test]
    fn end_and_failed_after_pass_leave_platform_task_intact() {
        let forwarder = Forwarder::new(Arc::new(|_| {}));
        let pauses = Arc::new(Mutex::new(Vec::new()));
        let cancelled = Arc::new(AtomicU64::new(0));
        let mock = Arc::new(MockNetwork::new(pauses.clone(), cancelled.clone()));
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(mock),
        };

        let mut task = network.fetch(
            HttpRequest::get("https://api.test/stray-terminal"),
            Box::new(|_| {}),
        );
        forwarder.reply(1, FetchReply::Pass);
        forwarder.reply(1, FetchReply::End);
        forwarder.reply(
            1,
            FetchReply::Failed {
                message: "late".into(),
            },
        );

        assert_eq!(cancelled.load(Ordering::SeqCst), 0);
        task.pause(true);
        assert_eq!(*pauses.lock().unwrap(), vec![true]);

        drop(task);
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
        assert!(forwarder.lock().is_empty());
    }

    #[test]
    fn panicking_callbacks_clean_up_entries_and_preserve_cancellation() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let forwarder = Forwarder::new(Arc::new(move |m| log.lock().unwrap().push(m)));

        // 1. Panic inside deliver callback removes the entry and sends Cancel(1).
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: None,
        };
        let task1 = network.fetch(
            HttpRequest::get("https://api.test/panic-deliver"),
            Box::new(|_| panic!("deliver boom")),
        );
        let res = catch_unwind(AssertUnwindSafe(|| {
            forwarder.reply(
                1,
                FetchReply::Head {
                    status: 200,
                    headers: Vec::new(),
                    url: "https://api.test/panic-deliver".into(),
                },
            );
        }));
        assert!(res.is_err());
        assert!(forwarder.lock().is_empty());
        assert_eq!(cancel_ids(&sent), vec![1]);
        forwarder.reply(1, FetchReply::Pass);
        drop(task1);
        assert_eq!(cancel_ids(&sent), vec![1]);

        // 2. Panic inside platform network.fetch during Pass removes the entry cleanly.
        let mut panic_fetch = MockNetwork::new(
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(AtomicU64::new(0)),
        );
        panic_fetch.on_fetch = Some(Arc::new(|_| panic!("fetch boom")));
        let network2 = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(Arc::new(panic_fetch)),
        };
        let task2 = network2.fetch(
            HttpRequest::get("https://api.test/panic-pass"),
            Box::new(|_| {}),
        );
        let res = catch_unwind(AssertUnwindSafe(|| {
            forwarder.reply(2, FetchReply::Pass);
        }));
        assert!(res.is_err());
        assert!(forwarder.lock().is_empty());
        drop(task2);
        assert_eq!(cancel_ids(&sent), vec![1]);

        // 3. Panic inside platform task.pause while live re-attaches the task so drop cancels it.
        let cancelled3 = Arc::new(AtomicU64::new(0));
        let mut panic_pause =
            MockNetwork::new(Arc::new(Mutex::new(Vec::new())), cancelled3.clone());
        panic_pause.on_pause = Some(Arc::new(|_| panic!("pause boom")));
        let network3 = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(Arc::new(panic_pause)),
        };
        let mut task3 = network3.fetch(
            HttpRequest::get("https://api.test/panic-pause-live"),
            Box::new(|_| {}),
        );
        forwarder.reply(3, FetchReply::Pass);
        let res = catch_unwind(AssertUnwindSafe(|| {
            task3.pause(true);
        }));
        assert!(res.is_err());
        assert_eq!(cancelled3.load(Ordering::SeqCst), 0);
        drop(task3);
        assert_eq!(cancelled3.load(Ordering::SeqCst), 1);
        assert!(forwarder.lock().is_empty());

        // 4. Panic inside platform task.pause after cancel immediately cancels the platform task.
        let cancelled4 = Arc::new(AtomicU64::new(0));
        let slot4: Arc<Mutex<Option<Box<dyn FetchTask>>>> = Arc::new(Mutex::new(None));
        let drop_slot4 = slot4.clone();
        let mut panic_pause_cancel =
            MockNetwork::new(Arc::new(Mutex::new(Vec::new())), cancelled4.clone());
        panic_pause_cancel.on_pause = Some(Arc::new(move |_| {
            let task = drop_slot4.lock().unwrap().take();
            drop(task);
            panic!("pause boom after cancel");
        }));
        let network4 = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(Arc::new(panic_pause_cancel)),
        };
        let task4 = network4.fetch(
            HttpRequest::get("https://api.test/panic-pause-cancel"),
            Box::new(|_| {}),
        );
        *slot4.lock().unwrap() = Some(task4);
        forwarder.reply(4, FetchReply::Pass);
        let res = catch_unwind(AssertUnwindSafe(|| {
            forwarder.pause(4, true);
        }));
        assert!(res.is_err());
        assert_eq!(cancelled4.load(Ordering::SeqCst), 1);
        assert!(forwarder.lock().is_empty());
        assert_eq!(cancel_ids(&sent), vec![1]);
    }

    #[test]
    fn reentrant_and_concurrent_replies_during_deliver_preserve_fifo_order() {
        let forwarder = Forwarder::new(Arc::new(|_| {}));

        // 1. Re-entrant Data and End issued from inside Head callback are queued and drained FIFO.
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: None,
        };
        let got1 = Arc::new(Mutex::new(Vec::new()));
        let events1 = got1.clone();
        let reentrant_fwd1 = forwarder.clone();
        let _task1 = network.fetch(
            HttpRequest::get("https://api.test/reentrant-end"),
            Box::new(move |event| {
                let is_head = matches!(event, FetchEvent::Head(_));
                events1.lock().unwrap().push(event);
                if is_head {
                    reentrant_fwd1.reply(
                        1,
                        FetchReply::Data {
                            bytes: b"chunk".to_vec(),
                        },
                    );
                    reentrant_fwd1.reply(1, FetchReply::End);
                }
            }),
        );
        forwarder.reply(
            1,
            FetchReply::Head {
                status: 200,
                headers: Vec::new(),
                url: "https://api.test/reentrant-end".into(),
            },
        );
        {
            let got1 = got1.lock().unwrap();
            assert_eq!(got1.len(), 3);
            assert!(matches!(got1[0], FetchEvent::Head(_)));
            assert_eq!(got1[1], FetchEvent::Data(b"chunk".to_vec()));
            assert_eq!(got1[2], FetchEvent::End);
        }
        assert!(forwarder.lock().is_empty());

        // 2. Re-entrant Pass issued from inside Head callback transitions cleanly after Head returns.
        let pauses2 = Arc::new(Mutex::new(Vec::new()));
        let cancelled2 = Arc::new(AtomicU64::new(0));
        let mock2 = Arc::new(MockNetwork::new(pauses2.clone(), cancelled2.clone()));
        let network2 = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(mock2.clone()),
        };
        let reentrant_fwd2 = forwarder.clone();
        let mut task2 = network2.fetch(
            HttpRequest::get("https://api.test/reentrant-pass"),
            Box::new(move |event| {
                if matches!(event, FetchEvent::Head(_)) {
                    reentrant_fwd2.reply(2, FetchReply::Pass);
                }
            }),
        );
        forwarder.reply(
            2,
            FetchReply::Head {
                status: 200,
                headers: Vec::new(),
                url: "https://api.test/reentrant-pass".into(),
            },
        );
        assert_eq!(mock2.fetch_calls.load(Ordering::SeqCst), 1);
        task2.pause(true);
        assert_eq!(*pauses2.lock().unwrap(), vec![true]);
        drop(task2);
        assert_eq!(cancelled2.load(Ordering::SeqCst), 1);
        assert!(forwarder.lock().is_empty());

        // 3. Multi-threaded barrier-synchronized Data + End while Head callback is in flight.
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let entered_cb = entered.clone();
        let release_cb = release.clone();
        let got3 = Arc::new(Mutex::new(Vec::new()));
        let events3 = got3.clone();
        let _task3 = network.fetch(
            HttpRequest::get("https://api.test/concurrent"),
            Box::new(move |event| {
                let is_head = matches!(event, FetchEvent::Head(_));
                events3.lock().unwrap().push(event);
                if is_head {
                    entered_cb.wait();
                    release_cb.wait();
                }
            }),
        );
        let peer = forwarder.clone();
        let handle = std::thread::spawn(move || {
            entered.wait();
            peer.reply(
                3,
                FetchReply::Data {
                    bytes: b"sync".to_vec(),
                },
            );
            peer.reply(3, FetchReply::End);
            release.wait();
        });
        forwarder.reply(
            3,
            FetchReply::Head {
                status: 200,
                headers: Vec::new(),
                url: "https://api.test/concurrent".into(),
            },
        );
        handle.join().unwrap();
        {
            let got3 = got3.lock().unwrap();
            assert_eq!(got3.len(), 3);
            assert!(matches!(got3[0], FetchEvent::Head(_)));
            assert_eq!(got3[1], FetchEvent::Data(b"sync".to_vec()));
            assert_eq!(got3[2], FetchEvent::End);
        }
        assert!(forwarder.lock().is_empty());
    }
}
