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

use nsh_engine::CacheOptions;
use objc2::{
    AnyThread, Message,
    rc::{Retained, autoreleasepool},
};
use objc2_foundation::{
    NSCachedURLResponse, NSHTTPCookieStorage, NSHTTPURLResponse, NSObjectProtocol, NSString, NSURL,
    NSURLCache, NSURLCacheStoragePolicy, NSURLRequest, NSURLSessionConfiguration,
    NSURLSessionDataTask, NSURLSessionTask, ns_string,
};
use rustc_hash::FxHashSet;

/// The HTTP cache of an embedded app holds as much as the system's shared
/// one does by default.
const MEMORY_CAPACITY: usize = 512_000;
const DISK_CAPACITY: usize = 20_000_000;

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
        open_ahead(cache);
    }
    configuration
}

/// Opens the file of `cache` on a thread of its own: the first request to
/// look for an answer in it would wait for that. The app was just loaded,
/// and has not made one yet.
fn open_ahead(cache: Retained<NSURLCache>) {
    struct Opened(Retained<NSURLCache>);
    // SAFETY: `NSURLCache` is thread-safe (documented).
    unsafe impl Send for Opened {}
    let opened = Opened(cache);
    let thread = std::thread::Builder::new().name("nsh-http-cache".into());
    // Without a thread, the first request opens it.
    let _ = thread.spawn(move || {
        let opened = opened;
        autoreleasepool(|_| {
            if let Some(url) = NSURL::URLWithString(ns_string!("https://localhost/")) {
                let request = NSURLRequest::requestWithURL(&url);
                let _ = opened.0.cachedResponseForRequest(&request);
            }
        });
    });
}

/// How much of a response is stored, as far as it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Nothing (`cache: "no-store"`).
    Nothing,
    /// In memory only: the request went with credentials, or the response
    /// sets a cookie.
    InMemory,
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
}

impl Answer {
    pub fn new(headers: &[(String, String)]) -> Self {
        let mut answer = Self {
            sets_cookie: false,
            may_be_stored: true,
        };
        for (name, value) in headers {
            if name.eq_ignore_ascii_case("set-cookie") {
                answer.sets_cookie = true;
            } else if name.eq_ignore_ascii_case("cache-control") {
                answer.may_be_stored = !value.to_ascii_lowercase().contains("no-store");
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
    /// Hashes of the URLs that have been answered to a signed-in user. An
    /// entry in memory does not say it is to stay there: a session asks
    /// again about each response it takes from the cache, and what a request
    /// without credentials finds there would be written to the disk.
    urls: Mutex<FxHashSet<usize>>,
    /// Goes up with each response that sets a cookie, or takes one away.
    changes: AtomicU32,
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
            Keep::InMemory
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
        match keep {
            Keep::Nothing => keep,
            _ if answer.sets_cookie => Keep::InMemory,
            Keep::Unknown(changes) if answer.may_be_stored => {
                let url = task.currentRequest().and_then(|request| request.URL());
                // Cookies that came or went while it was under way: it may
                // have gone with some that are no longer there.
                let changed = self.changes.load(Ordering::Relaxed) != changes;
                match changed || url.is_none_or(|url| self.has_cookies(&url)) {
                    true => Keep::InMemory,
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
        let signed_in = match keep {
            Keep::Nothing => return None,
            Keep::InMemory => true,
            Keep::Allowed => false,
            Keep::Unknown(_) => self.is_signed_in(task, proposed),
        };
        let url = || task.currentRequest().and_then(|request| request.URL());
        let mut urls = self.urls.lock().unwrap_or_else(|e| e.into_inner());
        let known = if signed_in {
            url().is_some_and(|url| !urls.insert(url.hash()))
        } else if urls.is_empty() || url().is_some_and(|url| !urls.contains(&url.hash())) {
            return Some(proposed.retain());
        } else {
            true
        };
        drop(urls);
        // An entry in memory does not replace one on the disk, which would
        // answer again once the memory's is gone. From then on, none of the
        // URL is written there.
        if !known && let Some(cache) = &self.cache {
            cache.removeCachedResponseForDataTask(task);
        }
        Some(in_memory(proposed))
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

/// `proposed`, to be stored in memory only.
fn in_memory(proposed: &NSCachedURLResponse) -> Retained<NSCachedURLResponse> {
    // SAFETY: `userInfo` is the one the response came with.
    unsafe {
        NSCachedURLResponse::initWithResponse_data_userInfo_storagePolicy(
            NSCachedURLResponse::alloc(),
            &proposed.response(),
            &proposed.data(),
            proposed.userInfo().as_deref(),
            NSURLCacheStoragePolicy::AllowedInMemoryOnly,
        )
    }
}
