//! `fetch` on `NSURLSession`: the system's HTTP stack (HTTP/2 and 3, system
//! proxies, cookies, App Transport Security). One for the process, and one
//! for each app embedded in it ([`nsh_platform_apple::http_store`]).
//!
//! Data tasks report to a session delegate: the response head, then the
//! body as it arrives (suspending the task is the back pressure). A
//! streamed request body goes through a bound stream pair: a thread per
//! request writes the chunks JS hands over into the pair's output, which
//! the task reads as its `HTTPBodyStream` (sent chunked).

use std::{
    ptr::{self, NonNull},
    sync::{
        Arc, LazyLock, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

use nsh_core::pieces::Pieces;
use nsh_engine::{
    FetchEvent, FetchEvents, FetchTask, HttpBody, HttpCache, HttpHead, HttpRequest, Network,
};
use nsh_platform_apple::{
    body_stream::body_stream,
    head_deadline::{self, HeadDeadline, TIMED_OUT},
    http_store::{self, Answer, EmbeddedApp, Keep, MemoryOnly},
    shared_data::shared_data,
};
use objc2::{
    AnyThread, DefinedClass, Message, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, ProtocolObject},
};
use objc2_foundation::{
    NSCachedURLResponse, NSData, NSError, NSHTTPURLResponse, NSInputStream, NSMutableURLRequest,
    NSObjectProtocol, NSOutputStream, NSStream, NSString, NSURL, NSURLRequest,
    NSURLRequestCachePolicy, NSURLResponse, NSURLSession, NSURLSessionDataDelegate,
    NSURLSessionDataTask, NSURLSessionDelegate, NSURLSessionResponseDisposition, NSURLSessionTask,
    NSURLSessionTaskDelegate,
};
use rustc_hash::FxHashMap;

use crate::image::ImageSession;

/// The network stack of the process's own app, and of the Rust code compiled
/// into it.
pub(crate) fn network() -> Arc<dyn Network> {
    static NETWORK: OnceLock<Arc<UrlSessionNetwork>> = OnceLock::new();
    NETWORK
        .get_or_init(|| Arc::new(UrlSessionNetwork::new(None)))
        .clone()
}

/// The network stack of an app embedded in this process, the same one each
/// time it runs, and the session its images download in: with the cookies of
/// its `fetch`.
pub(crate) fn embedded_network(app: EmbeddedApp) -> (Arc<dyn Network>, ImageSession) {
    static NETWORKS: OnceLock<Mutex<FxHashMap<EmbeddedApp, Arc<UrlSessionNetwork>>>> =
        OnceLock::new();
    let mut networks = NETWORKS.get_or_init(Mutex::default).lock().expect("apps");
    let network = networks
        .entry(app)
        .or_insert_with_key(|app| Arc::new(UrlSessionNetwork::new(Some(app))));
    let sessions = network.sessions.clone();
    let images = move || sessions.follow.session.clone();
    (network.clone(), Box::new(images))
}

/// Bytes the bound stream pair buffers between the writer and the task.
const BODY_BUFFER: usize = 64 << 10;

/// How long a request may go without moving before its response's head. (The
/// body has no deadline: an event stream may be quiet for long.)
const HEAD_LIMIT: Duration = Duration::from_secs(60);

/// A task: its session's number ([`Session`]) and, as those repeat from one
/// session to the next, its identifier.
type TaskKey = (u32, usize);

/// A task under way: what the delegate reports to, how much of its response
/// is stored, and its deadline until the response's head.
struct Reporting {
    events: FetchEvents,
    keep: Keep,
    head: Option<HeadDeadline>,
    /// The body when it is still in a file: a task may ask for it again.
    pieces: Option<Pieces>,
    /// Tells the thread that writes the body that the task reads it. Dropped
    /// before, it tells that the task never will.
    reads: Option<Sender<()>>,
}

type Tasks = Mutex<FxHashMap<TaskKey, Reporting>>;

fn tasks() -> &'static Tasks {
    static TASKS: OnceLock<Tasks> = OnceLock::new();
    TASKS.get_or_init(Tasks::default)
}

/// The `NSURLRequest` policy for a Fetch cache mode. `no-cache` reloads:
/// `NSURLSession` does not implement revalidating every cached response.
fn cache_policy(cache: HttpCache) -> NSURLRequestCachePolicy {
    match cache {
        HttpCache::Default => NSURLRequestCachePolicy::UseProtocolCachePolicy,
        HttpCache::NoStore | HttpCache::Reload | HttpCache::NoCache => {
            NSURLRequestCachePolicy::ReloadIgnoringLocalCacheData
        }
        HttpCache::ForceCache => NSURLRequestCachePolicy::ReturnCacheDataElseLoad,
        HttpCache::OnlyIfCached => NSURLRequestCachePolicy::ReturnCacheDataDontLoad,
    }
}

/// Reports `event` for the task (dropped when the task is not known: it
/// was cancelled or already completed).
fn report(session: u32, task: &NSURLSessionTask, event: FetchEvent) {
    report_of((session, task.taskIdentifier()), event);
}

fn report_of(key: TaskKey, event: FetchEvent) {
    let mut tasks = tasks().lock().expect("tasks");
    let done = matches!(event, FetchEvent::End | FetchEvent::Failed(_));
    if let Some(task) = tasks.get_mut(&key) {
        if matches!(event, FetchEvent::Head(_)) {
            task.head = None;
        }
        (task.events)(event);
    }
    if done {
        tasks.remove(&key);
    }
}

/// Task `key` moved, which puts its deadline off.
fn moved(key: TaskKey) {
    let mut tasks = tasks().lock().expect("tasks");
    if let Some(head) = tasks.get_mut(&key).and_then(|task| task.head.as_mut()) {
        head.moved();
    }
}

/// Task `key` sent a part of its body, and moved by that.
fn sent(key: TaskKey) {
    let mut tasks = tasks().lock().expect("tasks");
    let Some(task) = tasks.get_mut(&key) else {
        return;
    };
    if let Some(reads) = task.reads.take() {
        let _ = reads.send(());
    }
    if let Some(head) = &mut task.head {
        head.moved();
    }
}

/// Whether a timer runs [`end_late`]: one for all tasks, however many start.
static WATCHED: AtomicBool = AtomicBool::new(false);

/// Fails the tasks whose deadline passed; how long until the next one's.
fn end_late() -> Option<Duration> {
    let mut tasks = tasks().lock().expect("tasks");
    let mut next: Option<Duration> = None;
    tasks.retain(|_, task| {
        let Some(head) = &task.head else {
            return true;
        };
        let Some(left) = head.left() else {
            (task.events)(FetchEvent::Failed(TIMED_OUT.to_owned()));
            head.task().cancel();
            return false;
        };
        next = Some(next.map_or(left, |next| next.min(left)));
        true
    });
    if next.is_none() {
        // Under the lock: a task registered later starts the timer again.
        WATCHED.store(false, Ordering::Relaxed);
    }
    next
}

struct UrlSessionNetwork {
    sessions: Arc<LazySessions>,
}

/// The sessions of an app. An embedded app's are made off the main thread
/// that loads it ([`http_store::ahead`]).
type LazySessions = LazyLock<Sessions, Box<dyn FnOnce() -> Sessions + Send>>;

struct Sessions {
    /// Follows redirects (the default for `fetch`).
    follow: Session,
    /// Stops at redirects (`redirect: "manual"`).
    manual: Session,
    /// What both store.
    memory_only: Arc<MemoryOnly>,
}

/// A session and its number.
struct Session {
    session: Retained<NSURLSession>,
    number: u32,
}

// SAFETY: NSURLSession is thread-safe (documented); the sessions are never
// mutated after creation.
unsafe impl Send for Sessions {}
// SAFETY: as above.
unsafe impl Sync for Sessions {}

impl UrlSessionNetwork {
    /// The stack of embedded app `app` (`None`: the process's own).
    fn new(app: Option<&EmbeddedApp>) -> Self {
        let embedded = app.is_some();
        let app = app.cloned();
        let make = Box::new(move || Sessions::new(app.as_ref()));
        let sessions = Arc::new(LazySessions::new(make));
        if embedded {
            let sessions = sessions.clone();
            http_store::ahead(move || sessions.memory_only.open());
        } else {
            LazyLock::force(&sessions);
        }
        Self { sessions }
    }
}

impl Sessions {
    fn new(app: Option<&EmbeddedApp>) -> Self {
        static SESSIONS: AtomicU32 = AtomicU32::new(0);
        let configuration = http_store::configuration(app);
        let memory_only = MemoryOnly::of(app, &configuration);
        let session = |follow| {
            let number = SESSIONS.fetch_add(1, Ordering::Relaxed);
            let delegate = Delegate::new(number, follow, memory_only.clone());
            // SAFETY: a configuration (both sessions share its stores) and
            // a delegate; the session keeps the delegate alive and calls it
            // on its own serial queue.
            let session = unsafe {
                NSURLSession::sessionWithConfiguration_delegate_delegateQueue(
                    &configuration,
                    Some(ProtocolObject::from_ref(&*delegate)),
                    None,
                )
            };
            Session { session, number }
        };
        Self {
            follow: session(true),
            manual: session(false),
            memory_only,
        }
    }
}

/// A task handle used from the engine thread.
struct Task {
    task: Retained<NSURLSessionDataTask>,
    key: TaskKey,
    /// Chunks for the body writer (`None`: the end).
    body: Option<Sender<Option<Vec<u8>>>>,
}

// SAFETY: NSURLSessionTask is thread-safe (`suspend`, `resume`, `cancel`).
unsafe impl Send for Task {}

impl FetchTask for Task {
    fn send(&mut self, chunk: Vec<u8>) {
        if let Some(body) = &self.body {
            let _ = body.send(Some(chunk));
        }
    }

    fn finish(&mut self) {
        if let Some(body) = self.body.take() {
            let _ = body.send(None);
        }
    }

    fn pause(&mut self, paused: bool) {
        if paused {
            self.task.suspend();
        } else {
            self.task.resume();
        }
    }

    fn cancel(self: Box<Self>) {
        tasks().lock().expect("tasks").remove(&self.key);
        if let Some(body) = &self.body {
            let _ = body.send(None);
        }
        self.task.cancel();
    }
}

impl Network for UrlSessionNetwork {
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

impl UrlSessionNetwork {
    /// Starts `request`, with the cookies the session keeps if `cookies`.
    fn start(
        &self,
        request: HttpRequest,
        cookies: bool,
        mut events: FetchEvents,
    ) -> Box<dyn FetchTask> {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(&request.url)) else {
            events(FetchEvent::Failed(format!("invalid URL `{}`", request.url)));
            return Box::new(Failed);
        };
        let ns = NSMutableURLRequest::requestWithURL(&url);
        head_deadline::no_timeout(&ns);
        // `GET` is what a request is made with.
        if request.method != "GET" {
            ns.setHTTPMethod(&NSString::from_str(&request.method));
        }
        if request.cache != HttpCache::Default {
            ns.setCachePolicy(cache_policy(request.cache));
        }
        if !cookies {
            ns.setHTTPShouldHandleCookies(false);
        }
        for (name, value) in &request.headers {
            ns.addValue_forHTTPHeaderField(&NSString::from_str(value), &NSString::from_str(name));
        }
        // CFNetwork announces a `POST` body without a type as a submitted
        // form, which a server that goes by the type parses it as. It cannot
        // be told to send none, so the body goes as what RFC 9110 (8.3) lets
        // a recipient assume without one.
        let typed = |(name, _): &(String, String)| name.eq_ignore_ascii_case("content-type");
        if request.method == "POST"
            && !matches!(request.body, HttpBody::Empty)
            && !request.headers.iter().any(typed)
        {
            ns.setValue_forHTTPHeaderField(
                Some(&NSString::from_str("application/octet-stream")),
                &NSString::from_str("Content-Type"),
            );
        }
        let (mut writer, mut pieces) = (None, None);
        match &request.body {
            HttpBody::Empty => {}
            HttpBody::Bytes(bytes) => ns.setHTTPBody(Some(&NSData::with_bytes(bytes))),
            HttpBody::Shared(bytes) => ns.setHTTPBody(Some(&shared_data(bytes.clone()))),
            // The delegate gives the stream they are sent from.
            HttpBody::Pieces(parts) => {
                ns.setValue_forHTTPHeaderField(
                    Some(&NSString::from_str(&parts.len().to_string())),
                    &NSString::from_str("Content-Length"),
                );
                pieces = Some(parts.clone());
            }
            HttpBody::Stream => {
                let (mut input, mut output) = (None, None);
                NSStream::getBoundStreamsWithBufferSize_inputStream_outputStream(
                    BODY_BUFFER,
                    Some(&mut input),
                    Some(&mut output),
                );
                let (Some(input), Some(output)) = (input, output) else {
                    events(FetchEvent::Failed("no stream for the request body".into()));
                    return Box::new(Failed);
                };
                ns.setHTTPBodyStream(Some(&input));
                writer = Some(output);
            }
        }
        let sessions = &**self.sessions;
        let session = match request.follow_redirects {
            true => &sessions.follow,
            false => &sessions.manual,
        };
        let task = match &pieces {
            Some(_) => Retained::into_super(session.session.uploadTaskWithStreamedRequest(&ns)),
            None => session.session.dataTaskWithRequest(&ns),
        };
        let key = (session.number, task.taskIdentifier());
        let store = request.cache != HttpCache::NoStore;
        let keep = (sessions.memory_only).keep(&request.method, &request.headers, store, cookies);
        let mut reads = None;
        // The thread that writes a streamed body reports, too.
        let writer = writer.map(|output| {
            let (sender, receiver) = channel();
            reads = Some(sender);
            let shared = Arc::new(Mutex::new(std::mem::replace(&mut events, Box::new(|_| {}))));
            let reported = shared.clone();
            events = Box::new(move |e| (reported.lock().expect("events"))(e));
            (output, receiver, shared)
        });
        let head = Some(HeadDeadline::new(
            Retained::into_super(task.clone()),
            HEAD_LIMIT,
        ));
        // Registered before the task starts: the delegate may report at once.
        (tasks().lock().expect("tasks")).insert(
            key,
            Reporting {
                events,
                keep,
                head,
                pieces,
                reads,
            },
        );
        let body = writer.map(|(output, reads, events)| {
            let (tx, rx) = channel::<Option<Vec<u8>>>();
            let output = Output(output);
            std::thread::Builder::new()
                .name("nsh-net-body".into())
                .spawn(move || write_body(&output, reads, &rx, &events))
                .expect("body thread");
            tx
        });
        task.resume();
        if !WATCHED.swap(true, Ordering::Relaxed) {
            head_deadline::watch(HEAD_LIMIT, end_late);
        }
        Box::new(Task { task, key, body })
    }
}

/// The output of a bound pair, written on the body's thread only.
struct Output(Retained<NSOutputStream>);

// SAFETY: the stream is used by one thread at a time (made on the engine
// thread, then only touched by the body thread).
unsafe impl Send for Output {}

/// Writes the chunks of a streamed body as JS hands them over, asking for
/// each; closes the stream at the end (or when the request is gone). `reads`
/// is as [`body_stream`]'s.
fn write_body(
    output: &Output,
    reads: Receiver<()>,
    chunks: &Receiver<Option<Vec<u8>>>,
    events: &Mutex<FetchEvents>,
) {
    let stream = &output.0;
    let mut reads = Some(reads);
    stream.open();
    'chunks: loop {
        (events.lock().expect("events"))(FetchEvent::BodyWanted);
        let Ok(Some(chunk)) = chunks.recv() else {
            break;
        };
        let mut at = 0;
        while at < chunk.len() {
            let rest = &chunk[at..];
            // As in `body_stream`: nobody may ever read the other end.
            if let Some(word) = &reads
                && !stream.hasSpaceAvailable()
            {
                if word.recv().is_err() {
                    break 'chunks;
                }
                reads = None;
            }
            // SAFETY: a valid buffer of `rest.len()` bytes. An unscheduled
            // stream blocks until the task has read enough of the pair.
            let n = unsafe { stream.write_maxLength(NonNull::from(rest).cast::<u8>(), rest.len()) };
            if n <= 0 {
                break 'chunks;
            }
            at += n as usize;
        }
    }
    stream.close();
}

/// The handle of a request that failed before it started.
struct Failed;

impl FetchTask for Failed {
    fn send(&mut self, _: Vec<u8>) {}
    fn finish(&mut self) {}
    fn pause(&mut self, _: bool) {}
    fn cancel(self: Box<Self>) {}
}

/// The head of an HTTP response to `task`, whose session follows redirects if
/// `follow`. (The request is copied to be looked at, so only when it matters.)
fn head(response: &NSHTTPURLResponse, task: &NSURLSessionTask, follow: bool) -> HttpHead {
    let url = response.URL();
    let redirected =
        follow && (requested(task).as_ref().zip(url.as_ref())).is_some_and(|(r, url)| r != url);
    let url = url
        .or_else(|| requested(task))
        .and_then(|url| url.absoluteString())
        .map(|url| url.to_string())
        .unwrap_or_default();
    let (keys, values) = response.allHeaderFields().to_vecs();
    let headers = keys
        .iter()
        .zip(values.iter())
        .filter_map(|(k, v)| {
            let k = k.downcast_ref::<NSString>()?;
            let v = v.downcast_ref::<NSString>()?;
            Some((k.to_string(), v.to_string()))
        })
        .collect();
    HttpHead {
        status: response.statusCode() as u16,
        // HTTP/2 and 3 have no reason phrases; browsers report "" too.
        status_text: String::new(),
        redirected,
        url,
        headers,
    }
}

/// The URL the task was made with.
fn requested(task: &NSURLSessionTask) -> Option<Retained<NSURL>> {
    task.originalRequest()?.URL()
}

/// The delegate's state: which session it serves.
struct DelegateIvars {
    session: u32,
    follow: bool,
    memory_only: Arc<MemoryOnly>,
}

define_class!(
    /// Session delegate: reports heads, body data and completion; refuses
    /// redirects for the manual session (the 3xx response itself is
    /// delivered, `redirect: "manual"`).
    #[unsafe(super(NSObject))]
    #[name = "NshUrlSessionDelegate"]
    #[ivars = DelegateIvars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSURLSessionDelegate for Delegate {}

    unsafe impl NSURLSessionTaskDelegate for Delegate {
        #[unsafe(method(URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:))]
        fn will_redirect(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionTask,
            response: &NSHTTPURLResponse,
            request: &NSURLRequest,
            completion: &block2::DynBlock<dyn Fn(*mut NSURLRequest)>,
        ) {
            moved((self.ivars().session, task.taskIdentifier()));
            let next = if self.ivars().follow {
                self.ivars().memory_only.redirected(response);
                request as *const NSURLRequest as *mut NSURLRequest
            } else {
                std::ptr::null_mut()
            };
            completion.call((next,));
        }

        #[unsafe(method(URLSession:task:didSendBodyData:totalBytesSent:totalBytesExpectedToSend:))]
        fn did_send_body_data(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionTask,
            _sent: i64,
            _total: i64,
            _expected: i64,
        ) {
            sent((self.ivars().session, task.taskIdentifier()));
        }

        #[unsafe(method(URLSession:task:needNewBodyStream:))]
        fn need_new_body_stream(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionTask,
            completion: &block2::DynBlock<dyn Fn(*mut NSInputStream)>,
        ) {
            let key = (self.ivars().session, task.taskIdentifier());
            let (sender, reads) = channel();
            let pieces = (tasks().lock().expect("tasks").get_mut(&key)).and_then(|t| {
                t.reads = Some(sender);
                t.pieces.clone()
            });
            let stream = pieces.and_then(|pieces| {
                let failed = move |why| report_of(key, FetchEvent::Failed(why));
                body_stream(task.retain(), pieces, reads, failed)
            });
            // Another streamed body cannot be sent again (after an
            // authentication challenge or a 307 / 308): the task fails.
            completion.call((stream
                .as_deref()
                .map_or(std::ptr::null_mut(), |s| ptr::from_ref(s).cast_mut()),));
        }

        #[unsafe(method(URLSession:task:didCompleteWithError:))]
        fn did_complete(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionTask,
            error: Option<&NSError>,
        ) {
            let event = match error {
                Some(e) => FetchEvent::Failed(e.localizedDescription().to_string()),
                None => FetchEvent::End,
            };
            report(self.ivars().session, task, event);
        }
    }

    unsafe impl NSURLSessionDataDelegate for Delegate {
        #[unsafe(method(URLSession:dataTask:didReceiveResponse:completionHandler:))]
        fn did_receive_response(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionDataTask,
            response: &NSURLResponse,
            completion: &block2::DynBlock<dyn Fn(NSURLSessionResponseDisposition)>,
        ) {
            let Some(http) = response.downcast_ref::<NSHTTPURLResponse>() else {
                let error = "not an HTTP response".to_owned();
                report(self.ivars().session, task, FetchEvent::Failed(error));
                completion.call((NSURLSessionResponseDisposition::Cancel,));
                return;
            };
            // First, so that the body is on its way meanwhile. It is reported
            // on this queue, after the head.
            completion.call((NSURLSessionResponseDisposition::Allow,));
            let head = head(http, task, self.ivars().follow);
            let answer = Answer::new(&head.headers);
            report(self.ivars().session, task, FetchEvent::Head(head));
            self.settle(task, response, answer);
        }

        #[unsafe(method(URLSession:dataTask:willCacheResponse:completionHandler:))]
        fn will_cache_response(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionDataTask,
            proposed: &NSCachedURLResponse,
            completion: &block2::DynBlock<dyn Fn(*mut NSCachedURLResponse)>,
        ) {
            let key = (self.ivars().session, task.taskIdentifier());
            let keep = tasks().lock().expect("tasks").get(&key).map(|t| t.keep);
            // An image's ([`embedded_network`]) has a delegate of its own;
            // else it was cancelled.
            let keep = keep.unwrap_or_else(|| match task.delegate() {
                Some(_) => Keep::Unknown(0),
                None => Keep::Nothing,
            });
            let response = self.ivars().memory_only.to_store(task, proposed, keep);
            completion.call((response
                .as_ref()
                .map_or(std::ptr::null_mut(), |r| Retained::as_ptr(r).cast_mut()),));
        }

        #[unsafe(method(URLSession:dataTask:didReceiveData:))]
        fn did_receive_data(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionDataTask,
            data: &NSData,
        ) {
            report(
                self.ivars().session,
                task,
                FetchEvent::Data(http_store::to_vec(data)),
            );
        }
    }
);

impl Delegate {
    /// Settles how much of `response`, `task`'s, is stored.
    fn settle(&self, task: &NSURLSessionTask, response: &NSURLResponse, answer: Answer) {
        let key = (self.ivars().session, task.taskIdentifier());
        let known = |keep: Option<Keep>| {
            let mut tasks = tasks().lock().expect("tasks");
            let task = tasks.get_mut(&key)?;
            task.keep = keep.unwrap_or(task.keep);
            Some(task.keep)
        };
        // Not under the lock: it asks the cookies.
        if let Some(keep) = known(None) {
            let keep = self.ivars().memory_only.settle(keep, response, answer);
            known(Some(keep));
        }
    }

    fn new(session: u32, follow: bool, memory_only: Arc<MemoryOnly>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DelegateIvars {
            session,
            follow,
            memory_only,
        });
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
    };

    use super::*;

    /// The `Content-Type` a server on this machine is sent with a request of
    /// `method` and `body` (streamed when `stream`).
    fn sent_type(method: &str, body: &[u8], stream: bool, named: Option<&str>) -> Option<String> {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        let mut request = HttpRequest::new(method, url);
        request.headers = named
            .map(|v| ("content-type".to_owned(), v.to_owned()))
            .into_iter()
            .collect();
        request.body = match stream {
            true => HttpBody::Stream,
            false if body.is_empty() => HttpBody::Empty,
            false => HttpBody::Bytes(body.to_vec()),
        };
        let mut task = UrlSessionNetwork::new(None).fetch(request, Box::new(|_| {}));
        if stream {
            task.send(body.to_vec());
            task.finish();
        }
        let (mut socket, _) = server.accept().unwrap();
        let mut reader = BufReader::new(socket.try_clone().unwrap());
        let (mut sent, mut length) = (None, 0);
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let Some((name, value)) = line.trim_end().split_once(": ") else {
                if line.trim_end().is_empty() {
                    break;
                }
                continue;
            };
            match name.to_ascii_lowercase().as_str() {
                "content-type" => sent = Some(value.to_owned()),
                "content-length" => length = value.parse().unwrap(),
                _ => {}
            }
        }
        reader.take(length).read_to_end(&mut Vec::new()).unwrap();
        let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        sent
    }

    /// CFNetwork calls a `POST` body without a type a submitted form.
    #[test]
    fn a_body_without_a_type_is_not_sent_as_a_form() {
        let bytes = Some("application/octet-stream".to_owned());
        assert_eq!(sent_type("POST", &[1, 2], false, None), bytes);
        assert_eq!(sent_type("POST", &[1, 2], true, None), bytes);
        // A type the app names stays, and no other request gets one.
        let named = "application/x-protobuf";
        assert_eq!(
            sent_type("POST", &[1, 2], false, Some(named)).as_deref(),
            Some(named)
        );
        assert_eq!(sent_type("PUT", &[1, 2], false, None), None);
        assert_eq!(sent_type("POST", &[], false, None), None);
    }

    /// Uploads a stream of 300 KB. What sends it holds `body` until it is
    /// through.
    fn upload(network: &UrlSessionNetwork, url: &str, body: &Arc<()>) -> Box<dyn FetchTask> {
        let (mut request, held) = (HttpRequest::new("PUT", url), body.clone());
        request.body = HttpBody::Stream;
        // The thread that writes the body reports, too.
        let mut task = network.fetch(request, Box::new(move |_| _ = &held));
        task.send(vec![0; 300_000]);
        task
    }

    /// Waits until no upload of `body` is under way.
    fn let_go(body: &Arc<()>) {
        let start = std::time::Instant::now();
        while Arc::strong_count(body) > 1 {
            assert!(start.elapsed() < Duration::from_secs(10), "kept");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A request that fails before it is connected never opens the stream its
    /// body comes from. The body is let go of all the same.
    #[test]
    fn a_body_that_is_never_asked_for_is_let_go() {
        // Nobody listens there any more.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", closed.local_addr().unwrap());
        drop(closed);
        let (network, body) = (UrlSessionNetwork::new(None), Arc::new(()));
        let _task = upload(&network, &url, &body);
        let_go(&body);
    }

    /// A task that is canceled as it connects may set its stream up after it
    /// has completed. CFNetwork ends the process if the stream was opened.
    #[test]
    fn an_upload_is_canceled_as_it_connects() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in server.incoming() {
                let mut stream = stream.unwrap();
                std::thread::spawn(move || std::io::copy(&mut stream, &mut std::io::sink()));
            }
        });
        let (network, body) = (UrlSessionNetwork::new(None), Arc::new(()));
        for i in 0..200 {
            let task = upload(&network, &url, &body);
            std::thread::sleep(Duration::from_micros(i % 20 * 20));
            task.cancel();
        }
        let_go(&body);
    }
}
