//! A web view's `proxy` ([`WebViewProxy`]): its website data store's
//! `proxyConfigurations`, one Network.framework HTTP CONNECT proxy matching
//! the prop's domains (each with its subdomains). WebKit takes them from
//! macOS 14 and iOS 17. Network's functions are looked up the first time a
//! proxy is set, so an app runs on iOS 15 and 16 too, where the prop is
//! ignored with one warning.
//!
//! The proxy is the store's: an `incognito` web view's store is its own,
//! the app's default store is every other web view's, so a proxy set on one
//! of those applies to all of them, the last one set winning.

use std::{
    ffi::{CStr, CString, c_char},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use nsh_core::WebViewProxy;
use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool},
    sel,
};

/// `nw_endpoint_create_host`, `nw_proxy_config_create_http_connect` and
/// `nw_proxy_config_add_match_domain`.
type Endpoint = unsafe extern "C" fn(*const c_char, *const c_char) -> *mut AnyObject;
type Connect = unsafe extern "C" fn(*mut AnyObject, *mut AnyObject) -> *mut AnyObject;
type MatchDomain = unsafe extern "C" fn(*mut AnyObject, *const c_char);

/// Network.framework's proxy functions, where the system has them.
fn network() -> Option<(Endpoint, Connect, MatchDomain)> {
    static API: OnceLock<Option<(usize, usize, usize)>> = OnceLock::new();
    let (endpoint, connect, domain) = (*API.get_or_init(|| {
        // SAFETY: dlopen and dlsym with NUL-terminated names; the handle is
        // never closed, so the symbols stay valid.
        unsafe {
            let handle = libc::dlopen(
                c"/System/Library/Frameworks/Network.framework/Network".as_ptr(),
                libc::RTLD_LAZY,
            );
            if handle.is_null() {
                return None;
            }
            let symbol = |name: &CStr| {
                Some(libc::dlsym(handle, name.as_ptr()))
                    .filter(|p| !p.is_null())
                    .map(|p| p as usize)
            };
            Some((
                symbol(c"nw_endpoint_create_host")?,
                symbol(c"nw_proxy_config_create_http_connect")?,
                symbol(c"nw_proxy_config_add_match_domain")?,
            ))
        }
    }))?;
    // SAFETY: each address is the function its name says, with that
    // signature (Network.framework's C API).
    unsafe {
        Some((
            std::mem::transmute::<usize, Endpoint>(endpoint),
            std::mem::transmute::<usize, Connect>(connect),
            std::mem::transmute::<usize, MatchDomain>(domain),
        ))
    }
}

/// Gives `store` (a `WKWebsiteDataStore`) `proxy`, or none: an empty list,
/// which takes back a proxy set before.
///
/// # Safety
///
/// `store` is a `WKWebsiteDataStore`; call it on the main thread.
pub unsafe fn apply(store: &AnyObject, proxy: Option<&WebViewProxy>) {
    static UNSUPPORTED: AtomicBool = AtomicBool::new(false);
    let unsupported = || {
        if !UNSUPPORTED.swap(true, Ordering::Relaxed) {
            log::warn!("a web view's `proxy` needs macOS 14 or iOS 17; it is ignored here");
        }
    };
    // SAFETY: WebKit's, Foundation's and Network.framework's documented
    // API on the main thread; each `create` returns an object this owns.
    unsafe {
        let responds: Bool = msg_send![store, respondsToSelector: sel!(setProxyConfigurations:)];
        if !responds.as_bool() {
            if proxy.is_some() {
                unsupported();
            }
            return;
        }
        let Some(class) = AnyClass::get(c"NSMutableArray") else {
            return;
        };
        let list: Retained<AnyObject> = msg_send![class, array];
        if let Some(proxy) = proxy {
            let Some((endpoint, connect, add_domain)) = network() else {
                unsupported();
                return;
            };
            let (Ok(host), Ok(port)) = (
                CString::new(&*proxy.host),
                CString::new(proxy.port.to_string()),
            ) else {
                return;
            };
            let Some(at) = Retained::from_raw(endpoint(host.as_ptr(), port.as_ptr())) else {
                return;
            };
            let Some(config) = Retained::from_raw(connect(
                Retained::as_ptr(&at).cast_mut(),
                std::ptr::null_mut(),
            )) else {
                return;
            };
            for domain in &proxy.domains {
                if let Ok(domain) = CString::new(&**domain) {
                    add_domain(Retained::as_ptr(&config).cast_mut(), domain.as_ptr());
                }
            }
            let _: () = msg_send![&list, addObject: &*config];
        }
        let _: () = msg_send![store, setProxyConfigurations: &*list];
    }
}
