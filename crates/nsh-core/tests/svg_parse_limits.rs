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

/// Many elements that many rules set a long value for.
fn each_takes_much(selector: &str, element: &str) -> String {
    let rule = format!("{selector}{{font-family:{}}}", "a".repeat(100));
    format!(
        "<style>{}</style>{}",
        rule.repeat(200),
        element.repeat(20_000)
    )
}

/// Little text whose uses make 4^8 copies of a shape. The sheet is so short that
/// only the number of copies tells that it takes much.
fn nested_icon(group: impl Fn(usize, &str) -> String) -> String {
    let groups: String = (0..8)
        .map(|i| group(i, &format!("<use href='#l{}'/>", i + 1).repeat(4)))
        .collect();
    let rule = format!("*{{{}}}", "font:9px a;".repeat(3));
    format!("<style>{rule}</style><defs>{groups}<path id='l8'/></defs><use href='#l0'/>")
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
        (
            "a selector that goes through the ancestors again and again",
            format!(
                "<style>x{}{{mask:none}}</style>{}{}",
                " g".repeat(19),
                "<g>".repeat(40),
                "</g>".repeat(40)
            ),
        ),
        (
            "such a selector after a string that ends a block",
            format!(
                "<style>a{{b:'}} @media{{ '}} x{}{{mask:none}}</style>{}{}",
                " g".repeat(19),
                "<g>".repeat(40),
                "</g>".repeat(40)
            ),
        ),
        (
            "a selector of very many siblings",
            format!(
                "<style>*{}{{fill:red}}</style>{shape}{}",
                "+*".repeat(40_000),
                "<g/>".repeat(40_000)
            ),
        ),
        (
            "many rules for many elements",
            format!(
                "<style>{}</style>{}",
                "a{mask:none}".repeat(2_000),
                "<g/>".repeat(300_000)
            ),
        ),
        (
            "many rules in one list",
            format!(
                "<style>{}b{{mask:none}}</style>{}",
                "a,".repeat(20_000),
                "<g/>".repeat(30_000)
            ),
        ),
        (
            "many selectors for one long value",
            format!(
                "<style>{}*{{fill:{}}}</style>{shape}",
                "*,".repeat(40_000),
                "a".repeat(300_000)
            ),
        ),
        (
            "many selectors for many declarations in a short text",
            format!(
                "<style>{}*{{{}}}</style>{}",
                "*,".repeat(400),
                "font:9px a;".repeat(300),
                "<g/>".repeat(60)
            ),
        ),
        (
            "elements far from the one before",
            format!(
                "<style>{}</style><g/>{}<g/>",
                "*+*{x:y}".repeat(3_000),
                "<!---->".repeat(150_000)
            ),
        ),
        (
            "rules for what a use copies",
            format!(
                "<style>{}</style><g id='a'>{}</g>{}",
                "a{mask:none}".repeat(2_000),
                "<g/>".repeat(1_000),
                "<use href='#a'/>".repeat(900)
            ),
        ),
        ("more copies than a number holds", {
            let group = |i: usize| {
                let uses = format!("<use href='#l{}'/>", i + 1).repeat(260);
                format!("<g id='l{i}'>{uses}<path/></g>")
            };
            let groups: String = (1..8).map(group).collect();
            format!(
                "<g fill='inherit'/>{groups}<g id='l8'>{}</g><use href='#l1'/>",
                "<path/>".repeat(260)
            )
        }),
        (
            "an icon with uses in one another",
            nested_icon(|i, uses| format!("<g id='l{i}'>{uses}</g>")),
        ),
        (
            "an icon with uses in one another by an id with a namespace",
            nested_icon(|i, uses| format!("<g xml:id='l{i}'>{uses}</g>")),
        ),
        (
            "an element in many, after others like it in none",
            format!(
                "<style>b * * * * * * a{{x:y}}</style>{}{}<a/>{}",
                "<a/>".repeat(100),
                "<g>".repeat(200),
                "</g>".repeat(200)
            ),
        ),
        (
            "rules for a class with quotes in it",
            each_takes_much("[class=\"'a'\"]", "<a class=\"'a'\"/>"),
        ),
        (
            "rules for an id among others",
            each_takes_much("[id~=\"'a'\"]", "<a id=\"b 'a'\"/>"),
        ),
        (
            "rules for a value with a space",
            each_takes_much("[x='a b']", "<a x='a b'/>"),
        ),
        ("rules for a name", each_takes_much("b,a", "<a/>")),
        (
            "rules for the ninth attribute",
            each_takes_much(
                "[a='']{}[b='1']{}[c='1']{}[d='1']{}[e='1']{}[f='1']{}[g='1']{}[h='1']{}[i='1']{}[j='1']",
                "<a j='1'/>",
            ),
        ),
        (
            "many declarations for many elements",
            format!(
                "<style>*{{{}}}</style>{}",
                "x:y;".repeat(2_000),
                "<g/>".repeat(200_000)
            ),
        ),
        (
            "declarations that set much",
            format!(
                "<style>*{{{}}}</style>{}",
                "font:9px a;marker:none;".repeat(3_000),
                "<g/>".repeat(20_000)
            ),
        ),
        (
            // What looks like a block in it has no end.
            "a selector for many ancestors after a string with braces",
            format!(
                "<style>a{{b:\"}}@media x{{{{\"}}b {}a{{x:y}}</style>{}{}{}",
                "g ".repeat(12),
                "<g>".repeat(40),
                "<a/>".repeat(100),
                "</g>".repeat(40)
            ),
        ),
        (
            "a long value for many elements",
            format!(
                "<style>*{{font-family:{}}}</style>{}",
                "a".repeat(20_000),
                "<g/>".repeat(100_000)
            ),
        ),
        (
            "values looked for in what the elements are in",
            format!(
                "<style>a{{{}}}</style>{}{}{}",
                "fill:inherit;".repeat(1_000),
                "<g>".repeat(900),
                "<a/>".repeat(5_000),
                "</g>".repeat(900)
            ),
        ),
        (
            "values looked for in elements with a long style",
            format!(
                "<style>a{{{}}}</style>{}{}{}",
                "font:9px inherit;".repeat(500),
                format!(
                    "<g style='{}'>",
                    "fill:red;stroke:red;opacity:1;mask:none;font-size:9px;".repeat(5)
                )
                .repeat(900),
                "<a/>".repeat(500),
                "</g>".repeat(900)
            ),
        ),
        (
            "attributes that take values from elements with rules",
            format!(
                "<style>.x{{{}}}</style>{}<g id='a'>{}</g>{}{}",
                "fill:red;stroke:red;opacity:1;mask:none;font:9px a;marker:none;",
                "<g class='x'>".repeat(900),
                "<g fill-rule='inherit' style='kerning:inherit'/>".repeat(1_000),
                "<use href='#a'/>".repeat(900),
                "</g>".repeat(900)
            ),
        ),
        (
            "attributes that take values from elements with many",
            format!(
                "{}<g id='a'>{}</g>{}{}",
                "<g fill='red' stroke='red' opacity='1' mask='none' color='red'>".repeat(900),
                "<g fill-rule='inherit' kerning='inheri&#116;'/>".repeat(1_000),
                "<use href='#a'/>".repeat(900),
                "</g>".repeat(900)
            ),
        ),
        (
            "many elements in one with a long class",
            format!(
                "<style>.x&gt;a{{fill:red}}</style><g class='{}y'>{}</g>",
                " ".repeat(200_000),
                "<a/>".repeat(60_000)
            ),
        ),
        ("long names that differ at the end", {
            let name = "a".repeat(100_000);
            let uses = |id: &str| format!("<use href='#{id}'/>").repeat(100);
            format!(
                "<style>{}</style><g id='a' {name}=''/><g id='b'>{}</g><g id='c'>{}</g>{}",
                format!("[{name}b]{{x:y}}").repeat(4),
                uses("a"),
                uses("b"),
                uses("c")
            )
            .replace(&format!("{name}="), &format!("{name}c="))
        }),
        (
            "very many stylesheets",
            "<style>a{x:y}</style>".repeat(60_000),
        ),
        (
            "very many stylesheets beside a copy of itself",
            "<style>a{x:y}</style>".repeat(60_000) + "<use id='x' href='#x'/><g fill='inherit'/>",
        ),
        ("many namespaces", {
            let declared: String = (0..4_000).map(|i| format!("xmlns:n{i}='{i}' ")).collect();
            format!("<g {declared}>{}</g>", "<g xmlns:z=''/>".repeat(50_000))
        }),
        (
            "a long namespace",
            format!("<g xmlns:a='{}'/>", "a".repeat(100_000)),
        ),
        (
            "values taken through copies in copies, beside a long one",
            {
                // The rule is for nothing here, but too long to hold for each.
                let names = "stroke stroke-width opacity color stroke-linecap stroke-linejoin \
                         stroke-miterlimit fill-opacity stroke-opacity fill-rule clip-rule \
                         font-size font-weight font-style visibility display overflow \
                         letter-spacing word-spacing text-anchor writing-mode direction \
                         stop-color stop-opacity flood-color flood-opacity lighting-color \
                         color-interpolation shape-rendering image-rendering text-rendering \
                         baseline-shift dominant-baseline alignment-baseline font-family \
                         font-stretch font-variant stroke-dashoffset";
                let style: String = names.split(' ').map(|name| format!("{name}:1;")).collect();
                let layers: String = (0..80)
                    .map(|i| {
                        let inside = match i {
                            79 => "<g fill='inherit'/>".repeat(12_000),
                            _ => format!("<use href='#l{}'/>", i + 1),
                        };
                        let groups = format!("<g style='{style}'>").repeat(9);
                        let end = "</g>".repeat(10);
                        format!("<g id='l{i}' style='{style}'>{groups}{inside}{end}")
                    })
                    .collect();
                let long = "a".repeat(8_000);
                format!("<style>.z{{font-family:{long}}}</style><defs>{layers}</defs>{shape}")
            },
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
        // Little more than the XML tree and the rules.
        assert!(
            peak < 16 * doc.len() + (16 << 20),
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
            "rules for attributes",
            format!(
                "<style>{}</style>{}",
                (0..200)
                    .map(|i| format!("path[class='c{i}']{{fill:#abc;stroke-width:1px}}"))
                    .collect::<String>(),
                "<path class='c7' d='M0 0h9v9z'/><path class='c9'/>".repeat(15_000)
            ),
        ),
        ("rules for ids", {
            let rule = |i| format!("#p{i}{{fill:#abc;stroke-width:1px}}");
            let path = |i| format!("<path id='p{i}' d='M0 0h9v9z'/>");
            let rules: String = (0..200).map(rule).collect();
            let paths: String = (0..20_000).map(path).collect();
            format!("<style>{rules}</style>{paths}")
        }),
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
            "selectors of every kind",
            format!(
                "<style>{}</style>{}",
                "svg .a .b, .a > .b + .b, rect[class~='b'], #c:first-child{fill:inherit}"
                    .repeat(100),
                "<g class='a'><g><rect class='b' width='9' height='9'/><rect class='b' width='9' height='9'/></g></g>"
                    .repeat(1_000)
            ),
        ),
        (
            "attributes that take values from around",
            "<g fill='red'><g><use href='#a'/><rect id='a' width='9' height='9' fill='inherit' style='stroke:inherit'/></g></g>"
                .repeat(5_000),
        ),
        (
            "very many classes",
            format!(
                "<style>{}</style>{}",
                (0..1_000)
                    .map(|i| format!(".c{i}{{fill:#abc}}"))
                    .collect::<String>(),
                (0..10_000)
                    .map(|i| format!("<path class='c{}' d='M0 0h9v9z'/>", i % 1_000))
                    .collect::<String>()
            ),
        ),
        (
            // Looking for the element before each one goes past no other.
            "many rules for many elements in one",
            format!(
                "<style>{}</style><g>{}</g>",
                "*{fill:#abc;stroke-width:1}".repeat(20),
                "<path d='M0 0h9v9z'/>".repeat(100_000)
            ),
        ),
        (
            "names for the element before",
            format!(
                "<style>{}</style><g>{}</g>",
                (0..200)
                    .map(|i| format!("#p{i} + path{{fill:#abc}}"))
                    .collect::<String>(),
                (0..30_000)
                    .map(|i| format!("<path id='p{i}' d='M0 0h9v9z'/>"))
                    .collect::<String>()
            ),
        ),
        (
            "escaped names",
            "<rect width='9' height='9' id='a&amp;b'/>".repeat(20_000),
        ),
    ];
    for (name, content) in documents {
        let start = Instant::now();
        let (result, peak) = read(&document(&content));
        let took = start.elapsed();
        assert_eq!(result, Ok(()), "{name}");
        assert!(took < LONGEST, "{name} took {took:?}");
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
