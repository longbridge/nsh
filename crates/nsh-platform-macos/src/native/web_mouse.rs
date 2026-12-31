//! Mouse events reaching a web page through an asynchronous input method.
//!
//! Before WebKit 325795@main (bug 329642), WebKit delivers each event as
//! soon as its own input-method reply arrives. A trackpad tap can then
//! deliver mouseUp before mouseDown and lose the click. Keep the requests
//! concurrent but give WebKit the answers in order, including the ones
//! the input method consumed. Only the web view's mouse dispatch sees the
//! adapter. Keyboard input and composition use the real input context.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::VecDeque,
    rc::Rc,
    sync::OnceLock,
};

use block2::{DynBlock, RcBlock};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool, ClassBuilder, MessageReceiver, Sel},
    sel,
};
use objc2_app_kit::{NSEvent, NSTextInputContext, NSWindow};
use objc2_foundation::{NSObject, NSObjectProtocol};

use super::{WebHandler, as_view, class};

type Reply = dyn Fn(Bool);

struct Pending {
    id: u64,
    reply: RcBlock<Reply>,
    handled: Option<Bool>,
}

#[derive(Default)]
struct Replies {
    next: Cell<u64>,
    pending: RefCell<VecDeque<Pending>>,
    draining: Cell<bool>,
}

impl Replies {
    fn push(&self, reply: &DynBlock<Reply>) -> u64 {
        let id = self.next.get();
        self.next.set(id.wrapping_add(1));
        WAITING.set(WAITING.get() + 1);
        self.pending.borrow_mut().push_back(Pending {
            id,
            reply: reply.copy(),
            handled: None,
        });
        id
    }

    fn resolve(&self, id: u64, handled: Bool) {
        {
            let mut pending = self.pending.borrow_mut();
            let Some(event) = pending.iter_mut().find(|event| event.id == id) else {
                return; // A reply after the view moved or the process exited.
            };
            event.handled.get_or_insert(handled);
        }
        self.drain();
    }

    fn drain(&self) {
        // A WebKit callback can itself dispatch a mouse event.
        if self.draining.replace(true) {
            return;
        }
        loop {
            let ready = self
                .pending
                .borrow_mut()
                .pop_front_if(|event| event.handled.is_some());
            let Some(event) = ready else { break };
            WAITING.set(WAITING.get() - 1);
            event.reply.call((event.handled.unwrap(),));
        }
        self.draining.set(false);
    }

    fn flush(&self) {
        for event in self.pending.borrow_mut().iter_mut() {
            event.handled.get_or_insert(Bool::NO);
        }
        self.drain();
    }

    fn clear(&self) {
        let pending = self.pending.take();
        WAITING.set(WAITING.get() - pending.len());
    }
}

impl Drop for Replies {
    fn drop(&mut self) {
        self.clear();
    }
}

#[derive(Default)]
struct Context {
    target: RefCell<Option<Retained<NSTextInputContext>>>,
    replies: Replies,
    dispatching: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Rc<Context>]
    #[name = "NshWebMouseContext"]
    struct MouseContext;

    unsafe impl NSObjectProtocol for MouseContext {}

    impl MouseContext {
        #[unsafe(method(forwardingTargetForSelector:))]
        fn forward(&self, _selector: Sel) -> *const NSTextInputContext {
            self.ivars().target.borrow().as_ref().map_or(std::ptr::null(), Retained::as_ptr)
        }

        #[unsafe(method(handleEvent:completionHandler:))]
        fn handle(&self, event: &NSEvent, reply: &DynBlock<Reply>) {
            let state = self.ivars();
            let id = state.replies.push(reply);
            let real = state.target.borrow().clone();
            // AppKit may query the view again while handling the event, or
            // run the reply synchronously. Both need the real input context.
            let previous = state.dispatching.replace(false);
            if let Some(real) = real {
                let weak = Rc::downgrade(state);
                let ordered = RcBlock::new(move |handled: Bool| {
                    if let Some(state) = weak.upgrade() {
                        state.replies.resolve(id, handled);
                    }
                });
                // SAFETY: Forward WebKit's NSTextInputContext SPI with its original
                // NSEvent and void (^)(BOOL) signature. Both run on the main thread.
                unsafe {
                    let _: () = msg_send![&*real, handleEvent: event, completionHandler: &*ordered];
                }
            } else {
                // Focus left the field while a previous reply was pending.
                state.replies.resolve(id, Bool::NO);
            }
            state.dispatching.set(previous);
        }
    }
);

/// One per WebHandler. The proxy is made on demand and reused across moves.
#[derive(Default)]
pub(super) struct MouseOrder {
    state: Rc<Context>,
    proxy: OnceCell<Retained<MouseContext>>,
}

impl MouseOrder {
    pub(super) fn clear(&self) {
        self.state.replies.clear();
    }

    fn dispatch<T>(&self, send: impl FnOnce() -> T) -> T {
        // A nested mouse event gets its own target. Restore the outer one
        // for subsequent queries and release it when dispatch finishes.
        let previous = self.state.dispatching.replace(true);
        let target = self.state.target.take();
        let result = send();
        self.state.dispatching.set(previous);
        self.state.target.replace(target);
        result
    }

    fn context(
        &self,
        mtm: MainThreadMarker,
        real: Option<Retained<NSTextInputContext>>,
    ) -> Option<Retained<NSObject>> {
        if !self.state.dispatching.get()
            || real
                .as_ref()
                .is_some_and(|ctx| !ctx.respondsToSelector(sel!(handleEvent:completionHandler:)))
        {
            return real.map(Retained::into_super);
        }
        if real.is_none() && self.state.replies.pending.borrow().is_empty() {
            return None;
        }
        let proxy = self.proxy.get_or_init(|| {
            let this = MouseContext::alloc(mtm).set_ivars(self.state.clone());
            // SAFETY: NSObject's designated initializer.
            unsafe { msg_send![super(this), init] }
        });
        self.state.target.replace(real);
        Some(proxy.clone().into_super())
    }
}

thread_local! {
    /// How many web views are handling a mouse event now. With none, the
    /// input context is asked for by something else (the keyboard, mostly)
    /// and is the real one without looking the view up.
    static SENDING: Cell<usize> = const { Cell::new(0) };
    /// How many events wait for an input method's answer, in every web view.
    static WAITING: Cell<usize> = const { Cell::new(0) };
}

/// `WKWebView`: WebKit is loaded before the first web view is made.
fn web_view() -> &'static AnyClass {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| class(c"WKWebView").unwrap())
}

fn handler(web: &AnyObject) -> Option<Retained<WebHandler>> {
    // SAFETY: Called only on NshWKWebView. A spare has no delegate yet.
    let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![web, navigationDelegate] };
    delegate?.downcast().ok()
}

unsafe extern "C-unwind" fn input_context(web: &AnyObject, _: Sel) -> *mut NSObject {
    // SAFETY: NSView's nullable inputContext getter on the main thread. Not
    // retained: most callers are the keyboard's, and get it as it is.
    let real: *mut NSTextInputContext = unsafe { msg_send![super(web, web_view()), inputContext] };
    if SENDING.get() == 0 {
        return real.cast();
    }
    let Some(h) = handler(web) else {
        return real.cast();
    };
    // SAFETY: a live object or null, as the getter just answered it.
    let real = unsafe { Retained::retain(real) };
    let context = h.ivars().mouse.context(MainThreadMarker::from(&*h), real);
    context.map_or(std::ptr::null_mut(), Retained::autorelease_return)
}

unsafe extern "C-unwind" fn will_move(web: &AnyObject, _: Sel, window: Option<&NSWindow>) {
    // AppKit sends this even for moves within the same window. In that
    // case the input method must still be allowed to consume the press.
    // SAFETY: This override is installed only on the WKWebView subclass.
    let current = unsafe { as_view(web) }.window();
    if current.as_deref() != window
        && let Some(h) = handler(web)
    {
        h.ivars().mouse.state.replies.flush();
    }
    // SAFETY: Forward NSView's window change before the view detaches.
    unsafe {
        let _: () = msg_send![super(web, web_view()), viewWillMoveToWindow: window];
    }
}

/// Has WebKit handle `event`.
fn send(web: &AnyObject, selector: Sel, event: &NSEvent) {
    // SAFETY: Only registered for NSResponder's single-event mouse methods.
    unsafe {
        let _: () = web.send_super_message(web_view(), selector, (event,));
    }
}

/// A drag is put behind the events before it while one waits for its answer,
/// the press most of all. With none waiting it goes straight to WebKit: there
/// are many in a drag, and a click does not depend on them.
unsafe extern "C-unwind" fn drag_event(web: &AnyObject, selector: Sel, event: &NSEvent) {
    if WAITING.get() == 0 {
        send(web, selector, event);
    } else {
        // SAFETY: the same signature, for the same methods.
        unsafe { mouse_event(web, selector, event) };
    }
}

unsafe extern "C-unwind" fn mouse_event(web: &AnyObject, selector: Sel, event: &NSEvent) {
    let send = || send(web, selector, event);
    let outer = SENDING.replace(SENDING.get() + 1);
    if let Some(h) = handler(web) {
        h.ivars().mouse.dispatch(send);
    } else {
        send();
    }
    SENDING.set(outer);
}

pub(super) fn register(builder: &mut ClassBuilder) {
    // SAFETY: NSView's inputContext and viewWillMoveToWindow: signatures.
    unsafe {
        builder.add_method(
            sel!(inputContext),
            input_context as unsafe extern "C-unwind" fn(_, _) -> _,
        );
        builder.add_method(
            sel!(viewWillMoveToWindow:),
            will_move as unsafe extern "C-unwind" fn(_, _, _),
        );
    }
    // Not the moves without a button: no click depends on their order, and
    // they come all the time.
    type Method = unsafe extern "C-unwind" fn(&AnyObject, Sel, &NSEvent);
    for (selector, method) in [
        (sel!(mouseDown:), mouse_event as Method),
        (sel!(mouseDragged:), drag_event),
        (sel!(mouseUp:), mouse_event),
        (sel!(rightMouseDown:), mouse_event),
        (sel!(rightMouseDragged:), drag_event),
        (sel!(rightMouseUp:), mouse_event),
        (sel!(otherMouseDown:), mouse_event),
        (sel!(otherMouseDragged:), drag_event),
        (sel!(otherMouseUp:), mouse_event),
    ] {
        // SAFETY: Each NSResponder method takes one NSEvent and returns void.
        unsafe { builder.add_method(selector, method as unsafe extern "C-unwind" fn(_, _, _)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_input_context_or_pending_event_needs_no_proxy() {
        let _appkit = crate::test_appkit::lock();
        let mtm = crate::test_appkit::marker();
        let order = MouseOrder::default();
        assert!(order.dispatch(|| order.context(mtm, None)).is_none());
        assert!(order.proxy.get().is_none());
    }

    #[test]
    fn losing_the_input_context_does_not_let_the_release_overtake_the_press() {
        let _appkit = crate::test_appkit::lock();
        let mtm = crate::test_appkit::marker();
        let order = MouseOrder::default();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let record = |name| {
            let seen = seen.clone();
            RcBlock::new(move |handled: Bool| seen.borrow_mut().push((name, handled.as_bool())))
        };
        let down = order.state.replies.push(&record("down"));
        order.dispatch(|| {
            let proxy = order.context(mtm, None).unwrap();
            let up = record("up");
            // SAFETY: The proxy accepts an NSEvent and a void (^)(BOOL) reply.
            unsafe {
                let _: () =
                    msg_send![&*proxy, handleEvent: &*NSEvent::new(), completionHandler: &*up];
            }
        });
        assert!(seen.borrow().is_empty());
        order.state.replies.resolve(down, Bool::YES);
        assert_eq!(*seen.borrow(), [("down", true), ("up", false)]);
        assert!(order.dispatch(|| order.context(mtm, None)).is_none());
    }

    #[test]
    fn repeated_queries_forward_to_the_real_context_only_during_dispatch() {
        use objc2_app_kit::NSTextView;
        use objc2_foundation::NSRect;
        let _appkit = crate::test_appkit::lock();
        let mtm = crate::test_appkit::marker();
        let text = NSTextView::initWithFrame(NSTextView::alloc(mtm), NSRect::default());
        let real = text.inputContext().unwrap();
        let order = MouseOrder::default();
        let query = || order.context(mtm, Some(real.clone())).unwrap();
        let original = real.clone().into_super();
        assert_eq!(query(), original);
        order.dispatch(|| {
            let proxy = query();
            if !real.respondsToSelector(sel!(handleEvent:completionHandler:)) {
                assert_eq!(proxy, original);
                return;
            }
            assert_ne!(proxy, original);
            assert_eq!(query(), proxy);
            let target = || {
                // SAFETY: NSObject's forwarding target for an input-context selector.
                unsafe { msg_send![&*proxy, forwardingTargetForSelector: sel!(client)] }
            };
            let forwarded: Retained<NSTextInputContext> = target();
            assert_eq!(forwarded, real);
            order.dispatch(|| assert!(order.context(mtm, None).is_none()));
            assert_eq!(target(), real);
        });
        assert_eq!(query(), original);
        assert!(order.state.target.borrow().is_none());
    }

    #[test]
    fn moving_flushes_in_order_and_late_replies_cannot_reach_a_new_page() {
        let queue = Replies::default();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let event = |name| {
            let seen = seen.clone();
            let reply = RcBlock::new(move |handled: Bool| {
                seen.borrow_mut().push((name, handled.as_bool()));
            });
            queue.push(&reply)
        };

        let down = event("down");
        let up = event("up");
        queue.resolve(up, Bool::YES);
        assert!(seen.borrow().is_empty());
        queue.flush();
        assert_eq!(*seen.borrow(), [("down", false), ("up", true)]);

        let old = event("old");
        queue.clear();
        let new = event("new");
        queue.resolve(down, Bool::YES);
        queue.resolve(old, Bool::YES);
        queue.resolve(new, Bool::NO);
        assert_eq!(
            *seen.borrow(),
            [("down", false), ("up", true), ("new", false)]
        );
    }

    #[test]
    fn dispatching_another_event_from_a_reply_does_not_interrupt_it() {
        let queue = Rc::new(Replies::default());
        let seen = Rc::new(RefCell::new(Vec::new()));
        let first = {
            let queue = queue.clone();
            let seen = seen.clone();
            RcBlock::new(move |_: Bool| {
                seen.borrow_mut().push("start");
                let log = seen.clone();
                let nested = RcBlock::new(move |_: Bool| log.borrow_mut().push("nested"));
                queue.resolve(queue.push(&nested), Bool::NO);
                seen.borrow_mut().push("end");
            })
        };
        queue.resolve(queue.push(&first), Bool::NO);
        assert_eq!(*seen.borrow(), ["start", "end", "nested"]);
    }
}
