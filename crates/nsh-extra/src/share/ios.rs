//! The share sheet on iOS: `UIActivityViewController`, presented over the
//! top controller of the surface's window (`nsh::presenting_controller`'s
//! surface, found with `nsh::native_view`). The text and the link are items
//! of their own, the files file URLs (one made later an item that makes it
//! when its target asks); the title is the subject the first item gives (a
//! mail's subject line). On an iPad the sheet is a popover
//! pointing at the anchor's view, or at the middle of the surface without
//! an arrow. Its completion answers the share: shared with the activity
//! type that finished, or dismissed. A new share of the same engine closes
//! its sheet still showing, once its transitions end, and shows in its
//! place.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    ptr::NonNull,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use block2::RcBlock;
use dispatch2::{
    DispatchQueue, DispatchQueueGlobalPriority, DispatchTime, GlobalQueueIdentifier,
    MainThreadBound,
};
use nsh_core::{
    ROOT_ID,
    element::{EngineId, run_on_main_thread},
};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, class, define_class,
    msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyObject, Bool, ProtocolObject},
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSBundle, NSError, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_ui_kit::{
    UIActivityItemProvider, UIActivityItemSource, UIActivityType, UIActivityTypeSaveToCameraRoll,
    UIActivityViewController, UIPopoverArrowDirection, UIView, UIViewController,
    UIViewControllerTransitionCoordinator, UIViewControllerTransitionCoordinatorContext,
};

use super::{LateFile, Reply, ShareError, ShareOutcome, ShareSheet};

/// The most main-thread turns a share looks for its surface's views on.
/// A batch being applied holds the surface, and UIKit can run the main
/// queue inside one, so a turn may find no view; the share then looks
/// again on a later turn, as the mounter's own deferred calls do. A
/// surface that stays without views (closed) gives up after these.
const MAX_BUSY: u32 = 60;

/// Whether this engine's surface shows a share sheet: it is a UIKit
/// surface (always, for an engine iOS runs).
pub(super) async fn available() -> bool {
    for _ in 0..MAX_BUSY {
        let found = run_on_main_thread(|| {
            MainThreadMarker::new()
                .is_some_and(|mtm| nsh_platform_ios::native_view(mtm, ROOT_ID).is_some())
        })
        .await;
        match found {
            Ok(true) => return true,
            Ok(false) => continue,
            Err(_) => return false,
        }
    }
    false
}

/// Shows the share sheet for `sheet` in the calling engine's surface, and
/// answers `reply` once.
pub(super) async fn show(sheet: ShareSheet, reply: Reply) {
    let owner = reply.0.owner;
    let mut late = Vec::with_capacity(sheet.late_files.len());
    for file in &sheet.late_files {
        match Placeholder::new(file) {
            Ok(placeholder) => late.push(Arc::new(placeholder)),
            Err(error) => {
                reply.send(Err(ShareError::failed(format!(
                    "share: cannot make `{}`: {error}",
                    file.path.display()
                ))));
                return;
            }
        }
    }
    let mut sheet = sheet;
    for _ in 0..MAX_BUSY {
        let task = reply.clone();
        let late = late.clone();
        let tried = run_on_main_thread(move || {
            // `sheet` comes back when the surface's views were not found.
            if present(owner, &sheet, &late, task) {
                None
            } else {
                Some(sheet)
            }
        })
        .await;
        match tried {
            Ok(None) => return,
            Ok(Some(back)) => sheet = back,
            Err(error) => {
                reply.send(Err(ShareError::failed(format!(
                    "share: the share sheet cannot be shown: {error}"
                ))));
                return;
            }
        }
    }
    reply.send(Err(ShareError::failed("share: the surface has no view")));
}

nsh_core::pooled_thread_local! {
    /// Each engine's open share, which its next share replaces (main
    /// thread). A share's entry goes when the share ends on the screen
    /// (its sheet answers, or it is refused) or a newer one takes its
    /// place, so the table holds open shares only.
    static CURRENT: RefCell<HashMap<Option<EngineId>, Last>> = RefCell::new(HashMap::new());
}

/// What one shared item holds: the item and the subject it gives.
pub(crate) struct ItemIvars {
    item: Retained<AnyObject>,
    subject: Option<Retained<NSString>>,
}

define_class!(
    /// An item of the sheet that also gives the share's title as its
    /// subject (`UIActivityItemSource`): a share sheet takes a title from
    /// nowhere else.
    #[unsafe(super(NSObject))]
    #[ivars = ItemIvars]
    pub(crate) struct ShareItem;

    unsafe impl NSObjectProtocol for ShareItem {}

    unsafe impl UIActivityItemSource for ShareItem {
        #[unsafe(method_id(activityViewControllerPlaceholderItem:))]
        fn placeholder(&self, _controller: &UIActivityViewController) -> Retained<AnyObject> {
            self.ivars().item.clone()
        }

        #[unsafe(method_id(activityViewController:itemForActivityType:))]
        fn item(
            &self,
            _controller: &UIActivityViewController,
            _activity: Option<&UIActivityType>,
        ) -> Option<Retained<AnyObject>> {
            Some(self.ivars().item.clone())
        }

        #[unsafe(method_id(activityViewController:subjectForActivityType:))]
        fn subject(
            &self,
            _controller: &UIActivityViewController,
            _activity: Option<&UIActivityType>,
        ) -> Retained<NSString> {
            self.ivars().subject.clone().unwrap_or_default()
        }
    }
);

impl ShareItem {
    fn new(item: Retained<AnyObject>, subject: Option<Retained<NSString>>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(ItemIvars { item, subject });
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

// `LPLinkMetadata`, which gives the sheet's heading of a file made later.
#[link(name = "LinkPresentation", kind = "framework")]
unsafe extern "C" {}

/// An empty file with the name of one made later, which stands for it in the
/// sheet. It is in a directory of its own, not where the app's file will be,
/// and goes once the share is answered, whether a target asked for the file
/// or not.
pub(crate) struct Placeholder {
    /// Until it is removed.
    directory: Mutex<Option<PathBuf>>,
    path: PathBuf,
}

impl Placeholder {
    fn new(file: &LateFile) -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        if let Some(directory) = file.path.parent() {
            // The file cannot be made later without its directory either.
            std::fs::metadata(directory)?;
        }
        let name = file
            .path
            .file_name()
            .ok_or(std::io::ErrorKind::InvalidInput)?;
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let directory =
            std::env::temp_dir().join(format!("nsh-share-{}-{next}", std::process::id()));
        let path = directory.join(name);
        // Dropped, it takes away what there is of it.
        let placeholder = Self {
            directory: Mutex::new(Some(directory.clone())),
            path,
        };
        std::fs::create_dir_all(&directory)?;
        std::fs::File::create(&placeholder.path)?;
        Ok(placeholder)
    }

    fn remove(&self) {
        let directory = self
            .directory
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let Some(directory) = directory else { return };
        // UIKit answers, and lets go of the sheet, on the main thread.
        DispatchQueue::global_queue(GlobalQueueIdentifier::Priority(
            DispatchQueueGlobalPriority::Low,
        ))
        .exec_async(move || {
            if let Err(error) = std::fs::remove_dir_all(&directory) {
                log::debug!("the placeholder of a shared file stays: {error}");
            }
        });
    }
}

impl Drop for Placeholder {
    fn drop(&mut self) {
        // A share that never showed.
        self.remove();
    }
}

/// What a file made later holds: the file, the empty one that stands for it,
/// the subject it gives and the icon of its type.
pub(crate) struct LateIvars {
    file: LateFile,
    _placeholder: Arc<Placeholder>,
    subject: Option<Retained<NSString>>,
    icon: Option<Retained<AnyObject>>,
}

define_class!(
    /// A file of the sheet that is made once the target the user chose asks
    /// for it (`UIActivityItemProvider`, which asks on a thread of its own):
    /// until then an empty file of its name stands for it ([`Placeholder`]),
    /// which the sheet reads the type from.
    #[unsafe(super(UIActivityItemProvider))]
    #[ivars = LateIvars]
    pub(crate) struct LateItem;

    impl LateItem {
        #[unsafe(method_id(item))]
        fn item(&self) -> Retained<AnyObject> {
            let file = &self.ivars().file;
            // On the main thread the wait would hold up the app, and the
            // maker's own work with it. A target fails with a file that is
            // not there.
            if MainThreadMarker::new().is_some() || !file.make() {
                log::warn!("share: `{}` was not made", file.path.display());
            }
            object(file_url(&file.path))
        }

        #[unsafe(method_id(activityViewController:subjectForActivityType:))]
        fn subject(
            &self,
            _controller: &UIActivityViewController,
            _activity: Option<&UIActivityType>,
        ) -> Retained<NSString> {
            self.ivars().subject.clone().unwrap_or_default()
        }

        // Read from the empty file, the heading would tell a size of zero.
        #[unsafe(method_id(activityViewControllerLinkMetadata:))]
        fn metadata(&self, _controller: &UIActivityViewController) -> Option<Retained<AnyObject>> {
            let ivars = self.ivars();
            let name = ivars.file.path.file_name().unwrap_or_default().to_string_lossy();
            // SAFETY: `LPLinkMetadata`'s and `NSItemProvider`'s own
            // initializers and properties, with objects of the types they
            // take (a string, a provider of an image).
            unsafe {
                let metadata: Retained<AnyObject> = msg_send![class!(LPLinkMetadata), new];
                let () = msg_send![&metadata, setTitle: &*NSString::from_str(&name)];
                if let Some(icon) = &ivars.icon {
                    let provider: Allocated<AnyObject> = msg_send![class!(NSItemProvider), alloc];
                    let provider: Retained<AnyObject> =
                        msg_send![provider, initWithObject: &**icon];
                    let () = msg_send![&metadata, setIconProvider: &*provider];
                }
                Some(metadata)
            }
        }
    }
);

impl LateItem {
    /// The item of `file`, for which `placeholder` stands until it is made.
    fn new(
        file: LateFile,
        placeholder: Arc<Placeholder>,
        subject: Option<Retained<NSString>>,
    ) -> Retained<Self> {
        let url = file_url(&placeholder.path);
        // SAFETY: a controller of a file URL, asked for the icons of the
        // file's type (an array of images) on the main thread.
        let icon = unsafe {
            let controller: Retained<AnyObject> = msg_send![
                class!(UIDocumentInteractionController),
                interactionControllerWithURL: &*url
            ];
            let icons: Retained<NSArray<AnyObject>> = msg_send![&controller, icons];
            icons.lastObject()
        };
        let this = Self::alloc().set_ivars(LateIvars {
            file,
            _placeholder: placeholder,
            subject,
            icon,
        });
        // SAFETY: the superclass's designated initializer, with a URL, which
        // a share sheet takes.
        unsafe { msg_send![super(this), initWithPlaceholderItem: &*url] }
    }
}

/// The file URL of `path`.
fn file_url(path: &std::path::Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// `value` as the object an `NSArray` of items holds.
fn object<T: objc2::Message>(value: Retained<T>) -> Retained<AnyObject> {
    // SAFETY: every Objective-C object is an `AnyObject`.
    unsafe { Retained::cast_unchecked(value) }
}

/// An engine's open share: the one waiting to be presented, else the one
/// UIKit last got, while it lives. A new share replaces it.
struct Last {
    /// The share while it waits to be presented (its waits hold it).
    waiting: std::rc::Weak<Presenting>,
    /// Its sheet, while UIKit holds it.
    sheet: objc2::rc::Weak<UIActivityViewController>,
    phase: Rc<Cell<Phase>>,
}

/// Where a share sheet is on its way to the screen.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// Waiting for transitions to end before it is presented.
    Waiting,
    /// Handed to UIKit and not shown yet: a popover starts presenting some
    /// turns later on an iPad, and says nothing of it until then.
    Requested,
    /// Presented (and maybe closed since).
    Shown,
}

/// A sheet a share closes before it shows, while UIKit holds it: one it
/// let go of (a presentation it dropped) will not show.
struct Earlier {
    sheet: objc2::rc::Weak<UIActivityViewController>,
    phase: Rc<Cell<Phase>>,
}

/// Makes `next` `owner`'s open share, and returns the sheet it has to
/// close first: the one shown, or the one a share still waiting was to
/// close (that share now never shows).
fn replace(owner: Option<EngineId>, next: &Rc<Presenting>) -> Option<Earlier> {
    let last = CURRENT.with_borrow_mut(|current| {
        current.insert(
            owner,
            Last {
                waiting: Rc::downgrade(next),
                sheet: objc2::rc::Weak::from_retained(&next.controller),
                phase: next.phase.clone(),
            },
        )
    })?;
    if last.phase.get() == Phase::Waiting {
        let waiting = last.waiting.upgrade()?;
        waiting.replaced.set(true);
        return waiting.earlier.take();
    }
    last.sheet.load()?;
    Some(Earlier {
        sheet: last.sheet,
        phase: last.phase,
    })
}

/// Drops `owner`'s entry if it is still the share of `phase`: that share
/// ended on the screen. A newer share's entry stays.
fn ended(owner: Option<EngineId>, phase: &Rc<Cell<Phase>>) {
    CURRENT.with_borrow_mut(|current| {
        if current
            .get(&owner)
            .is_some_and(|last| Rc::ptr_eq(&last.phase, phase))
        {
            current.remove(&owner);
        }
    });
}

/// Shows the share sheet for `sheet` over the top controller of the
/// window of the surface's root view, pointing at the anchor node's own
/// view (in whatever modal it is) where it is a popover, and answers
/// `reply` once: when it closes, or at once when it cannot be presented.
/// `owner`'s share sheet still showing is closed first, with what its
/// target presented over it. Runs in a main-thread task, with the surface
/// current, so it finds its views as a module's system UI does. Returns
/// `false`, answering nothing, when no view of the surface is found on
/// this turn (a batch holds it, or it closed). A share answered before its
/// turn (a later one replaced it while it waited) shows nothing. `late` are
/// the placeholders of its files made later, in their order.
fn present(
    owner: Option<EngineId>,
    sheet: &ShareSheet,
    late: &[Arc<Placeholder>],
    reply: Reply,
) -> bool {
    if reply.is_answered() {
        return true;
    }
    let fail = |error: ShareError| {
        reply.send(Err(error));
        true
    };
    let Some(mtm) = MainThreadMarker::new() else {
        return fail(ShareError::failed("share: not on the main thread"));
    };
    let Some(root) = nsh_platform_ios::native_view(mtm, ROOT_ID) else {
        return false;
    };
    let anchor = sheet
        .anchor
        .and_then(|anchor| nsh_platform_ios::native_view(mtm, anchor));
    if root.window().is_none() {
        return fail(ShareError::failed("share: the surface is in no window"));
    }
    let mut items: Vec<Retained<AnyObject>> = Vec::new();
    if let Some(text) = &sheet.text {
        items.push(object(NSString::from_str(text)));
    }
    if let Some(url) = &sheet.url {
        match NSURL::URLWithString(&NSString::from_str(url)) {
            Some(url) => items.push(object(url)),
            None => return fail(ShareError::failed(format!("share: not a URL ({url})"))),
        }
    }
    for path in &sheet.files {
        items.push(object(NSURL::fileURLWithPath(&NSString::from_str(path))));
    }
    let title = sheet.title.as_deref().map(NSString::from_str);
    if let Some(title) = &title
        && !items.is_empty()
    {
        let first = items.remove(0);
        let item = ShareItem::new(first, Some(title.clone()));
        items.insert(0, object(item));
    }
    for (file, placeholder) in sheet.late_files.iter().zip(late) {
        let item = LateItem::new(file.clone(), placeholder.clone(), title.clone());
        items.push(object(item));
    }
    if items.is_empty() {
        return fail(ShareError::failed("share: nothing to share"));
    }
    let items = NSArray::from_retained_slice(&items);
    // SAFETY: the items are objects a share sheet takes (strings, URLs and
    // item sources), and no application activities are given.
    let controller = unsafe {
        UIActivityViewController::initWithActivityItems_applicationActivities(
            UIActivityViewController::alloc(mtm),
            &items,
            None,
        )
    };
    if !can_save_photos() {
        // Saving an image to Photos needs the app's reason for adding to
        // the library; without it the system ends the app, so the sheet
        // does not offer it.
        // SAFETY: a constant UIKit defines.
        let save = unsafe { UIActivityTypeSaveToCameraRoll };
        controller.setExcludedActivityTypes(Some(&NSArray::from_slice(&[save])));
    }
    let phase = Rc::new(Cell::new(Phase::Waiting));
    let answer = Rc::new(Answer {
        reply,
        owner,
        phase: phase.clone(),
        late: late.to_vec(),
    });
    let shown = objc2::rc::Weak::from_retained(&controller);
    let completion = {
        let answer = answer.clone();
        RcBlock::new(
            move |activity: *mut UIActivityType,
                  completed: Bool,
                  _: *mut NSArray,
                  error: *mut NSError| {
                // SAFETY: UIKit passes a valid error or null.
                let error = unsafe { error.as_ref() };
                // SAFETY: UIKit passes a valid activity type or null.
                let activity = unsafe { activity.as_ref() };
                // A share extension the user cancelled leaves the sheet up
                // to choose another target: only its final call (a target
                // that finished, or the sheet closed) answers. Should that
                // call never come, the sheet gone answers.
                if !completed.as_bool() && activity.is_some() && error.is_none() && up(&shown) {
                    let presenter = shown
                        .load()
                        .and_then(|sheet| sheet.presentingViewController())
                        .map(|presenter| objc2::rc::Weak::from_retained(&presenter))
                        .unwrap_or_default();
                    return watch(mtm, shown.clone(), presenter, answer.clone());
                }
                let result = match error {
                    Some(error) => {
                        Err(ShareError::failed(error.localizedDescription().to_string()))
                    }
                    None if completed.as_bool() => {
                        Ok(ShareOutcome::shared(activity.map(ToString::to_string)))
                    }
                    None => Ok(ShareOutcome::dismissed()),
                };
                answer.send(result);
            },
        )
    };
    // SAFETY: the block lives as long as UIKit keeps it (it copies it).
    unsafe { controller.setCompletionWithItemsHandler(RcBlock::as_ptr(&completion)) };
    // The app's appearance, which NSH sets on the root view: a presented
    // controller takes its window's, not the root's.
    controller.setOverrideUserInterfaceStyle(root.overrideUserInterfaceStyle());
    if let Some(popover) = controller.popoverPresentationController() {
        // iPad and Mac: a popover pointing at the anchor's own view, else
        // at the middle of the surface without an arrow.
        match anchor.filter(|view| view.window().is_some()) {
            Some(view) => {
                popover.setSourceView(Some(&view));
                popover.setSourceRect(view.bounds());
            }
            None => {
                popover.setSourceView(Some(&root));
                let bounds = root.bounds();
                popover.setSourceRect(CGRect::new(
                    CGPoint::new(bounds.size.width / 2.0, bounds.size.height / 2.0),
                    CGSize::ZERO,
                ));
                popover.setPermittedArrowDirections(UIPopoverArrowDirection::empty());
            }
        }
    }
    let presenting = Rc::new(Presenting {
        mtm,
        controller,
        phase,
        root,
        answer,
        waits: Cell::new(0),
        requested: Cell::new(0),
        replaced: Cell::new(false),
        earlier: RefCell::new(None),
    });
    // The engine's earlier sheet gives way (the module answered it
    // already).
    *presenting.earlier.borrow_mut() = replace(owner, &presenting);
    presenting.go();
    true
}

/// Whether the sheet is still presented and not on its way out.
fn up(sheet: &objc2::rc::Weak<UIActivityViewController>) -> bool {
    sheet
        .load()
        .is_some_and(|c| c.presentingViewController().is_some() && !c.isBeingDismissed())
}

/// Whether the sheet, or what took its place over `presenter` (the next
/// target's view, presented once a popover closed), is still presented
/// and not on its way out. A controller presents one controller at a
/// time, so what `presenter` presents now stands where the sheet was.
fn held(
    sheet: &objc2::rc::Weak<UIActivityViewController>,
    presenter: &objc2::rc::Weak<UIViewController>,
) -> bool {
    up(sheet)
        || presenter
            .load()
            .and_then(|presenter| presenter.presentedViewController())
            .is_some_and(|presented| !presented.isBeingDismissed())
}

/// How often a sheet that may never call its completion again is looked
/// at, in milliseconds.
const WATCH_MS: u64 = 500;

/// Answers dismissed once `sheet` is gone, with nothing presented in its
/// place over `presenter`, without its completion having answered: after
/// a share extension was cancelled some systems call the completion no
/// more, whichever way the sheet then closes. Watches until then even when
/// a newer share answered this one, so the share's entry goes with its
/// sheet.
fn watch(
    mtm: MainThreadMarker,
    sheet: objc2::rc::Weak<UIActivityViewController>,
    presenter: objc2::rc::Weak<UIViewController>,
    answer: Rc<Answer>,
) {
    later(mtm, WATCH_MS, move || {
        if held(&sheet, &presenter) {
            return watch(mtm, sheet, presenter, answer);
        }
        // Gone, or going: a completion still to come answers first.
        next_turn(move || answer.send(Ok(ShareOutcome::dismissed())));
    });
}

/// Runs `f` on the main queue after `ms` milliseconds.
fn later(mtm: MainThreadMarker, ms: u64, f: impl FnOnce() + 'static) {
    let f = MainThreadBound::new(f, mtm);
    let when = DispatchTime::NOW.time((ms * 1_000_000) as i64);
    let scheduled = DispatchQueue::main().after(when, move || {
        let mtm = MainThreadMarker::new().expect("main queue");
        (f.into_inner(mtm))();
    });
    if let Err(err) = scheduled {
        log::warn!("share: cannot schedule a look at the sheet: {err:?}");
    }
}

/// One share's answer, sent once whoever sends it, by the share's end on
/// the screen: the sheet's completion, the sheet gone, or a refusal.
struct Answer {
    reply: Reply,
    owner: Option<EngineId>,
    /// The share's phase, which tells its entry in [`CURRENT`].
    phase: Rc<Cell<Phase>>,
    /// What stands for its files made later. UIKit holds the sheet's items
    /// for longer than the sheet shows.
    late: Vec<Arc<Placeholder>>,
}

impl Answer {
    /// Answers the share (unless a newer one answered it already) and
    /// drops its entry: it is no longer open.
    fn send(&self, result: super::Answered) {
        self.reply.send(result);
        for placeholder in &self.late {
            placeholder.remove();
        }
        ended(self.owner, &self.phase);
    }
}

/// A share sheet on its way to the screen.
struct Presenting {
    mtm: MainThreadMarker,
    controller: Retained<UIActivityViewController>,
    phase: Rc<Cell<Phase>>,
    /// The surface's root view, whose window's top controller presents.
    root: Retained<UIView>,
    answer: Rc<Answer>,
    /// The waits for transitions to end so far.
    waits: Cell<u32>,
    /// The looks so far for the earlier sheet to begin presenting.
    requested: Cell<u32>,
    /// A newer share replaced this one before it was presented: it never
    /// is (the module answered it already).
    replaced: Cell<bool>,
    /// The surface's earlier sheet, to close before this one shows.
    earlier: RefCell<Option<Earlier>>,
}

/// The most waits a share makes for transitions before it gives up: a
/// transition takes one, a look for one ending takes [`LOOK_MS`].
const MAX_WAITS: u32 = 120;

/// How long a share waits before it looks again at a transition that
/// cannot tell when it ends, in milliseconds (a frame).
const LOOK_MS: u64 = 16;

/// The most looks a share makes for an earlier sheet UIKit holds to begin
/// presenting (ten seconds: a sheet of many files loads them first).
const MAX_REQUESTED: u32 = (10_000 / LOOK_MS) as u32;

impl Presenting {
    /// Closes the earlier sheet, once no transition runs in it or what
    /// its target presented over it, then presents this one.
    fn go(self: Rc<Self>) {
        if self.replaced.get() {
            return;
        }
        let earlier = self
            .earlier
            .borrow()
            .as_ref()
            .map(|e| (e.sheet.load(), e.phase.get()));
        let Some((earlier, phase)) = earlier else {
            let Some(top) = top_controller(&self.root) else {
                return self.refuse();
            };
            return self.present_over(top);
        };
        let Some(earlier) = earlier else {
            // UIKit let go of it: dropped before it showed, or closed.
            self.earlier.take();
            return self.go();
        };
        if phase == Phase::Requested && self.requested.get() < MAX_REQUESTED {
            // UIKit has not begun presenting it: look again shortly. (Never
            // begun after all these looks, it is not coming.)
            self.requested.set(self.requested.get() + 1);
            return later(self.mtm, LOOK_MS, move || self.go());
        }
        let Some(presenter) = earlier.presentingViewController() else {
            // Never shown, or gone.
            self.earlier.take();
            return self.go();
        };
        if let Some(moving) = moving_from(&earlier) {
            return self.wait(&moving, |this| this.go());
        }
        // Closing from its presenter closes what is over it too: a share
        // extension, or a view its target presented.
        self.earlier.take();
        let once = Cell::new(Some(self));
        let then = RcBlock::new(move || {
            if let Some(this) = once.take() {
                this.go();
            }
        });
        presenter.dismissViewControllerAnimated_completion(false, Some(&then));
    }

    /// Presents the sheet over `top`, once a transition `top` is in ends.
    /// UIKit presents nothing over a controller that is presenting another
    /// one, being presented, or out of the window (and then calls no
    /// completion), so those are decided here, before presenting: what
    /// passes is presented, what cannot is answered as refused.
    fn present_over(self: Rc<Self>, top: Retained<UIViewController>) {
        if self.replaced.get() {
            return;
        }
        let moving = match top.presentedViewController() {
            Some(leaving) if leaving.isBeingDismissed() => Some(leaving),
            Some(_) => return self.refuse(),
            None if top.isBeingPresented() => Some(top.clone()),
            None => None,
        };
        let Some(moving) = moving else {
            if top.viewIfLoaded().and_then(|view| view.window()).is_none() {
                return self.refuse();
            }
            return self.present(&top);
        };
        self.wait(&moving, move |this| this.present_over(top));
    }

    /// Runs `then` once the transition `moving` is in ends, or refuses
    /// the share after too many turns.
    fn wait(self: Rc<Self>, moving: &UIViewController, then: impl FnOnce(Rc<Self>) + 'static) {
        if self.waits.replace(self.waits.get() + 1) >= MAX_WAITS {
            return self.refuse();
        }
        let self_mtm = self.mtm;
        let once = Cell::new(Some((self, then)));
        let then = Rc::new(move || {
            if let Some((this, then)) = once.take() {
                then(this);
            }
        });
        let done = {
            let then = then.clone();
            RcBlock::new(
                move |_: NonNull<
                    ProtocolObject<dyn UIViewControllerTransitionCoordinatorContext>,
                >| { then() },
            )
        };
        // Refused when the transition is already ending: look again on the
        // next turn.
        let waiting = moving.transitionCoordinator().is_some_and(|coordinator| {
            coordinator.animateAlongsideTransition_completion(None, Some(&done))
        });
        if !waiting {
            let mtm = self_mtm;
            later(mtm, LOOK_MS, move || then());
        }
    }

    /// Presents the sheet over `top`. Its answer comes from the sheet's
    /// completion. (A popover's presentation starts some turns later on an
    /// iPad, so the controller says nothing of it right after this call.)
    fn present(self: Rc<Self>, top: &UIViewController) {
        self.phase.set(Phase::Requested);
        let phase = self.phase.clone();
        let shown = RcBlock::new(move || phase.set(Phase::Shown));
        top.presentViewController_animated_completion(&self.controller, true, Some(&shown));
    }

    /// Answers the request as a sheet UIKit cannot show.
    fn refuse(&self) {
        self.answer.send(Err(ShareError::failed(
            "share: the share sheet could not be presented (another view is being presented)",
        )));
    }
}

/// The controller to present over in `view`'s window: its root
/// controller's top presented one that is not leaving.
fn top_controller(view: &UIView) -> Option<Retained<UIViewController>> {
    let mut top = view.window()?.rootViewController()?;
    while let Some(next) = top.presentedViewController() {
        if next.isBeingDismissed() {
            break;
        }
        top = next;
    }
    Some(top)
}

/// The first controller in a transition from `sheet` up through what is
/// presented over it.
fn moving_from(sheet: &UIViewController) -> Option<Retained<UIViewController>> {
    let mut next = Some(sheet.retain());
    while let Some(controller) = next {
        if controller.isBeingPresented() || controller.isBeingDismissed() {
            return Some(controller);
        }
        next = controller.presentedViewController();
    }
    None
}

/// Runs `f` on a later turn of the main run loop.
fn next_turn(f: impl FnOnce() + 'static) {
    let once = Cell::new(Some(f));
    let block = RcBlock::new(move || {
        if let Some(f) = once.take() {
            f();
        }
    });
    // SAFETY: NSRunLoop's documented `performBlock:` on the main run loop,
    // called on the main thread.
    unsafe {
        let run_loop: Retained<AnyObject> = msg_send![objc2::class!(NSRunLoop), mainRunLoop];
        let _: () = msg_send![&run_loop, performBlock: &*block];
    }
}

/// Whether the app gives a reason for adding to the photo library
/// (`NSPhotoLibraryAddUsageDescription` in its Info.plist), without which
/// saving an image to Photos ends the app.
fn can_save_photos() -> bool {
    NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&NSString::from_str("NSPhotoLibraryAddUsageDescription"))
        .is_some()
}
