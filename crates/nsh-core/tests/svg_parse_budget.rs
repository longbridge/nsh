//! What reading an SVG from the network may take. usvg converts what a
//! document shares again for each use, so a small file could make it hold
//! gigabytes or run for minutes: each document here did, and is refused before
//! usvg starts. An allocator that counts tells what either takes.
#![cfg(feature = "svg")]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

use nsh_core::svg::{self, Error};

struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

impl Counting {
    fn add(size: usize) {
        PEAK.fetch_max(HELD.fetch_add(size, Relaxed) + size, Relaxed);
    }
}

// SAFETY: every call goes to the system allocator as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::add(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        HELD.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        Self::add(size);
        HELD.fetch_sub(layout.size(), Relaxed);
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The most reading a document may hold, beside the document.
const LIMIT: usize = 512 << 20;

fn document(content: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100">{content}</svg>"#
    )
}

/// The result of reading `doc` and the most it held meanwhile.
fn read(doc: &str) -> (Result<(), Error>, usize) {
    let before = HELD.load(Relaxed);
    PEAK.store(before, Relaxed);
    let result = svg::size(doc.as_bytes()).map(|_| ());
    (result, PEAK.load(Relaxed) - before)
}

fn numbers(count: usize) -> String {
    "1 ".repeat(count)
}

fn stops(count: usize) -> String {
    (0..count)
        .map(|i| {
            format!(
                r##"<stop offset="{}" stop-color="#abc"/>"##,
                i as f32 / count as f32
            )
        })
        .collect()
}

fn rects(count: usize, attributes: &str) -> String {
    format!(r#"<rect width="9" height="9" {attributes}/>"#).repeat(count)
}

#[test]
fn amplified_documents_are_refused_before_they_are_converted() {
    let gradient = format!(
        r#"<linearGradient id="g">{}</linearGradient>"#,
        stops(10_000)
    );
    let own = rects(10_000, "fill='url(#g)'");
    let plain = rects(10_000, "");
    let line = |marker: &str| format!(r#"<path d="M0 0{}" {marker}/>"#, "h1".repeat(100));
    let nested_markers: String = (0..4)
        .map(|i| {
            let marker = format!("marker-mid='url(#m{})'", i - 1);
            format!(r#"<marker id="m{i}">{}</marker>"#, line(&marker))
        })
        .collect();
    let kernel = format!(
        r#"<filter id="f"><feConvolveMatrix order="200" kernelMatrix="{}"/></filter>"#,
        numbers(40_000)
    );
    let documents = [
        ("a gradient for each shape", format!("{gradient}{own}")),
        ("an inherited one", format!("{gradient}<g fill='url(#g)'>{plain}</g>")),
        ("one from a stylesheet", format!("<style>rect{{fill:url(#g)}}</style>{gradient}{plain}")),
        (
            "one that takes its stops from another",
            format!("{gradient}<linearGradient id='h' href='#g'/><g fill='url(#h)'>{plain}</g>"),
        ),
        (
            "one a marker takes from its shape",
            format!(
                "{gradient}<marker id='m'><path d='M0 0h1v1' fill='context-stroke'/></marker><path stroke='url(#g)' marker-mid='url(#m)' d='M0 0{}'/>",
                "h1v1".repeat(5_000)
            ),
        ),
        (
            "one the target of a filter inherits",
            format!(
                "{gradient}<g fill='url(#g)'><path id='t' d='M0 0h9v9'/></g><filter id='f'><feImage href='#t'/></filter>{}",
                rects(10_000, "filter='url(#f)'")
            ),
        ),
        ("nested markers", format!("{nested_markers}{}", line("marker-mid='url(#m3)'"))),
        (
            "a pattern for each shape",
            format!(
                "<pattern id='p' width='1' height='1'>{}</pattern><g fill='url(#p)'>{}</g>",
                rects(3_000, ""),
                rects(3_000, "")
            ),
        ),
        ("a filter for each shape", format!("{kernel}{}", rects(10_000, "filter='url(#f)'"))),
        (
            "dashes for each shape",
            format!("<g stroke='red' stroke-dasharray='{}'>{plain}</g>", numbers(50_000)),
        ),
        (
            "dashes for each character",
            format!(
                "<text stroke='red' stroke-dasharray='{}' x='{}'>{}</text>",
                numbers(50_000),
                numbers(10_000),
                "a".repeat(10_000)
            ),
        ),
        (
            "copies of a long path",
            format!(
                "<path id='p' d='M0 0{}'/>{}",
                "h1".repeat(50_000),
                "<use href='#p'/>".repeat(10_000)
            ),
        ),
        (
            "copies of an image",
            format!(
                "<image id='i' width='9' height='9' href='data:image/png;base64,{}'/>{}",
                "A".repeat(1 << 20),
                "<use xlink:href='#none' href='#i'/>".repeat(2_000)
            ),
        ),
        (
            "a long declaration for each element",
            format!("<style>*{{font-family:{}}}</style>{}", "a".repeat(200_000), "<g/>".repeat(30_000)),
        ),
        (
            "a list of selectors",
            format!("<style>{}b{{{}}}</style>", "a,".repeat(20_000), "x:y;".repeat(20_000)),
        ),
        (
            "gradients in a chain",
            (0..20_000)
                .map(|i| format!("<linearGradient id='g{i}' href='#g{}'/><rect width='9' height='9' fill='url(#g{i})'/>", i + 1))
                .collect(),
        ),
        ("many spans", format!("<text>{}</text>", "<tspan>a</tspan>".repeat(20_000))),
        (
            "many shapes in many groups",
            format!("{}{}{}", "<g>".repeat(100), rects(60_000, ""), "</g>".repeat(100)),
        ),
        (
            "clip paths usvg makes",
            "<svg width='1' height='1'/>".repeat(200_000),
        ),
        (
            "copies of comments",
            format!(
                "<g id='a'>{}</g>{}",
                "<!---->".repeat(100_000),
                "<use href='#a'/>".repeat(20_000)
            ),
        ),
        ("many attributes", {
            let attributes: String = (0..60_000).map(|i| format!("a{i}='' ")).collect();
            format!("<g {attributes}/>")
        }),
    ];
    for (name, content) in documents {
        let doc = document(&content);
        let (result, peak) = read(&doc);
        assert_eq!(result, Err(Error::TooManyNodes), "{name}");
        // Little more than the XML tree.
        assert!(
            peak < 16 * doc.len() + (4 << 20),
            "{name} held {peak} bytes"
        );
    }

    // The XML parser would overflow the stack of any thread.
    for open in ["<g>", "<g a='/>'>", "<g><!--</g>--><![CDATA[</g>]]>"] {
        let (result, _) = read(&document(&open.repeat(100_000)));
        assert_eq!(result, Err(Error::TooManyNodes), "{open}");
    }

    // An entity repeats its text before there is a tree.
    let entity = format!(
        "<!DOCTYPE svg [<!ENTITY a '{}'>]>{}",
        "x".repeat(20_000),
        document(&"<g id='&a;'/>".repeat(50_000))
    );
    assert_eq!(read(&entity).0, Err(Error::TooLarge));

    // The largest documents that repeat nothing are read, within the limit.
    let doc = document(&rects(560_000, "").replace(" />", "/>"));
    assert!(doc.len() > svg::MAX_BYTES * 9 / 10);
    let (result, peak) = read(&doc);
    assert_eq!(result, Ok(()));
    assert!(peak < LIMIT, "{peak}");
}
