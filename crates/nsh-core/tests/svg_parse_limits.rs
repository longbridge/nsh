//! What the XML and CSS parsers may take for an SVG from the network. A small
//! file could make them hold gigabytes or run for minutes: each document here
//! did, and is refused before they read it. An allocator that counts tells what
//! either takes.
#![cfg(feature = "svg")]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::{Duration, Instant},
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

/// What refusing a document may take. Each takes two seconds at most in a debug
/// build, and minutes when a check goes through the same elements again and again.
const LONGEST: Duration = Duration::from_secs(60);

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
            "a list where references nest deeply",
            format!(
                "<style>{}b{{{}}}</style>{}",
                "a,".repeat(5_000),
                "x:y;".repeat(5_000),
                (0..10_000)
                    .map(|i| format!("<pattern id='p{i}' fill='url(#p{})'/>", i + 1))
                    .collect::<String>()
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
        (
            "a style that is copied",
            format!(
                "<g id='a'><g style='x:{}'/></g><defs>{}</defs>",
                "+".repeat(40_000),
                "<use href='#a'/>".repeat(200)
            ),
        ),
        (
            "a copy of copies of a style",
            format!(
                "<g id='a' style='x:{}'/><g id='b'>{}</g>{}",
                "+".repeat(1_000),
                "<use href='#a'/>".repeat(200),
                "<use href='#b'/>".repeat(200)
            ),
        ),
        (
            "copies of a style without errors",
            format!(
                "<g id='a' style='x:{}'/>{}",
                "a".repeat(400_000),
                "<use href='#a'/>".repeat(20_000)
            ),
        ),
        (
            "copies in a cycle",
            format!(
                "<g id='a' style='x:{}'>{1}{1}</g><g id='b'>{2}</g><g id='c'>{3}</g>",
                "+".repeat(2_000),
                "<use href='#b'/>",
                "<use href='#c'/>",
                "<use href='#a'/>"
            ),
        ),
        (
            "many uses of a large group",
            format!(
                "<g id='s' style='{}'>{shape}<use href='#s'/></g><g id='a'>{}</g>{}",
                "fill:red;stroke:#abc;".repeat(10),
                "<use href='#s'/>".repeat(100_000),
                "<use href='#a'/>".repeat(100_000)
            ),
        ),
        (
            "uses of a long link",
            format!(
                "<g id='s' style='{}'><use href='#{}'/></g>{}",
                "fill:red;stroke:#abc;".repeat(10),
                "a".repeat(4_000_000),
                format!("<g>{}</g>", "<use href='#s'/>".repeat(10)).repeat(40_000)
            ),
        ),
        (
            "copies of what holds a use of another namespace",
            format!(
                "<defs><g id='a'><g style='x:{}'/><other:use xmlns:other='x' href='#a'/></g></defs>{}",
                "+".repeat(4_000),
                "<use href='#a'/>".repeat(50_000)
            ),
        ),
        ("many namespaces", {
            let declared: String = (0..4_000).map(|i| format!("xmlns:n{i}='{i}' ")).collect();
            format!("<g {declared}>{}</g>", "<g xmlns:z=''/>".repeat(50_000))
        }),
        (
            "a long namespace",
            format!("<g xmlns:a='{}'/>", "a".repeat(100_000)),
        ),
        ("many attributes", {
            let attributes: String = (0..60_000).map(|i| format!("a{i}='' ")).collect();
            format!("<g {attributes}/>")
        }),
    ];
    for (name, content) in documents {
        let doc = document(&content);
        let start = Instant::now();
        let (result, peak) = read(&doc);
        let took = start.elapsed();
        assert_eq!(result, Err(Error::TooManyNodes), "{name}");
        assert!(took < LONGEST, "{name} took {took:?}");
        // Little more than the XML tree.
        assert!(
            peak < 16 * doc.len() + (4 << 20),
            "{name} held {peak} bytes"
        );
    }

    // usvg follows a use that leads back when no element has a namespace.
    let plain = format!(
        "<svg><g id='a' style='x:{}'><use href='#a'/></g></svg>",
        "+".repeat(10_000)
    );
    assert_eq!(read(&plain).0, Err(Error::TooManyNodes));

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
            "rules after a comment with an apostrophe",
            format!(
                "<style>/* don't {{ edit */{}</style>{shape}",
                ".a,.b > c{fill:url(#a);stroke:#123;content:'(;'}".repeat(800)
            ),
        ),
        (
            "an image in a style",
            format!(
                "<g style='background:url(data:image/png;base64,{})'>{shape}</g>",
                "A1/+".repeat(500_000)
            ),
        ),
        (
            "data in a script",
            format!(
                "<script><![CDATA[{}]]></script><!-- {} -->{shape}",
                r#""a","xmlns","#.repeat(40_000),
                r#"<g "a" "#.repeat(40_000)
            ),
        ),
        (
            "uses that lead to themselves",
            format!(
                "<g id='a' style='{0}'>{shape}<use href='#a'/></g><use id='b' href='#c'/><g id='c' style='{0}'>{shape}<use href='#b'/></g>",
                "fill:red;stroke:#abc;stroke-width:1.5;".repeat(10),
            ),
        ),
        (
            "uses that name each other, and one in what is no part of SVG",
            format!(
                "<g style='{}'>{shape}</g><use id='a' href='#b'/><use id='b' href='#a'/><use href='#c'/><other id='c'><use href='#d'/></other><g id='d'><use href='#c'/></g>",
                "fill:red;stroke:#abc;stroke-width:1.5;".repeat(5),
            ),
        ),
        (
            "a copy with both kinds of link",
            (1..25).fold(
                format!("<g id='g0' style='x:{}'/>", "+".repeat(300)),
                |all, i| {
                    let last = i - 1;
                    format!("{all}<g id='g{i}'><use href='#g{last}' xlink:href='#g{last}'/></g>")
                },
            ),
        ),
        (
            "copies of a shape with a style",
            format!(
                "<defs><rect id='a' style='{}'/></defs>{}",
                "fill:red;stroke:#abc;stroke-width:1.5;".repeat(10),
                "<use href='#a'/>".repeat(20_000)
            ),
        ),
        (
            "very many copies of a style",
            format!(
                "<defs><g id='a'>{}</g></defs>{}",
                format!(
                    "<g style='{}'/>",
                    "fill:red;stroke:#abc;stroke-width:1.500;".repeat(6)
                )
                .repeat(10),
                "<use href='#a'/>".repeat(28_000)
            ),
        ),
        (
            "a comment that holds a rule in a list of selectors",
            format!(
                "<style>.a, /* .b {{ fill:blue }} */ .c{{fill:red;src:url({})}}</style>{shape}",
                "A".repeat(200_000)
            ),
        ),
        (
            "copies of a text with a title",
            format!(
                "<text id='a'>a<title style='x:{}'/></text>{}",
                "+".repeat(40_000),
                "<use href='#a'/>".repeat(20)
            ),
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

    // Each use names one of many nested elements: they are walked once.
    let ids = 0..900;
    let nested: String = ids.clone().map(|i| format!("<g id='n{i}'>")).collect();
    let uses: String = ids.map(|i| format!("<use href='#n{i}'/>")).collect();
    let nested = document(&format!(
        "<defs>{nested}<g style='x:{}'/>{}{}</defs>{uses}",
        "a".repeat(300),
        "<g/>".repeat(20_000),
        "</g>".repeat(900)
    ));
    assert_eq!(read(&nested).0, Err(Error::TooManyNodes));

    // Illustrator may write a style as an entity.
    let styles: String = (0..60)
        .map(|i| format!("<!ENTITY st{i} \"fill:#123;stroke:#456;stroke-width:{i};\">"))
        .collect();
    let paths: String = (0..4_000)
        .map(|i| format!("<path style='&st{};' d='M0 0h9v9z'/>", i % 60))
        .collect();
    let styles = format!("<!DOCTYPE svg [{styles}]>{}", document(&paths));
    assert_eq!(read(&styles).0, Ok(()));

    // As Illustrator writes them.
    let namespaces: String = ('a'..='z')
        .map(|name| {
            let path = "extensions/".repeat(9);
            format!("<!ENTITY {name} \"http://ns.example.com/{path}{name}/1.0/\">")
        })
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
fn a_short_document_is_checked_for_what_it_can_repeat() {
    let shape = "<rect width='9' height='9'/>";
    // Each group holds the last one twice.
    let copies: String = (1..20)
        .map(|i| {
            format!(
                "<g id='g{i}'>{}</g>",
                format!("<use href='#g{}'/>", i - 1).repeat(2)
            )
        })
        .collect();
    let copies = document(&format!(
        "<g id='g0' style='x:{}'/>{copies}",
        "+".repeat(2_500)
    ));
    assert!(copies.len() < 5_000);
    assert_eq!(read(&copies).0, Err(Error::TooManyNodes));

    let entities = format!(
        "<!DOCTYPE svg [<!ENTITY a '{}'><!ENTITY b '{}'>]>{}",
        "x".repeat(2_000),
        "&a;".repeat(250),
        document(&"<g id='&b;'/>".repeat(150))
    );
    assert!(entities.len() < 5_000);
    assert_eq!(read(&entities).0, Err(Error::TooLarge));

    // The rest is read without a check. These rules take the most.
    let rules = document(&format!(
        "<style>{}b{{{}}}</style>{shape}",
        "a,".repeat(1_200),
        "x:y;".repeat(600)
    ));
    assert!((4_900..5_120).contains(&rules.len()), "{}", rules.len());
    let (result, peak) = read(&rules);
    assert_eq!(result, Ok(()));
    assert!(peak < 64 << 20, "held {peak} bytes");
}

#[test]
fn what_the_parsers_repeat_is_bounded() {
    text_the_parsers_repeat_is_refused_before_they_read_it();
    large_drawings_are_read();
    a_short_document_is_checked_for_what_it_can_repeat();
}
