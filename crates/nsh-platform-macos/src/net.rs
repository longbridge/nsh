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
    ptr::NonNull,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
        mpsc::{Sender, channel},
    },
};

use nsh_core::image::loader::Transport;
use nsh_engine::{
    FetchEvent, FetchEvents, FetchTask, HttpBody, HttpCache, HttpHead, HttpRequest, Network,
};
use nsh_platform_apple::http_store::{self, Answer, EmbeddedApp, Keep, MemoryOnly};
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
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

/// A task: its session's number ([`Session`]) and, as those repeat from one
/// session to the next, its identifier.
type TaskKey = (u32, usize);

/// A task under way: what the delegate reports to, and how much of its
/// response is stored.
struct Reporting {
    events: FetchEvents,
    keep: Keep,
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
    let key = (session, task.taskIdentifier());
    let mut tasks = tasks().lock().expect("tasks");
    let done = matches!(event, FetchEvent::End | FetchEvent::Failed(_));
    if let Some(task) = tasks.get_mut(&key) {
        (task.events)(event);
    }
    if done {
        tasks.remove(&key);
    }
}

struct UrlSessionNetwork {
    /// Follows redirects (the default for `fetch`).
    follow: Session,
    /// Stops at redirects (`redirect: "manual"`).
    manual: Session,
    /// What both store.
    memory_only: Arc<MemoryOnly>,
    /// Whether it is an embedded app's.
    embedded: bool,
}

/// A session and its number.
struct Session {
    session: Retained<NSURLSession>,
    number: u32,
}

// SAFETY: NSURLSession is thread-safe (documented); the sessions are never
// mutated after creation.
unsafe impl Send for UrlSessionNetwork {}
// SAFETY: as above.
unsafe impl Sync for UrlSessionNetwork {}

impl UrlSessionNetwork {
    /// The stack of embedded app `app` (`None`: the process's own).
    fn new(app: Option<&EmbeddedApp>) -> Self {
        static SESSIONS: AtomicU32 = AtomicU32::new(0);
        let configuration = http_store::configuration(app);
        let memory_only = Arc::new(MemoryOnly::new(&configuration));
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
            embedded: app.is_some(),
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
        self.embedded
            .then(|| crate::image::transport(self.follow.session.clone()))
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
        // `GET` is what a request is made with.
        if request.method != "GET" {
            ns.setHTTPMethod(&NSString::from_str(&request.method));
        }
        ns.setCachePolicy(cache_policy(request.cache));
        if !cookies {
            ns.setHTTPShouldHandleCookies(false);
        }
        for (name, value) in &request.headers {
            ns.addValue_forHTTPHeaderField(&NSString::from_str(value), &NSString::from_str(name));
        }
        let mut writer = None;
        match &request.body {
            HttpBody::Empty => {}
            HttpBody::Bytes(bytes) => ns.setHTTPBody(Some(&NSData::with_bytes(bytes))),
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
        let session = match request.follow_redirects {
            true => &self.follow,
            false => &self.manual,
        };
        let task = session.session.dataTaskWithRequest(&ns);
        let key = (session.number, task.taskIdentifier());
        let store = request.cache != HttpCache::NoStore;
        let keep = (self.memory_only).keep(&request.method, &request.headers, store, cookies);
        // The thread that writes a streamed body reports, too.
        let writer = writer.map(|output| {
            let shared = Arc::new(Mutex::new(std::mem::replace(&mut events, Box::new(|_| {}))));
            let reported = shared.clone();
            events = Box::new(move |e| (reported.lock().expect("events"))(e));
            (output, shared)
        });
        // Registered before the task starts: the delegate may report at once.
        (tasks().lock().expect("tasks")).insert(key, Reporting { events, keep });
        let body = writer.map(|(output, events)| {
            let (tx, rx) = channel::<Option<Vec<u8>>>();
            let output = Output(output);
            std::thread::Builder::new()
                .name("nsh-net-body".into())
                .spawn(move || write_body(&output, &rx, &events))
                .expect("body thread");
            tx
        });
        task.resume();
        Box::new(Task { task, key, body })
    }
}

/// The output of a bound pair, written on the body's thread only.
struct Output(Retained<NSOutputStream>);

// SAFETY: the stream is used by one thread at a time (made on the engine
// thread, then only touched by the body thread).
unsafe impl Send for Output {}

/// Writes the chunks of a streamed body as JS hands them over, asking for
/// each; closes the stream at the end (or when the request is gone).
fn write_body(
    output: &Output,
    chunks: &std::sync::mpsc::Receiver<Option<Vec<u8>>>,
    events: &Mutex<FetchEvents>,
) {
    let stream = &output.0;
    stream.open();
    'chunks: loop {
        (events.lock().expect("events"))(FetchEvent::BodyWanted);
        let Ok(Some(chunk)) = chunks.recv() else {
            break;
        };
        let mut at = 0;
        while at < chunk.len() {
            let rest = &chunk[at..];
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

/// The head of an HTTP response.
fn head(response: &NSURLResponse, requested: Option<Retained<NSURL>>) -> Result<HttpHead, String> {
    let Some(http) = response.downcast_ref::<NSHTTPURLResponse>() else {
        return Err("not an HTTP response".to_owned());
    };
    let url = response.URL();
    let redirected = (requested.as_ref().zip(url.as_ref())).is_some_and(|(r, url)| r != url);
    let url = url
        .or(requested)
        .and_then(|url| url.absoluteString())
        .map(|url| url.to_string())
        .unwrap_or_default();
    let (keys, values) = http.allHeaderFields().to_vecs();
    let headers = keys
        .iter()
        .zip(values.iter())
        .filter_map(|(k, v)| {
            let k = k.downcast_ref::<NSString>()?;
            let v = v.downcast_ref::<NSString>()?;
            Some((k.to_string(), v.to_string()))
        })
        .collect();
    Ok(HttpHead {
        status: http.statusCode() as u16,
        // HTTP/2 and 3 have no reason phrases; browsers report "" too.
        status_text: String::new(),
        redirected,
        url,
        headers,
    })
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
            _task: &NSURLSessionTask,
            response: &NSHTTPURLResponse,
            request: &NSURLRequest,
            completion: &block2::DynBlock<dyn Fn(*mut NSURLRequest)>,
        ) {
            let next = if self.ivars().follow {
                self.ivars().memory_only.redirected(response);
                request as *const NSURLRequest as *mut NSURLRequest
            } else {
                std::ptr::null_mut()
            };
            completion.call((next,));
        }

        #[unsafe(method(URLSession:task:needNewBodyStream:))]
        fn need_new_body_stream(
            &self,
            _session: &NSURLSession,
            _task: &NSURLSessionTask,
            completion: &block2::DynBlock<dyn Fn(*mut NSInputStream)>,
        ) {
            // A streamed body cannot be sent again (after an authentication
            // challenge or a 307 / 308): the task fails.
            completion.call((std::ptr::null_mut(),));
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
            match head(response, requested(task)) {
                Ok(head) => {
                    let answer = Answer::new(&head.headers);
                    report(self.ivars().session, task, FetchEvent::Head(head));
                    completion.call((NSURLSessionResponseDisposition::Allow,));
                    self.settle(task, answer);
                }
                Err(e) => {
                    report(self.ivars().session, task, FetchEvent::Failed(e));
                    completion.call((NSURLSessionResponseDisposition::Cancel,));
                }
            }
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
            report(self.ivars().session, task, FetchEvent::Data(data.to_vec()));
        }
    }
);

impl Delegate {
    /// Settles how much of `task`'s response is stored.
    fn settle(&self, task: &NSURLSessionTask, answer: Answer) {
        let key = (self.ivars().session, task.taskIdentifier());
        let known = |keep: Option<Keep>| {
            let mut tasks = tasks().lock().expect("tasks");
            let task = tasks.get_mut(&key)?;
            task.keep = keep.unwrap_or(task.keep);
            Some(task.keep)
        };
        // Not under the lock: it asks the cookies.
        if let Some(keep) = known(None) {
            known(Some(self.ivars().memory_only.settle(keep, task, answer)));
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
        sync::atomic::{AtomicBool, AtomicUsize},
        time::{Duration, Instant},
    };

    use nsh_core::image::loader::Get;
    use nsh_engine::{CacheLocation, CacheOptions};

    use super::*;

    /// A server on this machine that answers every request with the `Cookie`
    /// it came with; `/set/<name>` sets a cookie, and `/cached/…` may be
    /// cached.
    struct Server {
        url: String,
        /// Requests answered.
        count: Arc<AtomicUsize>,
    }

    impl Server {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let count = Arc::new(AtomicUsize::new(0));
            let counter = count.clone();
            std::thread::spawn(move || {
                for socket in listener.incoming() {
                    let counter = counter.clone();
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
                            let body = format!("{path} [{cookie}]");
                            let mut head = format!("Content-Length: {}\r\n", body.len());
                            if let Some(name) = path.strip_prefix("/set/") {
                                head += &format!("Set-Cookie: {name}=1; Path=/\r\n");
                            }
                            if path.starts_with("/cached/") {
                                head += "Cache-Control: max-age=600\r\n";
                            }
                            let answer = format!("HTTP/1.1 200 OK\r\n{head}\r\n{body}");
                            if socket.write_all(answer.as_bytes()).is_err() {
                                break;
                            }
                        }
                    });
                }
            });
            Self { url, count }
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

    #[test]
    fn an_embedded_app_keeps_its_cookies_to_itself() {
        let server = Server::start();
        let host = network();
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
        assert!(network().image_transport().is_none());
    }

    /// What a response is known to be allowed when its head arrives.
    #[test]
    fn credentials_settle_how_much_of_a_response_is_stored() {
        let stores = MemoryOnly::new(&http_store::configuration(None));
        let header = |name: &str| [(name.to_owned(), "x".to_owned())];
        let url = NSURL::URLWithString(&NSString::from_str("https://settle.example/")).unwrap();
        let task = NSURLSession::sharedSession().dataTaskWithURL(&url);
        let plain = Answer::new(&[]);
        let signs_in = Answer::new(&header("set-cookie"));
        let made = |headers: &[_], store, cookies| stores.keep("GET", headers, store, cookies);

        let keep = made(&[], true, true);
        assert_eq!(stores.settle(keep, &task, plain), Keep::Allowed);
        assert_eq!(made(&header("authorization"), true, false), Keep::InMemory);
        assert_eq!(made(&[], true, false), Keep::Allowed);
        assert_eq!(made(&header("Cookie"), false, true), Keep::Nothing);
        assert_eq!(stores.settle(Keep::Nothing, &task, signs_in), Keep::Nothing);
        assert_eq!(
            stores.settle(Keep::Allowed, &task, signs_in),
            Keep::InMemory
        );
        // Another response signed the user in or out while it was under way.
        assert_eq!(stores.settle(keep, &task, plain), Keep::InMemory);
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

    #[test]
    fn what_a_signed_in_user_gets_is_cached_in_memory_only() {
        let server = Server::start();
        let dir = std::env::temp_dir().join(format!("nsh-http-{}", std::process::id()));
        let app = embedded("com.example.disk", CacheLocation::Dir(dir.clone()));
        let cache = dir.join("com.example.disk/http");
        let written = |text: &str| {
            let deadline = Instant::now() + Duration::from_secs(30);
            while !on_disk(&cache, text) {
                assert!(Instant::now() < deadline, "{text} is not on the disk");
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let token: &[_] = &[("Authorization", "Bearer secret-token")];
        let named: &[_] = &[("Cookie", "named=1")];
        server.get(&*app, "/cached/account", token, true);
        server.get(&*app, "/cached/named", named, true);
        server.get(&*app, "/cached/news", &[], true);
        written("/cached/news");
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
        // CFNetwork writes entries together, some time later: by the time
        // this one is there, so would the others be.
        server.get(&*app, "/cached/last", &[], false);
        written("/cached/last");
        std::thread::sleep(Duration::from_millis(500));
        for text in ["secret-token", "/cached/account", "named=1", "sid=1"] {
            assert!(!on_disk(&cache, text), "{text} is on the disk");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
