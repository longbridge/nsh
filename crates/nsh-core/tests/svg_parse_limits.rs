//! What the XML and CSS parsers may take for an SVG from the network. A small
//! file could make them hold gigabytes or run for minutes: each document here
//! did, and is refused before they read it. An allocator that counts tells what
//! either takes.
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

fn text_the_parsers_repeat_is_refused_before_they_read_it() {
    let shape = "<rect width='9' height='9'/>";
    let list = format!(
        "<style>{}b{{{}}}</style>",
        "a,".repeat(3_000),
        "x:y;".repeat(3_000)
    );
    let documents = [
        (
            "a list of selectors",
            format!(
                "<style>{}b{{{}}}</style>{shape}",
                "a,".repeat(20_000),
                "x:y;".repeat(20_000)
            ),
        ),
        (
            "several lists of selectors",
            format!("{}{shape}", list.repeat(12)),
        ),
        (
            "a string that hides a brace",
            format!(
                "<style>{}b[x=\"{{}}\"]{{{}}}</style>{shape}",
                "a,".repeat(20_000),
                "x:y;".repeat(20_000)
            ),
        ),
        (
            "a list after an at-rule",
            format!(
                "<style>@import x;{}b{{{}}}</style>{shape}",
                "a,".repeat(20_000),
                "x:y;".repeat(20_000)
            ),
        ),
        (
            "a list that no name of an at-rule starts",
            format!(
                "<style>@ {}b{{{}}}</style>{shape}",
                "a,".repeat(20_000),
                "x:y;".repeat(20_000)
            ),
        ),
        (
            "a list that goes on past a brace",
            format!(
                "<style>{}b$}}{{{}}}</style>{shape}",
                "a,".repeat(20_000),
                "x:y;".repeat(20_000)
            ),
        ),
        (
            "a list without a block",
            format!("<style>{}b</style>{shape}", "a,".repeat(3_000_000)),
        ),
        (
            "a function that hides a brace",
            format!(
                "<style>{}b{{x:url(}});{}}}</style>{shape}",
                "a,".repeat(20_000),
                "x:y;".repeat(20_000)
            ),
        ),
        (
            "a comment that hides a brace",
            format!(
                "<style>{}b{{/*/}}/*/{}}}</style>{shape}",
                "a,".repeat(20_000),
                "x:y;".repeat(20_000)
            ),
        ),
        (
            "a rule in a rule",
            format!(
                "<style>{}b{{{}c{{}}}}</style>{shape}",
                "a,".repeat(20_000),
                "x:y;".repeat(20_000)
            ),
        ),
        (
            "declarations without semicolons",
            format!(
                "<style>{}b{{{}}}</style>{shape}",
                "a,".repeat(20_000),
                "x:y*".repeat(20_000)
            ),
        ),
        (
            "a long style attribute",
            format!("<g style='{}'>{shape}</g>", "x:y;".repeat(250_000)),
        ),
        (
            "many long style attributes",
            format!("<g style='{}'/>", "x:y;".repeat(40_000)).repeat(8),
        ),
        (
            "a rule of many declarations",
            format!("<style>g{{{}}}</style>{shape}", "fill:red;".repeat(100_000)),
        ),
        (
            "a value of many numbers",
            format!(
                "<style>g{{stroke-dasharray:{}}}</style>{shape}",
                "1 ".repeat(200_000)
            ),
        ),
        (
            "a value of many colors",
            format!("<style>g{{x:{}}}</style>{shape}", "#1".repeat(200_000)),
        ),
        (
            "at-rules without a name",
            format!("<style>{}</style>{shape}", "@".repeat(200_000)),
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

    // An entity repeats its text before there is a tree, also one that holds
    // what looks like another or the end of the declarations.
    for start in ["", r#"<!ENTITY "" "#, "]><svg>", "<!-- "] {
        let entity = format!(
            "<!DOCTYPE svg [<!ENTITY a '{start}{}'>]>{}",
            "x".repeat(20_000),
            document(&"<g id='&a;'/>".repeat(50_000))
        );
        assert_eq!(read(&entity).0, Err(Error::TooLarge), "{start}");
    }
}

fn large_drawings_are_read() {
    let shape = "<rect width='9' height='9'/>";
    let classes: String = (0..500)
        .map(|i| format!(".c{i}{{fill:#abc;stroke-width:1px;opacity:.5}}"))
        .collect();
    let font = format!(
        "@font-face{{font-family:'A';src:url(\"data:font/woff2;base64,{}\");unicode-range:{}}}",
        "A".repeat(3 << 20),
        "U+4E00-4E02,".repeat(90)
    );
    let documents = [
        ("only shapes", shape.repeat(560_000)),
        (
            "classes",
            format!(
                "<style>{classes}</style>{}",
                "<path class='c7' d='M0 0h9v9z'/>".repeat(20_000)
            ),
        ),
        (
            "a font and classes",
            format!("<style>{classes}{font}</style>{shape}"),
        ),
        (
            "a style for each shape",
            "<rect style='fill:red;stroke:#abc;stroke-width:1.5' width='9' height='9'/>"
                .repeat(100_000),
        ),
        (
            "escaped names",
            "<rect width='9' height='9' id='a&amp;b'/>".repeat(20_000),
        ),
    ];
    for (name, content) in documents {
        let (result, peak) = read(&document(&content));
        assert_eq!(result, Ok(()), "{name}");
        assert!(peak < LIMIT, "{name} held {peak} bytes");
    }

    // As Illustrator writes them.
    let namespaces: String = ('a'..'k')
        .map(|name| format!("<!ENTITY {name} \"http://ns.example.com/{name}/1.0/\">"))
        .collect();
    let entities = format!(
        "<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"x.dtd\" [{namespaces}]>{}",
        document(&format!(
            "<g xmlns:x='&a;' xmlns:y='&b;'>{}</g>",
            shape.repeat(100_000)
        ))
    );
    assert_eq!(read(&entities).0, Ok(()));
}

/// One test, as the counts are of the whole process.
#[test]
fn what_the_parsers_repeat_is_bounded() {
    text_the_parsers_repeat_is_refused_before_they_read_it();
    large_drawings_are_read();
}
