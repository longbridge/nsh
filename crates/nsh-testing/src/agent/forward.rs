//! The network of a test session's app on a real host: every request goes
//! to the test (`nsh test`'s side, over the dev server), which answers it
//! from its routes, fails it, or lets it through ([`FetchReply::Pass`]):
//! then the host's own network makes it, as it would without a test.

use std::{
    collections::HashMap,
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

/// A request the test has not finished answering.
struct Pending {
    /// Where its events go (`None` while a reply callback runs or once handed
    /// to the host's network).
    events: Option<FetchEvents>,
    /// The request, for the host's network to make if the test lets it
    /// through.
    request: HttpRequest,
    /// Whether it goes with the cookies the host's network keeps.
    cookies: bool,
    /// The host's network ([`ForwardNetwork::platform`]).
    platform: Option<Arc<dyn Network>>,
    /// The host's network's task, once the test let it through.
    task: Option<Box<dyn FetchTask>>,
    /// Whether the app paused the answer: the host's network's task is told
    /// once it is here.
    paused: bool,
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
            Pending {
                events: Some(events),
                request,
                cookies,
                platform,
                task: None,
                paused: false,
            },
        );
        (self.send)(Outgoing::Fetch(id, wire));
        id
    }

    /// The test's `reply` to request `id`.
    pub(crate) fn reply(&self, id: u64, reply: FetchReply) {
        match reply {
            FetchReply::Pass => {
                let mut pending = self.lock();
                let Some(entry) = pending.get_mut(&id) else {
                    return;
                };
                let Some(mut events) = entry.events.take() else {
                    return;
                };
                match entry.platform.clone() {
                    Some(network) => {
                        let request = entry.request.clone();
                        let cookies = entry.cookies;
                        drop(pending);
                        let mut task = match cookies {
                            true => network.fetch(request, events),
                            false => network.fetch_without_cookies(request, events),
                        };
                        let mut pending = self.lock();
                        if let Some(entry) = pending.get_mut(&id) {
                            // Its body may already arrive, and the app pause
                            // it, before `fetch` returned.
                            if entry.paused {
                                task.pause(true);
                            }
                            entry.task = Some(task);
                        } else {
                            drop(pending);
                            task.cancel();
                        }
                    }
                    None => {
                        let removed = pending.remove(&id);
                        drop(pending);
                        drop(removed);
                        events(FetchEvent::Failed("the host has no network".into()));
                    }
                }
            }
            FetchReply::Head { .. } | FetchReply::Data { .. } => {
                let mut pending = self.lock();
                let Some(mut events) = pending.get_mut(&id).and_then(|e| e.events.take()) else {
                    return;
                };
                drop(pending);
                events(match reply {
                    FetchReply::Head {
                        status,
                        headers,
                        url,
                    } => FetchEvent::Head(HttpHead {
                        status,
                        status_text: String::new(),
                        url,
                        redirected: false,
                        headers,
                    }),
                    FetchReply::Data { bytes } => FetchEvent::Data(bytes),
                    _ => unreachable!(),
                });
                {
                    let mut pending = self.lock();
                    if let Some(entry) = pending.get_mut(&id)
                        && entry.events.is_none()
                        && entry.task.is_none()
                    {
                        entry.events = Some(events);
                    }
                }
            }
            FetchReply::End | FetchReply::Failed { .. } => {
                let mut pending = self.lock();
                if !pending.get(&id).is_some_and(|e| e.events.is_some()) {
                    return;
                }
                let removed = pending.remove(&id);
                drop(pending);
                if let Some(mut events) = removed.and_then(|e| e.events) {
                    events(match reply {
                        FetchReply::Failed { message } => FetchEvent::Failed(message),
                        _ => FetchEvent::End,
                    });
                }
            }
        }
    }

    /// Stops request `id` unless its answer already ended: the host's
    /// network stops it, or the test does.
    fn cancel(&self, id: u64) {
        let entry = self.lock().remove(&id);
        match entry {
            Some(Pending {
                task: Some(task), ..
            }) => task.cancel(),
            Some(_) => (self.send)(Outgoing::Cancel(id)),
            None => {}
        }
    }

    fn pause(&self, id: u64, paused: bool) {
        if let Some(entry) = self.lock().get_mut(&id) {
            entry.paused = paused;
            if let Some(task) = entry.task.as_mut() {
                task.pause(paused);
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
    use super::*;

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
        let start = |net: &ForwardNetwork, url: &str| {
            let slot: Arc<Mutex<Option<Box<dyn FetchTask>>>> = Arc::new(Mutex::new(None));
            let drop_slot = slot.clone();
            let got = Arc::new(Mutex::new(Vec::new()));
            let events = got.clone();
            let task = net.fetch(
                HttpRequest::get(url),
                Box::new(move |e| {
                    events.lock().unwrap().push(e);
                    drop(drop_slot.lock().unwrap().take());
                }),
            );
            *slot.lock().unwrap() = Some(task);
            got
        };

        let cases = [
            FetchReply::Head {
                status: 200,
                headers: Vec::new(),
                url: "https://api.test/1".into(),
            },
            FetchReply::Data { bytes: b"x".into() },
            FetchReply::End,
            FetchReply::Failed {
                message: "boom".into(),
            },
            FetchReply::Pass,
        ];
        for (i, reply) in cases.into_iter().enumerate() {
            let id = (i + 1) as u64;
            let got = start(&network, "https://api.test/a");
            forwarder.reply(id, reply);
            forwarder.reply(id, FetchReply::End);
            assert_eq!(got.lock().unwrap().len(), 1);
        }
        let cancels: Vec<_> = sent
            .lock()
            .unwrap()
            .iter()
            .filter_map(|m| matches!(m, Outgoing::Cancel(_)).then_some(m.clone()))
            .collect();
        assert_eq!(cancels, [Outgoing::Cancel(1), Outgoing::Cancel(2)]);

        struct PassTask(Arc<AtomicU64>);
        impl FetchTask for PassTask {
            fn send(&mut self, _: Vec<u8>) {}
            fn finish(&mut self) {}
            fn pause(&mut self, _: bool) {}
            fn cancel(self: Box<Self>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        struct PassNet(Arc<AtomicU64>);
        impl Network for PassNet {
            fn fetch(&self, _: HttpRequest, mut events: FetchEvents) -> Box<dyn FetchTask> {
                events(FetchEvent::End);
                Box::new(PassTask(self.0.clone()))
            }
        }
        let cancelled = Arc::new(AtomicU64::new(0));
        let pass_net = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(Arc::new(PassNet(cancelled.clone()))),
        };
        let _pass = start(&pass_net, "https://api.test/pass");
        forwarder.reply(6, FetchReply::Pass);
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
        assert!(forwarder.lock().is_empty());
    }

    #[test]
    fn a_pause_before_the_hosts_fetch_returns_reaches_its_task() {
        struct HostTask(Arc<Mutex<Vec<bool>>>);
        impl FetchTask for HostTask {
            fn send(&mut self, _: Vec<u8>) {}
            fn finish(&mut self) {}
            fn pause(&mut self, paused: bool) {
                self.0.lock().unwrap().push(paused);
            }
            fn cancel(self: Box<Self>) {}
        }
        /// The app's task, which the host's `fetch` pauses as the app's
        /// thread would while the body already arrives.
        type App = Arc<Mutex<Option<Box<dyn FetchTask>>>>;
        struct HostNet(App, Arc<Mutex<Vec<bool>>>);
        impl Network for HostNet {
            fn fetch(&self, _: HttpRequest, _: FetchEvents) -> Box<dyn FetchTask> {
                self.0.lock().unwrap().as_mut().unwrap().pause(true);
                Box::new(HostTask(self.1.clone()))
            }
        }
        let (app, paused) = (App::default(), Arc::new(Mutex::new(Vec::new())));
        let forwarder = Forwarder::new(Arc::new(|_| {}));
        let network = ForwardNetwork {
            forwarder: forwarder.clone(),
            platform: Some(Arc::new(HostNet(app.clone(), paused.clone()))),
        };
        let task = network.fetch(HttpRequest::get("https://api.test/a"), Box::new(|_| {}));
        *app.lock().unwrap() = Some(task);
        forwarder.reply(1, FetchReply::Pass);
        assert_eq!(*paused.lock().unwrap(), [true]);
        app.lock().unwrap().as_mut().unwrap().pause(false);
        assert_eq!(*paused.lock().unwrap(), [true, false]);
    }
}
