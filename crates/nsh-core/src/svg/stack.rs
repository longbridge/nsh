//! The stack resvg takes to draw a tree, known before it draws: an overflow
//! ends the process.
//!
//! resvg draws a group, and what a pattern, a mask or an `feImage` holds, with
//! one call of `render_nodes` in another. With link-time optimization the
//! decoders of the raster images are inlined in it, and each call takes 34 KiB,
//! ten times what converting a level of the document does ([`super::nesting`]).
//! A thread with too little stack for a tree has another draw it.

use resvg::{
    tiny_skia::{PixmapMut, Transform},
    usvg,
};

use super::Error;

/// At most what one call of `render_nodes` takes, with those to it: measured for
/// arm64 Apple systems, and 38 KiB for Android, Linux and Windows.
pub(super) const NODES: usize = if cfg!(all(target_vendor = "apple", target_arch = "aarch64")) {
    34 << 10
} else {
    40 << 10
};

/// At most what the calls take that clip or mask, paint with a pattern or filter
/// with an `feImage`, beside those to `render_nodes` in them.
pub(super) const PART: usize = 4 << 10;

/// What the calls take that draw a path, or a filter.
pub(super) const LEAF: usize = 24 << 10;

/// What decoding an image takes beside.
pub(super) const IMAGE: usize = 80 << 10;

/// What any thread has that draws. Nearly every picture takes less.
#[cfg(not(target_arch = "wasm32"))]
const SMALL: usize = LEAF + IMAGE + 4 * NODES;

/// The most stack a tree gets.
#[cfg(not(target_arch = "wasm32"))]
const MAX_STACK: usize = 160 << 20;

/// Draws `tree`, which takes `stack` bytes ([`super::layers::peak`]), in
/// `pixmap`.
pub(super) fn render(
    tree: &usvg::Tree,
    stack: usize,
    transform: Transform,
    pixmap: &mut PixmapMut<'_>,
) -> Result<(), Error> {
    #[cfg(not(target_arch = "wasm32"))]
    if stack > SMALL && stack > left() {
        return render_on(stack, tree, transform, pixmap);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = stack;
    resvg::render(tree, transform, pixmap);
    Ok(())
}

/// Draws on a thread with `stack` bytes. Only the pages used take memory.
#[cfg(not(target_arch = "wasm32"))]
#[cold]
fn render_on(
    stack: usize,
    tree: &usvg::Tree,
    transform: Transform,
    pixmap: &mut PixmapMut<'_>,
) -> Result<(), Error> {
    if stack > MAX_STACK {
        return Err(Error::TooManyNodes);
    }
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("nsh-svg".into())
            .stack_size(stack + LEAF)
            .spawn_scoped(scope, || resvg::render(tree, transform, pixmap))
            .map_err(|error| {
                log::warn!("svg: no thread to draw a deeply nested document: {error}");
                Error::TooManyNodes
            })?
            .join()
            .map_err(|_| Error::Panicked)
    })
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
crate::pooled_thread_local! {
    /// The lowest address of this thread's stack, or 0 before the first tree
    /// that needs it. It stays the same, and asking costs more than reading it.
    static LOWEST: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The bytes of stack below the caller's on this thread.
#[inline(never)]
#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn left() -> usize {
    let here = 0u8;
    let here = &raw const here as usize;
    LOWEST.with(|known| {
        if known.get() == 0 {
            match lowest() {
                Ok(lowest) => known.set(lowest),
                Err(left) => return left,
            }
        }
        here.saturating_sub(known.get())
    })
}

/// The lowest address of this thread's stack, or the bytes to count on below
/// the caller's where that is not known.
#[cold]
#[inline(never)]
#[cfg(target_vendor = "apple")]
fn lowest() -> Result<usize, usize> {
    // SAFETY: both only read what the thread was made with.
    let (top, size) = unsafe {
        let thread = libc::pthread_self();
        (
            libc::pthread_get_stackaddr_np(thread) as usize,
            libc::pthread_get_stacksize_np(thread),
        )
    };
    Ok(top.saturating_sub(size))
}

/// The bytes of stack below the caller's on this thread.
#[inline(never)]
#[cfg(windows)]
fn left() -> usize {
    use windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits;

    let here = 0u8;
    let (mut low, mut high) = (0, 0);
    // SAFETY: it writes the two.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    (&raw const here as usize).saturating_sub(low)
}

/// The lowest address of this thread's stack, or the bytes to count on below
/// the caller's where that is not known.
#[cold]
#[inline(never)]
#[cfg(any(target_os = "linux", target_os = "android"))]
fn lowest() -> Result<usize, usize> {
    use std::{mem::MaybeUninit, ptr};

    // SAFETY: each is given what it writes, and the attributes are destroyed
    // once they were made.
    unsafe {
        // The stack of the main thread grows up to a limit, and to ask where it
        // is reads a file. The half of it has room for what called this.
        if libc::syscall(libc::SYS_gettid) == libc::c_long::from(libc::getpid()) {
            let mut limit = MaybeUninit::<libc::rlimit>::uninit();
            let left = match libc::getrlimit(libc::RLIMIT_STACK, limit.as_mut_ptr()) {
                0 => limit.assume_init().rlim_cur.min(8 << 20) as usize / 2,
                _ => 0,
            };
            return Err(left);
        }
        let mut attributes = MaybeUninit::<libc::pthread_attr_t>::uninit();
        if libc::pthread_getattr_np(libc::pthread_self(), attributes.as_mut_ptr()) != 0 {
            return Err(0);
        }
        let (mut low, mut size) = (ptr::null_mut(), 0);
        libc::pthread_attr_getstack(attributes.as_ptr(), &mut low, &mut size);
        libc::pthread_attr_destroy(attributes.as_mut_ptr());
        Ok(low as usize)
    }
}

/// Not known: each document that nests is drawn on a thread of its own.
#[cfg(not(any(
    target_vendor = "apple",
    windows,
    target_os = "linux",
    target_os = "android",
    target_arch = "wasm32"
)))]
fn left() -> usize {
    0
}

#[cfg(test)]
mod tests {
    use super::{super::*, *};

    const PATH: &str = r##"<path d="M0 0h9v9z""##;

    fn tree(content: &str) -> usvg::Tree {
        let doc = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{content}</svg>"#
        );
        guarded(doc.as_bytes(), parse).unwrap()
    }

    fn taken(tree: &usvg::Tree) -> usize {
        layers::peak(tree, Transform::identity(), (10, 10))
            .unwrap()
            .stack
    }

    /// `count` resources, each painted with the next.
    fn chain(count: usize, resource: impl Fn(usize, String) -> String, user: &str) -> String {
        let resources: String = (0..count)
            .map(|i| resource(i, format!("url(#r{})", i + 1)))
            .collect();
        format!("{resources}{PATH} {user}/>")
    }

    fn groups(count: usize, attributes: &str) -> String {
        let (open, close) = (format!("<g {attributes}>").repeat(count), "</g>");
        format!("{open}{PATH}/>{}", close.repeat(count))
    }

    /// Every way resvg draws one thing in another counts.
    #[test]
    fn svg_safety_the_stack_of_what_is_nested_adds_up() {
        let count = 20;
        let docs = [
            ("a group", groups(count, r#"transform="scale(.9)""#)),
            ("a layer", groups(count, r#"opacity=".9""#)),
            (
                "a pattern",
                chain(
                    count,
                    |i, next| {
                        format!(
                            r#"<pattern id="r{i}" patternUnits="userSpaceOnUse" width="9" height="9">{PATH} fill="{next}"/></pattern>"#
                        )
                    },
                    r##"fill="url(#r0)""##,
                ),
            ),
            (
                "a mask",
                chain(
                    count,
                    |i, next| {
                        format!(r#"<mask id="r{i}">{PATH} fill="red" mask="{next}"/></mask>"#)
                    },
                    r##"mask="url(#r0)""##,
                ),
            ),
            (
                "an feImage",
                chain(
                    count,
                    |i, _| {
                        let next = i + 1;
                        format!(
                            r##"<filter id="r{i}"><feImage href="#p{next}"/></filter><g id="p{i}" filter="url(#r{i})">{PATH}/></g>"##
                        )
                    },
                    r##"filter="url(#r0)""##,
                ),
            ),
        ];
        for (nested, content) in docs {
            let stack = taken(&tree(&content));
            assert!(stack > (count - 1) * NODES, "{nested}: {stack}");
        }
        // These have calls of their own, which take less.
        let clips = |next: &dyn Fn(String) -> (String, String)| {
            chain(
                count,
                |i, url| {
                    let (own, childs) = next(format!(r#"clip-path="{url}""#));
                    format!(r#"<clipPath id="r{i}" {own}>{PATH} {childs}/></clipPath>"#)
                },
                r##"clip-path="url(#r0)""##,
            )
        };
        let masks = chain(
            count,
            |i, next| format!(r#"<mask id="r{i}" mask="{next}">{PATH} fill="red"/></mask>"#),
            r##"mask="url(#r0)""##,
        );
        for content in [
            clips(&|url| (url, String::new())),
            clips(&|url| (String::new(), url)),
            masks,
        ] {
            let stack = taken(&tree(&content));
            assert!(stack > NODES + (count - 1) * PART, "{content}: {stack}");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn on_stack<T: Send>(bytes: usize, f: impl FnOnce() -> T + Send) -> T {
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(bytes)
                .spawn_scoped(scope, f)
                .unwrap()
                .join()
                .unwrap()
        })
    }

    #[test]
    #[cfg(any(
        target_vendor = "apple",
        windows,
        target_os = "linux",
        target_os = "android"
    ))]
    fn svg_safety_the_stack_left_is_known() {
        for bytes in [512 << 10, 4 << 20] {
            let (first, deeper) = on_stack(bytes, || {
                #[inline(never)]
                fn deeper() -> usize {
                    let used = std::hint::black_box([1u8; 100 << 10]);
                    left().min(usize::from(used[0]) * usize::MAX)
                }
                (left(), deeper())
            });
            assert!(first > bytes - (64 << 10), "{first} of {bytes}");
            // glibc may give a thread the larger stack of one that ended.
            if cfg!(any(target_vendor = "apple", windows)) {
                assert!(first <= bytes + (64 << 10), "{first} of {bytes}");
            }
            assert!(first - deeper >= 100 << 10, "{first} {deeper}");
        }
    }

    /// Whichever thread draws it, a picture is the same, and one that takes
    /// more stack than any gets is refused.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn svg_safety_a_tree_is_drawn_with_the_stack_it_takes() {
        let tree = tree(&groups(40, r#"opacity=".99""#));
        let stack = taken(&tree);
        assert!(stack > 1 << 20);
        let drawn = |bytes| {
            on_stack(bytes, || {
                let mut pixmap = tiny_skia::Pixmap::new(10, 10).unwrap();
                render(&tree, stack, Transform::identity(), &mut pixmap.as_mut()).unwrap();
                pixmap.take()
            })
        };
        let small = drawn(512 << 10);
        assert!(small.iter().any(|&byte| byte > 0));
        assert_eq!(small, drawn(8 << 20));
        let mut pixmap = tiny_skia::Pixmap::new(10, 10).unwrap();
        let refused = render_on(
            MAX_STACK + 1,
            &tree,
            Transform::identity(),
            &mut pixmap.as_mut(),
        );
        assert_eq!(refused, Err(Error::TooManyNodes));
    }
}
