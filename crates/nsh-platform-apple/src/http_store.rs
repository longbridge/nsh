//! What the `NSURLSession`s behind `fetch` keep, and for whom: cookies,
//! credentials and the HTTP cache.
//!
//! The app a runner starts is the process's own, and uses the system's
//! shared stores. An app embedded in another gets stores of its own
//! ([`EmbeddedApp`]): cookies and credentials in memory, and an HTTP cache in
//! its cache directory. Whichever stores they are, a response that belongs to
//! a signed-in user is kept as long as the process runs only ([`MemoryOnly`],
//! and [`GuardedCache`] for redirects).

use std::{
    path::PathBuf,
    ptr,
    sync::{
        Arc, Mutex, MutexGuard, Once, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

use block2::DynBlock;
use dispatch2::{DispatchQoS, DispatchQueue, DispatchTime, GlobalQueueIdentifier};
use nsh_engine::CacheOptions;
use objc2::{
    AnyThread, DefinedClass, Message, define_class, msg_send,
    rc::{Retained, autoreleasepool},
};
use objc2_foundation::{
    NSCachedURLResponse, NSData, NSHTTPCookieStorage, NSHTTPURLResponse, NSObjectProtocol,
    NSString, NSURL, NSURLCache, NSURLCacheStoragePolicy, NSURLRequest, NSURLRequestCachePolicy,
    NSURLResponse, NSURLSession, NSURLSessionConfiguration, NSURLSessionDataTask, ns_string,
};
use rustc_hash::FxHashMap;

use crate::unnamed_files::{UnnamedFiles, aside, pieces};

/// The HTTP cache of an embedded app holds as much as the system's shared
/// one does by default.
const MEMORY_CAPACITY: usize = 512_000;
const DISK_CAPACITY: usize = 20_000_000;

/// What the memory of a cache grows to at most, for responses that are kept
/// there only ([`make_room`]): as much as the disk has. Their bodies are in
/// [`UnnamedFiles`], which count for the cache but take none of the memory.
const MAX_MEMORY_CAPACITY: usize = DISK_CAPACITY;
/// And of a cache without a disk, whose bodies do take memory.
const NO_DISK_MEMORY_CAPACITY: usize = 10_000_000;
/// A body of this size or less is stored as it is.
const SMALL: usize = 1024;
/// How long a received body stays where it is for others to come
/// ([`MemoryOnly::later`]), and how many bytes do at most.
const TOGETHER: Duration = Duration::from_millis(100);
const MAX_WAITING: usize = 250_000;
/// A few large ones may be more: each move is in the way of the requests that
/// are made meanwhile, and it is many small ones that leave the heap larger.
const FEW: usize = 8;
const MAX_WAITING_FEW: usize = 1_000_000;
/// With more a busy device does not get to them.
const TOO_MANY: usize = 4_000_000;
/// The share of its memory an `NSURLCache` gives one response at most: one
/// in so many. A larger one it keeps on the disk only.
const IN_MEMORY: usize = 20;
/// What an entry takes besides its body, at most: the request and the
/// response's head.
const ENTRY_OVERHEAD: usize = 4096;

/// The embedded app a set of stores belongs to. Views running the same app
/// share them, so an app that is closed and opened again is still signed in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EmbeddedApp {
    /// The name of its directories, as its storage's.
    name: String,
    /// Its HTTP cache; `None` in memory only.
    cache: Option<PathBuf>,
}

impl EmbeddedApp {
    /// App `id`, keeping its caches where `cache` says.
    pub fn new(id: Option<&str>, cache: &CacheOptions) -> Self {
        Self {
            name: nsh_engine::app_dir_name(id).to_owned(),
            cache: cache.http_dir(id),
        }
    }
}

/// The configuration of `app`'s sessions (`None`: the process's own app).
/// Sessions share the stores of the configuration they are made with.
pub fn configuration(app: Option<&EmbeddedApp>) -> Retained<NSURLSessionConfiguration> {
    let Some(app) = app else {
        shared_cache_guarded();
        return NSURLSessionConfiguration::defaultSessionConfiguration();
    };
    // Its cookies and credentials are its own; its cache is, too, but in
    // memory only.
    let configuration = NSURLSessionConfiguration::ephemeralSessionConfiguration();
    if let Some(directory) = &app.cache {
        let directory = NSURL::fileURLWithPath_isDirectory(
            &NSString::from_str(&directory.to_string_lossy()),
            true,
        );
        let cookies = configuration.HTTPCookieStorage();
        let cache = GuardedCache::new(MEMORY_CAPACITY, DISK_CAPACITY, Some(&directory), cookies);
        configuration.setURLCache(Some(&cache));
    } else if let Some(cache) = configuration.URLCache() {
        // Public responses have no disk to be on, either.
        cache.setMemoryCapacity(NO_DISK_MEMORY_CAPACITY);
    }
    configuration
}

define_class!(
    /// An HTTP cache that has the redirects a signed-in user got in memory
    /// only. A session stores a permanent one (301, 308) as it arrives, with
    /// the request's headers, and before it asks its delegate; only the cache
    /// can still say where it goes.
    #[unsafe(super(NSURLCache))]
    #[name = "NshUrlCache"]
    #[ivars = Option<Retained<NSHTTPCookieStorage>>]
    struct GuardedCache;

    impl GuardedCache {
        // (Every response that is stored comes here.)
        #[unsafe(method(storeCachedResponse:forRequest:))]
        fn store(&self, proposed: &NSCachedURLResponse, request: &NSURLRequest) {
            let response = proposed.response();
            let private = (status(&response).is_some_and(|status| (300..400).contains(&status))
                && is_signed_in(request, &response, self.ivars().as_deref()))
                .then(|| in_memory(proposed, &proposed.data()));
            if let Some(private) = &private {
                // One from before the sign-in would stay on the disk, and
                // answer again after a restart.
                self.removeCachedResponseForRequest(request);
                if private.data().length() + ENTRY_OVERHEAD > self.memoryCapacity() / IN_MEMORY {
                    // The memory does not take it, and it is not to go elsewhere.
                    return;
                }
            }
            let proposed = private.as_deref().unwrap_or(proposed);
            // SAFETY: the method overridden, with arguments of its types.
            unsafe { msg_send![super(self), storeCachedResponse: proposed, forRequest: request] }
        }
    }
);

impl GuardedCache {
    /// In `directory` (`None`: where the system keeps the shared one), for
    /// sessions that keep their cookies in `cookies`.
    fn new(
        memory: usize,
        disk: usize,
        directory: Option<&NSURL>,
        cookies: Option<Retained<NSHTTPCookieStorage>>,
    ) -> Retained<Self> {
        let this = Self::alloc().set_ivars(cookies);
        // SAFETY: NSURLCache's designated initializer.
        unsafe {
            msg_send![
                super(this),
                initWithMemoryCapacity: memory,
                diskCapacity: disk,
                directoryURL: directory
            ]
        }
    }
}

/// Whether this process is the app's own ([`guard_shared_cache`]).
static OWN_PROCESS: AtomicBool = AtomicBool::new(false);

/// Makes the system's shared cache a [`GuardedCache`], over the same files.
/// For a process that is the app's own, before its first request: a session
/// keeps the cache it was made with. (In a host's process the shared cache is
/// the host's.) It loads the system's HTTP stack, which takes milliseconds,
/// so another thread does it while the app starts.
pub fn guard_shared_cache() {
    OWN_PROCESS.store(true, Ordering::Release);
    ahead(shared_cache_guarded);
}

/// Returns once the shared cache is the one it is to be.
fn shared_cache_guarded() {
    static GUARD: Once = Once::new();
    if !OWN_PROCESS.load(Ordering::Acquire) {
        return;
    }
    GUARD.call_once(|| {
        let shared = NSURLCache::sharedURLCache();
        NSURLCache::setSharedURLCache(&GuardedCache::new(
            shared.memoryCapacity(),
            shared.diskCapacity(),
            None,
            Some(NSHTTPCookieStorage::sharedHTTPCookieStorage()),
        ));
    });
}

/// The system's shared session, which has the shared cache.
pub fn shared_session() -> Retained<NSURLSession> {
    shared_cache_guarded();
    NSURLSession::sharedSession()
}

/// Runs `prepare` on another thread, soon: an app that was just loaded has
/// yet to make its first request, which would wait for it, as would the main
/// thread.
pub fn ahead(prepare: impl FnOnce() + Send + 'static) {
    DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
        DispatchQoS::UserInitiated,
    ))
    .exec_async(move || autoreleasepool(|_| prepare()));
}

/// How much of a response is stored, as far as it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Nothing (`cache: "no-store"`).
    Nothing,
    /// In memory only: the request went with credentials, or the response
    /// sets a cookie. `again`: it can answer another request
    /// ([`Answer::again`]).
    InMemory { again: bool },
    /// What the server allows: it went without.
    Allowed,
    /// Depends on the cookies kept for its URL ([`MemoryOnly::settle`]);
    /// [`MemoryOnly::changes`] as it was made.
    Unknown(u32),
}

/// What the headers of a response say to [`MemoryOnly::settle`].
#[derive(Clone, Copy, Debug)]
pub struct Answer {
    sets_cookie: bool,
    /// Without `Cache-Control: no-store`.
    may_be_stored: bool,
    /// Says how long it is fresh, or how to ask whether it still is. Without
    /// either it is stored, too, but the next request is made anyway.
    again: bool,
}

impl Answer {
    pub fn new(headers: &[(String, String)]) -> Self {
        let mut answer = Self {
            sets_cookie: false,
            may_be_stored: true,
            again: false,
        };
        for (name, value) in headers {
            if name.eq_ignore_ascii_case("set-cookie") {
                answer.sets_cookie = true;
            } else if name.eq_ignore_ascii_case("cache-control") {
                let value = value.to_ascii_lowercase();
                answer.may_be_stored = !value.contains("no-store");
                answer.again |= value.contains("max-age") && !value.contains("max-age=0");
            } else if ["etag", "last-modified", "expires"]
                .iter()
                .any(|says| name.eq_ignore_ascii_case(says))
            {
                answer.again = true;
            }
        }
        answer
    }
}

/// Which responses the sessions of one configuration keep in memory only.
pub struct MemoryOnly {
    /// The stores of the sessions, at hand: asking a session for its
    /// configuration copies it.
    cookies: Option<Retained<NSHTTPCookieStorage>>,
    cache: Option<Retained<NSURLCache>>,
    /// The URLs that have been answered to a signed-in user, by hash. An
    /// entry in memory does not say it is to stay there: a session asks
    /// again about each response it takes from the cache, and what a request
    /// without credentials finds there would be written to the disk.
    urls: Arc<Mutex<Urls>>,
    /// Bodies on their way to `files`.
    waiting: Arc<Mutex<Waiting>>,
    files: Arc<Mutex<UnnamedFiles>>,
    /// Goes up with each response that sets a cookie, or takes one away.
    changes: AtomicU32,
}

#[derive(Default)]
struct Urls {
    last: FxHashMap<usize, Stored>,
    /// What those in `last` take together.
    taken: usize,
    /// The cache was given more memory. It is there for the public responses,
    /// too, so from then on the bodies of all go to [`UnnamedFiles`].
    grown: bool,
}

/// The last answer to a URL.
#[derive(Clone, Copy)]
struct Stored {
    /// Where its body is; 0 if the cache has no memory for it.
    body: usize,
    /// What it takes of the cache's memory; 0 if it answers no other request.
    takes: usize,
    /// Went to no signed-in user: the disk may have it, too.
    public: bool,
    /// The disk may have one from an earlier run.
    earlier: bool,
}

/// The bodies that are still where they were received.
#[derive(Default)]
struct Waiting {
    bodies: Vec<Moving>,
    /// What they take together.
    length: usize,
    /// When they are moved.
    when: Option<When>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum When {
    Later,
    Soon,
    Now,
}

/// A stored response whose body is to move ([`MemoryOnly::later`]).
struct Moving {
    url: usize,
    /// Where its body is, and how long.
    body: usize,
    length: usize,
    cache: Retained<NSURLCache>,
    task: Retained<NSURLSessionDataTask>,
    response: Retained<NSCachedURLResponse>,
}

// SAFETY: `NSURLCache` and `NSURLSessionTask` are thread-safe (documented),
// and an `NSCachedURLResponse` does not change.
unsafe impl Send for Moving {}

impl Moving {
    /// Moves the body to `files`. A cache without a disk gets a copy: a body
    /// was received in a buffer that has room left from growing, up to as
    /// much again.
    fn run(self, urls: &Mutex<Urls>, files: &Mutex<UnnamedFiles>) {
        let received = self.response.data();
        let data = match self.cache.diskCapacity() {
            0 => None,
            _ => lock(files).put(&received).ok(),
        };
        let data = data.unwrap_or_else(|| NSData::from_vec(to_vec(&received)));
        let mut urls = lock(urls);
        // Unless another answer came.
        if let Some(last) = (urls.last.get_mut(&self.url)).filter(|last| last.body == self.body) {
            last.body = address(&data);
            // (The disk has had a public one.)
            let response = in_memory(&self.response, &data);
            (self.cache).storeCachedResponse_forDataTask(&response, &self.task);
        }
    }
}

// SAFETY: `NSHTTPCookieStorage` and `NSURLCache` are thread-safe
// (documented); the rest is behind a lock.
unsafe impl Send for MemoryOnly {}
// SAFETY: as above.
unsafe impl Sync for MemoryOnly {}

/// The one of the process's own app, whose cache is the system's shared one.
static OWN: OnceLock<Arc<MemoryOnly>> = OnceLock::new();

/// Answers `URLSession:dataTask:willCacheResponse:completionHandler:` of an
/// image's task delegate, which is asked in place of its session's.
pub fn store_image(
    session: &NSURLSession,
    task: &NSURLSessionDataTask,
    proposed: &NSCachedURLResponse,
    completion: &DynBlock<dyn Fn(*mut NSCachedURLResponse)>,
) {
    if let Some(delegate) = session.delegate() {
        // An embedded app's session: its delegate knows.
        // SAFETY: the delegates of its backend's sessions have the method.
        let () = unsafe {
            msg_send![
                &*delegate,
                URLSession: session,
                dataTask: task,
                willCacheResponse: proposed,
                completionHandler: completion
            ]
        };
        return;
    }
    // The system's shared session has none, and stores what the server
    // allows, unless `fetch` got it with credentials.
    let response = match OWN.get() {
        Some(own) => own.to_store(task, proposed, Keep::Allowed),
        None => Some(proposed.retain()),
    };
    completion.call((response
        .as_ref()
        .map_or(ptr::null_mut(), |r| Retained::as_ptr(r).cast_mut()),));
}

impl MemoryOnly {
    /// For the sessions of `app`, made with `configuration`.
    pub fn of(app: Option<&EmbeddedApp>, configuration: &NSURLSessionConfiguration) -> Arc<Self> {
        let new = || Arc::new(Self::new(configuration));
        match app {
            Some(_) => new(),
            None => OWN.get_or_init(new).clone(),
        }
    }

    fn new(configuration: &NSURLSessionConfiguration) -> Self {
        Self {
            cookies: configuration.HTTPCookieStorage(),
            cache: configuration.URLCache(),
            urls: Arc::default(),
            files: Arc::default(),
            waiting: Arc::default(),
            changes: AtomicU32::new(0),
        }
    }

    /// Opens the file of the cache, which takes a few milliseconds.
    pub fn open(&self) {
        if let Some(cache) = &self.cache
            && let Some(url) = NSURL::URLWithString(ns_string!("https://localhost/"))
        {
            let _ = cache.cachedResponseForRequest(&NSURLRequest::requestWithURL(&url));
        }
    }

    /// Of a request about to be made with `method` and `headers`, with the
    /// kept cookies if `cookies`; `store`: not `cache: "no-store"`.
    pub fn keep(
        &self,
        method: &str,
        headers: &[(String, String)],
        store: bool,
        cookies: bool,
    ) -> Keep {
        let named = |name: &str| {
            ["authorization", "cookie", "proxy-authorization"]
                .iter()
                .any(|credential| name.eq_ignore_ascii_case(credential))
        };
        if !store {
            Keep::Nothing
        } else if method != "GET" || headers.iter().any(|(name, _)| named(name)) {
            // (The cache keeps answers to GETs only.)
            Keep::InMemory { again: false }
        } else if cookies {
            Keep::Unknown(self.changes.load(Ordering::Relaxed))
        } else {
            Keep::Allowed
        }
    }

    /// A redirect sets a cookie, which the next request goes with.
    pub fn redirected(&self, response: &NSHTTPURLResponse) {
        if (response.valueForHTTPHeaderField(ns_string!("Set-Cookie"))).is_some() {
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// What `keep` comes to, now that `response` starts with `answer`. Called
    /// once the app has the head: it looks at the cookies (a microsecond or
    /// two) while the body is on its way.
    pub fn settle(&self, keep: Keep, response: &NSURLResponse, answer: Answer) -> Keep {
        if answer.sets_cookie {
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
        let in_memory = Keep::InMemory {
            again: answer.again,
        };
        if matches!(status(response), Some(301 | 308)) {
            // The cache has it already ([`GuardedCache`]).
            return Keep::Nothing;
        }
        match keep {
            Keep::Nothing => keep,
            Keep::InMemory { .. } => in_memory,
            _ if answer.sets_cookie => in_memory,
            Keep::Unknown(changes) if answer.may_be_stored => {
                let url = response.URL();
                // Cookies that came or went while it was under way: it may
                // have gone with some that are no longer there.
                let changed = self.changes.load(Ordering::Relaxed) != changes;
                match changed || url.is_none_or(|url| has_cookies(self.cookies.as_deref(), &url)) {
                    true => in_memory,
                    false => Keep::Allowed,
                }
            }
            _ => keep,
        }
    }

    /// What a session stores of `proposed`, the answer of `task`, where
    /// `keep` is what is known. What a request with credentials gets stays in
    /// memory, so neither they nor what they gave access to are written to
    /// its files (an entry keeps the request's headers beside the response).
    pub fn to_store(
        &self,
        task: &NSURLSessionDataTask,
        proposed: &NSCachedURLResponse,
        keep: Keep,
    ) -> Option<Retained<NSCachedURLResponse>> {
        let (signed_in, again) = match keep {
            Keep::Nothing => return None,
            Keep::InMemory { again } => (true, again),
            // (Where the URL is known, its answers have only the memory.)
            Keep::Allowed => (false, true),
            // (An image's: NSH has a cache of its own for those.)
            Keep::Unknown(_) => {
                let cookies = self.cookies.as_deref();
                let signed_in = task
                    .currentRequest()
                    .is_none_or(|request| is_signed_in(&request, &proposed.response(), cookies));
                (signed_in, false)
            }
        };
        let mut urls = lock(&self.urls);
        if !signed_in && urls.last.is_empty() {
            return Some(proposed.retain());
        }
        // (The request's, too, but that would be copied to be looked at.)
        let url = proposed.response().URL()?.hash();
        let last = urls.last.get(&url).copied();
        let public = !signed_in && last.is_none_or(|last| last.public);
        if public && !urls.grown {
            return Some(proposed.retain());
        }
        let cache = self.cache.as_ref()?;
        let data = proposed.data();
        let body = address(&data);
        let at_once = |data: &NSData| match public {
            true => proposed.retain(),
            false => in_memory(proposed, data),
        };
        let small = data.length() <= SMALL;
        if public && small {
            // (One on its way to its place must not come after it.)
            urls.last.entry(url).and_modify(|last| last.body = 0);
            return Some(at_once(&data));
        }
        if let Some(last) = last
            && last.body == body
        {
            // It comes from the cache.
            if !public && last.public {
                // The same body, now an answer to a signed-in user.
                let private = Stored {
                    public,
                    earlier: false,
                    ..last
                };
                urls.last.insert(url, private);
                cache.removeCachedResponseForDataTask(task);
            }
            let response = at_once(&data);
            // It may have a new head, from the server.
            let mut waiting = lock(&self.waiting);
            let moving = (waiting.bodies.iter_mut().rev()).find(|moving| moving.body == body);
            if let Some(moving) = moving {
                moving.response = response.clone();
            }
            return Some(response);
        }
        let most = match cache.diskCapacity() {
            0 => NO_DISK_MEMORY_CAPACITY,
            _ => MAX_MEMORY_CAPACITY,
        };
        let takes = data.length() + ENTRY_OVERHEAD;
        let takes = match again && takes <= most / IN_MEMORY {
            true => takes,
            false => 0,
        };
        urls.taken = urls.taken + takes - last.map_or(0, |last| last.takes);
        let all = urls.taken.saturating_mul(2).min(most);
        let capacity = make_room(cache, takes, all, &mut urls.grown);
        let kept = data.length() <= capacity / IN_MEMORY;
        // An entry in memory does not replace one on the disk, which would
        // answer again once the memory's is gone. From then on, none of the
        // URL is written there. One from an earlier run is no longer fresh if
        // the request went to the server, or answered it, unless the request
        // was not to have it.
        let earlier = last.is_none_or(|last| last.earlier);
        let remove = !public
            && (!kept || last.is_some_and(|last| last.public) || earlier && overrides_cache(task));
        let stored = Stored {
            body: if kept { body } else { 0 },
            takes,
            public,
            earlier: earlier && !remove,
        };
        urls.last.insert(url, stored);
        if remove {
            cache.removeCachedResponseForDataTask(task);
        }
        if kept && !small {
            let response = at_once(&data);
            drop(urls);
            self.later(Moving {
                url,
                body,
                length: data.length(),
                cache: cache.retain(),
                task: task.retain(),
                response: response.clone(),
            });
            return Some(response);
        }
        // (The disk may still take a public one.)
        (kept || public).then(|| at_once(&data))
    }

    /// Has the body of `response`, which was just stored, moved out of the
    /// process's memory. Some time later and together with others, as the
    /// system writes what goes to the disk: the next request would be slower.
    fn later(&self, moving: Moving) {
        let mut waiting = lock(&self.waiting);
        waiting.length += moving.length;
        waiting.bodies.push(moving);
        let when = match (waiting.length, waiting.bodies.len()) {
            (0..=MAX_WAITING, _) | (0..=MAX_WAITING_FEW, 0..FEW) => When::Later,
            (length, _) if length > TOO_MANY => When::Now,
            _ => When::Soon,
        };
        if waiting.when.is_some_and(|before| before >= when) {
            return;
        }
        waiting.when = Some(when);
        drop(waiting);
        let (waiting, urls, files) = (self.waiting.clone(), self.urls.clone(), self.files.clone());
        let all = move || {
            let bodies = std::mem::take(&mut *lock(&waiting)).bodies;
            for moving in bodies {
                autoreleasepool(|_| moving.run(&urls, &files));
            }
        };
        match when {
            When::Later => {
                let at = DispatchTime::NOW.time(TOGETHER.as_nanos() as i64);
                let _ = aside().after(at, all);
            }
            When::Soon => aside().exec_async(all),
            When::Now => ahead(all),
        }
    }
}

/// The status of `response`, if it is an HTTP one.
fn status(response: &NSURLResponse) -> Option<isize> {
    (response.downcast_ref::<NSHTTPURLResponse>()).map(|http| http.statusCode())
}

/// Whether `request` went with credentials, those kept in `cookies` included,
/// or `response` sets a cookie.
fn is_signed_in(
    request: &NSURLRequest,
    response: &NSURLResponse,
    cookies: Option<&NSHTTPCookieStorage>,
) -> bool {
    let named = [
        ns_string!("Authorization"),
        ns_string!("Cookie"),
        ns_string!("Proxy-Authorization"),
    ];
    named
        .iter()
        .any(|name| request.valueForHTTPHeaderField(name).is_some())
        // The session adds the cookies it keeps without showing them.
        || (request.HTTPShouldHandleCookies()
            && request.URL().is_some_and(|url| has_cookies(cookies, &url)))
        || (response.downcast_ref::<NSHTTPURLResponse>()).is_some_and(|http| {
            http.valueForHTTPHeaderField(ns_string!("Set-Cookie"))
                .is_some()
        })
}

/// Whether `cookies` has any for `url`.
fn has_cookies(cookies: Option<&NSHTTPCookieStorage>, url: &NSURL) -> bool {
    cookies
        .and_then(|cookies| cookies.cookiesForURL(url))
        .is_some_and(|cookies| !cookies.is_empty())
}

/// Lets `cache` keep a response that takes `takes` in memory, and `all` of
/// them. It would keep larger ones, and those there is no more room for, on
/// the disk, where these are not to be. The cache of an app with little of
/// them stays as it is. Returns its capacity.
fn make_room(cache: &NSURLCache, takes: usize, all: usize, grown: &mut bool) -> usize {
    let capacity = cache.memoryCapacity();
    let room = (takes * IN_MEMORY).max(all);
    // (With no memory at all, it is not to keep any.)
    if !(1..room).contains(&capacity) {
        return capacity;
    }
    cache.setMemoryCapacity(room);
    *grown = true;
    room
}

/// Whether `task` was to go to the server whatever the cache has.
fn overrides_cache(task: &NSURLSessionDataTask) -> bool {
    (task.currentRequest()).is_none_or(|request| {
        request.cachePolicy() != NSURLRequestCachePolicy::UseProtocolCachePolicy
    })
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

/// The bytes of `data`, which may be in pieces: asking for its `bytes` would
/// put them together in a copy of its own first.
pub fn to_vec(data: &NSData) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(data.length());
    pieces(data, |piece, _| {
        bytes.extend_from_slice(piece);
        true
    });
    bytes
}

/// Where the bytes of `data` start. A body that was just received is in
/// pieces, which asking for its `bytes` would put together: for a large one
/// that takes a tenth of the request's time.
fn address(data: &NSData) -> usize {
    let mut at = 0;
    pieces(data, |piece, _| {
        at = piece.as_ptr() as usize;
        false
    });
    at
}

/// `proposed` with `data` for its body, to be stored in memory only.
fn in_memory(proposed: &NSCachedURLResponse, data: &NSData) -> Retained<NSCachedURLResponse> {
    with_body(proposed, data, NSURLCacheStoragePolicy::AllowedInMemoryOnly)
}

/// `proposed` with `data` for its body, to be stored as `policy` says.
fn with_body(
    proposed: &NSCachedURLResponse,
    data: &NSData,
    policy: NSURLCacheStoragePolicy,
) -> Retained<NSCachedURLResponse> {
    // SAFETY: `userInfo` is the one the response came with.
    unsafe {
        NSCachedURLResponse::initWithResponse_data_userInfo_storagePolicy(
            NSCachedURLResponse::alloc(),
            &proposed.response(),
            data,
            proposed.userInfo().as_deref(),
            policy,
        )
    }
}
