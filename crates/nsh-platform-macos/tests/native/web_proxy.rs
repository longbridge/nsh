//! A web view's `proxy` sends its requests to the proxy's domains through
//! that HTTP CONNECT proxy, and nothing else: a page on `app.localhost` (a
//! name macOS resolves only from macOS 26) loads through it, a page on
//! `127.0.0.1` goes direct, and with the proxy taken back (`None`) the
//! proxy is asked nothing more. A page server and a CONNECT proxy on
//! 127.0.0.1, each counting what it is asked.
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use nsh_core::WebViewProxy;
use nsh_platform_macos::{
    objc2::{
        MainThreadMarker, msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject, Bool},
    },
    objc2_app_kit::NSApplication,
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString, NSURL, NSURLRequest},
};

#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

/// Reads a request's head from `stream`.
fn head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && matches!(stream.read(&mut byte), Ok(1)) {
        head.push(byte[0]);
    }
    String::from_utf8_lossy(&head).into_owned()
}

/// A page titled `page` on any path; the request lines it was asked.
fn page_server() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let head = head(&mut stream);
            let host = head
                .lines()
                .find_map(|l| l.strip_prefix("Host: "))
                .unwrap_or_default()
                .to_owned();
            seen.lock().unwrap().push(host);
            let body = "<!doctype html><title>page</title>";
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (port, asked)
}

/// An HTTP CONNECT proxy that tunnels every target to `127.0.0.1:<its
/// port>`, each connection on a thread of its own (WebKit may open one
/// ahead and leave it idle); the targets it was asked for.
fn connect_proxy() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut client) = stream else { continue };
            let seen = seen.clone();
            std::thread::spawn(move || {
                let head = head(&mut client);
                let target = head
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                if target.is_empty() {
                    return;
                }
                seen.lock().unwrap().push(target.clone());
                let Some(Ok(to)) = target.rsplit_once(':').map(|(_, p)| p.parse::<u16>()) else {
                    return;
                };
                let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", to)) else {
                    return;
                };
                let _ = client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
                let (mut up_read, mut client_write) =
                    (upstream.try_clone().unwrap(), client.try_clone().unwrap());
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut up_read, &mut client_write);
                });
                let _ = std::io::copy(&mut client, &mut upstream);
            });
        }
    });
    (port, asked)
}

/// Runs the main run loop for `seconds`, or until `done`.
fn pump_until(seconds: f64, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs_f64(seconds);
    while Instant::now() < end {
        if done() {
            return true;
        }
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
    }
    done()
}

/// Loads `url` in `web` and waits for it to end; the page's title.
fn load(web: &AnyObject, url: &str) -> String {
    let request = NSURLRequest::requestWithURL(
        &NSURL::URLWithString(&NSString::from_str(url)).expect("a URL"),
    );
    // SAFETY: WebKit's documented API on the main thread.
    unsafe {
        let _: Option<Retained<AnyObject>> = msg_send![web, loadRequest: &*request];
    }
    let started = Instant::now();
    pump_until(15.0, || {
        // SAFETY: as above.
        let loading: Bool = unsafe { msg_send![web, isLoading] };
        !loading.as_bool() && started.elapsed() > Duration::from_millis(300)
    });
    // SAFETY: as above.
    let title: Option<Retained<NSString>> = unsafe { msg_send![web, title] };
    title.map(|t| t.to_string()).unwrap_or_default()
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    let (page_port, page_asked) = page_server();
    let (proxy_port, proxy_asked) = connect_proxy();
    // SAFETY: WebKit's documented API on the main thread; the store and
    // the web view live until the end of the check.
    let (store, web) = unsafe {
        let config: Retained<AnyObject> = msg_send![
            AnyClass::get(c"WKWebViewConfiguration").expect("WebKit"),
            new
        ];
        let store: Retained<AnyObject> = msg_send![
            AnyClass::get(c"WKWebsiteDataStore").expect("WebKit"),
            nonPersistentDataStore
        ];
        let _: () = msg_send![&config, setWebsiteDataStore: &*store];
        let web: Allocated<AnyObject> =
            msg_send![AnyClass::get(c"WKWebView").expect("WebKit"), alloc];
        let web: Retained<AnyObject> = msg_send![
            web,
            initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 300.0)),
            configuration: &*config
        ];
        (store, web)
    };
    let proxy = WebViewProxy::new("127.0.0.1", proxy_port).domain("app.localhost");
    // SAFETY: a WKWebsiteDataStore, on the main thread.
    unsafe { nsh_platform_apple::web_proxy::apply(&store, Some(&proxy)) };

    let title = load(&web, &format!("http://app.localhost:{page_port}/"));
    assert_eq!(
        title, "page",
        "the page on app.localhost loads through the proxy"
    );
    let app = format!("app.localhost:{page_port}");
    let asked = proxy_asked.lock().unwrap().clone();
    assert!(
        !asked.is_empty() && asked.iter().all(|target| *target == app),
        "the proxy is asked to CONNECT to app.localhost, and only that: {asked:?}"
    );
    assert!(
        page_asked
            .lock()
            .unwrap()
            .contains(&format!("app.localhost:{page_port}")),
        "the page server answered app.localhost's request"
    );

    // Another host goes direct.
    let title = load(&web, &format!("http://127.0.0.1:{page_port}/direct"));
    assert_eq!(title, "page");
    let asked = proxy_asked.lock().unwrap().clone();
    assert!(
        asked.iter().all(|target| *target == app),
        "127.0.0.1 is not the proxy's: {asked:?}"
    );
    let before = asked.len();

    // Taken back: the proxy is asked nothing more.
    // SAFETY: as above.
    unsafe { nsh_platform_apple::web_proxy::apply(&store, None) };
    let _ = load(&web, &format!("http://app.localhost:{page_port}/again"));
    assert_eq!(
        proxy_asked.lock().unwrap().len(),
        before,
        "a proxy taken back is asked nothing"
    );

    drop(web);
    println!("web_proxy: a web view's proxy takes its domains' requests, and only those");
}
