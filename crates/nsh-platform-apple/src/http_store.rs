//! What the `NSURLSession`s behind `fetch` keep, and for whom: cookies,
//! credentials and the HTTP cache.
//!
//! The app a runner starts is the process's own, and uses the system's
//! shared stores. An app embedded in another gets stores of its own
//! ([`EmbeddedApp`]): cookies and credentials in memory, and an HTTP cache in
//! its cache directory. Whichever stores they are, a response that belongs to
//! a signed-in user is kept in memory only ([`MemoryOnly`]).

use std::{path::PathBuf, sync::Mutex};

use nsh_engine::CacheOptions;
use objc2::{
    AnyThread, Message,
    rc::{Retained, autoreleasepool},
};
use objc2_foundation::{
    NSCachedURLResponse, NSHTTPCookieStorage, NSHTTPURLResponse, NSObjectProtocol, NSString, NSURL,
    NSURLCache, NSURLCacheStoragePolicy, NSURLRequest, NSURLSessionConfiguration,
    NSURLSessionDataTask, ns_string,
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
        }
    }

    /// What a session stores of `proposed`, the answer of `task`: in memory
    /// only when the request went with credentials or the response sets a
    /// cookie, so neither they nor what they gave access to are written to
    /// the disk (an entry keeps the request's headers beside the response).
    pub fn to_store(
        &self,
        task: &NSURLSessionDataTask,
        proposed: &NSCachedURLResponse,
    ) -> Retained<NSCachedURLResponse> {
        let Some(request) = task.currentRequest() else {
            return in_memory(proposed);
        };
        let url = request.URL();
        let signed_in = self.is_signed_in(&request, url.as_deref(), proposed);
        let mut urls = self.urls.lock().unwrap_or_else(|e| e.into_inner());
        if signed_in {
            urls.extend(url.map(|url| url.hash()));
        } else if urls.is_empty() || url.is_none_or(|url| !urls.contains(&url.hash())) {
            return proposed.retain();
        }
        drop(urls);
        // An entry in memory does not replace one on the disk, which would
        // answer again once the memory's is gone.
        if let Some(cache) = &self.cache {
            cache.removeCachedResponseForDataTask(task);
        }
        in_memory(proposed)
    }

    /// Whether `request`, for `url`, went with credentials, or was answered
    /// with a cookie.
    fn is_signed_in(
        &self,
        request: &NSURLRequest,
        url: Option<&NSURL>,
        proposed: &NSCachedURLResponse,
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
                && (self.cookies.as_ref().zip(url))
                    .and_then(|(cookies, url)| cookies.cookiesForURL(url))
                    .is_some_and(|cookies| !cookies.is_empty()))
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
