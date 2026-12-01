//! Prepares WebKit's network content rules before a view can load a page.

use std::cell::Cell;

use block2::RcBlock;
use nsh_core::{EventPayload, PayloadValue, element::codes};
use objc2::{
    msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject, Bool},
    sel,
};
use objc2_foundation::{NSError, NSString};

const IDENTIFIER: &str = "dev.nsh.web-view.block-network-loads.v1";
const RULES: &str = r#"[{"trigger":{"url-filter":"^https?://"},"action":{"type":"block"}},{"trigger":{"url-filter":"^wss?://"},"action":{"type":"block"}}]"#;
/// Content rules do not cover WebRTC: its ICE servers resolve their host
/// names whatever the page's rules or Content Security Policy say. Frames
/// that load a document lose the constructors before its first script runs;
/// a frame left on its initial empty document gets no user scripts, so
/// Lockdown Mode removes WebRTC there.
const WEBRTC_GUARD: &str = r#"(() => { for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection", "RTCDataChannel", "RTCIceCandidate", "RTCSessionDescription"]) { try { Object.defineProperty(globalThis, name, { value: undefined, writable: false, configurable: false }); } catch (_) {} } })();"#;

/// The payload of the web view's error event if its rules cannot be installed.
pub fn unavailable() -> EventPayload {
    EventPayload::Map(vec![
        (
            "message",
            PayloadValue::Str("WebKit could not install the web view's network rules".into()),
        ),
        ("code", PayloadValue::Str(codes::UNAVAILABLE.into())),
    ])
}

/// Adds the WebRTC guard to `content`, a `WKUserContentController`, as a
/// document-start script for every frame. Add it again after removing the
/// controller's scripts. False if WebKit could not make the script.
pub fn add_webrtc_guard(content: &AnyObject) -> bool {
    let Some(class) = AnyClass::get(c"WKUserScript") else {
        return false;
    };
    // SAFETY: WebKit's documented API.
    unsafe {
        let alloc: Allocated<AnyObject> = msg_send![class, alloc];
        let script: Option<Retained<AnyObject>> = msg_send![
            alloc,
            initWithSource: &*NSString::from_str(WEBRTC_GUARD),
            injectionTime: 0isize,
            forMainFrameOnly: Bool::NO
        ];
        let Some(script) = script else {
            return false;
        };
        let _: () = msg_send![content, addUserScript: &*script];
    }
    true
}

/// Turns on Lockdown Mode for pages this configuration loads, which takes
/// WebRTC out of every frame. Set it before WebKit copies the configuration
/// into a view. False if this WebKit has no Lockdown Mode or kept it off.
pub fn enable_lockdown(config: &AnyObject) -> bool {
    // SAFETY: WebKit's documented API, checked for before it is sent.
    unsafe {
        let prefs: Option<Retained<AnyObject>> = msg_send![config, defaultWebpagePreferences];
        let Some(prefs) = prefs else {
            return false;
        };
        let supported: Bool = msg_send![&prefs, respondsToSelector: sel!(setLockdownModeEnabled:)];
        if !supported.as_bool() {
            return false;
        }
        let _: () = msg_send![&prefs, setLockdownModeEnabled: Bool::YES];
        let enabled: Bool = msg_send![&prefs, isLockdownModeEnabled];
        enabled.as_bool()
    }
}

/// Turns on Lockdown Mode, then compiles the rules and adds them to this
/// configuration's content controller. The main-thread completion is true
/// only after installation.
pub fn install(config: &AnyObject, done: impl FnOnce(bool) + 'static) {
    if !enable_lockdown(config) {
        log::warn!("WebKit Lockdown Mode is unavailable");
        done(false);
        return;
    }
    let Some(class) = AnyClass::get(c"WKContentRuleListStore") else {
        log::warn!("WebKit content rule store is unavailable");
        done(false);
        return;
    };
    // SAFETY: WebKit's documented API. The completion is called on the main
    // thread, and its rule list is borrowed for the length of that call.
    unsafe {
        let store: Option<Retained<AnyObject>> = msg_send![class, defaultStore];
        let Some(store) = store else {
            log::warn!("WebKit could not open its content rule store");
            done(false);
            return;
        };
        let content: Retained<AnyObject> = msg_send![config, userContentController];
        let done = Cell::new(Some(done));
        let completion = RcBlock::new(move |rules: *mut AnyObject, error: *mut NSError| {
            let Some(done) = done.take() else {
                return;
            };
            let mut installed = error.is_null() && !rules.is_null();
            if installed {
                let _: () = msg_send![&content, addContentRuleList: rules];
                installed = add_webrtc_guard(&content);
            } else if let Some(error) = error.as_ref() {
                log::warn!(
                    "WebKit content rule compilation failed ({} {})",
                    error.domain(),
                    error.code()
                );
            } else {
                log::warn!("WebKit did not return a compiled content rule list");
            }
            done(installed);
        });
        let _: () = msg_send![
            &store,
            compileContentRuleListForIdentifier: &*NSString::from_str(IDENTIFIER),
            encodedContentRuleList: &*NSString::from_str(RULES),
            completionHandler: &*completion
        ];
    }
}
