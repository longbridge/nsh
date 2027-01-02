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

use nsh_core::{image::loader::Transport, pieces::Pieces};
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
    rc::{Retained, autoreleasepool},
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

/// The network stack of the process's own app, and of the Rust code compiled
/// into it.
pub(crate) fn network() -> Arc<dyn Network> {
    static NETWORK: OnceLock<Arc<UrlSessionNetwork>> = OnceLock::new();
    NETWORK
        .get_or_init(|| Arc::new(UrlSessionNetwork::new(None)))
        .clone()
}

/// The network stack of an app embedded in this process: the same one each
/// time it runs. Its images download with the cookies of its `fetch`.
pub(crate) fn embedded_network(app: EmbeddedApp) -> Arc<dyn Network> {
    static NETWORKS: OnceLock<Mutex<FxHashMap<EmbeddedApp, Arc<UrlSessionNetwork>>>> =
        OnceLock::new();
    let mut networks = NETWORKS.get_or_init(Mutex::default).lock().expect("apps");
    networks
        .entry(app)
        .or_insert_with_key(|app| Arc::new(UrlSessionNetwork::new(Some(app))))
        .clone()
}

/// Bytes the bound stream pair buffers between the writer and the task.
const BODY_BUFFER: usize = 64 << 10;

/// How long a request may go without moving before its response's head. (The
/// body has no deadline: an event stream may be quiet for long.)
const HEAD_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 60 });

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
    /// Whether it is an embedded app's.
    embedded: bool,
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
        Self { sessions, embedded }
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
        // Called on the engine's thread, which has no autorelease pool of
        // its own: what Foundation autoreleases here (the request with its
        // body, the task) would stay until the thread ends, a whole upload
        // body per request.
        autoreleasepool(|_| self.start(request, true, events))
    }

    fn fetch_without_cookies(
        &self,
        request: HttpRequest,
        events: FetchEvents,
    ) -> Box<dyn FetchTask> {
        autoreleasepool(|_| self.start(request, false, events))
    }

    fn image_transport(&self) -> Option<Arc<dyn Transport>> {
        let sessions = self.sessions.clone();
        (self.embedded).then(|| crate::image::transport(move || sessions.follow.session.clone()))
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
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        path::Path,
        sync::atomic::AtomicUsize,
        time::Instant,
    };

    use nsh_core::{image::loader::Get, pieces::SourceFile};
    use nsh_engine::{CacheLocation, CacheOptions};

    use super::*;

    /// A server on this machine that answers every request with the `Cookie`
    /// it came with; `/set/<name>` sets a cookie, and `/cached/…` may be
    /// cached (`/cached/size/<bytes>/…`: with so many more).
    /// `/moved/<status>/<name>` redirects to `/to/<name>`, with a body of
    /// 30 KB if the name starts with `large`.
    struct Server {
        url: String,
        /// Requests answered.
        count: Arc<AtomicUsize>,
        /// How much longer the answers under `/cached/size/` are.
        grow: Arc<AtomicUsize>,
    }

    impl Server {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let count = Arc::new(AtomicUsize::new(0));
            let counter = count.clone();
            let grow = Arc::new(AtomicUsize::new(0));
            let grown = grow.clone();
            std::thread::spawn(move || {
                for socket in listener.incoming() {
                    let (counter, grown) = (counter.clone(), grown.clone());
                    std::thread::spawn(move || {
                        let mut socket = socket.unwrap();
                        let mut lines = BufReader::new(socket.try_clone().unwrap()).lines();
                        while let Some(Ok(first)) = lines.next() {
                            let path = first.split(' ').nth(1).unwrap().to_owned();
                            let mut cookie = String::new();
                            for line in lines.by_ref().map_while(Result::ok) {
                                if line.is_empty() {
                                    break;
                                }
                                if let Some(value) = line.strip_prefix("Cookie: ") {
                                    cookie = value.to_owned();
                                }
                            }
                            counter.fetch_add(1, Ordering::Relaxed);
                            let mut body = format!("{path} [{cookie}]");
                            if let Some(size) = path.strip_prefix("/cached/size/") {
                                let size = size.split('/').next().unwrap();
                                let size: usize = size.parse().unwrap();
                                body += &"-".repeat(size + grown.load(Ordering::Relaxed));
                            }
                            let mut head = format!("Content-Length: {}\r\n", body.len());
                            if let Some(name) = path.strip_prefix("/set/") {
                                head += &format!("Set-Cookie: {name}=1; Path=/\r\n");
                            }
                            if path.starts_with("/cached/") {
                                head += "Cache-Control: max-age=600\r\n";
                            }
                            let mut status = "200";
                            if let Some(moved) = path.strip_prefix("/moved/") {
                                let (code, name) = moved.split_once('/').unwrap();
                                status = code;
                                if name.starts_with("large") {
                                    body = "-".repeat(30_000);
                                    head = format!("Content-Length: {}\r\n", body.len());
                                }
                                head += &format!("Location: /to/{name}\r\n");
                            }
                            let answer = format!("HTTP/1.1 {status} OK\r\n{head}\r\n{body}");
                            if socket.write_all(answer.as_bytes()).is_err() {
                                break;
                            }
                        }
                    });
                }
            });
            Self { url, count, grow }
        }

        fn count(&self) -> usize {
            self.count.load(Ordering::Relaxed)
        }

        /// What `network` gets for `path`, sent with `headers` and, if
        /// `cookies`, with those it keeps.
        fn get(
            &self,
            network: &dyn Network,
            path: &str,
            headers: &[(&str, &str)],
            cookies: bool,
        ) -> String {
            let mut request = HttpRequest::get(format!("{}{path}", self.url));
            for (name, value) in headers {
                request = request.header(*name, *value);
            }
            self.send(network, path, request, cookies)
        }

        fn send(
            &self,
            network: &dyn Network,
            path: &str,
            request: HttpRequest,
            cookies: bool,
        ) -> String {
            let (tx, rx) = channel();
            let events: FetchEvents = Box::new(move |event| {
                let _ = tx.send(event);
            });
            let _task = match cookies {
                true => network.fetch(request, events),
                false => network.fetch_without_cookies(request, events),
            };
            let mut body = Vec::new();
            loop {
                match rx.recv_timeout(Duration::from_secs(30)).unwrap() {
                    FetchEvent::Data(data) => body.extend(data),
                    FetchEvent::End => return String::from_utf8(body).unwrap(),
                    FetchEvent::Failed(error) => panic!("{path}: {error}"),
                    _ => {}
                }
            }
        }
    }

    /// The stack of embedded app `id`, its caches in `cache`.
    fn embedded(id: &str, cache: CacheLocation) -> Arc<dyn Network> {
        embedded_network(EmbeddedApp::new(Some(id), &CacheOptions::at(cache)))
    }

    /// The stack of the process's own app, as `run_app` starts it.
    fn own_app() -> Arc<dyn Network> {
        http_store::guard_shared_cache();
        network()
    }

    /// Where the system keeps the shared cache of this process.
    fn own_cache() -> std::path::PathBuf {
        let caches = std::env::home_dir().unwrap().join("Library/Caches");
        caches.join(std::env::current_exe().unwrap().file_name().unwrap())
    }

    #[test]
    fn an_embedded_app_keeps_its_cookies_to_itself() {
        let server = Server::start();
        let host = own_app();
        let app = || embedded("com.example.cookies", CacheLocation::Off);
        let other = embedded("com.example.other", CacheLocation::Off);
        server.get(&*host, "/set/host", &[], true);
        assert_eq!(server.get(&*host, "/1", &[], true), "/1 [host=1]");
        assert_eq!(server.get(&*app(), "/2", &[], true), "/2 []");
        server.get(&*app(), "/set/app", &[], true);
        // The app run again is still signed in; no one else is.
        assert_eq!(server.get(&*app(), "/3", &[], true), "/3 [app=1]");
        assert_eq!(server.get(&*other, "/4", &[], true), "/4 []");
        assert_eq!(server.get(&*host, "/5", &[], true), "/5 [host=1]");
    }

    #[test]
    fn the_images_of_an_embedded_app_download_with_its_cookies() {
        let server = Server::start();
        let app = embedded("com.example.images", CacheLocation::Off);
        server.get(&*app, "/set/app", &[], true);
        let images = app.image_transport().expect("a transport of its own");
        let image = images.get(Get {
            url: &format!("{}/image", server.url),
            headers: &[],
            cached: true,
            access: &nsh_engine::Access::all(),
            cancelled: &AtomicBool::new(false),
            progress: &mut |_, _| {},
        });
        assert_eq!(&image.unwrap().body[..], b"/image [app=1]");
        // The process's own app's download as they always did.
        assert!(own_app().image_transport().is_none());
    }

    /// What a response is known to be allowed when its head arrives.
    #[test]
    fn credentials_settle_how_much_of_a_response_is_stored() {
        // An app of its own: other tests change the cookies of the process's.
        let options = CacheOptions::at(CacheLocation::Off);
        let app = EmbeddedApp::new(Some("com.example.settle"), &options);
        let stores = MemoryOnly::of(Some(&app), &http_store::configuration(Some(&app)));
        let header = |name: &str| [(name.to_owned(), "x".to_owned())];
        let url = NSURL::URLWithString(&NSString::from_str("https://settle.example/")).unwrap();
        let response = NSURLResponse::initWithURL_MIMEType_expectedContentLength_textEncodingName(
            NSURLResponse::alloc(),
            &url,
            None,
            0,
            None,
        );
        let plain = Answer::new(&[]);
        let signs_in = Answer::new(&header("set-cookie"));
        let tagged = Answer::new(&header("ETag"));
        let once = Keep::InMemory { again: false };
        let made = |headers: &[_], store, cookies| stores.keep("GET", headers, store, cookies);

        let keep = made(&[], true, true);
        assert_eq!(stores.settle(keep, &response, plain), Keep::Allowed);
        let signed_in = made(&header("authorization"), true, false);
        assert_eq!(signed_in, once);
        assert_eq!(stores.settle(signed_in, &response, plain), once);
        let again = Keep::InMemory { again: true };
        assert_eq!(stores.settle(signed_in, &response, tagged), again);
        assert_eq!(made(&[], true, false), Keep::Allowed);
        assert_eq!(made(&header("Cookie"), false, true), Keep::Nothing);
        assert_eq!(
            stores.settle(Keep::Nothing, &response, signs_in),
            Keep::Nothing
        );
        assert_eq!(stores.settle(Keep::Allowed, &response, signs_in), once);
        // Another response signed the user in or out while it was under way.
        assert_eq!(stores.settle(keep, &response, plain), once);
    }

    #[test]
    fn a_request_that_omits_credentials_neither_sends_nor_keeps_cookies() {
        let server = Server::start();
        let app = embedded("com.example.omit", CacheLocation::Off);
        server.get(&*app, "/set/kept", &[], true);
        server.get(&*app, "/set/dropped", &[], false);
        assert_eq!(server.get(&*app, "/1", &[], false), "/1 []");
        assert_eq!(server.get(&*app, "/2", &[], true), "/2 [kept=1]");
    }

    /// Whether a file in `dir` holds `text`.
    fn on_disk(dir: &Path, text: &str) -> bool {
        std::fs::read_dir(dir).into_iter().flatten().any(|file| {
            let path = file.unwrap().path();
            match path.is_dir() {
                true => on_disk(&path, text),
                false => std::fs::read(&path)
                    .is_ok_and(|bytes| bytes.windows(text.len()).any(|w| w == text.as_bytes())),
            }
        })
    }

    /// Waits until a file in `dir` holds `text`: CFNetwork writes entries
    /// together, some time later.
    fn written(dir: &Path, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !on_disk(dir, text) {
            assert!(Instant::now() < deadline, "{text} is not on the disk");
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(500));
    }

    #[test]
    fn what_a_signed_in_user_gets_is_cached_in_memory_only() {
        let server = Server::start();
        let dir = std::env::temp_dir().join(format!("nsh-http-{}", std::process::id()));
        let app = embedded("com.example.disk", CacheLocation::Dir(dir.clone()));
        let cache = dir.join("com.example.disk/http");
        let token: &[_] = &[("Authorization", "Bearer secret-token")];
        let named: &[_] = &[("Cookie", "named=1")];
        server.get(&*app, "/cached/account", token, true);
        server.get(&*app, "/cached/named", named, true);
        server.get(&*app, "/cached/news", &[], true);
        written(&cache, "/cached/news");
        server.get(&*app, "/set/sid", &[], true);
        let own = server.get(&*app, "/cached/orders", &[], true);
        assert_eq!(own, "/cached/orders [sid=1]");
        // Answered from the cache, to a request without credentials too: it
        // finds the entries in memory, and does not write them.
        let sent = server.count();
        for (path, headers) in [("/cached/account", token), ("/cached/news", &[])] {
            server.get(&*app, path, headers, true);
        }
        for (path, body) in [
            ("/cached/account", "/cached/account []"),
            ("/cached/named", "/cached/named [named=1]"),
            ("/cached/orders", "/cached/orders [sid=1]"),
        ] {
            assert_eq!(server.get(&*app, path, &[], false), body);
        }
        assert_eq!(server.count(), sent, "sent again");
        // By the time this one is there, so would the others be.
        server.get(&*app, "/cached/last", &[], false);
        written(&cache, "/cached/last");
        for text in ["secret-token", "/cached/account", "named=1", "sid=1"] {
            assert!(!on_disk(&cache, text), "{text} is on the disk");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Permanent redirects, which a session stores without asking its
    /// delegate: `app`, whose cache is in `cache`, has those a signed-in user
    /// got in memory only, whether it follows them or not.
    fn redirects_of_a_signed_in_user_stay_in_memory(app: &dyn Network, cache: &Path) {
        let mut server = Server::start();
        // Not the host of the other tests, whose cookies this one would get.
        server.url = server.url.replace("127.0.0.1", "localhost");
        let run = std::process::id();
        let get = |path: &str, token: bool, follow: bool| {
            let mut request = HttpRequest::get(format!("{}{path}", server.url));
            if token {
                request = request.header("Authorization", format!("Bearer secret-{run}"));
            }
            request.follow_redirects = follow;
            server.send(app, path, request, true);
        };
        let public = format!("/moved/301/public-{run}");
        get(&public, false, false);
        let mut own = vec![format!("secret-{run}")];
        let mut twice = |by: &str, token| {
            for (code, follow) in [(301, false), (308, false), (301, true), (308, true)] {
                let name = format!("{by}-{code}-{follow}-{run}");
                let path = format!("/moved/{code}/{name}");
                get(&path, token, follow);
                let sent = server.count();
                get(&path, token, follow);
                // (Where it leads to is not cached.)
                let again = usize::from(follow);
                assert_eq!(server.count(), sent + again, "{path} was sent again");
                own.push(format!("/to/{name}"));
            }
        };
        twice("token", true);
        let large = format!("large-{run}");
        get(&format!("/moved/301/{large}"), true, false);
        // A token NSH does not know for one, sent as the docs say.
        let other = format!("other-{run}");
        let path = format!("/moved/301/{other}");
        let request = HttpRequest::get(format!("{}{path}", server.url))
            .header("X-Auth-Token", format!("unnamed-{run}"))
            .cache(HttpCache::NoStore);
        server.send(app, &path, request, true);
        server.get(app, "/set/sid", &[], true);
        twice("cookie", false);
        let sent = server.count();
        get(&public, false, false);
        assert_eq!(server.count(), sent, "the public one was sent again");
        // By the time this one is there, so would the others be.
        let last = format!("/moved/301/last-{run}");
        let request = HttpRequest::get(format!("{}{last}", server.url));
        server.send(app, &last, request, false);
        written(cache, &format!("/to/last-{run}"));
        assert!(on_disk(cache, &format!("/to/public-{run}")));
        own.extend([large, other, format!("unnamed-{run}")]);
        for text in own {
            assert!(!on_disk(cache, &text), "{text} is on the disk");
        }
    }

    #[test]
    fn redirects_a_signed_in_user_of_an_embedded_app_gets_stay_in_memory() {
        let dir = std::env::temp_dir().join(format!("nsh-http-moved-{}", std::process::id()));
        let app = embedded("com.example.moved", CacheLocation::Dir(dir.clone()));
        let cache = dir.join("com.example.moved/http");
        redirects_of_a_signed_in_user_stay_in_memory(&*app, &cache);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn redirects_a_signed_in_user_of_the_own_app_gets_stay_in_memory() {
        redirects_of_a_signed_in_user_stay_in_memory(&*own_app(), &own_cache());
    }

    /// A redirect with credentials takes the place of an older one (which had
    /// expired, say), kept or not: a new run does not find that on the disk.
    #[test]
    fn a_redirect_of_a_signed_in_user_replaces_the_one_on_the_disk() {
        let dir = std::env::temp_dir().join(format!("nsh-http-replaced-{}", std::process::id()));
        let options = CacheOptions::at(CacheLocation::Dir(dir.clone()));
        let app = EmbeddedApp::new(Some("com.example.old"), &options);
        let run = || http_store::configuration(Some(&app)).URLCache().unwrap();
        let cache = run();
        for length in [100, 30_000] {
            let url = NSString::from_str(&format!("https://replaced.example/{length}"));
            let url = NSURL::URLWithString(&url).unwrap();
            let public = NSMutableURLRequest::requestWithURL(&url);
            let private = NSMutableURLRequest::requestWithURL(&url);
            private.setValue_forHTTPHeaderField(
                Some(&NSString::from_str("Bearer x")),
                &NSString::from_str("Authorization"),
            );
            let response = NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
                NSHTTPURLResponse::alloc(),
                &url,
                301,
                None,
                None,
            )
            .unwrap();
            let answer = NSCachedURLResponse::initWithResponse_data(
                NSCachedURLResponse::alloc(),
                &response,
                &NSData::with_bytes(&vec![b'-'; length]),
            );
            let on_the_disk = |expected: bool| {
                let found = || run().cachedResponseForRequest(&public).is_some();
                let start = std::time::Instant::now();
                while found() != expected {
                    assert!(start.elapsed().as_secs() < 20, "{length}: not {expected}");
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            };
            cache.storeCachedResponse_forRequest(&answer, &public);
            on_the_disk(true);
            cache.storeCachedResponse_forRequest(&answer, &private);
            on_the_disk(false);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Images of the process's own app download in the system's shared
    /// session, whose cache its `fetch` uses.
    #[test]
    fn an_image_does_not_put_an_answer_to_a_signed_in_user_on_the_disk() {
        let server = Server::start();
        let app = own_app();
        let token: &[_] = &[("Authorization", "Bearer secret-token")];
        let images = crate::image::transport(http_store::shared_session);
        let image = |path: &str| {
            let image = images.get(Get {
                url: &format!("{}{path}", server.url),
                headers: &[],
                cached: false,
                access: &nsh_engine::Access::all(),
                cancelled: &AtomicBool::new(false),
                progress: &mut |_, _| {},
            });
            image.unwrap().body
        };
        let own = format!("/cached/size/3000/image-{}", std::process::id());
        let body = server.get(&*app, &own, token, true);
        std::thread::sleep(Duration::from_millis(500));
        let sent = server.count();
        assert_eq!(&image(&own)[..], body.as_bytes());
        assert_eq!(server.count(), sent, "sent again");
        let public = format!("/cached/size/3000/public-{}", std::process::id());
        image(&public);
        let cache = own_cache();
        written(&cache, &public);
        assert!(!on_disk(&cache, &own), "on the disk");
    }

    /// The memory of a cache takes the responses that are not to be in its
    /// files: large ones, and many.
    #[test]
    fn large_responses_to_a_signed_in_user_are_cached_too() {
        let server = Server::start();
        let dir = std::env::temp_dir().join(format!("nsh-http-large-{}", std::process::id()));
        let app = embedded("com.example.large", CacheLocation::Dir(dir.clone()));
        let token: &[_] = &[("Authorization", "Bearer secret-token")];
        let many = (0..40).map(|n| format!("/cached/size/300000/{n}"));
        let paths: Vec<_> = many.chain(["/cached/size/900000/0".to_owned()]).collect();
        for path in &paths {
            let sent = server.count();
            for _ in 0..2 {
                server.get(&*app, path, token, true);
            }
            assert_eq!(server.count(), sent + 1, "{path} was sent again at once");
        }
        // And once the bodies are in their files.
        std::thread::sleep(Duration::from_millis(500));
        let sent = server.count();
        for path in &paths {
            assert!(server.get(&*app, path, token, true).starts_with(path));
        }
        assert_eq!(server.count(), sent, "sent again");
        // By the time the last one is written, the others would be.
        let cache = dir.join("com.example.large/http");
        server.get(&*app, "/cached/size/2000/last", &[], true);
        written(&cache, "/cached/size/2000/last");
        assert!(!on_disk(&cache, "/cached/size/300000/"), "on the disk");
        // A larger answer takes the place of the one before.
        let path = &paths[0];
        let old = server.get(&*app, path, token, true).len();
        server.grow.store(300_000, Ordering::Relaxed);
        let request = HttpRequest::get(format!("{}{path}", server.url))
            .header("Authorization", "Bearer secret-token")
            .cache(HttpCache::Reload);
        let new = server.send(&*app, path, request, true).len();
        assert_eq!(new, old + 300_000);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(server.get(&*app, path, token, true).len(), new);
        let _ = std::fs::remove_dir_all(dir);
        // An app that caches nothing on the disk has them, too.
        let app = embedded("com.example.no-disk", CacheLocation::Off);
        server.grow.store(0, Ordering::Relaxed);
        server.get(&*app, path, token, true);
        std::thread::sleep(Duration::from_millis(500));
        let sent = server.count();
        assert_eq!(server.get(&*app, path, token, true).len(), old);
        assert_eq!(server.count(), sent, "sent again");
    }

    /// The URL of a server that hands its one connection to `serve`.
    fn one_connection(serve: impl FnOnce(std::net::TcpStream) + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || serve(listener.accept().unwrap().0));
        url
    }

    /// Longer than [`HEAD_LIMIT`].
    const LATE: Duration = Duration::from_secs(4);

    /// An event stream may be quiet for longer than the head may take.
    #[test]
    fn a_quiet_body_goes_on() {
        let url = one_connection(|mut socket| {
            let request = BufReader::new(socket.try_clone().unwrap()).lines();
            (request.map_while(Result::ok)).find(|line| line.is_empty());
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
            socket.write_all(head.as_bytes()).unwrap();
            socket.write_all(b"a").unwrap();
            std::thread::sleep(LATE);
            socket.write_all(b"b").unwrap();
        });
        let (tx, rx) = channel();
        let _task = network().fetch(
            HttpRequest::get(url),
            Box::new(move |event| drop(tx.send(event))),
        );
        // Nor does the system end it, whose own limit is a minute.
        for reporting in tasks().lock().unwrap().values() {
            if let Some(head) = &reporting.head {
                let request = head.task().originalRequest().unwrap();
                assert!(request.timeoutInterval() > 24.0 * 60.0 * 60.0);
            }
        }
        let mut body = Vec::new();
        loop {
            match rx.recv_timeout(Duration::from_secs(30)).unwrap() {
                FetchEvent::Data(data) => body.extend(data),
                FetchEvent::End => break,
                FetchEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
        assert_eq!(body, b"ab");
    }

    #[test]
    fn a_response_that_does_not_begin_times_out() {
        let (closed_tx, closed) = channel();
        let url = one_connection(move |socket| {
            let lines = BufReader::new(socket).lines();
            let _ = closed_tx.send(lines.map_while(Result::ok).count());
        });
        let (tx, rx) = channel();
        let start = Instant::now();
        let _task = network().fetch(
            HttpRequest::get(url),
            Box::new(move |event| drop(tx.send(event))),
        );
        match rx.recv_timeout(Duration::from_secs(30)).unwrap() {
            FetchEvent::Failed(error) => assert_eq!(error, TIMED_OUT),
            _ => panic!("the response began"),
        }
        assert!(start.elapsed() >= HEAD_LIMIT);
        // The connection went with it.
        closed.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    /// One timer ends them all, each at its own time, and starts again for
    /// a request after the last one.
    #[test]
    fn requests_time_out_one_by_one() {
        let start = || {
            let url = one_connection(|socket| {
                BufReader::new(socket).lines().map_while(Result::ok).count();
            });
            let (tx, rx) = channel();
            let events: FetchEvents = Box::new(move |event| drop(tx.send((event, Instant::now()))));
            let start = Instant::now();
            (network().fetch(HttpRequest::get(url), events), rx, start)
        };
        let took = |(_task, rx, start): (Box<dyn FetchTask>, Receiver<_>, Instant)| {
            let (event, at): (FetchEvent, Instant) =
                rx.recv_timeout(Duration::from_secs(30)).unwrap();
            assert!(matches!(event, FetchEvent::Failed(error) if error == TIMED_OUT));
            assert!(at - start >= HEAD_LIMIT);
            at
        };
        let first = start();
        std::thread::sleep(Duration::from_secs(1));
        let second = start();
        assert!(took(first) < took(second));
        took(start());
    }

    /// The parts of a body put the deadline off: an upload may take longer.
    #[test]
    fn a_long_upload_does_not_time_out() {
        let url = one_connection(|socket| {
            let mut lines = BufReader::new(socket.try_clone().unwrap()).lines();
            // The end of the chunked body.
            lines
                .by_ref()
                .map_while(Result::ok)
                .find(|line| line == "0");
            let answer = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
            (&socket).write_all(answer.as_bytes()).unwrap();
        });
        let mut request = HttpRequest::get(url);
        request.method = "POST".into();
        request.body = HttpBody::Stream;
        let (tx, rx) = channel();
        let mut task = network().fetch(request, Box::new(move |event| drop(tx.send(event))));
        let mut parts = 0;
        loop {
            match rx.recv_timeout(Duration::from_secs(30)).unwrap() {
                FetchEvent::BodyWanted if parts < LATE.as_secs() => {
                    std::thread::sleep(Duration::from_secs(1));
                    parts += 1;
                    task.send(b"part\n".to_vec());
                }
                FetchEvent::BodyWanted => task.finish(),
                FetchEvent::Head(head) => assert_eq!(head.status, 200),
                FetchEvent::End => break,
                FetchEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
    }

    /// Bytes in a file go out with their length, not chunked, one
    /// request after the other; a file that changed fails the request.
    #[test]
    fn pieces_are_sent_at_their_length() {
        use std::io::Read;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let (tx, received) = channel();
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let (mut socket, tx) = (socket.unwrap(), tx.clone());
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(socket.try_clone().unwrap());
                    loop {
                        let (mut length, mut chunked) = (0, false);
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                                return;
                            }
                            let line = line.trim_end().to_ascii_lowercase();
                            if let Some(n) = line.strip_prefix("content-length: ") {
                                length = n.parse().unwrap();
                            }
                            chunked |= line.starts_with("transfer-encoding");
                            if line.is_empty() {
                                break;
                            }
                        }
                        let mut body = Vec::new();
                        let _ = reader.by_ref().take(length).read_to_end(&mut body);
                        let _ = tx.send((length, body, chunked));
                        let answer = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
                        if socket.write_all(answer.as_bytes()).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        let path = std::env::temp_dir().join(format!("nsh-mac-pieces-{}", std::process::id()));
        let bytes: Vec<u8> = (0..3_000_000u32).map(|n| (n / 3) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let file = SourceFile::new(file, "big".into(), Default::default()).unwrap();
        let whole = Pieces::file(file.into(), 0..3_000_000);
        let send = |pieces: Pieces| {
            let mut request = HttpRequest::new("PUT", url.as_str());
            request.body = HttpBody::Pieces(pieces);
            let (tx, rx) = channel();
            let task = network().fetch(request, Box::new(move |event| drop(tx.send(event))));
            (task, rx)
        };
        for _ in 0..3 {
            let (_task, rx) = send(whole.slice(1..2_900_000));
            let (length, body, chunked) = received.recv_timeout(Duration::from_secs(30)).unwrap();
            assert_eq!((length, chunked), (2_899_999, false));
            assert!(body == bytes[1..2_900_000]);
            let head = rx.recv_timeout(Duration::from_secs(30)).unwrap();
            assert!(matches!(head, FetchEvent::Head(head) if head.status == 200));
        }
        // A canceled one lets go of the file, whether it had begun or not.
        let file = SourceFile::new(
            std::fs::File::open(&path).unwrap(),
            "gone".into(),
            Default::default(),
        );
        let file = Arc::new(file.unwrap());
        let quiet = TcpListener::bind("127.0.0.1:0").unwrap();
        for wait in [0, 0, 1, 20, 200] {
            let mut request =
                HttpRequest::new("PUT", format!("http://{}/", quiet.local_addr().unwrap()));
            request.body = HttpBody::Pieces(Pieces::file(file.clone(), 0..3_000_000));
            let task = network().fetch(request, Box::new(|_| {}));
            std::thread::sleep(Duration::from_millis(wait));
            task.cancel();
        }
        let start = Instant::now();
        while Arc::strong_count(&file) > 1 {
            assert!(start.elapsed() < Duration::from_secs(20), "still in use");
            std::thread::sleep(Duration::from_millis(20));
        }
        std::fs::write(&path, b"short").unwrap();
        let (_task, rx) = send(whole);
        match rx.recv_timeout(Duration::from_secs(30)).unwrap() {
            FetchEvent::Failed(why) => {
                assert!(why.contains("`big` changed after it was read"), "{why}");
            }
            _ => panic!("a changed file was sent"),
        }
        std::fs::remove_file(&path).unwrap();
    }

    /// A file of 300 KB.
    fn big_file(name: &str) -> Arc<SourceFile> {
        let path = std::env::temp_dir().join(format!("nsh-mac-{name}-{}", std::process::id()));
        std::fs::write(&path, vec![0; 300_000]).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        Arc::new(SourceFile::new(file, name.into(), Default::default()).unwrap())
    }

    /// Uploads 300 KB, from `file` or as a stream. What sends them holds
    /// `file` until it is through.
    fn upload(url: &str, file: &Arc<SourceFile>, streamed: bool) -> Box<dyn FetchTask> {
        let (mut request, held) = (HttpRequest::new("PUT", url), file.clone());
        if !streamed {
            request.body = HttpBody::Pieces(Pieces::file(held, 0..300_000));
            return network().fetch(request, Box::new(|_| {}));
        }
        request.body = HttpBody::Stream;
        // The thread that writes the body reports, too.
        let mut task = network().fetch(request, Box::new(move |_| _ = &held));
        task.send(vec![0; 300_000]);
        task
    }

    /// Waits until no upload of `file` is under way.
    fn let_go(file: &Arc<SourceFile>, what: &str) {
        let start = Instant::now();
        while Arc::strong_count(file) > 1 {
            assert!(start.elapsed() < Duration::from_secs(10), "kept: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A request that fails or is canceled before it is connected never opens
    /// the stream its body comes from. The body is let go of all the same.
    #[test]
    fn a_body_that_is_never_asked_for_is_let_go() {
        // Nobody listens there any more.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", closed.local_addr().unwrap());
        drop(closed);
        for (streamed, canceled) in [(false, false), (false, true), (true, false), (true, true)] {
            let file = big_file("unsent");
            let mut task = Some(upload(&url, &file, streamed));
            if canceled {
                task.take().unwrap().cancel();
            }
            let_go(&file, &format!("streamed {streamed}, canceled {canceled}"));
        }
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
        let file = big_file("canceled");
        for i in 0..200 {
            let task = upload(&url, &file, i % 2 == 0);
            std::thread::sleep(Duration::from_micros(i % 20 * 20));
            task.cancel();
        }
        let_go(&file, "canceled");
    }
}
