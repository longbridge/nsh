//! What the `NSURLSession`s behind `fetch` keep, and for whom: cookies,
//! credentials and the HTTP cache.
//!
//! The app a runner starts is the process's own, and uses the system's
//! shared stores. An app embedded in another gets stores of its own
//! ([`EmbeddedApp`]): cookies and credentials in memory, and an HTTP cache in
//! its cache directory. Whichever stores they are, a response that belongs to
//! a signed-in user is kept in memory only ([`MemoryOnly`]).

use std::{
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

use dispatch2::{DispatchQoS, DispatchQueue, GlobalQueueIdentifier};
use nsh_engine::CacheOptions;
use objc2::{
    AnyThread, Message,
    rc::{Retained, autoreleasepool},
};
use objc2_foundation::{
    NSCachedURLResponse, NSData, NSHTTPCookieStorage, NSHTTPURLResponse, NSObjectProtocol,
    NSString, NSURL, NSURLCache, NSURLCacheStoragePolicy, NSURLRequest, NSURLSessionConfiguration,
    NSURLSessionDataTask, NSURLSessionTask, ns_string,
};
use rustc_hash::FxHashMap;

/// The HTTP cache of an embedded app holds as much as the system's shared
/// one does by default.
const MEMORY_CAPACITY: usize = 512_000;
const DISK_CAPACITY: usize = 20_000_000;

/// What the memory of a cache grows to at most, for responses that are kept
/// there only ([`make_room`]): with it, one may be as large as on
/// the disk.
const MAX_MEMORY_CAPACITY: usize = DISK_CAPACITY;
/// And for many of them, none of which needs as much.
const MANY_MEMORY_CAPACITY: usize = MAX_MEMORY_CAPACITY / 2;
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
        return NSURLSessionConfiguration::defaultSessionConfiguration();
    };
    // Its cookies and credentials are its own; its cache is, too, but in
    // memory only.
    let configuration = NSURLSessionConfiguration::ephemeralSessionConfiguration();
    if let Some(directory) = &app.cache {
        let cache = NSURLCache::initWithMemoryCapacity_diskCapacity_directoryURL(
            NSURLCache::alloc(),
            MEMORY_CAPACITY,
            DISK_CAPACITY,
            Some(&NSURL::fileURLWithPath_isDirectory(
                &NSString::from_str(&directory.to_string_lossy()),
                true,
            )),
        );
        configuration.setURLCache(Some(&cache));
    } else if let Some(cache) = configuration.URLCache() {
        // Public responses have no disk to be on, either.
        cache.setMemoryCapacity(MANY_MEMORY_CAPACITY);
    }
    configuration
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
    urls: Mutex<Urls>,
    /// Goes up with each response that sets a cookie, or takes one away.
    changes: AtomicU32,
}

#[derive(Default)]
struct Urls {
    last: FxHashMap<usize, Stored>,
    /// What those in `last` take together.
    taken: usize,
}

/// The last answer to a URL.
#[derive(Default, Clone, Copy)]
struct Stored {
    /// Where its body is.
    body: usize,
    /// What it takes of the cache's memory; 0 if it answers no other request.
    takes: usize,
}

// SAFETY: `NSHTTPCookieStorage` and `NSURLCache` are thread-safe
// (documented); the rest is behind a lock.
unsafe impl Send for MemoryOnly {}
// SAFETY: as above.
unsafe impl Sync for MemoryOnly {}

impl MemoryOnly {
    /// For the sessions made with `configuration`.
    pub fn new(configuration: &NSURLSessionConfiguration) -> Self {
        Self {
            cookies: configuration.HTTPCookieStorage(),
            cache: configuration.URLCache(),
            urls: Mutex::default(),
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

    /// What `keep` comes to, now that the response to `task` starts with
    /// `answer`. Called once the app has the head: it looks at the cookies (a
    /// microsecond or two) while the body is on its way.
    pub fn settle(&self, keep: Keep, task: &NSURLSessionTask, answer: Answer) -> Keep {
        if answer.sets_cookie {
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
        let in_memory = Keep::InMemory {
            again: answer.again,
        };
        match keep {
            Keep::Nothing => keep,
            Keep::InMemory { .. } => in_memory,
            _ if answer.sets_cookie => in_memory,
            Keep::Unknown(changes) if answer.may_be_stored => {
                let url = task.currentRequest().and_then(|request| request.URL());
                // Cookies that came or went while it was under way: it may
                // have gone with some that are no longer there.
                let changed = self.changes.load(Ordering::Relaxed) != changes;
                match changed || url.is_none_or(|url| self.has_cookies(&url)) {
                    true => in_memory,
                    false => Keep::Allowed,
                }
            }
            _ => keep,
        }
    }

    /// Whether cookies are kept for `url`.
    fn has_cookies(&self, url: &NSURL) -> bool {
        (self.cookies.as_ref())
            .and_then(|cookies| cookies.cookiesForURL(url))
            .is_some_and(|cookies| !cookies.is_empty())
    }

    /// What a session stores of `proposed`, the answer of `task`, where
    /// `keep` is what is known. What a request with credentials gets stays in
    /// memory, so neither they nor what they gave access to are written to
    /// the disk (an entry keeps the request's headers beside the response).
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
            Keep::Unknown(_) => (self.is_signed_in(task, proposed), false),
        };
        // (A task without a URL has no answer.)
        let url = || Some(task.currentRequest()?.URL()?.hash());
        let mut urls = self.urls.lock().unwrap_or_else(|e| e.into_inner());
        if !signed_in && (urls.last.is_empty() || !urls.last.contains_key(&url()?)) {
            return Some(proposed.retain());
        }
        let cache = self.cache.as_ref()?;
        let data = proposed.data();
        let takes = data.length() + ENTRY_OVERHEAD;
        let takes = match again && takes <= MAX_MEMORY_CAPACITY / IN_MEMORY {
            true => takes,
            false => 0,
        };
        let url = url()?;
        let last = urls.last.insert(url, Stored { body: 0, takes });
        urls.taken = urls.taken + takes - last.map_or(0, |last| last.takes);
        let capacity = make_room(cache, takes, urls.taken);
        // An entry in memory does not replace one on the disk, which would
        // answer again once the memory's is gone. From then on, none of the
        // URL is written there.
        let kept = data.length() <= capacity / IN_MEMORY;
        if last.is_none() || !kept {
            cache.removeCachedResponseForDataTask(task);
        }
        // What it would not keep in memory need not be copied for it.
        if !kept {
            return None;
        }
        // SAFETY: only its address is taken.
        let body = |data: &NSData| unsafe { data.as_bytes_unchecked() }.as_ptr() as usize;
        let data = match last {
            // It comes from the cache.
            Some(last) if last.body == body(&data) => data,
            // It was received in a buffer that has room left from growing, up
            // to as much again. The copy has none.
            _ if data.length() > MEMORY_CAPACITY / IN_MEMORY => NSData::from_vec(data.to_vec()),
            _ => data,
        };
        urls.last.insert(
            url,
            Stored {
                body: body(&data),
                takes,
            },
        );
        Some(in_memory(proposed, &data))
    }

    /// Whether `task`'s request went with credentials, or was answered with
    /// a cookie: asked of the task itself.
    fn is_signed_in(&self, task: &NSURLSessionDataTask, proposed: &NSCachedURLResponse) -> bool {
        let Some(request) = task.currentRequest() else {
            return true;
        };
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
                && request.URL().is_some_and(|url| self.has_cookies(&url)))
            || (proposed.response().downcast_ref::<NSHTTPURLResponse>()).is_some_and(|http| {
                http.valueForHTTPHeaderField(ns_string!("Set-Cookie"))
                    .is_some()
            })
    }
}

/// Lets `cache` keep a response that takes `takes` in memory, one of `all`
/// together. It would keep larger ones, and those there is no more room for,
/// on the disk, where these are not to be. `all` have half of its memory; the
/// cache of an app with little of them stays as it is. Returns its capacity.
fn make_room(cache: &NSURLCache, takes: usize, all: usize) -> usize {
    let capacity = cache.memoryCapacity();
    let room = (takes * IN_MEMORY).max((all * 2).min(MANY_MEMORY_CAPACITY));
    // (With no memory at all, it is not to keep any.)
    if !(1..room).contains(&capacity) {
        return capacity;
    }
    cache.setMemoryCapacity(room);
    room
}

/// `proposed` with `data` for its body, to be stored in memory only.
fn in_memory(proposed: &NSCachedURLResponse, data: &NSData) -> Retained<NSCachedURLResponse> {
    // SAFETY: `userInfo` is the one the response came with.
    unsafe {
        NSCachedURLResponse::initWithResponse_data_userInfo_storagePolicy(
            NSCachedURLResponse::alloc(),
            &proposed.response(),
            data,
            proposed.userInfo().as_deref(),
            NSURLCacheStoragePolicy::AllowedInMemoryOnly,
        )
    }
}
