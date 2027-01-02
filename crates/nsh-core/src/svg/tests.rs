use std::{io::Write, path::PathBuf, time::Instant};

use super::{
    nesting::Sheets,
    root::{MAX_NODES, MIN_CONTENT},
    *,
};

const ICON: &[u8] = include_bytes!("testdata/icon.svg");
const LOGO: &[u8] = include_bytes!("testdata/logo.svg");
const HALF_ALPHA: &[u8] = include_bytes!("testdata/half-alpha.svg");
const TEXT: &[u8] = include_bytes!("testdata/text.svg");

/// A red square that fills its 10 × 10 viewport.
const RED: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#f00"/></svg>"##;

fn pt(width: f32, height: f32) -> Size<Points> {
    Size::new(Points(width), Points(height))
}

fn pixel(raster: &Raster, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * raster.width + x) * 4) as usize;
    raster.pixels[i..i + 4].try_into().unwrap()
}

fn transparent(raster: &Raster) -> bool {
    raster.pixels.iter().all(|&b| b == 0)
}

fn svg(attrs: &str) -> Vec<u8> {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" {attrs}><rect width="1" height="1"/></svg>"#)
        .into_bytes()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

/// A directory of its own for one test's files.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nsh-svg-{}-{test}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_namespace_may_end_in_any_character() {
    // With a `use`, however short, the namespaces are checked.
    for name in ["urn:é", "urn:名", "é", ""] {
        for quote in ['"', '\''] {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:x={quote}{name}{quote} width="10" height="10"><defs><rect id="a" width="1" height="1"/></defs><use href="#a"/></svg>"##
            );
            assert_eq!(size(svg.as_bytes()), Ok(pt(10.0, 10.0)), "{svg}");
        }
    }
}

#[test]
fn svg_raster_sniffs_bytes_not_names() {
    assert!(sniff(ICON));
    assert!(
        sniff(LOGO),
        "XML declaration, comment and doctype before <svg"
    );
    assert!(sniff(b"\xEF\xBB\xBF  \n<svg/>"));
    assert!(sniff(b"<!DOCTYPE svg [ <!ENTITY a \"b>\"> ]><svg>"));
    // A `]` in a quoted value or a comment of the internal subset is no end.
    assert!(sniff(b"<!DOCTYPE svg [ <!ENTITY a \"]\"> ]><svg>"));
    assert!(sniff(
        b"<!DOCTYPE svg [ <!ENTITY a 'x]'> <!-- ] > ' --> ]><svg>"
    ));
    assert!(sniff(b"<!DOCTYPE svg PUBLIC \"a>\" \"b[\" [ ]><svg>"));
    assert!(!sniff(b"<!DOCTYPE svg [ <!ENTITY a \"]\"> ]><html>"));
    assert!(!sniff(b"<!DOCTYPE svg [ <!-- ]><svg>"));
    assert!(sniff(&gzip(ICON)), ".svgz");
    assert!(!sniff(b"\x89PNG\r\n\x1a\n"));
    assert!(!sniff(b"\xFF\xD8\xFF\xE0"));
    assert!(!sniff(b"<html><svg></svg></html>"));
    assert!(!sniff(b"<svgx>"));
    assert!(!sniff(b"<?xml version=\"1.0\""));
    assert!(!sniff(b""));
    assert!(!sniff(&gzip(b"not an svg")));
}

#[test]
fn svg_raster_size_from_width_height_and_view_box() {
    assert_eq!(size(ICON).unwrap(), pt(24.0, 24.0), "viewBox only");
    assert_eq!(
        size(LOGO).unwrap(),
        pt(48.0, 24.0),
        "width/height win over the viewBox"
    );
    assert_eq!(
        size(&svg(r#"width="30" height="20""#)).unwrap(),
        pt(30.0, 20.0)
    );
    assert_eq!(
        size(&svg(r#"width="10.5" height="10""#)).unwrap(),
        pt(10.5, 10.0),
        "fractions kept"
    );
    assert_eq!(
        size(&svg(r#"width="30px" height="1in""#)).unwrap(),
        pt(30.0, 96.0),
        "CSS units"
    );
    // One side alone takes the other from the viewBox's aspect ratio.
    assert_eq!(
        size(&svg(r#"width="16" viewBox="0 0 32 64""#)).unwrap(),
        pt(16.0, 32.0)
    );
    assert_eq!(
        size(&svg(r#"height="10" viewBox="0 0 32 64""#)).unwrap(),
        pt(5.0, 10.0)
    );
    assert_eq!(
        size(&svg(r#"width="0.25in" viewBox="0,0,1,2""#)).unwrap(),
        pt(24.0, 48.0)
    );
    assert_eq!(
        size(&svg(r#"height="1e1px" viewBox="0 0 2 1""#)).unwrap(),
        pt(20.0, 10.0)
    );
    // A relative unit, which usvg resolves (12 points a font size).
    assert_eq!(
        size(&svg(r#"width="2em" viewBox="0 0 32 64""#)).unwrap(),
        pt(24.0, 48.0)
    );
    let doc = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" viewBox="0 0 32 64"><rect width="32" height="64" fill="#f00"/></svg>"##;
    let one_side = rasterize(doc, 32).unwrap();
    assert_eq!((one_side.width, one_side.height), (16, 32));
    assert_eq!(
        pixel(&one_side, 0, 0),
        [255, 0, 0, 255],
        "the drawing fills the box"
    );
    assert_eq!(pixel(&one_side, 15, 31), [255, 0, 0, 255]);
}

#[test]
fn svg_raster_one_side_in_absolute_units() {
    fn side(value: &str) -> OneSide<'_> {
        OneSide {
            width: true,
            value,
            view_box: (1.0, 1.0),
            at: 0,
        }
    }
    assert_eq!(side("16").points(), Some(16.0));
    assert_eq!(side(" 30px ").points(), Some(30.0));
    assert_eq!(side("0.5in").points(), Some(48.0));
    assert_eq!(side("12pt").points(), Some(16.0));
    assert_eq!(side("1pc").points(), Some(16.0));
    assert_eq!(side("2em").points(), None);
    assert_eq!(side("3ex").points(), None);
    assert_eq!(side("inf").points(), None);
    assert_eq!(side("px").points(), None);
    assert_eq!(side(&"9".repeat(64)).points(), None);
}

#[test]
fn svg_raster_size_percentages() {
    assert_eq!(
        size(&svg(r#"width="50%" height="100%" viewBox="0 0 24 12""#)).unwrap(),
        pt(12.0, 12.0)
    );
    assert_eq!(
        size(&svg(r#"width="100%" height="25%" viewBox="0 0 8 8""#)).unwrap(),
        pt(8.0, 2.0)
    );
    // Without a viewBox, percentages and a missing size fall back to the
    // extent of what the SVG draws, from its origin.
    let drawing = |attrs: &str| {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" {attrs}><rect x="2" y="3" width="20" height="10"/></svg>"#)
            .into_bytes()
    };
    assert_eq!(
        size(&drawing(r#"width="100%" height="100%""#)).unwrap(),
        pt(22.0, 13.0)
    );
    assert_eq!(size(&drawing("")).unwrap(), pt(22.0, 13.0));
}

#[test]
fn svg_size_from_the_root_alone_is_that_of_the_whole_document() {
    let is_alone = |text: &str| {
        let doc = xml(text).unwrap();
        root_alone(&doc, text, Nesting::of(&doc, usize::MAX).unwrap()).is_some()
    };
    let ns = r#"xmlns="http://www.w3.org/2000/svg""#;
    let filler = format!(
        r##"<path d="M1 2h6v4z"/><!--{}-->"##,
        "x".repeat(MIN_CONTENT)
    );
    let style = "<style>svg{font-size:30px;width:77px;height:9px}</style>";
    // The prolog, the root's attributes, what is in it before the drawing, and
    // whether its size comes from the root alone.
    let cases = [
        ("", r#"viewBox="0 0 24 24""#, "", true),
        ("", r#"viewBox="-5,-5, 10 ,20.5""#, "", true),
        ("", r#"viewBox="0 0 24 24" width="50%""#, "", true),
        ("", r#"width="1in" height="2.5cm""#, "", true),
        ("", r#"width="8" viewBox="0 0 32 64""#, "", true),
        (
            "",
            r#"height="8pt" viewBox="0 0 32 64" data-x="a>b""#,
            "",
            true,
        ),
        ("", r#"viewBox="0 0 24 24" display="none""#, "", true),
        ("<!-- > --><?a >?>", r#"viewBox="0 0 24 24""#, "text", true),
        // A stylesheet sets the font size of `em`, but no side.
        ("", r#"width="9" height="9""#, style, true),
        ("", r#"width="2em" height="9""#, style, false),
        ("", r#"width="2ex" viewBox="0 0 32 64""#, style, false),
        // As large as the drawing.
        ("", "", "", false),
        ("", r#"width="50%" height="9""#, "", false),
        ("", r#"viewBox="0 0 0 24""#, "", false),
        (
            "",
            r#"viewBox="9007199791611905 0 536870912 24""#,
            "",
            false,
        ),
        ("", r#"viewBox="0 0 24""#, "", false),
        ("", r#"viewBox="0 0 24 24x" width="9""#, "", false),
        // Refused, as a whole.
        ("", r#"width="0" height="9""#, "", true),
        ("", r#"width="-3" height="9""#, "", true),
        // What an entity stands for is not in the tag, nor in the root.
        (
            r#"<!DOCTYPE svg [<!ENTITY e "24">]>"#,
            r#"width="&e;" height="9""#,
            "",
            false,
        ),
        (
            r#"<!DOCTYPE svg [<!ENTITY e "24">]>"#,
            r#"width="9" height="9""#,
            "&e;",
            false,
        ),
        // usvg reads these as if they had no prefix.
        ("", r#"xlink:width="7" viewBox="0 0 24 24""#, "", false),
    ];
    for (prolog, attributes, content, alone) in cases {
        let text = format!(
            r#"{prolog}<svg {ns} xmlns:xlink="{XLINK_NS}" {attributes}>{content}{filler}</svg>"#
        );
        assert_eq!(is_alone(&text), alone, "{text}");
        let whole = parse(checked(&text).unwrap().0, &text).map(|tree| points(tree.size()));
        assert_eq!(size(text.as_bytes()), whole, "{text}");
    }
    // Sooner converted than another document is parsed.
    let icon = format!(r#"<svg {ns} viewBox="0 0 24 24"><path d="M1 2h6v4z"/></svg>"#);
    assert!(!is_alone(&icon));
    // usvg refuses these: they nest too deep, or are too many with the copies.
    let deep = format!("<defs>{}{}</defs>", "<g>".repeat(1100), "</g>".repeat(1100));
    let cycle =
        r##"<symbol id="a"><use href="#b"/></symbol><symbol id="b"><use href="#a"/></symbol>"##;
    let copies: String = (1..21)
        .map(|n| {
            format!(
                r##"<g id="g{n}">{}</g>"##,
                format!(r##"<use href="#g{}"/>"##, n - 1).repeat(2)
            )
        })
        .collect();
    let copies = format!(r#"<defs><g id="g0"/>{copies}</defs>"#);
    let many = format!("<defs>{}</defs>", "<g/>".repeat(1_000_001));
    for content in [&deep, cycle, &copies, &many] {
        let text = format!(r#"<svg {ns} viewBox="0 0 24 24">{content}{filler}</svg>"#);
        assert!(
            matches!(size(text.as_bytes()), Err(Error::Invalid(_))),
            "{:.200}",
            text
        );
    }
    // The document, its root, the path and the comment are the others.
    let few = "<g/>".repeat(MAX_NODES - 4);
    for (more, alone) in [("", true), ("<g/>", false)] {
        let text = format!(r#"<svg {ns} viewBox="0 0 24 24">{few}{more}{filler}</svg>"#);
        assert_eq!(is_alone(&text), alone);
    }
    // What is too much to draw has no size either.
    let text = "x".repeat(MAX_TEXT_CHARS + 1);
    let doc = format!(r#"<svg {ns} viewBox="0 0 24 24"><text>{text}</text></svg>"#);
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_raster_reported_size_is_whole_points() {
    let reported = |w, h| {
        let s = reported_size(pt(w, h));
        (s.width.0, s.height.0)
    };
    assert_eq!(reported(24.0, 24.0), (24, 24));
    assert_eq!(reported(10.5, 10.4), (11, 10));
    assert_eq!(reported(0.2, 3.0), (1, 3), "at least a point");
    assert_eq!(reported(1e30, 2.0), (i32::MAX, 2), "never wraps");
}

#[test]
fn svg_raster_dimensions_fit_the_longest_side() {
    let logo = rasterize(LOGO, 96).unwrap();
    assert_eq!(
        (logo.width, logo.height, logo.size),
        (96, 48, pt(48.0, 24.0))
    );
    assert_eq!(logo.pixels.len(), 96 * 48 * 4);
    let small = rasterize(LOGO, 10).unwrap();
    assert_eq!((small.width, small.height), (10, 5));
    let icon = rasterize(ICON, 54).unwrap();
    assert_eq!((icon.width, icon.height), (54, 54));
    let tall = rasterize(&svg(r#"viewBox="0 0 1 100""#), 50).unwrap();
    assert_eq!(
        (tall.width, tall.height),
        (1, 50),
        "never narrower than a pixel"
    );
    // Colours land where the SVG puts them.
    assert_eq!(pixel(&logo, 10, 10), [255, 0, 0, 255]);
    assert_eq!(pixel(&logo, 80, 40), [0, 0, 255, 255]);
}

#[test]
fn svg_raster_pixel_budget_clamps() {
    let fit = |w: f32, h: f32, longest: f32, max_side| {
        raster_size(usvg::Size::from_wh(w, h).unwrap(), longest, max_side).unwrap()
    };
    assert_eq!(fit(24.0, 24.0, 54.0, MAX_SIDE), (54, 54));
    // Square: the pixel budget decides before the side does.
    assert_eq!(fit(24.0, 24.0, u32::MAX as f32, MAX_SIDE), (4096, 4096));
    // 4:1 at the longest side fills the budget exactly.
    assert_eq!(fit(400.0, 100.0, 1e9, MAX_SIDE), (8192, 2048));
    // Wide: the side decides.
    assert_eq!(fit(100.0, 1.0, 1e9, MAX_SIDE), (8192, 82));
    assert_eq!(fit(1e30, 1.0, 1e9, MAX_SIDE), (8192, 1));
    assert_eq!(fit(24.0, 24.0, 1e9, MAX_OVERSAMPLED_SIDE), (2048, 2048));
    for (w, h) in [(3.0, 2.0), (1000.0, 999.0), (7.0, 13.0), (1e6, 3.0)] {
        let (width, height) = fit(w, h, f32::MAX, MAX_SIDE);
        assert!(
            u64::from(width) * u64::from(height) <= u64::from(MAX_PIXELS),
            "{w}×{h}: {width}×{height}"
        );
        assert!(width <= MAX_SIDE && height <= MAX_SIDE);
    }
    assert_eq!(
        raster_size(usvg::Size::from_wh(1.0, 1.0).unwrap(), 0.0, MAX_SIDE),
        Err(Error::NoPixels)
    );
    let capped = rasterize(&svg(r#"viewBox="0 0 100 1""#), u32::MAX).unwrap();
    assert_eq!((capped.width, capped.height), (MAX_SIDE, 82));
}

#[test]
fn svg_raster_covering() {
    // A 2:1 logo for a view 96 pixels on its longer side: 96 tall, so a
    // square view's `cover` (96 × 96 of it) shows it unscaled.
    let logo = rasterize_covering(LOGO, 96).unwrap();
    assert_eq!((logo.width, logo.height), (192, 96));
    let tall = rasterize_covering(&svg(r#"viewBox="0 0 10 40""#), 30).unwrap();
    assert_eq!((tall.width, tall.height), (30, 120));
    assert_eq!(
        rasterize_covering(ICON, 54).unwrap().width,
        54,
        "square: as rasterize"
    );
    let capped = rasterize_covering(&svg(r#"viewBox="0 0 100 1""#), 1000).unwrap();
    assert_eq!(capped.width, MAX_SIDE);
    assert_eq!(rasterize_covering(ICON, 0), Err(Error::NoPixels));
}

#[test]
fn svg_raster_scaled() {
    let logo = rasterize_scaled(LOGO, 2.0).unwrap();
    assert_eq!((logo.width, logo.height), (96, 48));
    let icon = rasterize_scaled(ICON, 2.625).unwrap();
    assert_eq!((icon.width, icon.height), (63, 63));
    assert_eq!(rasterize_scaled(ICON, 0.0), Err(Error::NoPixels));
    assert_eq!(rasterize_scaled(ICON, f32::NAN), Err(Error::NoPixels));
}

#[test]
fn svg_raster_oversampled() {
    let icon = rasterize_oversampled(ICON).unwrap();
    assert_eq!((icon.width, icon.height), (96, 96));
    let big = rasterize_oversampled(&svg(r#"width="1000" height="500""#)).unwrap();
    assert_eq!(
        (big.width, big.height),
        (MAX_OVERSAMPLED_SIDE, MAX_OVERSAMPLED_SIDE / 2)
    );
}

#[test]
fn svg_raster_premultiplied_alpha() {
    let raster = rasterize(HALF_ALPHA, 10).unwrap();
    let [r, g, b, a] = pixel(&raster, 5, 5);
    assert!((127..=128).contains(&a), "alpha {a}");
    assert_eq!((r, g, b), (a, 0, 0), "red is premultiplied by alpha");
}

#[test]
fn svg_raster_svgz() {
    let raster = rasterize(&gzip(LOGO), 96).unwrap();
    assert_eq!(raster, rasterize(LOGO, 96).unwrap());
    assert_eq!(size(&gzip(LOGO)).unwrap(), pt(48.0, 24.0));
}

#[test]
fn svg_raster_invalid_data_is_an_error() {
    for bytes in [
        &b""[..],
        b"not an svg",
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
        b"\xff\xfe<\0s\0v\0g\0",
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect",
        b"<html/>",
        &[0x1f, 0x8b, 0x08, 0x00, 0x01],
    ] {
        assert!(matches!(size(bytes), Err(Error::Invalid(_))), "{bytes:?}");
        assert!(
            matches!(rasterize(bytes, 24), Err(Error::Invalid(_))),
            "{bytes:?}"
        );
    }
    let flat = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"0\" height=\"10\"/>";
    assert_eq!(size(flat), Err(Error::NoArea));
    assert_eq!(rasterize(ICON, 0), Err(Error::NoPixels));
    for error in [
        rasterize(b"x", 1).unwrap_err(),
        Error::NoArea,
        Error::NoPixels,
        Error::TooLarge,
        Error::OverBudget { pixels: 1 },
        Error::TooManyNodes,
        Error::Panicked,
    ] {
        assert!(!error.to_string().is_empty());
    }
    assert!(
        Error::NoArea.to_string().starts_with("the SVG has no area"),
        "not an invalid SVG"
    );
}

/// `cargo test --release -p nsh-core --features svg bench_svg_icon -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_svg_icon() {
    rasterize(ICON, 54).unwrap();
    let best = (0..20)
        .map(|_| {
            let start = Instant::now();
            rasterize(ICON, 54).unwrap();
            start.elapsed()
        })
        .min()
        .unwrap();
    eprintln!("24×24 icon at 54 px: {best:?}");
}

/// The SVG files the safety tests reference, holding a red square that would
/// show if the reference were followed.
fn sentinel(test: &str) -> PathBuf {
    let path = scratch(test).join("sentinel.svg");
    std::fs::write(&path, RED).unwrap();
    path
}

fn image_href(href: &str) -> Vec<u8> {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image width="10" height="10" href="{href}"/><image width="10" height="10" xlink:href="{href}"/></svg>"#
    )
    .into_bytes()
}

#[test]
fn svg_safety_file_hrefs_are_not_read() {
    let path = sentinel("file");
    let absolute = image_href(path.to_str().unwrap());
    // usvg's own options would read the file: the test would see a read.
    let tree = usvg::Tree::from_data(
        &absolute,
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .unwrap();
    let mut pixmap = tiny_skia::Pixmap::new(10, 10).unwrap();
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    assert_eq!(
        pixmap.pixel(5, 5).unwrap().alpha(),
        255,
        "the sentinel is readable"
    );

    assert!(
        transparent(&rasterize(&absolute, 10).unwrap()),
        "absolute path"
    );
    let file_url = image_href(&format!("file://{}", path.display()));
    assert!(transparent(&rasterize(&file_url, 10).unwrap()), "file URL");
    // A relative path resolves against nothing: there is no resources
    // directory, and the resolver ignores one even where it is set.
    let dir = path.parent().unwrap();
    let relative = image_href("sentinel.svg");
    let in_dir = |resolvers: usvg::Resolvers<'static>| {
        let options = usvg::Options {
            resources_dir: Some(dir.into()),
            ..usvg::Options::default()
        };
        parse_with(&relative, &options, &resolvers)
            .unwrap()
            .root()
            .has_children()
    };
    assert!(
        in_dir(usvg::Resolvers::default()),
        "the sentinel is reachable relatively"
    );
    assert!(!in_dir(resolvers()), "the resolver reads nothing");
    assert!(
        transparent(&rasterize(&relative, 10).unwrap()),
        "relative path"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// `bytes` as a percent-encoded `mime` data URI.
fn data_uri(mime: &str, bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut uri = format!("data:{mime},");
    for b in bytes {
        write!(uri, "%{b:02X}").unwrap();
    }
    uri
}

#[test]
fn svg_safety_remote_urls_and_nested_svgs_resolve_nothing() {
    // Files and URLs are never read: an image from either draws nothing.
    for href in [
        "http://127.0.0.1:9/a.svg".to_owned(),
        "https://127.0.0.1:9/a.svg".to_owned(),
    ] {
        let raster = rasterize(&image_href(&href), 10).unwrap();
        assert!(transparent(&raster), "{href}");
    }
    // An inline SVG is a document of its own: it would hide its tree and
    // images from the budget, so the resolver refuses it.
    let nested = data_uri("image/svg+xml", RED.as_bytes());
    assert!(transparent(&rasterize(&image_href(&nested), 10).unwrap()));
    // Only the declared MIME counts; SVG bytes declared as text do not.
    let text = data_uri("text/plain", RED.as_bytes());
    assert!(transparent(&rasterize(&image_href(&text), 10).unwrap()));
    // An inline raster image is part of the document (a canvas snapshot's
    // own images are self-contained) and draws.
    let mut pixmap = tiny_skia::Pixmap::new(2, 2).unwrap();
    pixmap.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
    let png = data_uri("image/png", &pixmap.encode_png().unwrap());
    assert!(
        !transparent(&rasterize(&image_href(&png), 10).unwrap()),
        "an inline raster image draws"
    );
}

#[test]
fn svg_safety_inline_raster_area_is_budgeted() {
    // Only the header is needed: the estimate reads the dimensions before
    // resvg decodes, so a small document cannot decode 400 megapixels.
    let mut huge = b"\x89PNG\r\n\x1a\n".to_vec();
    huge.extend_from_slice(&13u32.to_be_bytes());
    huge.extend_from_slice(b"IHDR");
    huge.extend_from_slice(&20_000u32.to_be_bytes());
    huge.extend_from_slice(&20_000u32.to_be_bytes());
    huge.extend_from_slice(&[8, 6, 0, 0, 0]);
    huge.extend_from_slice(&0u32.to_be_bytes());
    let doc = image_href(&data_uri("image/png", &huge));
    assert!(doc.len() < 1000, "{} bytes", doc.len());
    assert!(matches!(rasterize(&doc, 10), Err(Error::OverBudget { .. })));
}

#[test]
fn svg_safety_gif_area_uses_the_frame_not_the_screen() {
    // resvg decodes a GIF's first frame at its Image Descriptor size, which
    // can be larger than the 1x1 logical screen imagesize reports.
    let mut bytes = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut bytes, 1, 1, &[0, 0, 0, 255, 0, 0]).unwrap();
        let frame = gif::Frame {
            width: 1000,
            height: 1000,
            buffer: std::borrow::Cow::Owned(vec![0; 1000 * 1000]),
            ..Default::default()
        };
        encoder.write_frame(&frame).unwrap();
    }
    let doc = image_href(&data_uri("image/gif", &bytes));
    let tree = parse_with(&doc, &usvg::Options::default(), &super::resolvers()).unwrap();
    let pixels = super::layers::peak(&tree, tiny_skia::Transform::identity(), (10, 10)).unwrap();
    // 1000x1000 at 9 bytes a pixel is 2.25M layer pixels.
    assert!(pixels >= 2_250_000.0, "{pixels}");
}

#[test]
fn svg_safety_external_use_resolves_nothing() {
    let path = sentinel("use");
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><use href="{}#r"/><use href="sentinel.svg#r"/></svg>"##,
        path.display()
    );
    assert!(transparent(&rasterize(doc.as_bytes(), 10).unwrap()));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn svg_safety_svgz_inflation_is_bounded() {
    // Spaces compress about a thousandfold: a small file, a huge document.
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder
        .write_all(b"<svg xmlns=\"http://www.w3.org/2000/svg\"><!--")
        .unwrap();
    let spaces = vec![b' '; 1 << 20];
    for _ in 0..(MAX_BYTES >> 20) + 1 {
        encoder.write_all(&spaces).unwrap();
    }
    encoder.write_all(b"--></svg>").unwrap();
    let bomb = encoder.finish().unwrap();
    assert!(bomb.len() < MAX_BYTES / 100, "{} bytes", bomb.len());
    assert_eq!(size(&bomb), Err(Error::TooLarge));
    assert_eq!(rasterize(&bomb, 24), Err(Error::TooLarge));
}

#[test]
fn svg_safety_documents_are_bounded() {
    let mut doc = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><!--"#.to_vec();
    doc.resize(MAX_BYTES - 9, b' ');
    doc.extend_from_slice(b"--></svg>");
    assert_eq!(size(&doc).unwrap(), pt(1.0, 1.0), "at the limit");
    doc.insert(doc.len() - 9, b' ');
    assert_eq!(size(&doc), Err(Error::TooLarge));
}

#[test]
fn svg_safety_nested_layers_are_refused() {
    // Each group with opacity is a layer as large as its content (at most
    // 5 × the raster each way), and nested ones coexist.
    let depth = 40;
    let bomb = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512">{}<rect width="1e5" height="1e5"/>{}</svg>"#,
        r#"<g opacity=".9">"#.repeat(depth),
        "</g>".repeat(depth)
    );
    assert!(bomb.len() < 1000, "{} bytes", bomb.len());
    let start = Instant::now();
    assert!(matches!(
        rasterize(bomb.as_bytes(), 2048),
        Err(Error::OverBudget { .. })
    ));
    assert!(matches!(
        rasterize_oversampled(bomb.as_bytes()),
        Err(Error::OverBudget { .. })
    ));
    // At a small size the same document is cheap, and draws.
    rasterize(bomb.as_bytes(), 16).unwrap();
    // As deep, with content inside the canvas: each layer is the canvas.
    let canvas = bomb.replace("1e5", "512");
    let error = rasterize(canvas.as_bytes(), 2048).unwrap_err();
    assert!(matches!(error, Error::OverBudget { .. }), "{error}");
    rasterize(canvas.as_bytes(), 64).unwrap();
    log::info!("layer bombs refused in {:?}", start.elapsed());
}

#[test]
fn svg_safety_huge_filters_and_patterns_are_refused() {
    let doc = |defs: &str, body: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs>{defs}</defs>{body}</svg>"#
        )
    };
    let refused = |doc: String| {
        assert!(doc.len() < 1000, "{} bytes", doc.len());
        let error = rasterize(doc.as_bytes(), 100).unwrap_err();
        assert!(matches!(error, Error::OverBudget { .. }), "{error}: {doc}");
    };
    // A filter region is clamped to 5 × the canvas, so a huge one draws.
    let region = r#"<filter id="f" filterUnits="userSpaceOnUse" x="-1e5" y="-1e5" width="2e5" height="2e5"><feFlood/><feFlood/></filter>"#;
    let huge = doc(region, r#"<rect width="10" height="10" filter="url(#f)"/>"#);
    assert!(!transparent(&rasterize(huge.as_bytes(), 100).unwrap()));
    // The clamp is around the canvas without the group's skew, so skewed
    // groups grow it at every level.
    let depth = 3;
    refused(doc(
        region,
        &format!(
            r#"{}<rect width="10" height="10"/>{}"#,
            r#"<g transform="skewX(85)" filter="url(#f)">"#.repeat(depth),
            "</g>".repeat(depth)
        ),
    ));
    // A pattern's tile is not clamped.
    refused(doc(
        r#"<pattern id="p" patternUnits="userSpaceOnUse" width="1e5" height="1e5"><rect width="1" height="1"/></pattern>"#,
        r#"<rect width="10" height="10" fill="url(#p)"/>"#,
    ));
    // A filter on a normal canvas draws.
    let blur = doc(
        r#"<filter id="b"><feGaussianBlur stdDeviation="1"/></filter>"#,
        r#"<rect width="10" height="10" filter="url(#b)"/>"#,
    );
    assert!(!transparent(&rasterize(blur.as_bytes(), 100).unwrap()));
}

#[test]
fn svg_safety_tall_convolve_matrices_are_refused() {
    // feConvolveMatrix keeps a row of the image for each row of its matrix.
    let doc = |rows: usize| {
        let matrix = "1 ".repeat(rows);
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><filter id="f"><feConvolveMatrix order="1 {rows}" kernelMatrix="{matrix}"/></filter><rect width="10" height="10" filter="url(#f)"/></svg>"#
        )
    };
    rasterize(doc(3).as_bytes(), 1000).unwrap();
    assert!(matches!(
        rasterize(doc(20_000).as_bytes(), 1000),
        Err(Error::OverBudget { .. })
    ));
}

#[test]
fn svg_safety_slow_filters_and_long_gradients_are_refused() {
    let refused = |defs: String, body: String| {
        let doc = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs>{defs}</defs>{body}</svg>"#
        );
        let error = rasterize(doc.as_bytes(), 10).unwrap_err();
        assert!(
            matches!(error, Error::OverBudget { .. } | Error::TooManyNodes),
            "{error}"
        );
    };
    let rect = r#"<rect width="10" height="10" filter="url(#f)"/>"#;
    // Every node looks for a buffer among those of the others.
    refused(
        format!(
            r#"<filter id="f">{}</filter>"#,
            r#"<feOffset dx="1"/>"#.repeat(20_000)
        ),
        rect.into(),
    );
    // Every use of a filter reads all of its inputs.
    refused(
        format!(
            r#"<filter id="f"><feMerge>{}</feMerge></filter>"#,
            "<feMergeNode/>".repeat(2000)
        ),
        rect.repeat(1000),
    );
    // A gradient in linear RGB gets up to 255 stops between two of them.
    refused(
        format!(
            r#"<linearGradient id="g" color-interpolation="linearRGB">{}</linearGradient>"#,
            (0..40_000)
                .map(|i| format!(
                    r#"<stop offset="{}" stop-color="{}"/>"#,
                    f64::from(i) / 40_000.0,
                    if i % 2 == 0 { "black" } else { "white" }
                ))
                .collect::<String>()
        ),
        r#"<rect width="10" height="10" fill="url(#g)"/>"#.into(),
    );
}

#[test]
fn svg_safety_thin_layers_at_an_offset_are_budgeted() {
    // The thin box rounds to nothing at its offset in the canvas, but not in
    // the layer around it, where resvg draws it.
    let doc = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="1000"><defs><pattern id="p" patternUnits="userSpaceOnUse" width="15000" height="15000"><rect width="9" height="9"/></pattern></defs><g opacity=".5"><path d="M900 0h50v50h-50z"/><g transform="translate(900 0)" opacity=".5"><path d="M0 0H.00002V5H0z" fill="url(#p)"/></g></g></svg>"#;
    assert!(matches!(
        rasterize(doc.as_bytes(), 1000),
        Err(Error::OverBudget { .. })
    ));
}

#[test]
fn svg_safety_shapes_too_large_to_fill_are_refused() {
    let draw = |body: &str, px| {
        let doc = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{body}</svg>"#
        );
        rasterize(doc.as_bytes(), px)
    };
    // 6.4e9 pixels high or more at 32 pixels, from above the canvas to below.
    let tall = r#"<path fill="white" d="M1 -1e9h8v2e9h-8z"/>"#;
    let square = r#"<path d="M0 0h9v9h-9z" "#;
    let refused = [
        tall.into(),
        r#"<path d="M0 -1e9L9 9H0z"/>"#.into(),
        r#"<rect x="-1e30" y="-1e30" width="2e30" height="2e30"/>"#.into(),
        r#"<circle r="1e9"/>"#.into(),
        r#"<path d="M0 -1e9Q9 0 0 1e9z"/>"#.into(),
        r#"<path d="M0 -1e9C9 0 9 0 0 1e9z"/>"#.into(),
        // Strokes, which are filled outlines.
        r#"<path fill="none" stroke="red" stroke-width="2" d="M5 -1e9V9"/>"#.into(),
        r#"<path fill="none" stroke="red" stroke-width="2e9" d="M1 5H9"/>"#.into(),
        r#"<path fill="none" stroke="red" stroke-width="2" stroke-dasharray="1e8" d="M5 -1e9V9"/>"#
            .into(),
        // At the scale it is drawn.
        r#"<g transform="scale(1e9)"><path d="M0 -1h1v2h-1z"/></g>"#.into(),
        r#"<g transform="rotate(90)"><path d="M-1e9 -9h2e9v8h-2e9z"/></g>"#.into(),
        r#"<g transform="translate(0 1e30)"><g transform="translate(0 -1e30)"><path d="M1 -1e8h8v2e8h-8z"/></g></g>"#.into(),
        // In a layer, and as what a layer is cut or filled with.
        r#"<g opacity=".5"><path d="M1 -3e8h8V9h-8z"/></g>"#.into(),
        r#"<filter id="f"><feOffset/></filter><g filter="url(#f)" transform="rotate(9)"><path d="M1 -3e8h8V9h-8z"/></g>"#.into(),
        format!(r#"<clipPath id="c">{tall}</clipPath>{square} clip-path="url(#c)"/>"#),
        format!(r#"<mask id="m">{tall}</mask>{square} mask="url(#m)"/>"#),
        format!(
            r##"<mask id="m" maskUnits="userSpaceOnUse" x="0" y="-1e9" width="9" height="2e9"><path fill="white" d="M0 0h9v9z"/></mask>{square} mask="url(#m)"/>"##
        ),
        format!(
            r#"<pattern id="p" patternUnits="userSpaceOnUse" width="9" height="9">{tall}</pattern>{square} fill="url(#p)"/>"#
        ),
        format!(
            r##"<defs><g id="g">{tall}</g></defs><filter id="f"><feImage href="#g"/></filter>{square} filter="url(#f)"/>"##
        ),
        format!(
            r#"<image width="9" height="9" transform="translate(0 -1e9) scale(1 1e9)" href="{}"/>"#,
            "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7"
        ),
    ];
    for body in &refused {
        for px in [32, 300] {
            assert_eq!(draw(body, px), Err(Error::TooManyNodes), "{px}: {body}");
        }
    }
    // As wide, in a canvas that it does not cover.
    let wide = r#"<path d="M-1e9 2h2e9v5h-2e9z"/>"#;
    assert_eq!(draw(wide, 300), Err(Error::TooManyNodes));
    for (body, px) in [
        (wide, 32),
        // Large, but in the range.
        (r#"<path d="M1 -1e8h8v2e8h-8z"/>"#, 32),
        (r#"<circle r="1e8"/>"#, 32),
        // Drawn as lines, and without antialiasing.
        (
            r#"<path stroke="red" stroke-width=".1" d="M5 -1e9V9"/>"#,
            32,
        ),
        (
            r#"<path shape-rendering="crispEdges" d="M1 -3e8h8v6e8h-8z"/>"#,
            32,
        ),
    ] {
        assert!(!transparent(&draw(body, px).unwrap()), "{body}");
    }
    // Beside the canvas, and not drawn at all.
    for body in [
        r#"<path d="M1e9 -1e9h9v2e9h-9z"/>"#,
        r#"<path d="M0 -5e9h9v2e9h-9z"/>"#,
        r#"<path visibility="hidden" d="M1 -1e9h8v2e9h-8z"/>"#,
        r#"<path fill="none" d="M1 -1e9h8v2e9h-8z"/>"#,
        r#"<path d="M5 -1e9V1e9"/>"#,
    ] {
        assert!(transparent(&draw(body, 300).unwrap()), "{body}");
    }
}

#[test]
fn svg_safety_drawings_visiting_too_many_nodes_are_refused() {
    // Each pattern fills two squares with the next: drawing one square
    // draws 2^24 of the last.
    let patterns: String = (0..24)
        .map(|i| {
            let next = format!(r#"<rect width="1" height="1" fill="url(#p{})"/>"#, i + 1);
            format!(
                r#"<pattern id="p{i}" patternUnits="userSpaceOnUse" width="1" height="1">{next}{next}</pattern>"#
            )
        })
        .collect();
    let doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs>{patterns}<pattern id="p24" width="1" height="1"><rect width="1" height="1"/></pattern></defs><rect width="10" height="10" fill="url(#p0)"/></svg>"#
    );
    assert_eq!(rasterize(doc.as_bytes(), 10), Err(Error::TooManyNodes));
}

#[test]
fn svg_safety_text_length_is_bounded() {
    // usvg lays out every glyph while parsing, before the layer estimate:
    // a document with too much text is refused before that.
    let text = "a".repeat(super::MAX_TEXT_CHARS + 1);
    let doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text x="0" y="9">{text}</text></svg>"#
    );
    assert_eq!(rasterize(doc.as_bytes(), 10), Err(Error::TooMuchText));
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_use_is_bounded() {
    // Each <use> copies the tree's 1000 characters, so counting only the
    // source <text> would let 100 uses lay out 100 000.
    let text = "a".repeat(1000);
    let uses = r##"<use href="#t"/>"##.repeat(100);
    let doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><text id="t">{text}</text></defs>{uses}</svg>"#
    );
    assert_eq!(rasterize(doc.as_bytes(), 10), Err(Error::TooMuchText));
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_tref_is_bounded() {
    // <tref> may take the text of any element; each of the 70 references
    // lays out the 1000 characters of a <g> outside any <text>.
    let text = "b".repeat(1000);
    let refs = r##"<text x="0" y="9"><tref href="#d"/></text>"##.repeat(70);
    let doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><g id="d">{text}</g></defs>{refs}</svg>"#
    );
    assert_eq!(rasterize(doc.as_bytes(), 10), Err(Error::TooMuchText));
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_references_under_the_bound_still_parse() {
    // The same expansion, with a short target: a legitimate document stays
    // within the budget and parses.
    let uses = r##"<use href="#t"/>"##.repeat(3);
    let doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><text id="t">ok</text></defs>{uses}</svg>"#
    );
    assert!(size(doc.as_bytes()).is_ok());
}

#[test]
fn svg_safety_text_reference_fan_out_is_bounded() {
    // Ten uses of each of g1..g8, with no text: counting every path is 10^8
    // visits. The memo counts each target once, and the expanded node count
    // refuses the document before usvg expands it.
    let groups: String = (1..=8)
        .map(|i| {
            let uses = format!(r##"<use href="#g{}"/>"##, i - 1).repeat(10);
            format!(r#"<g id="g{i}">{uses}</g>"#)
        })
        .collect();
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><rect id="g0" width="1" height="1"/>{groups}</defs><use href="#g8"/></svg>"##
    );
    let tree = xml(&doc).unwrap();
    assert_eq!(check_text(&tree, None, false), Err(Error::TooManyNodes));
    assert_eq!(size(doc.as_bytes()), Err(Error::TooManyNodes));
}

#[test]
fn svg_safety_text_reference_spelling_matches_usvg() {
    // usvg takes `href` before `xlink:href`. A `tref` takes `xlink:href`
    // first, then the first `href` in any namespace. The IRI parser ignores
    // spaces around the `#id`. The walk must resolve the same references, or
    // 100 uses of a 1000-character text lay out 100 000 characters uncounted.
    let text = "a".repeat(1000);
    let doc = |uses: &str| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:x="urn:x" width="10" height="10"><defs><text id="t">{text}</text><g id="e"/></defs>{uses}</svg>"##
        )
    };
    for uses in [
        r##"<use href=" #t"/>"##.repeat(100),
        r##"<use href="#t "/>"##.repeat(100),
        r##"<use href="#t" xlink:href="#e"/>"##.repeat(100),
        r##"<use xlink:href="#e" href="#t"/>"##.repeat(100),
        r##"<text><tref href="#e" xlink:href="#t"/></text>"##.repeat(100),
        r##"<text><tref x:href="#t"/></text>"##.repeat(100),
        r##"<text><tref x:href="#t" href="#e"/></text>"##.repeat(100),
    ] {
        assert_eq!(size(doc(&uses).as_bytes()), Err(Error::TooMuchText));
    }
    // A `use` ignores an `href` in another namespace, so it copies nothing.
    let ignored = r##"<use x:href="#t"/>"##.repeat(100);
    assert!(size(doc(&ignored).as_bytes()).is_ok());
}

#[test]
fn svg_safety_text_tref_does_not_stop_at_a_cycle() {
    // A `tref` reads the referenced element's text nodes without expanding
    // it, so the target being on the walk's stack is not a reason to count
    // nothing: each of the 100 uses lays out the 1000 characters under `A`.
    let text = "a".repeat(1000);
    let uses = r##"<use href="#A"/>"##.repeat(100);
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><g id="A">{text}<text x="0" y="9"><tref href="#A"/></text></g></defs>{uses}</svg>"##
    );
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_in_a_cycle_is_bounded() {
    // `a` leads to `b` and `b` back to `a`. What is counted for `b` inside `a`
    // stops at `a`; that is not what `b` lays out where it is used itself.
    let text = format!(r#"<text y="9">{}</text>"#, "a".repeat(1000));
    let b = r##"<g id="b"><use href="#a"/></g>"##;
    for a in [
        format!(
            r##"<filter id="f"><feImage href="#b"/></filter><g id="a">{text}<rect filter="url(#f)"/></g>"##
        ),
        format!(
            r##"<mask id="m"><use href="#b"/></mask><g id="a">{text}<rect mask="url(#m)"/></g>"##
        ),
        format!(
            r##"<clipPath id="c"><use href="#b"/></clipPath><g id="a">{text}<rect clip-path="url(#c)"/></g>"##
        ),
    ] {
        let doc = format!(
            r##"{OPEN}<defs>{a}{b}</defs><use href="#a"/>{}</svg>"##,
            r##"<use href="#b"/>"##.repeat(100)
        );
        assert_eq!(check(&doc), Err(Error::TooMuchText), "{a}");
    }
}

#[test]
fn svg_safety_long_resource_links_in_a_cycle_are_bounded() {
    // Seven groups lead to each other, so each is counted in every order of the
    // others, and `f0` to `f3` with it: their `href`s lead back to the filter
    // that all of it is in, so a count of them is kept for one order only. Each
    // link is a step, or a small document takes minutes.
    let count = 7;
    let doc = |links: usize| {
        let links: String = (0..links)
            .map(|i| format!(r##"<filter id="f{i}" href="#f{}"/>"##, i + 1))
            .chain([format!(r#"<filter id="f{links}" filter="url(#R)"/>"#)])
            .collect();
        let groups: String = (0..count)
            .map(|i| {
                let images: String = (0..count)
                    .filter(|other| *other != i)
                    .map(|other| format!(r##"<feImage href="#g{other}"/>"##))
                    .collect();
                format!(r#"<g id="g{i}" filter="url(#f0) url(#f1) url(#f2) url(#f3)">{images}</g>"#)
            })
            .collect();
        format!(r#"{OPEN}{links}<filter id="R">{groups}</filter><g filter="url(#R)"/></svg>"#)
    };
    assert_eq!(check(&doc(10)), Ok(false));
    assert_eq!(check(&doc(240)), Err(Error::TooManyNodes));
}

#[test]
fn svg_safety_siblings_in_a_cycle_are_counted_once() {
    // What `b` expands to inside `a` is counted for the first of its uses there.
    // Counting it for each takes the product of the uses and of what is in `b`,
    // over the limit though little of it is drawn.
    let blank = "<desc/>".repeat(8000);
    let uses = |ids: &[&str], count| -> String {
        let uses = ids.iter().map(|id| format!(r##"<use href="#{id}"/>"##));
        uses.collect::<String>().repeat(count)
    };
    let rects = |id, count| format!(r#"<rect mask="url(#{id})"/>"#).repeat(count);
    for body in [
        format!(
            r#"<defs><g id="a"><g id="b">{blank}{}</g>{}</g></defs>{}"#,
            uses(&["a", "b"], 1),
            uses(&["b"], 1000),
            uses(&["a"], 1)
        ),
        // Counting `c` inside `b` must not replace what it is in `a`.
        format!(
            r#"<defs><g id="a">{blank}{}</g><g id="b">{blank}{}</g><g id="c">{blank}{}</g></defs>{}"#,
            uses(&["b", "c"], 40),
            uses(&["c", "a"], 40),
            uses(&["a", "b"], 40),
            uses(&["a"], 1)
        ),
        format!(
            r#"<mask id="a">{}</mask><mask id="b">{blank}{}</mask>{}"#,
            rects("b", 1000),
            rects("a", 1),
            rects("a", 1)
        ),
    ] {
        assert_eq!(
            check(&format!("{OPEN}{body}</svg>")),
            Ok(false),
            "{}",
            &body[..40]
        );
    }
}

#[test]
fn svg_a_clip_path_in_a_cycle_is_counted_once() {
    // usvg converts the clip path once, for the first of the uses of `b`.
    let text = "a".repeat(super::MAX_TEXT_CHARS / 2 + 1);
    let doc = format!(
        r##"{OPEN}<clipPath id="c"><text>{text}</text></clipPath><defs><g id="a"><use href="#b"/><use href="#b"/></g><g id="b" clip-path="url(#c)"><use href="#a"/></g></defs><use href="#a"/></svg>"##
    );
    assert_eq!(check(&doc), Ok(true));
}

#[test]
fn svg_a_cycle_that_ends_at_a_resource_needs_no_exact_count() {
    let paths = r#"<path d="M0 0h9v9z"/>"#.repeat(30);
    let count = |body: &str| {
        let runs = exact::RUNS.get();
        let result = check(&format!("{OPEN}{body}</svg>"));
        (result, exact::RUNS.get() - runs)
    };
    let uses = r##"<use href="#g"/>"##.repeat(12);
    let clip =
        format!(r##"<clipPath id="c">{uses}</clipPath><g id="g" clip-path="url(#c)">{paths}</g>"##);
    assert_eq!(count(&clip), (Ok(false), 0));
    // usvg draws the copy in the other mask again.
    let masks = format!(
        r##"<mask id="m"><use href="#g"/></mask><mask id="n"><use href="#g"/></mask><g id="g"><g mask="url(#m)">{paths}</g><g mask="url(#n)">{paths}</g></g>"##
    );
    assert_eq!(count(&masks), (Ok(false), 1));
    // With two resources in the cycle, the first one is counted once and the other
    // for each reference.
    let text = "a".repeat(super::MAX_TEXT_CHARS / 2 + 1);
    let two = format!(
        r##"<mask id="m" maskUnits="userSpaceOnUse"><text>{text}</text><g clip-path="url(#c)"/></mask><clipPath id="c"><g mask="url(#m)"/></clipPath><g mask="url(#m)" clip-path="url(#c)"/>"##
    );
    assert_eq!(count(&two), (Err(Error::TooMuchText), 1));
    // Too much text in the cycle is still refused.
    let much = format!(
        r##"<clipPath id="c"><use href="#g"/></clipPath><g id="g" clip-path="url(#c)"><text>{text}</text></g>"##
    );
    assert_eq!(count(&much).0, Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_in_clip_paths_is_bounded() {
    // An objectBoundingBox clip path is converted for every element that
    // references it, so 100 references lay out the text 100 times.
    let text = "a".repeat(1000);
    let rects = r#"<rect width="10" height="10" clip-path="url(#c)"/>"#.repeat(100);
    let doc = |units: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><clipPath id="c" clipPathUnits="{units}"><text x="0" y="9">{text}</text></clipPath></defs>{rects}</svg>"#
        )
    };
    assert_eq!(
        size(doc("objectBoundingBox").as_bytes()),
        Err(Error::TooMuchText)
    );
    // A userSpaceOnUse clip path is converted once, so the same text is under
    // the bound however many elements reference it.
    assert!(size(doc("userSpaceOnUse").as_bytes()).is_ok());
    // One clip path over the bound is refused even with a single reference.
    let big = "a".repeat(super::MAX_TEXT_CHARS + 1);
    let one = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><clipPath id="c"><text x="0" y="9">{big}</text></clipPath></defs><rect width="10" height="10" clip-path="url(#c)"/></svg>"#
    );
    assert_eq!(size(one.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_in_markers_is_bounded() {
    // A middle marker is drawn at every vertex of the path; a 100-vertex
    // path lays out the marker's 1000 characters 100 times.
    let text = "a".repeat(1000);
    let path: String = (0..100).map(|i| format!("L{i} 0")).collect();
    let doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><marker id="m" markerWidth="1" markerHeight="1"><text x="0" y="9">{text}</text></marker></defs><path d="M0 0{path}" fill="none" stroke="black" marker-mid="url(#m)"/></svg>"#
    );
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_in_markers_on_arcs_is_bounded() {
    // usvg makes more than four curves of a large arc, and two numbers of
    // `1e0.1`.
    let text = "a".repeat(160);
    for data in [
        "a3000 3000 0 103000 0".repeat(100),
        format!("h{}", "1e0.1 ".repeat(250)),
    ] {
        let doc = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><marker id="m" markerWidth="1" markerHeight="1"><text x="0" y="9">{text}</text></marker></defs><path d="M0 0{data}" fill="none" stroke="black" marker-mid="url(#m)"/></svg>"#
        );
        assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText), "{data}");
    }
}

#[test]
fn svg_safety_inherited_markers_are_bounded() {
    // Marker properties inherit: a `<g marker-mid>` draws the marker at every
    // vertex of every descendant path, not once for the group.
    let text = "a".repeat(1000);
    let paths: String = (0..100)
        .map(|i| format!(r#"<path d="M0 0L{i} 0L{i} {i}"/>"#))
        .collect();
    let doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><marker id="m" markerWidth="1" markerHeight="1"><text x="0" y="9">{text}</text></marker></defs><g marker-mid="url(#m)">{paths}</g></svg>"#
    );
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_in_markers_on_large_circles_is_bounded() {
    // usvg makes more curves of a large circle than of a small one.
    let text = "a".repeat(2000);
    let doc = |shape: &str| {
        format!(
            r#"{OPEN}<marker id="m"><text>{text}</text></marker><g marker-mid="url(#m)"><{shape}/></g></svg>"#
        )
    };
    for shape in [
        r#"circle r="9e9""#,
        r#"circle r="9e9%""#,
        r#"circle r="9e9em""#,
        r#"circle r="9e8in""#,
        r#"ellipse rx="1" ry="9e9""#,
        r#"rect width="9" height="9e9" ry="9e9""#,
        r#"rect width="9e9" height="9" rx="9e9%""#,
    ] {
        assert_eq!(check(&doc(shape)), Err(Error::TooMuchText), "{shape}");
    }
    // Not where the radius is small, or cut to half of a side.
    for shape in [
        r#"circle r="100""#,
        r#"circle r="5000" cx="5000""#,
        r#"circle r="50%""#,
        r#"ellipse rx="9""#,
        r#"rect width="9" height="9" rx="9e9""#,
        r#"rect width="9e9" height="9e9""#,
        r#"rect width="9e9" height="9e9" rx="50%""#,
    ] {
        assert_eq!(check(&doc(shape)), Ok(true), "{shape}");
    }
    // So is a marker without text, and one with text that usvg does not keep.
    let paths = r#"<path d="M0 0L1 1"/>"#.repeat(5000);
    let hidden = "\u{a0}".repeat(8000);
    let mask = r#"<rect mask="url(#t)" width="1" height="1"/>"#;
    for (before, content) in [
        (String::new(), &paths[..]),
        (
            format!(
                r#"<mask id="t" maskUnits="userSpaceOnUse"><text>{hidden}</text></mask>{mask}"#
            ),
            mask,
        ),
    ] {
        let doc = |radius: &str| {
            format!(
                r#"{OPEN}{before}<marker id="m">{content}</marker><circle r="{radius}" marker-mid="url(#m)"/></svg>"#
            )
        };
        let large = check(&doc("9e13"));
        assert!(matches!(large, Err(Error::TooManyNodes)), "{large:?}");
        assert!(check(&doc("100")).is_ok());
    }
    // The same where a stylesheet names the marker.
    let styled = |shape: &str| {
        format!(
            r#"{OPEN}<style>.a{{marker-mid:url(#m)}}</style><marker id="m"><text>{text}</text></marker><{shape} class="a"/></svg>"#
        )
    };
    assert_eq!(check(&styled(r#"circle r="9e9""#)), Err(Error::TooMuchText));
    assert_eq!(check(&styled(r#"circle r="100""#)), Ok(true));
}

/// A path with an arc of this radius, many times.
fn arcs(radius: &str, times: usize) -> String {
    let arc = format!("{radius} {radius} 0 119 9 ").repeat(times);
    format!(r#"<path d="M0 0a{arc}""#)
}

#[test]
fn svg_safety_markers_on_large_arcs_are_bounded() {
    // usvg makes more curves of a large arc than of a small one, and draws a middle marker
    // for each.
    let text = format!(r#"<text y="9">{}</text>"#, "a".repeat(300));
    let paths = r#"<path d="M0 0L1 1"/>"#.repeat(5000);
    let marker = |id: &str, content: &str| format!(r#"<marker id="{id}">{content}</marker>"#);
    for (content, error) in [(&text, Error::TooMuchText), (&paths, Error::TooManyNodes)] {
        let has_text = content == &text;
        let counted = |document: &dyn Fn(&str) -> String| {
            for radius in ["1", "100", "100000"] {
                let document = document(&arcs(radius, 5));
                assert_eq!(check(&document), Ok(has_text), "{}", &document[..300]);
            }
            let document = document(&arcs("9e13", 5));
            assert_eq!(check(&document), Err(error.clone()), "{}", &document[..300]);
        };
        let m = marker("m", content);
        let mid = r#"marker-mid="url(#m)""#;
        counted(&|path| format!("{OPEN}{m}{path} {mid}/></svg>"));
        counted(&|path| format!("{OPEN}{path} {mid}/>{m}</svg>"));
        counted(&|path| format!("{OPEN}{m}{} {mid}/></svg>", path.replace("0a", "0&#97;")));
        counted(&|path| format!(r#"{OPEN}{m}<g {mid}>{path}/></g></svg>"#));
        counted(&|path| format!(r#"{OPEN}{m}{path} style="marker:url(#m)"/></svg>"#));
        // The path is read before there is a middle marker.
        counted(&|path| {
            format!(r##"{OPEN}{path} id="p"/>{m}<use href="#p" {mid}/><path d="M0 0"/></svg>"##)
        });
        // By rules for all elements, for a class, and for one that is in a resource.
        for rule in ["path", ".a", "g .a"] {
            counted(&|path| {
                format!(
                    r#"{OPEN}<style>{rule}{{marker-mid:url(#m)}}</style>{m}<g>{path} class="a"/></g></svg>"#
                )
            });
        }
        counted(&|path| {
            format!(
                r#"{OPEN}<style>.a{{marker-mid:url(#m)}}</style>{m}<mask id="k">{path} class="a"/></mask><path mask="url(#k)" d="M0 0h9v9z"/></svg>"#
            )
        });
        // What only the exact count tells: an id that takes quotes to name.
        counted(&|path| {
            format!(
                r#"{OPEN}{}{path} marker-mid="url('#m x')"/></svg>"#,
                marker("m x", content)
            )
        });
    }
    // Once more for each marker in a marker.
    let nested = |path: &str| {
        let inner = marker("a", r#"<path d="M0 0h1"/>"#);
        let outer = marker("b", &format!(r#"{path} marker-mid="url(#a)"/>"#));
        format!(r#"{OPEN}{inner}{outer}{path} marker-mid="url(#b)"/></svg>"#)
    };
    assert_eq!(check(&nested(&arcs("9e13", 20))), Err(Error::TooManyNodes));
    assert_eq!(check(&nested(&arcs("100", 20))), Ok(false));
    // A marker at an end is drawn once, and there are few of an arc that is alone.
    let m = marker("m", &text);
    for (radius, times, property) in [("9e13", 100, "marker-end"), ("9e9", 1, "marker-mid")] {
        let path = arcs(radius, times);
        let document = format!(r#"{OPEN}{m}{path} {property}="url(#m)"/></svg>"#);
        assert_eq!(check(&document), Ok(true), "{property}");
    }
}

#[test]
fn svg_safety_radii_of_a_side_that_was_missing_are_bounded() {
    // usvg takes no side from this `viewBox`, but the missing one is made from it.
    for radius in ["50%", "50&#37;"] {
        let doc = |height: &str| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="a 0 0 1 {height}" width="9"><marker id="m"><path d="M0 0h1"/></marker><ellipse rx="9" ry="{radius}" marker-mid="url(#m)"/></svg>"#
            )
        };
        let drawn = |height| parse_drawing(&doc(height), None, Nesting::default()).map(|_| ());
        assert_eq!(drawn("1e30"), Err(Error::TooManyNodes), "{radius}");
        assert_eq!(drawn("2"), Ok(()), "{radius}");
    }
}

#[test]
fn svg_safety_spans_of_a_text_are_bounded() {
    // usvg lays out a text again for each of its text nodes.
    let text = |span: &str, times: usize| {
        let spans = span.repeat(times);
        format!(r#"<text id="t" y="9">{spans}</text>"#)
    };
    let doc =
        |body: &str| format!(r#"{OPEN}<g xmlns:s="http://www.w3.org/2000/svg">{body}</g></svg>"#);
    for span in [
        "<a>a</a>",
        r#"<tspan fill="red">a</tspan>"#,
        "a<!-- -->",
        r#"<tspan dx="1">a</tspan>"#,
        r#"<tspan x="1" display="none">a</tspan><a>a</a>"#,
        r#"<tspan x="" s:x="1">a</tspan>"#,
    ] {
        assert_eq!(check(&doc(&text(span, 1000))), Ok(true), "{span}");
        assert_eq!(
            check(&doc(&text(span, 2500))),
            Err(Error::TooMuchText),
            "{span}"
        );
    }
    // Those with a position are laid out alone.
    assert_eq!(
        check(&doc(&text(r#"<tspan x="1">a</tspan>"#, 9000))),
        Ok(true)
    );
    let lines = r#"<tspan x="1" y="2"><a>a </a><a>b </a><a>c</a></tspan>"#;
    assert_eq!(check(&doc(&text(lines, 3000))), Ok(true));

    // Every time a text is laid out counts: 500 times 500 for each.
    let text = text("<a>a</a>", 500);
    let rects = |attribute: &str, times: usize| {
        format!(r#"<rect width="9" height="9" {attribute}="url(#m)"/>"#).repeat(times)
    };
    let points = |times: usize| "1 ".repeat(times);
    let copies = |times: usize| {
        [
            format!(
                "<defs>{text}</defs>{}",
                r##"<use href="#t"/>"##.repeat(times)
            ),
            format!(r#"<mask id="m">{text}</mask>{}"#, rects("mask", times)),
            format!(
                r#"<style>rect{{mask:url(#m)}}</style><mask id="m">{text}</mask>{}"#,
                rects("class", times)
            ),
            format!(
                r#"<marker id="m">{text}</marker><polyline points="{}" marker-mid="url(#m)"/>"#,
                points(times)
            ),
        ]
    };
    for (few, many) in copies(4).iter().zip(&copies(60)) {
        assert_eq!(check(&doc(few)), Ok(true), "{few}");
        assert_eq!(check(&doc(many)), Err(Error::TooMuchText), "{many}");
    }
    // One that is converted once is laid out once.
    let once = format!(
        r#"<clipPath id="m">{text}</clipPath>{}"#,
        rects("clip-path", 9)
    );
    assert_eq!(check(&doc(&once)), Ok(true));
}

#[test]
fn svg_text_in_a_resource_of_a_rule_that_is_for_nothing_is_found() {
    // What is counted once is counted where the first of the two markers has it, but
    // only the second is drawn. Its text needs the fonts.
    let doc = |rule: &str, kind: &str, content: &str| {
        format!(
            r#"{OPEN}<style>{rule}.a{{marker-mid:url(#m)}}</style><{kind} id="p" width="9" height="9">{content}</{kind}><marker id="n"><path d="M0 0h1v1" fill="url(#p)" mask="url(#p)"/></marker><marker id="m"><path d="M0 0h1v1" fill="url(#p)" mask="url(#p)"/></marker><circle r="9" class="a"/></svg>"#
        )
    };
    for rule in [
        "",
        // Another takes its place.
        ".a{marker-mid:url(#n)}",
        // No element has the class.
        ".b{marker-mid:url(#n)}",
    ] {
        for kind in ["pattern", "mask"] {
            let text = doc(rule, kind, "<text>ab</text>");
            assert_eq!(check(&text), Ok(true), "{rule} {kind}");
            let path = doc(rule, kind, r#"<path d="M0 0h1"/>"#);
            assert_eq!(check(&path), Ok(false), "{rule} {kind}");
        }
    }
}

#[test]
fn svg_safety_linked_resources_are_bounded() {
    // A clip path can name another one; usvg converts the linked clip path,
    // including its text, so the walk follows that link too.
    let big = "a".repeat(super::MAX_TEXT_CHARS + 1);
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><clipPath id="b"><text x="0" y="9">{big}</text></clipPath><clipPath id="a" clip-path="url(#b)"/></defs><rect width="10" height="10" clip-path="url(#a)"/></svg>"##
    );
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_in_masks_is_bounded() {
    // An objectBoundingBox mask (the default) is converted for every element
    // that references it.
    let text = "a".repeat(1000);
    let rects = r#"<rect width="10" height="10" mask="url(#m)"/>"#.repeat(100);
    let doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><mask id="m"><text x="0" y="9">{text}</text></mask></defs>{rects}</svg>"#
    );
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_filter_lists_are_bounded() {
    // A filter value is a list; both filters convert and lay out their
    // `feImage` text.
    let text = "a".repeat(40_000);
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><filter id="a"><feImage href="#t"/></filter><filter id="b"><feImage href="#t"/></filter><text id="t" x="0" y="9">{text}</text></defs><rect width="10" height="10" filter="url(#a) url(#b)"/></svg>"##
    );
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_in_filters_is_bounded_per_reference() {
    // A filter's units default to objectBoundingBox, so usvg converts it for
    // every element that references it, laying out its `feImage` text each
    // time.
    let text = "a".repeat(1000);
    let rects = r#"<rect width="10" height="10" filter="url(#f)"/>"#.repeat(100);
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><filter id="f"><feImage href="#t"/></filter><text id="t" x="0" y="9">{text}</text></defs>{rects}</svg>"##
    );
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_stylesheet_resources_follow_use_copies() {
    // A style rule applies to every copy a `<use>` makes, so a mask named
    // only by a class is laid out once per copy, not once per source element.
    let text = "a".repeat(1000);
    let uses = r##"<use href="#g"/>"##.repeat(100);
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>.m{{mask:url(#m)}}</style><defs><mask id="m"><text x="0" y="9">{text}</text></mask><g id="g"><rect class="m" width="10" height="10"/></g></defs>{uses}</svg>"##
    );
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_in_patterns_is_bounded() {
    // A pattern is converted once, so a small text stays under the bound
    // however many elements fill with it; a pattern over the bound is refused
    // even with one reference.
    let small = "a".repeat(1000);
    let fills = r#"<rect width="10" height="10" fill="url(#p)"/>"#.repeat(100);
    let small_doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><pattern id="p" patternUnits="userSpaceOnUse" width="10" height="10"><text x="0" y="9">{small}</text></pattern></defs>{fills}</svg>"#
    );
    assert!(size(small_doc.as_bytes()).is_ok());
    let big = "a".repeat(super::MAX_TEXT_CHARS + 1);
    let big_doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><pattern id="p" patternUnits="userSpaceOnUse" width="10" height="10"><text x="0" y="9">{big}</text></pattern></defs><rect width="10" height="10" fill="url(#p)"/></svg>"#
    );
    assert_eq!(size(big_doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_in_filters_is_bounded() {
    // `feImage` can reference an element and draw it, including its text.
    let big = "a".repeat(super::MAX_TEXT_CHARS + 1);
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><filter id="f"><feImage href="#t"/></filter><text id="t" x="0" y="9">{big}</text></defs><rect width="10" height="10" filter="url(#f)"/></svg>"##
    );
    assert_eq!(size(doc.as_bytes()), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_only_in_a_clip_path_asks_for_fonts() {
    // usvg lays out this text, so the walk must report it and the parse must
    // load the font database; otherwise the clip path comes out empty.
    let doc = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><clipPath id="c"><text x="0" y="9">SALE</text></clipPath></defs><rect width="10" height="10" clip-path="url(#c)"/></svg>"#;
    let tree = xml(doc).unwrap();
    assert_eq!(check_text(&tree, None, false), Ok(true));
}

#[test]
fn svg_safety_resource_chains_do_not_overflow_the_stack() {
    // Resources can link to each other, and usvg converts the linked one.
    // The chain is flat XML, so only a depth carried through the resource
    // walk stops it.
    let chain: String = (1..5_000)
        .map(|i| format!(r##"<clipPath id="c{i}" clip-path="url(#c{})"/>"##, i - 1))
        .collect();
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><clipPath id="c0"><text x="0" y="9">SALE</text></clipPath>{chain}</defs><rect width="10" height="10" clip-path="url(#c4999)"/></svg>"##
    );
    assert_eq!(size(doc.as_bytes()), Err(Error::TooManyNodes));
}

#[test]
fn svg_safety_use_chains_do_not_overflow_the_stack() {
    // usvg refuses a chain deeper than 1024 elements; the walk must stop at
    // the same depth instead of recursing through all 50 000 links.
    let chain: String = (1..50_000)
        .map(|i| format!(r##"<g id="g{i}"><use href="#g{}"/></g>"##, i - 1))
        .collect();
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><rect id="g0" width="1" height="1"/>{chain}</defs><use href="#g49999"/></svg>"##
    );
    assert!(doc.len() < super::MAX_BYTES);
    assert_eq!(size(doc.as_bytes()), Err(Error::TooManyNodes));
}

#[test]
fn svg_safety_nested_transfer_functions_are_counted() {
    // A filter's plan holds 255 regions for a gamma function, and lives while
    // the `feImage` in it draws the next filter.
    let transfer = format!(
        "<feComponentTransfer>{}</feComponentTransfer>",
        ["R", "G", "B", "A"]
            .map(|c| format!(r#"<feFunc{c} type="gamma"/>"#))
            .concat()
    );
    let nested = |filters: usize, transfers: usize| {
        let filters: String = (0..filters)
            .map(|i| {
                format!(
                    r##"<filter id="f{i}" filterUnits="userSpaceOnUse" x="0" y="0" width="9" height="9"><feImage href="#g{}"/>{}</filter><g id="g{i}"><path d="M0 0h9v9z" filter="url(#f{i})"/></g>"##,
                    i + 1,
                    transfer.repeat(transfers)
                )
            })
            .collect();
        format!(r##"{OPEN}<defs>{filters}</defs><use href="#g0"/></svg>"##)
    };
    rasterize(nested(3, 3).as_bytes(), 9).unwrap();
    let error = rasterize(nested(60, 2_000).as_bytes(), 9).unwrap_err();
    assert!(
        matches!(error, Error::OverBudget { .. } | Error::TooManyNodes),
        "{error}"
    );
}

#[test]
fn svg_a_glow_over_a_4k_canvas_draws() {
    // Layers, buffers and the blur's planes: about six canvases of the eight
    // the budget holds.
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg" width="3840" height="2160"><filter id="f"><feGaussianBlur stdDeviation="8"/><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge></filter><path d="M0 0h3840v2160H0z" filter="url(#f)"/></svg>"##;
    let tree = parse_with(
        doc.as_bytes(),
        &usvg::Options::default(),
        &super::resolvers(),
    )
    .unwrap();
    let pixels =
        super::layers::peak(&tree, tiny_skia::Transform::identity(), (3840, 2160)).unwrap();
    assert!(pixels <= f64::from(super::MAX_LAYER_PIXELS), "{pixels}");
}

#[test]
fn svg_safety_reference_cycles_and_deep_xml_do_not_overflow_the_stack() {
    // usvg before 0.51 followed a cycle of three resources forever, and
    // roxmltree before 0.21.2 recursed into each nested element: both ended
    // the process, on a stack of any size.
    type Link = fn(usize, usize) -> String;
    let links: [(&str, Link); 4] = [
        ("clip-path", |i, to| {
            format!(
                r##"<clipPath id="e{i}" clip-path="url(#e{to})"><path d="M0 0h9v9z"/></clipPath>"##
            )
        }),
        ("mask", |i, to| {
            format!(r##"<mask id="e{i}"><path d="M0 0h9v9z" mask="url(#e{to})"/></mask>"##)
        }),
        ("fill", |i, to| {
            format!(
                r##"<pattern id="e{i}" width="9" height="9" patternUnits="userSpaceOnUse"><path d="M0 0h9v9z" fill="url(#e{to})"/></pattern>"##
            )
        }),
        ("filter", |i, to| {
            format!(
                r##"<filter id="e{i}"><feImage href="#g{i}"/></filter><g id="g{i}" filter="url(#e{to})"><path d="M0 0h9v9z"/></g>"##
            )
        }),
    ];
    let mut docs = Vec::new();
    for (property, link) in links {
        for count in [2, 3, 20] {
            let cycle: String = (0..count).map(|i| link(i, (i + 1) % count)).collect();
            docs.push(format!(
                r##"{OPEN}{cycle}<path d="M0 0h9v9z" {property}="url(#e0)"/></svg>"##
            ));
        }
    }
    let nested = format!(
        "{OPEN}{}{}</svg>",
        "<g>".repeat(50_000),
        "</g>".repeat(50_000)
    );
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            for doc in docs {
                rasterize(doc.as_bytes(), 10).unwrap_or_else(|e| panic!("{e}: {doc}"));
            }
            assert_eq!(size(nested.as_bytes()), Err(Error::TooManyNodes));
        })
        .unwrap()
        .join()
        .unwrap();
}

/// Measures, draws and records `doc` on a thread with the stack of the GCD
/// workers iOS and macOS decode images on. An overflow ends the process.
fn on_gcd_worker(doc: String) -> Result<Size<Points>, Error> {
    std::thread::Builder::new()
        .stack_size(512 << 10)
        .spawn(move || {
            let _ = rasterize(doc.as_bytes(), 10);
            let _ = super::drawing(&doc);
            size(doc.as_bytes())
        })
        .unwrap()
        .join()
        .unwrap()
}

fn nesting(doc: &str) -> Nesting {
    Nesting::of(&xml(doc).unwrap(), usize::MAX).unwrap()
}

/// Whether `doc` is drawn on a stack of its own.
fn is_deep(doc: &str) -> bool {
    let nesting = nesting(doc);
    nesting.cyclic || nesting.levels > super::MAX_INLINE_LEVELS
}

#[test]
fn svg_safety_deep_nesting_does_not_overflow_a_small_stack() {
    let nested = |open: &str, close: &str, depth: usize| {
        format!(
            r#"{OPEN}<filter id="f"><feOffset/></filter>{}<path d="M0 0h9v9z"/>{}</svg>"#,
            open.repeat(depth),
            close.repeat(depth)
        )
    };
    // The deepest drawn on the calling thread, and as deep as usvg goes.
    let inline = super::MAX_INLINE_LEVELS as usize;
    for (open, close) in [
        ("<g>", "</g>"),
        (r#"<g opacity=".9">"#, "</g>"),
        (r##"<g filter="url(#f)">"##, "</g>"),
        (r##"<svg width="9" height="9" opacity=".9">"##, "</svg>"),
    ] {
        let depth = (0..inline)
            .rev()
            .find(|&depth| !is_deep(&nested(open, close, depth)))
            .unwrap();
        assert!(depth > inline - 12, "{depth}");
        for depth in [depth, depth + 1, 1_000] {
            on_gcd_worker(nested(open, close, depth)).unwrap();
        }
    }
}

/// How a chain or a cycle of `count` masks is written, each naming the next in
/// a way a reader unlike usvg's may miss.
fn written_chains(count: usize, cycle: bool) -> Vec<(&'static str, String)> {
    let next = |i: usize| match i + 1 {
        next if next == count && cycle => 0,
        next => next,
    };
    let path = r##"<path d="M0 0h9v9z" fill="#fff""##;
    let last = |id: String| format!(r#"<mask id="{id}">{path}/></mask>"#);
    let inline = |mask: &dyn Fn(usize, usize) -> String, id: &str, user: &str| {
        let masks: String = (0..count).map(|i| mask(i, next(i))).collect();
        format!(
            r#"{OPEN}{masks}{}{path} {user}/></svg>"#,
            last(id.replace('N', &count.to_string()))
        )
    };
    let sheet = |rule: &dyn Fn(String, usize) -> String| {
        let rules: String = (0..count)
            .map(|i| rule(format!(".c{i}"), next(i)))
            .collect();
        let masks: String = (0..count)
            .map(|i| format!(r#"<mask id="m{i}">{path} class="c{i}"/></mask>"#))
            .collect();
        format!(
            r#"{OPEN}<style>{}{rules}</style>{masks}{}{path} class="z"/></svg>"#,
            rule(".z".into(), 0),
            last(format!("m{count}"))
        )
    };
    vec![
        (
            "an attribute",
            inline(
                &|i, to| format!(r##"<mask id="m{i}">{path} mask="url(#m{to})"/></mask>"##),
                "mN",
                r##"mask="url(#m0)""##,
            ),
        ),
        (
            "an id after one of another namespace",
            inline(
                &|i, to| {
                    format!(
                        r##"<mask xmlns:f="urn:f" f:id="x" id="m{i}">{path} mask="url(#m{to})"/></mask>"##
                    )
                },
                "mN",
                r##"mask="url(#m0)""##,
            ),
        ),
        (
            "a quoted id with a parenthesis",
            inline(
                &|i, to| format!(r##"<mask id="m{i})">{path} mask="url('#m{to})')"/></mask>"##),
                "mN)",
                r##"mask="url('#m0)')""##,
            ),
        ),
        (
            "a quoted id with a space",
            inline(
                &|i, to| format!(r##"<mask id="m {i}">{path} mask="url('#m {to}')"/></mask>"##),
                "m N",
                r##"mask="url('#m 0')""##,
            ),
        ),
        (
            "an id with a #",
            inline(
                &|i, to| format!(r##"<mask id="m#{i}">{path} mask="url(#m#{to})"/></mask>"##),
                "m#N",
                r##"mask="url(#m#0)""##,
            ),
        ),
        (
            "a character reference",
            inline(
                &|i, to| {
                    format!(r##"<mask id="m{i}">{path} mask="url(&#35;&#109;{to})"/></mask>"##)
                },
                "mN",
                r##"mask="url(#m0)""##,
            ),
        ),
        (
            "a style after an open url(",
            inline(
                &|i, to| {
                    format!(r##"<mask id="m{i}">{path} style="a:url(x;mask:url(#m{to})"/></mask>"##)
                },
                "mN",
                r##"style="a:url(x;mask:url(#m0)""##,
            ),
        ),
        (
            "a style after a comment with url(",
            inline(
                &|i, to| {
                    format!(
                        r##"<mask id="m{i}">{path} style="/* url( */mask:url(#m{to})"/></mask>"##
                    )
                },
                "mN",
                r##"style="/* url( */mask:url(#m0)""##,
            ),
        ),
        (
            "a stylesheet",
            sheet(&|class, to| format!("{class}{{mask:url(#m{to})}}")),
        ),
        (
            "a stylesheet with an XML comment in the id",
            sheet(&|class, to| format!("{class}{{mask:url(#<!---->m{to})}}")),
        ),
        (
            "a stylesheet with CDATA in the id",
            sheet(&|class, to| format!("{class}{{mask:url(#<![CDATA[m]]>{to})}}")),
        ),
        (
            "a stylesheet after an open url(",
            sheet(&|class, to| format!("{class}{{a:url(x;mask:url(#m{to})}}")),
        ),
        (
            "a stylesheet with a CSS comment with url(",
            sheet(&|class, to| format!("/* url( */{class}{{mask:url(#m{to})}}")),
        ),
        (
            "a stylesheet and one key",
            sheet(&|class, to| format!("{class}{{mask:url(#m{to})}}"))
                .replace("id=\"m", "id=\"m ")
                .replace("url(#m", "url('#m ")
                .replace(")}", "')}"),
        ),
    ]
}

#[test]
fn svg_safety_references_are_followed_however_written() {
    for (written, doc) in written_chains(100, false) {
        // As deep as the chain is long.
        assert!(nesting(&doc).levels > 100, "{written}");
        assert!(is_deep(&doc), "{written}");
    }
    for count in [2, 30, 300, 20_000] {
        for cycle in [false, true] {
            for (written, doc) in written_chains(count, cycle) {
                if count == 20_000 {
                    assert_eq!(
                        size(doc.as_bytes()),
                        Err(Error::TooManyNodes),
                        "{written} {cycle}"
                    );
                    continue;
                }
                let drawn = on_gcd_worker(doc);
                match count {
                    2 | 30 => assert_eq!(drawn, Ok(pt(10.0, 10.0)), "{written} {count} {cycle}"),
                    _ => {}
                }
            }
        }
    }
}

fn nesting_by_class(doc: &str) -> u64 {
    let doc = xml(doc).unwrap();
    Nesting::by_class(&doc, &Sheets::of(&doc)).unwrap().levels
}

/// The classes of a document that nests too deep at first sight are read.
#[test]
fn svg_safety_references_of_classes_are_followed() {
    let count = 100;
    let chain = |rule: &dyn Fn(usize) -> String, mask: &dyn Fn(usize) -> String| {
        let rules: String = (0..count).map(rule).collect();
        let masks: String = (0..count).map(mask).collect();
        format!(
            r##"{OPEN}<style>{rules}</style>{masks}<path class="c0" d="M0 0h9v9z"/><path mask="url(#m0)" d="M0 0h9v9z"/></svg>"##
        )
    };
    let path = |attributes: String| format!(r#"<path d="M0 0h9v9z" {attributes}/>"#);
    let mask = |i: usize, content: String| format!(r#"<mask id="m{i}">{content}</mask>"#);
    let named = |i: usize| mask(i, path(format!(r#"class="c{}""#, i + 1)));
    let docs = [
        chain(&|i| format!(".c{i}{{mask:url(#m{i})}}"), &named),
        chain(&|i| format!(".a,.c{i}{{MASK:url(#m{i})}}"), &named),
        chain(&|i| format!("*.c{i}{{mask:url(#m{i})}}"), &named),
        chain(&|i| format!("path.c{i}{{mask:url(#m{i})}}"), &named),
        chain(&|i| format!("mask .c{i}{{mask:url(#m{i})}}"), &named),
        chain(&|i| format!("[class='c{i}']{{mask:url(#m{i})}}"), &named),
        chain(&|i| format!("[class~='c{i}']{{mask:url(#m{i})}}"), &named),
        chain(&|i| format!(".c{i}.b{{mask:url(#m{i})}}"), &|i| {
            mask(i, path(format!(r#"class="a c{} b""#, i + 1)))
        }),
        chain(&|i| format!("#p{i}{{mask:url(#m{i})}}"), &|i| {
            mask(i, path(format!(r#"id="p{}""#, i + 1)))
        }),
        // Of the element around, inherited or asked for.
        chain(&|i| format!(".c{i}{{fill:url(#m{i})}}"), &|i| {
            let class = format!(r#"<g class="c{}">"#, i + 1);
            mask(i, format!("{class}{}</g>", path(String::new())))
                .replace("mask", "pattern")
                .replace("<pattern", r#"<pattern width="9" height="9""#)
        }),
        chain(&|i| format!(".c{i}{{mask:url(#m{i})}}"), &|i| {
            let class = format!(r#"<g class="c{}">"#, i + 1);
            mask(
                i,
                format!("{class}{}</g>", path(r#"style="MASK:INHERIT""#.into())),
            )
        }),
    ];
    for (doc, at) in docs.into_iter().zip(0..) {
        assert!(nesting(&doc).levels > count as u64, "{at}");
        assert!(nesting_by_class(&doc) > count as u64, "{at}");
    }
    // Clip paths that are not in each other, each deep.
    let open = "<g>".repeat(30);
    let content = format!(r#"{open}<path d="M0 0h9v9z"/>{}"#, "</g>".repeat(30));
    let (mut rules, mut clips) = (String::new(), String::new());
    for i in 0..1_000 {
        rules += &format!(".c{i}{{clip-path:url(#c{i})}}");
        clips += &format!(r#"<clipPath id="c{i}">{content}</clipPath><g class="c{i}"><path/></g>"#);
    }
    let doc = format!("{OPEN}<style>{rules}</style>{clips}</svg>");
    assert!(nesting(&doc).levels < 100);
    assert_eq!(on_gcd_worker(doc), Ok(pt(10.0, 10.0)));
}

/// A list of selectors takes no more memory than its rules' values may hold:
/// each selector has all of them.
#[test]
fn svg_safety_references_of_a_long_selector_list_are_limited() {
    let selectors = vec![".a"; 2_000].join(",");
    let value = "#".repeat(2_000);
    let content = r#"<g id="a"/>"#.repeat(7_000);
    let doc = format!("{OPEN}<style>{selectors}{{fill:url(#a{value})}}</style>{content}</svg>");
    let xml = xml(&doc).unwrap();
    assert_eq!(Nesting::by_class(&xml, &Sheets::of(&xml)), None);
    assert_eq!(
        rasterize(doc.as_bytes(), 9).err(),
        Some(Error::TooManyNodes)
    );
}

/// A few KB of a compressed document may hold millions of references, in an
/// attribute, a stylesheet, or a list of classes, or millions of elements for
/// one: following them all would take a gigabyte.
#[test]
fn svg_safety_references_in_a_document_are_limited() {
    let many = 600_000;
    let hashes = "#".repeat(many);
    let distinct: String = (0..many).map(|i| format!("#{i:x}")).collect();
    let docs = [
        format!(r#"{OPEN}<g id="a" a="url({hashes}"/></svg>"#),
        format!(r#"{OPEN}<g id="a" a="url({distinct}"/></svg>"#),
        format!(
            "{OPEN}<style>a{{b:{}}}</style></svg>",
            distinct.replace('#', "url(#")
        ),
        format!(r##"{OPEN}{}</svg>"##, r##"<use href="#a"/>"##.repeat(many)),
        format!(
            r##"{OPEN}<g mask="url(#a)"/>{}</svg>"##,
            r#"<g id="a"/>"#.repeat(many / 2)
        ),
    ];
    for (doc, at) in docs.iter().zip(0..) {
        // Not with `xml`, which refuses the styles of one before this.
        let xml = roxmltree::Document::parse(doc).unwrap();
        assert_eq!(Nesting::of(&xml, usize::MAX), None, "{at}");
        assert_eq!(
            size(doc.as_bytes()).err(),
            Some(Error::TooManyNodes),
            "{at}"
        );
    }
    let doc = format!(
        r##"{OPEN}<style>.a{{fill:url(#a)}}</style><g class="{}"/></svg>"##,
        "a ".repeat(many)
    );
    let doc = xml(&doc).unwrap();
    assert_eq!(Nesting::by_class(&doc, &Sheets::of(&doc)), None);

    // A plot of 200 000 points and an export of 50 000 clip paths are drawn.
    let point = r##"<use href="#p" style="fill:#1f77b4"/>"##.repeat(200_000);
    let clips: String = (0..50_000)
        .map(|i| format!(r##"<clipPath id="c{i}"/><g clip-path="url(#c{i})"/>"##))
        .collect();
    for content in [format!(r#"<path id="p"/>{point}"#), clips] {
        assert!(!is_deep(&format!("{OPEN}{content}</svg>")));
    }
}

/// The colors of a stylesheet are no references, but a `#` may follow what usvg
/// skips after the parenthesis of one.
#[test]
fn svg_safety_references_of_a_stylesheet_are_followed() {
    let doc = |value: &str| {
        format!(
            r##"{OPEN}<style>a{{fill:#abc;mask:{value}}}</style><mask id="m">{}</mask></svg>"##,
            "<g>".repeat(30) + &"</g>".repeat(30)
        )
    };
    let none = nesting(&doc("none")).levels;
    assert_eq!(nesting(&doc("url(m);stroke:#m")).levels, none);
    for value in ["url(#m)", "url( '#m')", "url(\n\"\t#m\")", "url(  #m  )"] {
        assert!(nesting(&doc(value)).levels > none, "{value}");
    }
}

#[test]
fn a_word_is_found_wherever_it_starts() {
    // Its first letters come before it, and it is read some bytes at once.
    for before in 0..70 {
        let text = format!("{}print inh in", "x".repeat(before));
        assert!(!limits::has_word(&text, "inherit"), "{before}");
        assert!(limits::has_word(&(text + "Herit"), "inherit"), "{before}");
    }
}

#[test]
fn the_colons_of_a_long_text_are_counted() {
    for length in [0, 1, 63, 64, 65, 1_000] {
        assert_eq!(limits::colons(&":".repeat(length)), length as u64);
        assert_eq!(limits::colons(&"é:".repeat(length)), length as u64);
    }
}

/// The bound ignores the case of a property, where usvg does not: it may only
/// count too much.
#[test]
fn svg_safety_inherit_in_capitals_is_followed() {
    let doc = |name: &str| {
        let open = format!(r#"<g style="{name}:inherit">"#).repeat(20);
        let masks: String = (0..7)
            .map(|i| {
                format!(
                    r##"<mask id="m{i}"><g style="mask:url(#m{})">{open}<path d="M0 0h9v9z"/>{}</g></mask>"##,
                    i + 1,
                    "</g>".repeat(20)
                )
            })
            .collect();
        format!(r##"{OPEN}{masks}<path mask="url(#m0)" d="M0 0h9v9z"/></svg>"##)
    };
    for name in ["mask", "MASK"] {
        assert!(nesting(&doc(name)).levels > 7 * 20, "{name}");
    }
    let _ = on_gcd_worker(doc("MASK"));
}

#[test]
fn svg_safety_reference_chains_do_not_overflow_a_small_stack() {
    let links: [fn(usize, usize) -> String; 10] = [
        |i, to| {
            format!(
                r##"<clipPath id="e{i}" clip-path="url(#e{to})"><path d="M0 0h9v9z"/></clipPath>"##
            )
        },
        |i, to| {
            format!(
                r##"<mask id="e{i}"><path d="M0 0h9v9z" fill="#fff" mask="url(#e{to})"/></mask>"##
            )
        },
        |i, to| {
            format!(
                r##"<pattern id="e{i}" width="9" height="9" patternUnits="userSpaceOnUse"><path d="M0 0h9v9z" fill="url(#e{to})"/></pattern>"##
            )
        },
        |i, to| {
            format!(
                r##"<marker id="e{i}"><path d="M0 0h9v9z" style="marker-start: url('#e{to}')"/></marker>"##
            )
        },
        |i, to| {
            format!(
                r##"<filter id="e{i}"><feImage href="#g{i}"/></filter><g id="g{i}" filter="url(#e{to})"><path d="M0 0h9v9z"/></g>"##
            )
        },
        |i, to| format!(r##"<g id="e{i}" opacity=".9"><use href="#e{to}"/></g>"##),
        |i, to| format!(r##"<use id="e{i}" xlink:href="#e{to}" opacity=".9"/>"##),
        |i, to| {
            format!(
                r##"<filter id="e{i}"><feImage href="#g{i}"/></filter><path id="g{i}" d="M0 0h9v9z" filter="url (#e{to})"/>"##
            )
        },
        // A `<use>` copies what a gradient holds.
        |i, to| format!(r##"<linearGradient id="e{i}"><use href="#e{to}"/></linearGradient>"##),
        // A reference inherited from around the element that is drawn.
        |i, to| {
            format!(
                r##"<g fill="url(#e{to})"><pattern id="e{i}" width="9" height="9" patternUnits="userSpaceOnUse"><path d="M0 0h9v9z"/></pattern></g>"##
            )
        },
    ];
    let uses = |id: usize| {
        format!(
            r##"<path d="M0 0h9v9z" fill="url(#e{id})" clip-path="url(#e{id})" mask="url(#e{id})" filter="url(#e{id})" marker-start="url(#e{id})"/><use href="#e{id}"/>"##
        )
    };
    for (link, at) in links.iter().zip(0..) {
        for count in [2, 100, 900, 5_000] {
            let chain: String = (1..=count).map(|i| link(i, i - 1)).collect();
            let cycle: String = (0..count).map(|i| link(i, (i + 1) % count)).collect();
            let chain = format!(
                r#"{OPEN}<path id="e0" d="M0 0h9v9z"/>{chain}{}</svg>"#,
                uses(count)
            );
            let cycle = format!("{OPEN}{cycle}{}</svg>", uses(0));
            assert!(count < 100 || is_deep(&chain), "{at} {count}");
            assert!(is_deep(&cycle) || at == 9, "{at} {count}");
            for doc in [chain, cycle] {
                match count {
                    // Not refused, and slow to draw.
                    900 if at == 7 => {}
                    5_000 => assert!(size(doc.as_bytes()).is_err() || at == 9, "{at}"),
                    _ => {
                        let _ = on_gcd_worker(doc);
                    }
                }
            }
        }
    }
}

#[test]
fn svg_safety_references_count_from_where_they_are() {
    // Each resource refers to the next from 28 elements down, so that a chain
    // of a few nests as deep as all of them together.
    let links: [(&str, &str, &str); 4] = [
        (
            "mask",
            "",
            r##"<path d="M0 0h9v9z" fill="#fff" mask="url(#eN)"/>"##,
        ),
        (
            "pattern",
            r#"width="9" height="9" patternUnits="userSpaceOnUse""#,
            r##"<path d="M0 0h9v9z" fill="url(#eN)"/>"##,
        ),
        (
            "marker",
            r#"overflow="visible""#,
            r##"<path d="M0 0h9v9z" marker-start="url(#eN)"/>"##,
        ),
        ("g", "", r##"<use href="#eN"/>"##),
    ];
    for (tag, attributes, user) in links {
        let doc = |count: usize, depth: usize, users: &str| {
            let to = |i: usize| user.replace('N', &i.to_string());
            let open = r#"<svg width="9" height="9" opacity=".9">"#.repeat(depth);
            let close = "</svg>".repeat(depth);
            let resources: String = (0..count)
                .map(|i| {
                    format!(
                        r#"<{tag} id="e{i}" {attributes}>{open}{}{close}</{tag}>"#,
                        to(i + 1)
                    )
                })
                .collect();
            let hidden: String = (1..count)
                .rev()
                .map(|i| to(i).replace("d=", r#"display="none" d="#))
                .collect();
            format!(
                r#"{OPEN}<defs>{resources}<{tag} id="e{count}"/></defs>{}{}</svg>"#,
                if users == "all" { &hidden } else { "" },
                to(0)
            )
        };
        let few = doc(8, 28, "first");
        assert!(nesting(&few).levels > 8 * 28, "{tag}");
        on_gcd_worker(few).unwrap();
        // The last ones first, so that the walk that counts the text knows
        // them before it gets as deep as it goes.
        assert_eq!(
            on_gcd_worker(doc(900, 40, "all")),
            Err(Error::TooManyNodes),
            "{tag}"
        );
    }
}

#[test]
fn svg_flat_documents_of_many_resources_draw() {
    let shape = r#"<path d="M0 0h9v9z"/>"#;
    let clips = |count: usize| -> String {
        (0..count)
            .map(|i| format!(r#"<clipPath id="c{i}">{shape}</clipPath>"#))
            .collect()
    };
    let rules = |count: usize, rule: &str| -> String {
        (0..count)
            .map(|i| rule.replace('N', &i.to_string()))
            .collect()
    };
    let docs = [
        // Clip paths named in a stylesheet.
        format!(
            "{OPEN}<style>{}</style>{}{}</svg>",
            rules(3_000, ".cN{clip-path:url(#cN)}\n"),
            clips(3_000),
            rules(3_000, r#"<g class="cN"><path d="M0 0h9v9z"/></g>"#)
        ),
        // Patterns too, and an arrow in the color of its line.
        format!(
            r##"{OPEN}<style>{}{}</style><marker id="m"><path d="M0 0h4v4z" fill="context-stroke"/></marker>{}{}{}{}<path d="M0 0h9" marker-end="url(#m)"/></svg>"##,
            rules(300, ".pN{fill:url(#pN)}"),
            rules(300, ".cN{clip-path:url(#cN)}"),
            clips(300),
            rules(300, r#"<g class="cN"><path d="M0 0h9v9z"/></g>"#),
            rules(
                300,
                r#"<pattern id="pN" width="4" height="4" patternUnits="userSpaceOnUse"><path d="M0 0h4"/></pattern>"#
            ),
            rules(300, r#"<path class="pN" d="M0 0h9v9z"/>"#)
        ),
        // `inherit` of what no reference is.
        format!(
            r##"{OPEN}{}{}<g style="font-family:inherit"/></svg>"##,
            clips(3_000),
            rules(
                3_000,
                r##"<g clip-path="url(#cN)"><path d="M0 0h9v9z"/></g>"##
            )
        ),
        // An id used twice, once around a `<use>` of the other.
        format!(
            r##"{OPEN}{}<defs><path id="s" d="M0 0h9v9z"/></defs>{}<g id="s"><use href="#s"/></g></svg>"##,
            clips(100),
            rules(100, r##"<path d="M0 0h9v9z" clip-path="url(#cN)"/>"##)
        ),
        // Exported layers, one named as the path it shows.
        format!(
            r##"{OPEN}{}<g id="p0"><use href="#p0"/></g></svg>"##,
            rules(
                1_000,
                r##"<path id="pN" d="M0 0h9v9z"/><mask id="mN" fill="#fff"><use href="#pN"/></mask><g mask="url(#mN)"><use href="#pN"/></g>"##
            )
        ),
        // A stylesheet with comments.
        format!(
            "{OPEN}<style>{}</style>{shape}</svg>",
            "/* A rule. */ .a { fill: red }\n".repeat(3_000)
        ),
    ];
    for (doc, at) in docs.into_iter().zip(0..) {
        assert_eq!(on_gcd_worker(doc), Ok(pt(10.0, 10.0)), "{at}");
    }
}

#[test]
fn svg_safety_inherited_references_nest_where_they_are_drawn() {
    // The marker is drawn on the path 40 groups below the one that names it,
    // the pattern on a path in it.
    let nested = |depth: usize, inner: &str| {
        format!("{}{inner}{}", "<g>".repeat(depth), "</g>".repeat(depth))
    };
    let path = r#"<path d="M0 0h9v9z"/>"#;
    let doc = format!(
        r##"{OPEN}<marker id="m">{}</marker><g marker-start="url(#m)">{}</g></svg>"##,
        nested(40, path),
        nested(40, path)
    );
    assert!(nesting(&doc).levels > 80);
    on_gcd_worker(doc).unwrap();
    // `inherit` takes the parent's, also of what is not inherited otherwise.
    let doc = format!(
        r##"{OPEN}<clipPath id="m">{path}</clipPath><g clip-path="url(#m)">{}</g></svg>"##,
        nested(50, r#"<path d="M0 0h9v9z" clip-path="inherit"/>"#)
    );
    let without = doc.replace("inherit", "none");
    assert!(nesting(&doc).levels > nesting(&without).levels);
    // A marker drawn with the paint of the shape it is on.
    let doc = |fill: &str| {
        let patterns: String = (0..10)
            .map(|i| {
                format!(
                    r##"<pattern id="p{i}" width="9" height="9" patternUnits="userSpaceOnUse"><path d="M0 0h9v9z" fill="url(#p{})" marker-start="url(#m)"/></pattern>"##,
                    i + 1
                )
            })
            .collect();
        format!(
            r##"{OPEN}<marker id="m">{}</marker>{patterns}<path d="M0 0h9v9z" fill="url(#p0)" marker-start="url(#m)"/></svg>"##,
            nested(20, &format!(r#"<path d="M0 0h9v9z" fill="{fill}"/>"#))
        )
    };
    assert!(nesting(&doc("context-fill")).levels > 10 * 20);
    assert!(nesting(&doc("red")).levels < 10 * 20);
    let _ = on_gcd_worker(doc("context-fill"));
    // One template for the patterns, each drawn in the next.
    let area = r#"width="9" height="9" patternUnits="userSpaceOnUse""#;
    let links: String = (0..25)
        .map(|i| {
            format!(
                r##"<pattern id="p{i}" href="#t" {area}/><marker id="m{i}" overflow="visible"><path d="M0 0h9v9z" fill="url(#p{i})" marker-start="url(#m{})"/></marker>"##,
                i - 1
            )
        })
        .collect();
    let doc = format!(
        r##"{OPEN}<pattern id="t" {area}>{}</pattern><pattern id="p" {area}>{path}</pattern>{links}<path d="M0 0h9v9z" fill="url(#p)" marker-start="url(#m24)"/></svg>"##,
        nested(900, r#"<path d="M0 0h9v9z" fill="context-fill"/>"#)
    );
    assert!(nesting(&doc).levels > 25 * 900);
    let _ = on_gcd_worker(doc);
}

#[test]
fn svg_safety_long_selectors_do_not_overflow_a_small_stack() {
    let doc = |style: &str, elements: usize| {
        format!(
            "{OPEN}<style>{style}</style>{}</svg>",
            "<g/>".repeat(elements)
        )
    };
    let siblings = vec!["g"; 6_000].join("+");
    let comments = "/**/".repeat(6_000);
    for style in [
        format!("{siblings}{{fill:red}}"),
        // What ends no selector.
        format!("g[a='{{']+{siblings}{{fill:red}}"),
        siblings.replace('+', "/*{*/+/*,*/") + "{fill:red}",
        siblings.replace('+', ":lang({)+") + "{fill:red}",
        format!("g{comments} g{{fill:red}}"),
        format!("g {} g{{fill:red}}", "/**/ ".repeat(6_000)),
    ] {
        let doc = doc(&style, 6_000);
        assert!(is_deep(&doc), "{}", &style[..60]);
        let _ = on_gcd_worker(doc);
    }
    assert_eq!(
        on_gcd_worker(doc(&"g+".repeat(400_000), 1)),
        Err(Error::TooManyNodes)
    );
    // Many short ones, in a sheet laid out for reading.
    let sheet: String = (0..2_000)
        .map(|i| format!("  .st{i} {{\n    fill: none;\n    stroke: #fff;\n  }}\n"))
        .collect();
    assert!(!is_deep(&doc(&sheet, 1)));
}

#[test]
fn svg_common_documents_stay_on_the_calling_thread() {
    // Another thread costs some of them a third more time.
    let clips: String = (0..500)
        .map(|i| {
            format!(
                r##"<clipPath id="c{i}"><path d="M0 0h9v9z"/></clipPath><linearGradient id="g{i}"><stop/><stop offset="1"/></linearGradient><g clip-path="url(#c{i})"><path d="M0 0h9v9z" class="g{i}" fill="url(#g{i})"/></g>"##
            )
        })
        .collect();
    let sheet: String = (0..500)
        .map(|i| format!(".g{i}{{fill:url(#g{i})}}"))
        .collect();
    let exported = format!(r#"{OPEN}<style>{sheet}</style>{clips}</svg>"#);
    for doc in [ICON, LOGO, TEXT, HALF_ALPHA, exported.as_bytes()] {
        let text = super::text_of(doc).unwrap();
        assert!(!is_deep(&text), "{:?}", nesting(&text));
    }
}

#[test]
fn svg_safety_nesting_is_found_in_linear_time() {
    let attributes: String = (0..200).map(|i| format!(" a{i}='#m'")).collect();
    let referring = r##"<a b="#m"/>"##.repeat(20_000);
    let docs = [
        // Many references in many levels of many attributes.
        format!(
            r#"{OPEN}{}<g id="m"/>{referring}{}</svg>"#,
            format!("<g{attributes}>").repeat(200),
            "</g>".repeat(200)
        ),
        // Many elements of one id, referred to by many.
        format!(
            r#"{OPEN}{}{referring}</svg>"#,
            r#"<g id="m"/>"#.repeat(20_000)
        ),
        // Ids in ids.
        format!(
            r#"{OPEN}{}{referring}{}</svg>"#,
            r#"<g id="m">"#.repeat(20_000),
            "</g>".repeat(20_000)
        ),
        // One long text of references.
        format!(
            r#"{OPEN}<g id="m" a="{0}"/><style>{0}</style></svg>"#,
            "#m".repeat(500_000)
        ),
    ];
    for (doc, at) in docs.iter().zip(0..) {
        let doc = xml(doc).unwrap();
        let start = Instant::now();
        let _ = Nesting::of(&doc, usize::MAX);
        let took = start.elapsed();
        assert!(took.as_secs() < 5, "{at}: {took:?}");
    }
}

#[test]
fn svg_safety_long_tags_are_looked_at_in_linear_time() {
    let spaces = " ".repeat(5_121);
    // Tags that nothing ends, and what may end one of them only at the end.
    for tag in [
        format!("<{spaces}"),
        format!("<a {spaces}="),
        format!("<a b='{spaces}"),
        format!("<a b=\"'\"{spaces}"),
        format!("<a b=''{spaces}"),
    ] {
        for end in ["", "\"", "'", ">", "\"'>"] {
            let doc = format!("{OPEN}{}{end}", tag.repeat((8 << 20) / tag.len()));
            // A search to the end for each takes over 6 seconds. This takes far less, but
            // for a busy machine.
            let is_quick = (0..3).any(|_| {
                let start = Instant::now();
                assert!(size(doc.as_bytes()).is_err());
                start.elapsed().as_secs() < 4
            });
            assert!(is_quick, "{:?} {end}", &tag[..8]);
        }
    }
}

#[test]
fn svg_safety_whitespace_is_not_a_visited_node() {
    // usvg builds no node for a whitespace text node. Counting them makes a
    // document of 500 001 paths fail a bound usvg itself accepts.
    let paths = "<path/>\n".repeat(500_001);
    let doc =
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{paths}</svg>"#);
    let tree = xml(&doc).unwrap();
    assert_eq!(check_text(&tree, None, false), Ok(false));
}

const OPEN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10">"#;

fn obb_clip(text: &str) -> String {
    format!(
        r#"<clipPath id="c" clipPathUnits="objectBoundingBox"><text x="0" y="0.9">{text}</text></clipPath>"#
    )
}

fn check(doc: &str) -> Result<bool, Error> {
    check_text(&xml(doc).unwrap(), None, false)
}

#[test]
fn svg_safety_duplicate_resource_ids_use_the_last() {
    // usvg's link table keeps the last element with an id for resource
    // links; the walk's `<use>` table keeps the first and must not be used
    // for a clip-path reference.
    let text = "a".repeat(1000);
    let rects = r#"<rect width="5" height="5" clip-path="url(#c)"/>"#.repeat(100);
    let doc = format!(
        r#"{OPEN}<defs><clipPath id="c"/>{}</defs>{rects}<text x="0" y="9">a</text></svg>"#,
        obb_clip(&text)
    );
    assert_eq!(check(&doc), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_duplicate_feimage_targets_use_the_last() {
    let text = "a".repeat(70_000);
    let doc = format!(
        r##"{OPEN}<defs><g id="t"/><filter id="f" filterUnits="userSpaceOnUse"><feImage href="#t"/></filter><text id="t" x="0" y="9">{text}</text></defs><rect width="10" height="10" filter="url(#f)"/><text x="0" y="9">a</text></svg>"##
    );
    assert_eq!(check(&doc), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_inline_style_parses_like_usvg() {
    // simplecss skips a comment before a name and drops a leading `*`; the
    // walk must use the same tokenizer.
    let text = "a".repeat(1000);
    for style in ["/**/clip-path:url(#c)", "*clip-path:url(#c)"] {
        let rects = format!(r#"<rect width="5" height="5" style="{style}"/>"#).repeat(100);
        let doc = format!(
            r#"{OPEN}<defs>{}</defs>{rects}<text x="0" y="9">a</text></svg>"#,
            obb_clip(&text)
        );
        assert_eq!(check(&doc), Err(Error::TooMuchText), "{style}");
    }
}

#[test]
fn svg_safety_inline_marker_shorthand_is_bounded() {
    // `marker: url(#m)` sets the three marker properties.
    let text = "a".repeat(1000);
    let path: String = (0..100).map(|i| format!("L{i} 0")).collect();
    let doc = format!(
        r#"{OPEN}<defs><marker id="m" markerWidth="1" markerHeight="1"><text x="0" y="9">{text}</text></marker></defs><path d="M0 0{path}" fill="none" stroke="black" style="marker:url(#m)"/><text x="0" y="9">a</text></svg>"#
    );
    assert_eq!(check(&doc), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_inherited_clip_paths_are_bounded() {
    // `clip-path="inherit"` takes the direct parent's value.
    let text = "a".repeat(1000);
    let rects = r#"<rect width="5" height="5" clip-path="inherit"/>"#.repeat(100);
    let doc = format!(
        r#"{OPEN}<defs>{}</defs><g clip-path="url(#c)">{rects}</g><text x="0" y="9">a</text></svg>"#,
        obb_clip(&text)
    );
    assert_eq!(check(&doc), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_markers_through_use_copies_are_bounded() {
    // The marker is on the `<g>` around a `<use>`; usvg draws it on every
    // path the use copies, not only on the source path.
    let text = "a".repeat(1000);
    let a = r##"<use href="#p"/>"##.repeat(10);
    let b = r##"<use href="#a"/>"##.repeat(10);
    let doc = format!(
        r##"{OPEN}<defs><marker id="m" markerWidth="1" markerHeight="1"><text x="0" y="9">{text}</text></marker><path id="p" d="M0 0L5 5" stroke="black"/><g id="a">{a}</g><g id="b">{b}</g></defs><g marker-start="url(#m)"><use href="#b"/></g><text x="0" y="9">a</text></svg>"##
    );
    assert_eq!(check(&doc), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_marker_on_the_use_itself_is_bounded() {
    let text = "a".repeat(1000);
    let a = r##"<use href="#p"/>"##.repeat(10);
    let b = r##"<use href="#a"/>"##.repeat(10);
    let doc = format!(
        r##"{OPEN}<defs><marker id="m" markerWidth="1" markerHeight="1"><text x="0" y="9">{text}</text></marker><path id="p" d="M0 0L5 5" stroke="black"/><g id="a">{a}</g><g id="b">{b}</g></defs><use href="#b" marker-start="url(#m)"/><text x="0" y="9">a</text></svg>"##
    );
    assert_eq!(check(&doc), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_free_stylesheet_marker_still_parses() {
    // An arrow marker without text is common; charging its path data against
    // the text budget refused a document usvg accepts.
    let d = format!("M0 0{}", "L1 1".repeat(50));
    let paths = format!(r#"<path d="{d}" stroke="black"/>"#).repeat(200);
    let doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>path{{marker-end:url(#a)}}</style><defs><marker id="a" markerWidth="4" markerHeight="4"><path d="M0 0L4 2L0 4z"/></marker></defs>{paths}</svg>"#
    );
    assert_eq!(check(&doc), Ok(false));
    assert!(size(doc.as_bytes()).is_ok());
}

#[test]
fn svg_text_draws_with_the_font_database() {
    // The machine's fonts are not part of this test: the document's family
    // comes from the database it is given.
    const PACIFICO: &[u8] =
        include_bytes!("../../../../tests/compat/cases/layout/fonts/Pacifico-Regular.ttf");
    let mut fontdb = usvg::fontdb::Database::new();
    fontdb.load_font_data(PACIFICO.to_vec());
    let fonts = usvg::FontdbResolver::new(move || fontdb);
    let resolvers = usvg::Resolvers {
        font: &fonts,
        ..resolvers()
    };
    let options = usvg::Options {
        font_family: "Pacifico".into(),
        ..usvg::Options::default()
    };
    let tree = parse_with(TEXT, &options, &resolvers).unwrap();
    let raster = draw(&tree, 40.0, MAX_SIDE).unwrap();
    assert_eq!(raster.size, pt(40.0, 20.0));
    assert!(
        !transparent(&raster),
        "text is drawn with the database's font"
    );
}

#[test]
fn svg_safety_text_uses_system_fonts() {
    use usvg::fontdb::{Family, Query, Stretch, Style, Weight};

    let raster = rasterize(TEXT, 40).unwrap();
    assert_eq!(raster.size, pt(40.0, 20.0));
    // A canvas may rasterize an app-generated SVG with text; the text uses
    // the system fonts the platform's text engine uses. A machine with no
    // font, or none of the families the fallback names, has nothing to draw
    // with.
    let serif = Query {
        families: &[Family::Serif],
        weight: Weight::NORMAL,
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    if super::SYSTEM_FONTS.query(&serif).is_some() {
        assert!(!transparent(&raster), "text is drawn with a system font");
    }
}

/// What a drawing of an SVG ([`drawing`]) fills and strokes, painted for a
/// box of `size` with text color `current`: each paint with the operations
/// before it (the state it draws with).
mod as_drawing {
    use super::*;
    use crate::{
        canvas::{
            CanvasOp, Drawing, FillRule, GradientShape, Num, Paint, PathOp, ViewPaint,
            point_in_path,
        },
        geometry::{Point, point, px},
        style::{Color, PaintStyle},
    };

    const GREEN: Color = Color(0x00ff_00ff);

    fn paint(drawing: &Drawing, size: Size<Points>) -> Drawing {
        drawing.painted(&PaintStyle::default(), GREEN, Color::TRANSPARENT, &[], size)
    }

    /// The paint of each shape, in order: `(fill or stroke style, the
    /// operations up to the shape, its path)`.
    fn shapes(drawing: &Drawing) -> Vec<(Paint, &[CanvasOp], &[PathOp])> {
        let (mut fill, mut stroke) = (None, None);
        let mut out = Vec::new();
        for (i, op) in drawing.ops.iter().enumerate() {
            match op {
                CanvasOp::FillStyle(p) => fill = Some(p.clone()),
                CanvasOp::StrokeStyle(p) => stroke = Some(p.clone()),
                CanvasOp::Fill(Some(path), _) => {
                    out.push((fill.clone().unwrap(), &drawing.ops[..i], &path[..]))
                }
                CanvasOp::Stroke(Some(path)) => {
                    out.push((stroke.clone().unwrap(), &drawing.ops[..i], &path[..]))
                }
                _ => {}
            }
        }
        out
    }

    fn inside(ops: &[CanvasOp], path: &[PathOp], x: f32, y: f32) -> bool {
        point_in_path(ops, Some(path), FillRule::NonZero, at(x, y), |_| 0.0)
    }

    fn at(x: f32, y: f32) -> Point<Points> {
        point(px(x), px(y))
    }

    /// A drawing parses text without scanning the system fonts: the vector
    /// replay has no glyphs, so the fonts would only cost a scan.
    #[test]
    fn svg_drawing_with_text_needs_no_fonts() {
        let doc = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="#00ff00"/><text x="2" y="12">hello</text></svg>"##;
        let d = drawing(doc).unwrap();
        let painted = paint(&d, pt(20.0, 20.0));
        assert_eq!(shapes(&painted).len(), 1);
    }

    /// An icon stroked with `currentColor` takes the view's text color,
    /// whatever it is when drawn; its own colors stay.
    #[test]
    fn svg_drawing_current_color_is_the_text_color() {
        let icon = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M4 4h16v16H4z" fill="none" stroke="currentColor" stroke-width="2"/><rect width="4" height="4" fill="#0000ff"/></svg>"##;
        let d = drawing(icon).unwrap();
        assert!(
            d.view_paints
                .iter()
                .any(|(_, v)| *v == ViewPaint::StrokeCurrentColor)
        );
        let painted = paint(&d, pt(24.0, 24.0));
        let paints: Vec<_> = shapes(&painted).into_iter().map(|s| s.0).collect();
        assert_eq!(
            paints,
            [Paint::Color(GREEN), Paint::Color(Color(0x0000_ffff))]
        );
        assert!(painted.ops.contains(&CanvasOp::LineWidth(Num::Const(2.0))));
        // A `color` of the document's own is what its `currentColor` is.
        let own = drawing(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 4" color="#ff0000"><rect width="4" height="4" fill="currentColor"/></svg>"##,
        )
        .unwrap();
        assert_eq!(
            shapes(&painted_of(&own))[0].0,
            Paint::Color(Color(0xff00_00ff))
        );
    }

    fn painted_of(d: &Drawing) -> Drawing {
        paint(d, d.fit().unwrap().size)
    }

    /// Gradients are drawn as gradients, in the shape's coordinates
    /// (`objectBoundingBox` included), with their stops' opacity.
    #[test]
    fn svg_drawing_keeps_gradients() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
            <defs>
              <linearGradient id="l"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff" stop-opacity="0.5"/></linearGradient>
              <radialGradient id="r" cx="50" cy="50" r="40" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000"/></radialGradient>
            </defs>
            <rect x="10" y="0" width="80" height="20" fill="url(#l)"/>
            <circle cx="50" cy="50" r="40" fill="url(#r)"/>
          </svg>"##;
        let painted = painted_of(&drawing(svg).unwrap());
        let shapes = shapes(&painted);
        let Paint::Gradient(linear) = &shapes[0].0 else {
            panic!("{:?}", shapes[0].0)
        };
        let GradientShape::Linear { start, end } = linear.shape else {
            panic!("{linear:?}")
        };
        // From the box's left edge to its right one.
        assert!((start.x.0 - 10.0).abs() < 1e-3 && (end.x.0 - 90.0).abs() < 1e-3);
        assert!((start.y.0 - end.y.0).abs() < 1e-3);
        assert_eq!(
            linear
                .stops
                .iter()
                .map(|(o, c)| (o.0, *c))
                .collect::<Vec<_>>(),
            [(0.0, Color(0xff00_00ff)), (1.0, Color(0x0000_ff80))]
        );
        let Paint::Gradient(radial) = &shapes[1].0 else {
            panic!("{:?}", shapes[1].0)
        };
        assert_eq!(
            radial.shape,
            GradientShape::Radial {
                start: at(50.0, 50.0),
                start_radius: Points::ZERO,
                end: at(50.0, 50.0),
                end_radius: px(40.0),
            }
        );
    }

    /// The view box is fitted into the canvas's box as
    /// `preserveAspectRatio` says: in the middle by default, stretched by
    /// `none`, covering it by `slice`; the canvas's natural size is the
    /// SVG's `width` and `height`.
    #[test]
    fn svg_drawing_fits_its_view_box_into_the_box() {
        let tall = |aspect: &str| {
            drawing(&format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="5" height="10" viewBox="0 0 10 20" {aspect}><rect width="10" height="20"/></svg>"##
            ))
            .unwrap()
        };
        let meet = tall("");
        assert_eq!(meet.fit().unwrap().size, pt(5.0, 10.0));
        let painted = paint(&meet, pt(40.0, 40.0));
        let (_, ops, path) = shapes(&painted)[0];
        // 20 × 40 in the middle of 40 × 40.
        assert!(inside(ops, path, 11.0, 1.0) && inside(ops, path, 29.0, 39.0));
        assert!(!inside(ops, path, 9.0, 20.0) && !inside(ops, path, 31.0, 20.0));
        let painted = painted_of(&tall(r#"preserveAspectRatio="none""#));
        let (_, ops, path) = shapes(&painted)[0];
        assert!(inside(ops, path, 4.9, 9.9) && !inside(ops, path, 5.1, 5.0));
        let stretched = drawing(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 20" preserveAspectRatio="none"><rect width="10" height="20"/></svg>"##,
        )
        .unwrap();
        let painted = paint(&stretched, pt(40.0, 40.0));
        let (_, ops, path) = shapes(&painted)[0];
        assert!(inside(ops, path, 1.0, 1.0) && inside(ops, path, 39.0, 39.0));
        // Sliced: 40 × 80 from 20 above the top; its top left quarter is
        // a red square, the rest blue.
        let sliced = drawing(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 20" preserveAspectRatio="xMinYMid slice"><rect width="10" height="20" fill="#00f"/><rect width="5" height="10" fill="#f00"/></svg>"##,
        )
        .unwrap();
        let painted = paint(&sliced, pt(40.0, 40.0));
        let (_, ops, red) = shapes(&painted)[1];
        assert!(inside(ops, red, 19.0, 19.0) && !inside(ops, red, 21.0, 19.0));
        assert!(!inside(ops, red, 19.0, 21.0));
        // A `width` and `height` beside the view box scale what usvg
        // draws; the drawing stays in the view box's coordinates.
        let big = drawing(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 24 24"><rect width="12" height="12"/></svg>"##,
        )
        .unwrap();
        assert_eq!(big.fit().unwrap().size, pt(48.0, 48.0));
        let painted = paint(&big, pt(24.0, 24.0));
        let (_, ops, path) = shapes(&painted)[0];
        assert!(inside(ops, path, 11.0, 11.0) && !inside(ops, path, 13.0, 5.0));
    }

    /// A document that is no SVG fails as the rasters do.
    #[test]
    fn svg_drawing_of_no_svg_fails() {
        assert!(matches!(drawing("<html/>"), Err(Error::Invalid(_))));
        assert!(drawing("not xml").is_err());
    }

    /// A shared `userSpaceOnUse` `<clipPath>` referenced across `<use>` groups
    /// is deduplicated via `Arc<[PathOp]>`, bounded by `MAX_STORED` and `MAX_REPLAYED`, and
    /// accounted for by `drawings::cost()`.
    #[test]
    fn svg_drawing_dedups_and_bounds_shared_clip_path_ops_and_cache_cost() {
        use std::sync::Arc;

        use rustc_hash::FxHashSet;

        use crate::canvas::PathOp;

        let make_dag = |segments: usize, levels: usize| -> String {
            let mut d = String::from("M0 0");
            for i in 0..segments {
                let x = (i % 10) + 1;
                d.push_str(&format!(" L{x} 1"));
            }
            let mut defs = format!(
                r##"<clipPath id="c"><path d="{d}"/></clipPath><g id="g0" clip-path="url(#c)"><rect width="5" height="5"/></g>"##
            );
            for level in 1..=levels {
                let prev = level - 1;
                defs.push_str(&format!(
                    r##"<g id="g{level}"><use href="#g{prev}"/><use href="#g{prev}"/><use href="#g{prev}"/></g>"##
                ));
            }
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><defs>{defs}</defs><use href="#g{levels}"/></svg>"##
            )
        };

        // 2,000 segments × 3^5 (243) groups = ~486k emitted PathOps:
        // succeeds, deduplicates all 243 clips onto one shared `Arc<[PathOp]>`,
        // and reports accurate cache cost charging that shared clip exactly once.
        let within_cap = make_dag(2_000, 5);
        let d = drawing(&within_cap).unwrap();
        let baseline_small_clip = drawing(&make_dag(1, 5)).unwrap();
        let clip_paths: Vec<_> = d
            .ops
            .iter()
            .filter_map(|op| match op {
                CanvasOp::Clip(Some(p), _) => Some(p),
                _ => None,
            })
            .collect();
        let baseline_clip_paths: Vec<_> = baseline_small_clip
            .ops
            .iter()
            .filter_map(|op| match op {
                CanvasOp::Clip(Some(p), _) => Some(p),
                _ => None,
            })
            .collect();
        assert_eq!(clip_paths.len(), 243);
        assert_eq!(d.ops.len(), baseline_small_clip.ops.len());
        assert_eq!(d.ops.capacity(), baseline_small_clip.ops.capacity());
        let unique_ptrs: FxHashSet<usize> = clip_paths
            .iter()
            .map(|p| Arc::as_ptr(p) as *const () as usize)
            .collect();
        assert_eq!(
            unique_ptrs.len(),
            1,
            "shared clipPath should share one Arc<[PathOp]>"
        );
        let expected_clip_delta =
            (clip_paths[0].len() - baseline_clip_paths[0].len()) * std::mem::size_of::<PathOp>();
        let cost_delta =
            super::super::drawings::cost(&d) - super::super::drawings::cost(&baseline_small_clip);
        assert_eq!(
            cost_delta, expected_clip_delta,
            "shared clipPath should be charged once in cache cost (delta {cost_delta} vs {expected_clip_delta})"
        );

        // A single large unshared path's `PathOp` storage is also counted in `cost()`.
        let mut big_d = String::from("M0 0");
        for i in 0..20_000 {
            big_d.push_str(&format!(" L{} 1", (i % 10) + 1));
        }
        let single_big = drawing(&format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="{big_d}"/></svg>"##
        ))
        .unwrap();
        let single_path_bytes = 20_001 * std::mem::size_of::<PathOp>();
        let single_cost = super::super::drawings::cost(&single_big);
        assert!(
            single_cost >= single_path_bytes,
            "cache cost {single_cost} must include path bytes {single_path_bytes}"
        );

        // 10,000 segments x 243 groups replay 2.43M PathOps but store one
        // clip path: drawn. 40,000 segments replay 9.7M: refused.
        assert!(drawing(&make_dag(10_000, 5)).is_ok());
        let err = drawing(&make_dag(40_000, 5)).unwrap_err();
        assert!(matches!(err, Error::TooManyNodes), "{err}");

        // `<use>` copies a path's segments: 6,000 x 243 store 1.46M. A fill and
        // a stroke share one copy, and a stretched radial gradient stores only
        // the transformed one: 3,000 x 243 store 729k either way.
        let copied = |segments: usize, paint: &str| {
            let d = "l1 1-1 2".repeat(segments / 2);
            let mut defs = format!(
                r##"<radialGradient id="rg"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue"/></radialGradient><g id="g0"><path d="M0 0{d}" {paint}/></g>"##
            );
            for level in 1..=5 {
                let used = format!(r##"<use href="#g{}"/>"##, level - 1).repeat(3);
                defs.push_str(&format!(r##"<g id="g{level}">{used}</g>"##));
            }
            drawing(&format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><defs>{defs}</defs><use href="#g5"/></svg>"##
            ))
        };
        assert!(matches!(
            copied(6_000, r##"fill="red""##),
            Err(Error::TooManyNodes)
        ));
        assert!(copied(3_000, r##"fill="red" stroke="black""##).is_ok());
        assert!(copied(3_000, r##"fill="url(#rg)""##).is_ok());
    }

    /// A large document that repeats nothing is drawn, however many segments
    /// it writes out: the limit on stored segments grows with its length.
    #[test]
    fn svg_drawing_keeps_large_documents_without_repeats() {
        let line = format!(r##"<path d="M0 0{}"/>"##, "l1 1-1 2".repeat(1_000));
        let map = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><g fill="red" stroke="black">{}</g></svg>"##,
            line.repeat(600)
        );
        let stored: usize = drawing(&map)
            .unwrap()
            .ops
            .iter()
            .map(|op| match op {
                CanvasOp::Fill(Some(p), _) => p.len(),
                _ => 0,
            })
            .sum();
        assert!(stored > 1 << 20, "{stored}");
    }
}

#[test]
fn svg_safety_text_counts_what_a_copy_inherits() {
    // A copy inherits from its `<use>`, not from where it is written.
    let mask = format!(
        r#"<mask id="m"><text y="9">{}</text></mask>"#,
        "a".repeat(1000)
    );
    let rects = r#"<rect width="5" height="5" mask="inherit"/>"#.repeat(100);
    let target = format!(r#"<defs><g id="x" mask="inherit">{rects}</g></defs>"#);
    let doc = |body: String| format!("{OPEN}{mask}{body}</svg>");
    for body in [
        format!(r##"{target}<use href="#x" mask="url(#m)"/>"##),
        format!(r##"{target}<use href="#x" style="mask:url(#m)"/>"##),
        format!(
            r##"{target}<use id="u" href="#x" mask="inherit"/><g mask="url(#m)"><use href="#u" mask="inherit"/></g>"##
        ),
        // The first use of the same target inherits nothing.
        format!(r##"{target}<use href="#x"/><use href="#x" mask="url(#m)"/>"##),
        format!(
            r##"<rect id="x" width="5" height="5" mask="inherit"/>{}"##,
            r##"<use href="#x" mask="url(#m)"/>"##.repeat(100)
        ),
    ] {
        assert_eq!(check(&doc(body)), Err(Error::TooMuchText));
    }
    // What the parent in the source has is not what the copy gets.
    assert_eq!(
        check(&doc(format!(
            r##"<defs mask="url(#m)">{target}</defs><use href="#x"/><text>a</text>"##
        ))),
        Ok(true)
    );
}

#[test]
fn svg_safety_text_counts_every_spelling_of_an_id() {
    let text = "a".repeat(1000);
    for (id, reference) in [
        ("m x", "url('#m x')"),
        ("m)", "url('#m)')"),
        ("m&#9;x", "url(#m&#9;x)"),
        ("m&#160;x", "url( ' #m&#160;x ' )"),
    ] {
        let rects = format!(r#"<rect width="5" height="5" mask="{reference}"/>"#).repeat(100);
        let doc = format!(r#"{OPEN}<mask id="{id}"><text y="9">{text}</text></mask>{rects}</svg>"#);
        assert_eq!(check(&doc), Err(Error::TooMuchText), "{reference}");
    }
    // A filter list has its own syntax.
    for (id, reference) in [("m'", "url(#m')"), ("m", "blur(1) url ( #m )")] {
        let rects = format!(r#"<rect width="5" height="5" filter="{reference}"/>"#).repeat(100);
        let doc = format!(
            r##"{OPEN}<text id="t" y="9">{text}</text><filter id="{id}"><feImage href="#t"/></filter>{rects}</svg>"##
        );
        assert_eq!(check(&doc), Err(Error::TooMuchText), "{reference}");
    }
}

#[test]
fn svg_safety_text_counts_the_resource_usvg_finds() {
    // An element usvg skips has no id to it, so the mask before it is used.
    let text = "a".repeat(1000);
    let rects = r#"<rect width="5" height="5" mask="url(#m)"/>"#.repeat(100);
    for skipped in [
        r#"<style id="m"/>"#,
        r#"<foo id="m"/>"#,
        r#"<foo><mask id="m"/></foo>"#,
        r#"<g xmlns="other" id="m"/>"#,
        r##"<use href="#m"><mask id="m"/></use>"##,
        r#"<text><mask id="m"/></text>"#,
    ] {
        let doc =
            format!(r#"{OPEN}<mask id="m"><text y="9">{text}</text></mask>{rects}{skipped}</svg>"#);
        assert_eq!(check(&doc), Err(Error::TooMuchText), "{skipped}");
    }
}

#[test]
fn svg_safety_text_counts_the_image_a_filter_finds() {
    // As for other references, one that usvg skips is not the image.
    let text = "a".repeat(1000);
    let rects = r#"<rect width="5" height="5" filter="url(#f)"/>"#.repeat(100);
    let filter = r##"<filter id="f"><feImage href="#t"/></filter>"##;
    for skipped in [r#"<foo id="t"/>"#, r#"<foo><g id="t"/></foo>"#] {
        let doc = format!(
            r#"{OPEN}<defs><text id="t" y="9">{text}</text></defs>{filter}{rects}{skipped}</svg>"#
        );
        assert_eq!(check(&doc), Err(Error::TooMuchText), "{skipped}");
    }
    let doc = format!(
        r#"{OPEN}<defs><text id="t" y="9">{text}</text><g id="t"/></defs>{filter}{rects}</svg>"#
    );
    assert_eq!(check(&doc), Ok(false));
}

#[test]
fn svg_safety_many_references_of_an_element_add_up() {
    // Each of them leads to as much as a number holds.
    let masks: String = (0..40)
        .map(|n| {
            let rect = format!(r#"<rect width="5" height="5" filter="url(#m{})"/>"#, n + 1);
            format!(r#"<filter id="m{n}"/><g id="g{n}">{rect}{rect}</g>"#)
        })
        .collect();
    let doc = format!(r#"{OPEN}{masks}</svg>"#);
    assert_eq!(check(&doc), Ok(false));
    let mut total = Expansion {
        again: u32::MAX - 1,
        ..Expansion::default()
    };
    total.add(total).unwrap();
    assert_eq!(total.again, u32::MAX);
}

#[test]
fn svg_safety_text_counts_what_stylesheets_name() {
    let mask = format!(
        r#"<mask id="m"><text y="9">{}</text></mask>"#,
        "a".repeat(1000)
    );
    let rects = r#"<rect width="5" height="5"/>"#.repeat(100);
    for body in [
        format!("<style>/*c*/<!-- -->rect{{mask:url(#m)}}</style>{rects}"),
        format!("<style>rect{{mask:<!-- -->url(#m)}}</style>{rects}"),
        format!(r#"<style>rect{{mask:inherit}}</style><g mask="url(#m)">{rects}</g>"#),
        format!(
            r##"<style>g,rect{{mask:inherit}}</style><defs><g id="x">{rects}</g></defs><use href="#x" mask="url(#m)"/>"##
        ),
        // Shapes that only a resource holds, which itself only a rule names.
        format!(
            r#"<style>g{{clip-path:url(#c)}}rect{{clip-path:url(#t)}}</style><clipPath id="t" clipPathUnits="objectBoundingBox"><text y="9">{}</text></clipPath><clipPath id="c">{rects}</clipPath><g><path d="M0 0L9 9L9 0"/></g>"#,
            "a".repeat(1000)
        ),
    ] {
        let doc = format!("{OPEN}{mask}{body}</svg>");
        assert_eq!(check(&doc), Err(Error::TooMuchText), "{}", &body[..60]);
    }
    // simplecss reads a parenthesis past the end of the rule, which makes the
    // selector and the mask of another one of what is in it.
    let doc = format!(
        "{OPEN}{mask}<style>.k{{fill:x(}}.l{{a:b)}}rect{{mask:url(#m)}}</style>{rects}</svg>"
    );
    assert_eq!(check(&doc), Err(Error::TooMuchText));
    // So it does a quote in one, and it leaves out spaces that are not of ASCII.
    let doc = format!(
        "{OPEN}{mask}<style>rect{{a:url(')')}}.k{{b:'x(' ();mask:url(#m)}}</style>{rects}</svg>"
    );
    assert_eq!(check(&doc), Err(Error::TooMuchText));
    let doc = format!(
        r#"{OPEN}{mask}<style>rect{{mask:&#x3000;inherit}}</style><g mask="url(#m)">{rects}</g></svg>"#
    );
    assert_eq!(check(&doc), Err(Error::TooMuchText));
    // simplecss skips an at-rule with what is in it.
    let doc = format!(
        "{OPEN}{mask}<style>@media print{{rect{{mask:url(#m)}}}}.k{{mask:url(#m)}}</style>{rects}</svg>"
    );
    assert_eq!(check(&doc), Ok(false));
    // A rule is charged for the elements it matches, not for all.
    let doc = format!(
        r#"{OPEN}{mask}<style>.k{{mask:url(#m)}}</style>{rects}<rect class="k" width="5" height="5"/></svg>"#
    );
    assert_eq!(check(&doc), Ok(true));
}

#[test]
fn svg_safety_text_of_a_class_is_counted_for_each_element() {
    // usvg lays this text out for each element that has the class, up to 65
    // times 1000 characters here.
    let mask = format!(
        r#"<mask id="m"><text y="9">{}</text></mask>"#,
        "a".repeat(1000)
    );
    let classes = |class: &str, times: usize| {
        format!(r#"<rect class="{class}" width="5" height="5"/>"#).repeat(times)
    };
    // The others have a rule that names no resource.
    let doc = |selector, times| {
        let sheet = format!("<style>{selector}{{mask:url(#m)}}.l{{fill:red}}</style>");
        let rects = classes("k", times) + &classes("l", 100);
        format!("{OPEN}{sheet}{mask}{rects}</svg>")
    };
    for selector in [".k", "[class=k]", "* > rect[class=k]"] {
        assert_eq!(check(&doc(selector, 65)), Ok(true), "{selector}");
        let refused = Err(Error::TooMuchText);
        assert_eq!(check(&doc(selector, 66)), refused, "{selector}");
    }
    // The elements in a clip path that a class names have a class themselves.
    let doc = |outer, inner| {
        let sheet = "<style>.k{mask:url(#m)}.c{clip-path:url(#c)}</style>";
        let clip = format!(
            r#"<clipPath id="c" clipPathUnits="objectBoundingBox">{}</clipPath>"#,
            classes("k", inner)
        );
        format!("{OPEN}{sheet}{mask}{clip}{}</svg>", classes("c", outer))
    };
    assert_eq!(check(&doc(5, 13)), Ok(true));
    assert_eq!(check(&doc(6, 11)), Err(Error::TooMuchText));
    // Each mask names the next for itself and for what it draws, so usvg draws
    // that twice as often.
    let doc = |masks: usize| {
        let mut body = String::from("<style>.k{mask:url(#m1)}");
        for at in 1..masks {
            body += &format!("#m{at},.c{at}{{mask:url(#m{})}}", at + 1);
        }
        body += "</style>";
        for at in 1..masks {
            let rect = classes(&format!("c{at}"), 1);
            body += &format!(r#"<mask id="m{at}">{rect}</mask>"#);
        }
        let last = mask.replace(r#""m""#, &format!(r#""m{masks}""#));
        format!("{OPEN}{body}{last}{}</svg>", classes("k", 1))
    };
    assert_eq!(check(&doc(7)), Ok(true));
    assert_eq!(check(&doc(12)), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_that_resources_inherit_is_counted() {
    // A mask inherits what a rule names for the group around it, and what it
    // draws inherits that in turn: ten times as much text for each mask.
    let doc = |masks: usize, value: &str| {
        let mut sheet = String::new();
        let mut body = String::new();
        for at in 1..masks {
            sheet += &format!(".c{at}{{mask:url(#m{})}}", at + 1);
            let rects = format!(r#"<rect width="5" height="5" {value}/>"#).repeat(10);
            body += &format!(r#"<g class="c{at}"><mask id="m{at}" {value}>{rects}</mask></g>"#);
        }
        let text = format!(r#"<text y="9">{}</text>"#, "a".repeat(100));
        body += &format!(r#"<mask id="m{masks}">{text}</mask>"#);
        format!(
            r#"{OPEN}<style>{sheet}</style>{body}<rect width="5" height="5" mask="url(#m1)"/></svg>"#
        )
    };
    for value in [r#"mask="inherit""#, r#"style="mask: inherit""#] {
        assert_eq!(check(&doc(2, value)), Ok(true), "{value}");
        let refused = Err(Error::TooMuchText);
        assert_eq!(check(&doc(5, value)), refused, "{value}");
    }
}

#[test]
fn svg_safety_markers_that_resources_inherit_are_counted() {
    // A mask passes on the marker that a rule names for the group around it, and
    // few shapes are drawn outside of it.
    let doc = |paths: usize| {
        let paths = r#"<path d="M0 0h9v9z"/>"#.repeat(paths);
        let text = format!(r#"<text y="9">{}</text>"#, "a".repeat(100));
        format!(
            r#"{OPEN}<style>.g{{marker-start:url(#k)}}</style><g class="g"><mask id="m">{paths}</mask></g><marker id="k">{text}</marker><rect width="5" height="5" mask="url(#m)"/></svg>"#
        )
    };
    assert_eq!(check(&doc(5)), Ok(true));
    assert_eq!(check(&doc(700)), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_counts_the_last_of_equal_rules() {
    let doc = |first: &str| {
        let text = format!(r#"<text y="9">{}</text>"#, "a".repeat(1000));
        let rects = r#"<rect width="5" height="5"/>"#.repeat(100);
        format!(
            r#"{OPEN}<style>rect{{{first}}}rect{{mask:url(#b)}}</style><mask id="a">{text}</mask><mask id="b"/>{rects}</svg>"#
        )
    };
    let refused = Err(Error::TooMuchText);
    // The text is in a mask that nothing has, so it needs no fonts.
    assert_eq!(check(&doc("mask:url(#a)")), Ok(false));
    assert_eq!(check(&doc("mask:url(#a)!important")), refused);
    // usvg reads the clip path that is not replaced.
    let clipped = doc("clip-path:url(#a)").replace("mask id=\"a\"", "clipPath id=\"a\"");
    let clipped = clipped.replacen("</mask>", "</clipPath>", 1);
    let clipped = clipped.replace(
        "clipPath id",
        "clipPath clipPathUnits=\"objectBoundingBox\" id",
    );
    assert_eq!(check(&clipped), refused);
    // So it does a mask after a paint that is, which is no pattern or not there.
    for paint in ["", r#"<linearGradient id="g"/>"#] {
        let paints = format!(r#"{paint}<pattern id="p"/>"#);
        let doc = doc("fill:url(#g);mask:url(#a)").replace("mask:url(#b)", "fill:url(#p)");
        let doc = doc.replace("</svg>", &format!("{paints}</svg>"));
        assert_eq!(check(&doc), refused, "{paint}");
    }
}

#[test]
fn svg_safety_markers_in_an_image_are_counted() {
    // A rule names a marker for the path that a filter draws, and only text has
    // the filter.
    let doc = |texts: usize| {
        let marker = format!(
            r#"<marker id="m"><text>{}</text></marker>"#,
            "a".repeat(2000)
        );
        let texts = r#"<text class="c">a</text>"#.repeat(texts);
        format!(
            r##"{OPEN}<style>.c{{filter:url(#f)}}.p{{marker-end:url(#m)}}</style>{marker}<filter id="f"><feFlood/><feImage href="#t"/></filter><defs><path id="t" class="p" d="M0 0h9"/></defs>{texts}</svg>"##
        )
    };
    assert_eq!(check(&doc(2)), Ok(true));
    assert_eq!(check(&doc(60)), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_text_in_an_image_of_an_element_is_counted() {
    // The only classes are outside of the resources, in what a filter draws.
    let doc = |filtered: usize| {
        let text = format!(r#"<text y="9">{}</text>"#, "a".repeat(100));
        let masked = r#"<rect class="x" width="5" height="5"/>"#.repeat(100);
        let rects = r#"<rect class="y" width="5" height="5"/>"#.repeat(filtered);
        format!(
            r##"{OPEN}<style>.y{{filter:url(#f)}}.x{{mask:url(#a)}}</style><mask id="a">{text}</mask><filter id="f"><feImage href="#e"/></filter><defs><g id="e">{masked}</g></defs>{rects}</svg>"##
        )
    };
    assert_eq!(check(&doc(2)), Ok(true));
    assert_eq!(check(&doc(20)), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_markers_of_shapes_in_a_marker_are_counted() {
    // A rule names a marker for a path that another marker draws: usvg has one at
    // each of its points, for each point of the line.
    let doc = |points: usize| {
        let line = "1,2 ".repeat(20);
        let text = format!(r#"<text y="9">{}</text>"#, "a".repeat(100));
        format!(
            r#"{OPEN}<style>.k{{marker-mid:url(#b)}}</style><marker id="a"><path class="k" d="M0 0{}"/></marker><marker id="b">{text}</marker><polyline marker-mid="url(#a)" points="{line}"/></svg>"#,
            "h1".repeat(points)
        )
    };
    assert_eq!(check(&doc(2)), Ok(true));
    assert_eq!(check(&doc(100)), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_markers_a_stylesheet_names_for_vertices_are_counted() {
    // One at an end is drawn once for a path, however many points that has.
    let doc = |sheets: &str| {
        let text = "a".repeat(1000);
        let points = "h1".repeat(100);
        format!(
            r#"{OPEN}{sheets}<marker id="m"><text y="9">{text}</text></marker><path d="M0 0{points}"/></svg>"#
        )
    };
    for property in ["marker-start", "marker-end"] {
        let sheet = format!("<style>path{{{property}: url(#m)}}</style>");
        assert_eq!(check(&doc(&sheet)), Ok(true), "{property}");
    }
    for sheets in [
        "<style>path{marker-mid:url(#m)}</style>",
        "<style>path{marker:url(#m)}</style>",
        "<style>path{marker-end:url(#m)}</style><style>path{marker-mid:url(#m)}</style>",
    ] {
        assert_eq!(check(&doc(sheets)), Err(Error::TooMuchText), "{sheets}");
    }
}

#[test]
fn svg_safety_filters_a_stylesheet_lists_are_counted() {
    // usvg converts each of the list, also one that it has again.
    let doc = |times: usize| {
        let list = "url(#f) ".repeat(times);
        let floods = "<feFlood/>".repeat(1000);
        let rects = r#"<rect class="k" width="5" height="5"/>"#.repeat(100);
        format!(
            r#"{OPEN}<style>.k{{filter:{list}}}.l{{filter:url(#f)}}</style><filter id="f">{floods}</filter>{rects}</svg>"#
        )
    };
    assert_eq!(check(&doc(5)), Ok(false));
    assert_eq!(check(&doc(5000)), Err(Error::TooManyNodes));
    // Also in a sheet that has something its rules are not read with.
    let text = format!(r#"<g id="t"><text y="9">{}</text></g>"#, "a".repeat(100));
    let list = "url(#f) ".repeat(1000);
    for unread in [r".z{font-family:'\5b8b'}", "@media{.z{fill:red}"] {
        let doc = format!(
            r##"{OPEN}<style>.c{{filter:{list}}}{unread}</style><filter id="f"><feImage href="#t"/></filter><defs>{text}</defs><rect class="c" width="5" height="5"/></svg>"##
        );
        assert_eq!(check(&doc), Err(Error::TooMuchText), "{unread}");
    }
}

#[test]
fn svg_safety_odd_references_are_not_refused_for_an_estimate() {
    // usvg paints nothing of a filter or a mask itself, which the first count
    // does not know.
    let text = format!(r#"<text y="9">{}</text>"#, "a".repeat(1000));
    let pattern = |id| format!(r#"<pattern id="{id}" width="9" height="9">{text}</pattern>"#);
    let rects = |of: &str| format!(r#"<rect width="5" height="5" {of}/>"#).repeat(100);
    for body in [
        pattern("p") + r#"<filter id="f" stroke="url(#p)"/>"# + &rects(r#"filter="url ( #f )""#),
        pattern("p x")
            + r##"<filter id="f" stroke="url('#p x')"/>"##
            + &rects(r#"filter="url(#f)""#),
    ] {
        let doc = format!("{OPEN}{body}</svg>");
        assert!(check(&doc).is_ok(), "{}", &body[body.len() - 60..]);
    }
}

#[test]
fn svg_safety_stylesheets_are_looked_up_in_linear_time() {
    // Each of these took minutes, or would.
    let start = std::time::Instant::now();
    let masks: String = (0..5000).map(|n| format!(r#"<mask id="m{n}">"#)).collect();
    let nested = format!(
        "{OPEN}<style>.x{{mask:url(#m0)}}</style>{masks}{}{}</svg>",
        "<a/>".repeat(500_000),
        "</mask>".repeat(5000)
    );
    let long = "A".repeat(500_000);
    let uses: String = (0..50_000)
        .map(|n| format!(r##"<mask id="m{n}"><use href="#t"/></mask>"##))
        .collect();
    let tags =
        format!(r#"{OPEN}<style>{long}b{{mask:url(#m0)}}</style><{long} id="t"/>{uses}</svg>"#);
    for doc in [nested, tags] {
        let doc = xml(&doc).unwrap();
        let mut sheets = matching::Sheets::default();
        let mut references = References::of(&doc, &mut sheets, None);
        references.styled(&sheets.styles);
    }
    // A long list of one filter, in a rule that is skipped, and masks that copy
    // the same comments and the same long reference. The markers name each other,
    // so what the rules are for is read.
    let markers = r#"<marker id="k"><path d="M0 0h9v9"/></marker><marker id="l"><path d="M0 0h9v9"/></marker><marker id="n"><path d="M0 0h9v9"/></marker><marker id="o"><path d="M0 0h9v9"/></marker>"#;
    let rules = "path{marker:url(#k)}path{marker-end:url(#l)}path{marker-mid:url(#n)}path{marker-start:url(#o)}.x{mask:url(#m0)}";
    let list = "url(#f)".repeat(50_000);
    let floods = "<feFlood/>".repeat(50_000);
    let uses = uses
        .split_inclusive("</mask>")
        .take(10_000)
        .collect::<String>();
    for body in [
        format!(
            "<style>@media x{{.y{{filter:{list}}}}}{rules}</style><filter id=\"f\">{floods}</filter>{uses}"
        ),
        format!(
            r#"<style>{rules}</style>{uses}<g id="t">{}</g>"#,
            "<!---->".repeat(100_000)
        ),
        format!(
            r##"<style>{rules}</style>{uses}<g id="t"><use href="#{}"/></g>"##,
            "x".repeat(1_000_000)
        ),
    ] {
        let _ = check(&format!(
            "{OPEN}{markers}{body}<path d=\"M0 0h9v9\"/></svg>"
        ));
    }
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}

#[test]
fn svg_safety_what_is_converted_in_vain_is_bounded() {
    // usvg converts a pattern again for each fill if nothing of it is drawn,
    // here for a clip path that is empty.
    let empty = r#"clip-path="url(#e)""#;
    let doc = |attributes: &str, chars: usize, body: &str| {
        format!(
            r#"{OPEN}<clipPath id="e"/><pattern id="p" width="9" height="9"><text y="9" {attributes}>{}</text></pattern>{body}</svg>"#,
            "a".repeat(chars),
        )
    };
    let rects = r#"<rect width="5" height="5" fill="url(#p)"/>"#.repeat(1000);
    assert_eq!(check(&doc(empty, 10_000, &rects)), Err(Error::TooManyNodes));
    assert_eq!(check(&doc("", 1000, &rects)), Ok(true));
    // Each piece of a text fills itself, and so do its decorations.
    for text in [
        format!(r#"<text fill="url(#p)">{}</text>"#, "a<!---->".repeat(1000)),
        format!(
            r#"<text fill="url(#p)" text-decoration="underline">{}</text>"#,
            r#"<tspan fill="red">a</tspan>"#.repeat(1000)
        ),
    ] {
        assert_eq!(check(&doc(empty, 10_000, &text)), Err(Error::TooManyNodes));
        assert_eq!(check(&doc(empty, 100, &text)), Ok(true));
    }
    // Masks that name the next one twice double that each time.
    let masks: String = (0..40)
        .map(|n| {
            let rect = format!(r#"<rect width="5" height="5" mask="url(#m{})"/>"#, n + 1);
            format!(r#"<mask id="m{n}" maskUnits="userSpaceOnUse">{rect}{rect}</mask>"#)
        })
        .collect();
    let doc = format!(
        r#"{OPEN}{masks}<mask id="m40" maskUnits="userSpaceOnUse"/><rect width="5" height="5" mask="url(#m0)"/></svg>"#
    );
    assert_eq!(check(&doc), Err(Error::TooManyNodes));
    let rules: String = (0..=40)
        .map(|n| format!(".c{n}{{mask:url(#m{n})}}"))
        .collect();
    let doc = doc
        .replace("mask=\"url(#m", "class=\"c")
        .replace(")\"/>", "\"/>");
    let doc = doc.replace(OPEN, &format!("{OPEN}<style>{rules}</style>"));
    assert!(!doc.contains("mask=") && doc.contains(r#"class="c40"/>"#));
    assert_eq!(check(&doc), Err(Error::TooManyNodes));
    // A long line of precise numbers with a marker at each point is fine.
    let points = "123.456789012345,-98.765432109876 ".repeat(100_000);
    let shapes = r#"<path d="M0 0L9 9"/>"#.repeat(5);
    let doc = format!(
        r#"{OPEN}<marker id="k">{shapes}</marker><polyline marker-mid="url(#k)" points="{points}"/></svg>"#
    );
    assert_eq!(check(&doc), Ok(false));
}

#[test]
fn svg_safety_copies_have_few_contexts() {
    // Uses in uses, each with one of ten patterns or markers.
    let resources: String = (0..10)
        .map(|n| format!(r#"<marker id="k{n}"/><pattern id="p{n}"/>"#))
        .collect();
    let groups: String = [
        ("fill", 'p'),
        ("stroke", 'p'),
        ("marker-start", 'k'),
        ("marker-mid", 'k'),
        ("marker-end", 'k'),
    ]
    .iter()
    .enumerate()
    .map(|(level, (property, id))| {
        let uses: String = (0..10)
            .map(|n| format!(r##"<use href="#g{level}" {property}="url(#{id}{n})"/>"##))
            .collect();
        format!(r#"<g id="g{}">{uses}</g>"#, level + 1)
    })
    .collect();
    let doc = format!(
        r##"{OPEN}{resources}<defs><rect id="g0"/>{groups}</defs><use href="#g5"/></svg>"##
    );
    // The walk that does not look at what a copy inherits takes no contexts.
    assert_eq!(check(&doc), Ok(false));
    assert_eq!(
        exact::check_text(&xml(&doc).unwrap()),
        Err(Error::TooManyNodes)
    );
}

#[test]
fn svg_safety_text_counts_what_a_resource_inherits() {
    // The content of a resource inherits from where the resource is written.
    let text = format!(r#"<text y="9">{}</text>"#, "a".repeat(1000));
    let paths = r#"<path d="M0 0L9 9" stroke="red"/>"#.repeat(100);
    for (outer, kind) in [
        ("g marker-end='url(#k)'", "mask"),
        ("defs marker-start='url(#k)'", "mask"),
        ("symbol style='marker:url(#k)'", "pattern"),
    ] {
        let close = outer.split(' ').next().unwrap();
        let user = if kind == "mask" { "mask" } else { "fill" };
        let doc = format!(
            r#"{OPEN}<marker id="k">{text}</marker><{outer}><{kind} id="m" width="9" height="9">{paths}</{kind}></{close}><rect width="9" height="9" {user}="url(#m)"/></svg>"#
        );
        assert_eq!(check(&doc), Err(Error::TooMuchText), "{outer}");
    }
    let long = "a".repeat(super::MAX_TEXT_CHARS + 1);
    let doc = format!(
        r#"{OPEN}<pattern id="p" width="9" height="9"><text y="9">{long}</text></pattern><defs fill="url(#p)"><mask id="m"><rect width="9" height="9"/></mask></defs><rect width="9" height="9" mask="url(#m)"/></svg>"#
    );
    assert_eq!(check(&doc), Err(Error::TooMuchText));
}

#[test]
fn svg_safety_copies_in_a_resource_of_the_same_group_are_counted() {
    // Each shape of the group converts the resource, which holds a copy of the
    // group: the cycle ends at the shapes of that copy, not at the copy.
    let doc = |property: &str, resource: &str, shapes: usize| {
        let shapes = format!(r#"<path d="M1 1L9 9" {property}="url(#r)"/>"#).repeat(shapes);
        format!(r##"{OPEN}<defs><g id="a">{shapes}</g>{resource}</defs><use href="#a"/></svg>"##)
    };
    for (property, resource) in [
        ("mask", r##"<mask id="r"><use href="#a"/></mask>"##),
        (
            "marker-end",
            r##"<marker id="r"><use href="#a"/></marker>"##,
        ),
        (
            "filter",
            r##"<filter id="r"><feImage href="#a"/></filter>"##,
        ),
    ] {
        assert_eq!(
            check(&doc(property, resource, 100)),
            Ok(false),
            "{property}"
        );
        assert_eq!(
            check(&doc(property, resource, 1100)),
            Err(Error::TooManyNodes),
            "{property}"
        );
    }
    // usvg converts this one once.
    let shared = r##"<mask id="r" maskUnits="userSpaceOnUse"><use href="#a"/></mask>"##;
    assert_eq!(check(&doc("mask", shared, 1100)), Ok(false));
}

#[test]
fn svg_safety_what_each_shape_keeps_is_bounded() {
    // usvg keeps what a marker draws at each vertex, and a copy of a pattern
    // for each shape unless it is in the units of the user.
    let shapes = r#"<path d="M0 0L9 9"/>"#.repeat(100);
    let marker = |points: usize| {
        format!(
            r#"{OPEN}<marker id="k">{shapes}</marker><path marker-mid="url(#k)" d="M0 0{}"/></svg>"#,
            "c1.25 1.25 2.25 2.25 3.25 3.25".repeat(points)
        )
    };
    assert_eq!(check(&marker(9000)), Ok(false));
    assert_eq!(check(&marker(11_000)), Err(Error::TooManyNodes));
    let pattern = |units: &str| {
        format!(
            r#"{OPEN}<pattern id="p" {units} width="9" height="9">{shapes}</pattern>{}</svg>"#,
            r#"<rect width="5" height="5" fill="url(#p)"/>"#.repeat(11_000)
        )
    };
    assert_eq!(check(&pattern("")), Err(Error::TooManyNodes));
    assert_eq!(
        check(&pattern(r#"patternUnits="userSpaceOnUse""#)),
        Ok(false)
    );
}

#[test]
fn svg_text_is_counted_once_where_few_elements_have_a_resource() {
    let path = r#"<path d="M0 0h9v9z"/>"#;
    let (many, few) = (path.repeat(3000), path.repeat(400));
    let ours = r#"<g><path class="k j" id="k" data-k="1" fill="red" d="M0 0h9v9z"/></g>"#;
    let mut documents = Vec::new();
    for selector in [
        ".k",
        "path.k",
        "g > .k, rect",
        "#k",
        "[data-k]",
        "path[fill='red']",
        ".k:lang(en)",
        "ellipse",
    ] {
        for (kind, property) in [
            ("mask", "mask"),
            ("clipPath", "clip-path"),
            ("pattern", "fill"),
            ("marker", "marker"),
        ] {
            documents.push(format!(
                r#"<style>{} {{{property}:url(#m)}}</style><{kind} id="m">{many}</{kind}>{few}{ours}"#,
                selector.replace('>', "&gt;")
            ));
        }
    }
    let mask = format!(r#"<style>.k{{mask:url(#m)}}</style><mask id="m">{many}</mask>"#);
    documents.extend([
        // One mask for a group, whatever is in it.
        format!(r#"{mask}<g class="k">{few}</g>"#),
        // A copy of the element, and copies of others.
        format!(
            r##"{mask}{few}<symbol id="u">{path}{path}{ours}</symbol><use href="#u"/><g id="v">{path}{path}</g><use href="#v"/>"##
        ),
        // A rule for what is in the mask that adds little.
        format!(
            r#"<style>.k{{mask:url(#m)}}.c{{clip-path:url(#c)}}</style><clipPath id="c">{path}</clipPath><mask id="m"><g class="c">{many}</g></mask>{few}{ours}"#
        ),
        // usvg caches these, however many name them.
        format!(
            r#"<clipPath id="m">{many}</clipPath>{}"#,
            r#"<path clip-path="url(#m)" d="M0 0h9v9z"/>"#.repeat(400)
        ),
        format!(
            r#"<style>path{{clip-path:url(#m)}}</style><clipPath id="m">{}</clipPath>{few}"#,
            many.replace("path", "line")
        ),
        format!(
            r#"<pattern id="m" patternUnits="userSpaceOnUse">{many}</pattern>{}"#,
            r#"<path fill="url(#m)" d="M0 0h9v9z"/>"#.repeat(400)
        ),
    ]);
    for body in documents {
        let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
        let runs = exact::RUNS.get();
        let start = &body[..body.len().min(90)];
        assert_eq!(
            check_text(&xml(&text).unwrap(), None, false),
            Ok(false),
            "{start}"
        );
        assert_eq!(exact::RUNS.get(), runs, "{start}");
    }
    // Each of these has the mask, which is too much.
    for body in [
        format!("{mask}{}", ours.repeat(400)),
        format!(
            r##"{mask}<g id="u">{ours}</g>{}"##,
            r##"<use href="#u"/>"##.repeat(400)
        ),
        format!("{}{few}", mask.replace(".k", "path")),
        format!("{}{few}", mask.replace(".k", "[d]")),
        // What inherits is not told by the rule that names the resource.
        format!(
            r#"<style>.z{{clip-path:inherit}}rect{{marker:url(#m)}}</style><marker id="m">{many}</marker>{}"#,
            few.replace("path", "rect")
        ),
    ] {
        let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
        let result = check_text(&xml(&text).unwrap(), None, false);
        assert_eq!(result, Err(Error::TooManyNodes), "{}", &body[..90]);
    }
}

#[test]
fn svg_text_of_nested_resources_by_class_is_counted_once() {
    let path = r#"<path d="M0 0h9v9z"/>"#;
    let many = path.repeat(1500);
    let sheet = "<style>.k{mask:url(#m)}.c{clip-path:url(#c)}</style>";
    let nested = |around: &str| {
        format!(
            r#"{sheet}<clipPath id="c">{many}</clipPath><mask id="m"><g class="c">{many}</g></mask>{}{around}"#,
            path.repeat(400)
        )
    };
    let count = |body: String| {
        let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
        let runs = exact::RUNS.get();
        let result = check_text(&xml(&text).unwrap(), None, false);
        (result, exact::RUNS.get() - runs)
    };
    let one = r#"<path class="k" d="M0 0h9v9z"/>"#;
    assert_eq!(count(nested(one)), (Ok(false), 0));
    // With a copy, an element is drawn more often than it is written.
    let copied = format!(r##"<g id="u">{one}</g><use href="#u"/>"##);
    assert_eq!(count(nested(&copied)), (Ok(false), 0));
    // The text in the resource inside is laid out for each element that has it.
    let text = format!(r#"<text class="c">{}</text>"#, "a".repeat(40));
    let clip =
        r#"<clipPath id="c" clipPathUnits="objectBoundingBox"><text>aaaaaaaaaa</text></clipPath>"#;
    let body = |texts: usize| {
        format!(
            r#"{sheet}{clip}<mask id="m">{}</mask>{}"#,
            text.repeat(texts),
            one.repeat(2)
        )
    };
    assert_eq!(count(body(100)).0, Ok(true));
    assert!(count(body(1000)).0.is_err());
}

#[test]
fn svg_rules_for_what_a_pattern_draws_are_not_counted_for_all() {
    let path = |class: &str| format!(r#"<path class="{class}" d="M0 0h9"/>"#);
    let marker = |id: &str, body: String| format!(r#"<marker id="{id}">{body}</marker>"#);
    let sheet = "<style>.l{marker-end:url(#m)}.h{marker-end:url(#n)}</style>";
    let count = |head: String, hatch: String, lines: String| {
        let head = marker("m", head);
        let text = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg">{sheet}{head}{}<pattern id="p">{hatch}</pattern>{lines}<rect width="9" height="9" fill="url(#p)"/></svg>"##,
            marker("n", r#"<path d="M0 0h1"/>"#.repeat(300)),
        );
        let runs = exact::RUNS.get();
        let result = check_text(&xml(&text).unwrap(), None, false);
        (result, exact::RUNS.get() - runs)
    };
    let head = || r#"<path d="M0 0h1"/>"#.to_string();
    let lines = || path("l").repeat(4000);
    let hatch = || path("h").repeat(200);
    assert_eq!(count(head(), hatch(), lines()), (Ok(false), 0));
    // Each line has an arrow head then, and that has the other marker.
    assert!(count(path("h"), hatch(), lines()).0.is_err());
    let around = format!(r#"<g class="h">{}</g>"#, head());
    assert!(count(around, hatch(), lines()).0.is_err());
    // So has each line here.
    assert!(count(head(), hatch(), path("h").repeat(4000)).0.is_err());
    // Also if only one selector of the rule is for what a resource draws.
    for selectors in [".g .h,.k", ".g&gt;.h,.k", ".k,.g .h"] {
        let sheet =
            format!("<style>{selectors}{{marker-end:url(#n)}}.l{{marker-end:url(#m)}}</style>");
        let text = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg">{sheet}{}{}{}<g class="g">{}</g></svg>"#,
            marker("m", path("k")),
            marker("n", r#"<path d="M0 0h1"/>"#.repeat(300)),
            path("l"),
            path("h").repeat(4000),
        );
        let result = check_text(&xml(&text).unwrap(), None, false);
        assert!(result.is_err(), "{selectors}");
    }
    // What is around the markers is inherited by the arrow heads.
    let wrapped = format!(r#"<g class="h">{}</g>"#, marker("m", head()));
    let text = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg">{sheet}{wrapped}{}{}</svg>"##,
        marker("n", r#"<path d="M0 0h1"/>"#.repeat(300)),
        lines()
    );
    assert!(check_text(&xml(&text).unwrap(), None, false).is_err());
}

#[test]
fn svg_safety_text_that_paints_a_long_text_is_counted() {
    // The text that is measured by its lines still has what its patterns lay out.
    let spans = |count: usize| "<tspan>ww</tspan>".repeat(count);
    let pattern = |id: usize| {
        format!(
            r#"<pattern id="p{id}" width="9" height="9"><text>{}</text></pattern>"#,
            spans(1300)
        )
    };
    let painted = |id: usize| format!(r#"<text><tspan x="1" fill="url(#p{id})">a</tspan></text>"#);
    let one = format!("{OPEN}{}{}</svg>", pattern(0), painted(0));
    assert_eq!(check(&one), Ok(true));
    let two = format!(
        "{OPEN}{}{}{}{}</svg>",
        pattern(0),
        pattern(1),
        painted(0),
        painted(1)
    );
    assert_eq!(check(&two), Err(Error::TooMuchText));
}

/// The bound of what rules add takes as many levels as they name resources, which only
/// holds as long as usvg does this.
#[test]
fn svg_usvg_draws_no_resource_in_itself() {
    fn shapes(group: &usvg::Group) -> usize {
        let of = |node: &usvg::Node| {
            let mut all = usize::from(matches!(node, usvg::Node::Path(_)));
            node.subroots(|root| all += shapes(root));
            if let usvg::Node::Group(group) = node {
                all += shapes(group);
            }
            all
        };
        group.children().iter().map(of).sum()
    }
    let count = |body: String| {
        let text = format!("{OPEN}{body}</svg>");
        let options = usvg::Options::default();
        let resolvers = usvg::Resolvers::default();
        shapes(
            usvg::Tree::from_str(&text, &options, &resolvers)
                .unwrap()
                .root(),
        )
    };
    let path = r#"<path stroke="red" d="M1 1h9v9z"/>"#;
    for (rule, kind, units) in [
        ("mask", "mask", ""),
        ("clip-path", "clipPath", ""),
        // Else usvg adds the shape that clips it.
        ("marker-start", "marker", r#"overflow="visible""#),
        ("fill", "pattern", r#"width="9" height="9""#),
    ] {
        let resource =
            |id: &str, inside: &str| format!(r#"<{kind} id="{id}" {units}>{inside}</{kind}>"#);
        let inside = path.repeat(3);
        let (first, second) = (resource("m", &inside), resource("n", &inside));
        let all = format!("<style>path{{{rule}:url(#m)}}</style>{first}");
        assert_eq!(count(format!("{all}{path}")), 1 + 3, "{kind}");
        // A copy in it is no other resource.
        let uses = r##"<use href="#p"/>"##.repeat(3);
        let all = format!(
            "<style>path{{{rule}:url(#m)}}</style>{}",
            resource("m", &uses)
        );
        let one = path.replace("<path", r#"<path id="p""#);
        assert_eq!(count(format!("{all}{one}")), 1 + 3, "{kind}");
        // Of two that lead to each other, one is in the other.
        let inner = format!(r#"<g class="n">{path}</g>"#);
        let both = format!(
            r#"<style>.m path{{{rule}:url(#m)}}.n path{{{rule}:url(#n)}}</style>{}{}<g class="m">{path}</g>"#,
            first.replace(path, &inner),
            second.replace(path, &inner.replace(r#""n""#, r#""m""#))
        );
        assert!(count(both) <= 1 + 3 + 3 * 3, "{kind}");
    }
    // The path in the image has no filter then, here and where it is written.
    let image = r##"<style>path{filter:url(#m)}</style><filter id="m"><feImage href="#p"/></filter><path id="p" d="M1 1h9v9z"/>"##;
    assert_eq!(count(format!("{image}{path}")), 2 + 1);
}

#[test]
fn svg_rules_for_what_resources_draw_are_counted_by_resource() {
    let count = |body: String| {
        let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
        let runs = exact::RUNS.get();
        let result = check_text(&xml(&text).unwrap(), None, false);
        (result, exact::RUNS.get() - runs)
    };
    let marker = |id: &str, body: &str| format!(r#"<marker id="{id}">{body}</marker>"#);
    let path = r#"<path d="M0 0h1"/>"#;
    let heads = marker("m", path) + &marker("n", &path.repeat(50));
    let pattern = |class: &str| {
        let hatch = format!(r#"<path class="{class}" d="M0 0h9"/>"#).repeat(200);
        format!(r#"<g class="o"><pattern id="p" class="g">{hatch}</pattern></g>"#)
    };
    let hatched = r##"<rect width="9" height="9" fill="url(#p)"/>"##;
    let lines = |count: usize| r#"<path class="l" d="M0 0h9"/>"#.repeat(count);
    let all = |sheet: &str, more: &str, count: usize| {
        let sheet = format!("<style>.l{{marker-end:url(#m)}}{sheet}</style>");
        let pattern = pattern("h");
        format!("{sheet}{heads}{pattern}{more}{}{hatched}", lines(count))
    };
    // What the lines have draws none of what the second rule is for.
    for selector in [
        "pattern path",
        "#p path",
        ".g path",
        ".o .h",
        ".g&gt;.h",
        ".h",
    ] {
        let sheet = format!("{selector}{{marker-end:url(#n)}}");
        for lines in [40, 4000, 12_000] {
            let body = all(&sheet, "", lines);
            assert_eq!(count(body), (Ok(false), 0), "{selector} {lines}");
        }
        // Too many lines have that here.
        let sheet = format!("{selector},.l{{marker-end:url(#n)}}");
        assert!(count(all(&sheet, "", 24_000)).0.is_err(), "{selector}");
    }
    let sheet = ".h{marker-end:url(#n)}";
    let copied = r##"<path id="u" d="M0 0h1"/><use href="#u"/>"##;
    assert_eq!(count(all(sheet, copied, 12_000)), (Ok(false), 0));
    // Each arrow head has the other marker, and that a pattern by class.
    let heads = |inside: &str| {
        let head = r#"<path class="h" d="M0 0h1"/>"#;
        marker("m", head) + &marker("n", &inside.repeat(50))
    };
    let sheet = "<style>.l{marker-end:url(#m)}.h{marker-end:url(#n)}.k{fill:url(#q)}</style>";
    // One that is not made for each shape.
    let units = r#"patternUnits="userSpaceOnUse""#;
    let small = format!(r#"<pattern id="q" {units}>{}</pattern>"#, path.repeat(9));
    let body = |inside: &str, count: usize| {
        let (heads, pattern) = (heads(inside), pattern("h"));
        format!("{sheet}{heads}{small}{pattern}{}{hatched}", lines(count))
    };
    let filled = r#"<path class="k" d="M0 0h1"/>"#;
    assert_eq!(count(body(path, 12_000)), (Ok(false), 0));
    assert_eq!(count(body(filled, 4000)), (Ok(false), 0));
    assert!(count(body(path, 24_000)).0.is_err());
}

#[test]
fn svg_safety_chains_of_resources_are_counted() {
    let path = r#"<path d="M0 0h1"/>"#;
    let many =
        |id: &str, count: usize| format!(r#"<marker id="{id}">{}</marker>"#, path.repeat(count));
    let inside = r#"<path class="h" d="M0 0h1"/>"#.repeat(200);
    // usvg converts such a clip path for each element.
    let clip = format!(r#"<clipPath id="c" clipPathUnits="objectBoundingBox">{inside}</clipPath>"#);
    let clipped = |count: usize| r##"<path clip-path="url(#c)" d="M0 0h1"/>"##.repeat(count);
    let mask = format!(r#"<mask id="c">{inside}</mask>"#);
    let masked = |count: usize| clipped(count).replace("clip-path", "mask");
    // An element names the resource itself, and the rule is for what is in that.
    for (selectors, body) in [
        (".h", mask.clone() + &masked(500)),
        ("mask path", mask.clone() + &masked(500)),
        // Around it, or the resource itself: what it draws inherits the marker.
        ("#c", mask.clone() + &masked(500)),
        (".o", format!(r#"<g class="o">{mask}</g>{}"#, masked(500))),
        (
            ".o .h",
            format!(r#"<g class="o">{mask}</g>{}"#, masked(500)),
        ),
    ] {
        let of = |heads: usize| {
            let sheet = format!("<style>{selectors}{{marker-end:url(#m)}}</style>");
            format!("{OPEN}{sheet}{}{body}</svg>", many("m", heads))
        };
        assert_eq!(check(&of(5)), Ok(false), "{selectors}");
        assert_eq!(check(&of(20)), Err(Error::TooManyNodes), "{selectors}");
    }
    let of = |heads: usize| {
        let sheet = "<style>.h{clip-path:url(#d)}</style>";
        let inner = format!(
            r#"<clipPath id="d" clipPathUnits="objectBoundingBox">{}</clipPath>"#,
            path.repeat(heads)
        );
        format!("{OPEN}{sheet}{inner}{clip}{}</svg>", clipped(500))
    };
    assert_eq!(check(&of(5)), Ok(false));
    assert_eq!(check(&of(20)), Err(Error::TooManyNodes));
    // A shape has one at each end that rules name.
    let lines = r#"<path class="l" d="M0 0h9"/>"#.repeat(6000);
    let of = |sheet: &str| {
        let heads = many("m", 100) + &many("n", 100);
        check(&format!("{OPEN}<style>{sheet}</style>{heads}{lines}</svg>"))
    };
    let (start, end) = ("marker-start:url(#m)", "marker-end:url(#n)");
    assert_eq!(of(&format!(".l{{{start}}}")), Ok(false));
    assert_eq!(of(&format!(".l{{{end}}}")), Ok(false));
    for both in [
        format!(".l{{{start};{end}}}"),
        format!(".l{{{start}}}path{{{end}}}"),
        ".l{marker:url(#m)}".to_string(),
        ".l{marker-start:url('#m');marker-end:url(#m)}".to_string(),
    ] {
        assert_eq!(of(&both), Err(Error::TooManyNodes), "{both}");
    }
}

#[test]
fn svg_rules_that_lead_into_their_own_resource_are_counted_once() {
    let path = r#"<path d="M0 0h9v9z"/>"#;
    let count = |sheet: &str, inside: &str, body: &str| {
        let text = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><style>{sheet}</style>{inside}{body}</svg>"#
        );
        let runs = exact::RUNS.get();
        let result = check_text(&xml(&text).unwrap(), None, false);
        (result, exact::RUNS.get() - runs)
    };
    let uses = r##"<use href="#t"/>"##.repeat(12);
    let clip = format!(r#"<clipPath id="m">{uses}</clipPath>"#);
    let group = |shapes: usize| {
        let paths = path.repeat(shapes);
        let ours = path.replace("<path", r#"<path class="k""#);
        format!(r#"<g id="t">{paths}{ours}</g>"#)
    };
    let sheet = "path{clip-path:url(#m)}";
    assert_eq!(count(sheet, &clip, &group(200)), (Ok(false), 0));
    // One element has it, whatever else is in the copies.
    let sheet = ".k{clip-path:url(#m)}";
    assert_eq!(count(sheet, &clip, &group(2000)), (Ok(false), 0));
    // The arrow is a shape that has one for each vertex too.
    let arrow = r#"<marker id="m"><path d="M0 0L4 2L0 4z"/></marker>"#;
    let sheet = "path{marker-mid:url(#m)}";
    assert_eq!(count(sheet, arrow, &path.repeat(8000)), (Ok(false), 0));
}

#[test]
fn svg_safety_rules_for_what_the_walk_skips_are_counted() {
    let text = |count: usize| format!(r#"<text y="9">{}</text>"#, "a".repeat(count));
    let paths = r#"<path d="M0 0h1" stroke="red"/>"#.repeat(1000);
    let marker = format!(r#"<marker id="m">{}</marker>"#, text(1000));
    for sheet in [".d{marker-end:url(#m)}", ".d path{marker-end:url(#m)}"] {
        // A `<defs>` between two resources is not drawn, but what is in it inherits.
        let doc = format!(
            r#"{OPEN}<style>{sheet}</style>{marker}<mask id="a"><defs class="d"><mask id="b">{paths}</mask></defs><rect width="9" height="9" mask="url(#b)"/></mask><rect width="9" height="9" mask="url(#a)"/></svg>"#
        );
        assert_eq!(check(&doc), Err(Error::TooMuchText), "{sheet}");
    }
    // The first copy counts the clip path that all of them share.
    let rects = r#"<rect width="9" height="9"/>"#.repeat(10);
    let doc = format!(
        r##"{OPEN}<style>.x{{mask:url(#m)}}</style><mask id="m">{}</mask><clipPath id="c">{rects}</clipPath><use href="#t"/><g id="t" class="x" clip-path="url(#c)"><rect width="9" height="9"/></g></svg>"##,
        text(40_000)
    );
    assert_eq!(check(&doc), Err(Error::TooMuchText));
    // Comments are no elements, however many there are.
    let doc = format!("{OPEN}{}{}</svg>", text(1), "<!---->".repeat(1_000_001));
    assert_eq!(check(&doc), Ok(true));
}

/// The text of what [`is_tiny`] tells to have few references is not walked
/// through, which would find nothing.
#[test]
fn svg_text_of_tiny_documents_is_not_walked() {
    let mut seen = [0; 2];
    for (deep, inner, wide) in [
        (1, 1, 1),
        (4, 4, 0),
        (20, 20, 9),
        (100, 1, 0),
        (170, 170, 0),
        (174, 174, 0),
        (340, 1, 0),
        (400, 1, 0),
    ] {
        for refers in [false, true] {
            let url = if refers {
                " mask='url(#m)' fill='url(#m)'"
            } else {
                ""
            };
            let text = format!(
                "<svg xmlns='{SVG_NS}'><mask id='m' fill='url(#m)'>{}{}</mask>{}{}{}</svg>",
                "<g>".repeat(inner),
                "</g>".repeat(inner),
                format!("<g{url}>").repeat(deep),
                "<path mask='url(#m)'/>".repeat(wide),
                "</g>".repeat(deep),
            );
            let doc = xml_checked(&text).unwrap();
            let mut sheets = matching::Sheets::default();
            let references = References::of(&doc, &mut sheets, None);
            assert_eq!(references.plain_resource(), Some(true));
            let tiny = is_tiny(&doc);
            seen[usize::from(tiny)] += 1;
            if tiny {
                let walked = walk_text(&doc, &sheets, references, false);
                assert!(matches!(walked, Ok(false)), "{deep} {inner} {wide}");
            }
        }
    }
    assert!(seen.iter().all(|seen| *seen > 2), "{seen:?}");
}

/// Text is told from other bytes wherever the first one is that is not ASCII.
#[test]
fn svg_utf8_is_told_wherever_it_is() {
    for before in (0..20).chain(240..270).chain(500..520) {
        for middle in [
            &b""[..],
            "\u{e9}".as_bytes(),
            "\u{1f600}".as_bytes(),
            b"\xff",
            b"\xc3",
            b"\x80",
        ] {
            for after in [0, 1, 255, 256, 300] {
                let bytes = [&vec![b' '; before][..], middle, &vec![b'a'; after]].concat();
                let expected = std::str::from_utf8(&bytes).is_ok();
                assert_eq!(is_utf8(&bytes), expected, "{before} {middle:?} {after}");
            }
        }
    }
}

/// A document for [`svg_safety_copies_of_a_context_paint_are_counted`]: `{m}` is a marker
/// of `n` paths and a line with it at `n` vertices, `{g}` `n` copies of a group of `n` paths.
fn context_paints(n: usize, server: &str, body: &str) -> String {
    let paths = "<path d='M0 0h9v9z'/>".repeat(n);
    let server = match server {
        "pattern" => format!(
            "<pattern id='p' width='9' height='9' patternUnits='userSpaceOnUse' fill='#fff'>{paths}</pattern>"
        ),
        tag => {
            let stop = |at: usize| format!("<stop offset='{}'/>", at as f32 / n as f32);
            let stops: String = (0..n).map(stop).collect();
            format!("<{tag} id='p'>{stops}</{tag}>")
        }
    };
    let line = format!("M1 1{}", "h1v1".repeat(n.div_ceil(2)));
    let uses = |paint: &str| format!("<use href='#g' {paint}/>").repeat(n);
    let body = body
        .replace("{paths}", &paths)
        .replace("{line}", &line)
        .replace("{uses}", &uses(""))
        .replace("{painted}", &uses("fill='url(#p)'"))
        .replace("{passed}", &uses("fill='context-fill'"))
        .replace("<marker ", "<marker markerWidth='9' markerHeight='9' ");
    format!(r#"<svg xmlns="{SVG_NS}" width="32" height="32">{server}{body}</svg>"#)
}

/// usvg makes a copy of a pattern or a gradient for each element that has it as the
/// `context-fill` or `context-stroke` of what is around. They count before it does.
#[test]
fn svg_safety_copies_of_a_context_paint_are_counted() {
    let counted = |doc: &str| {
        guarded(doc.as_bytes(), |checked, _| {
            check_text(&checked.doc, checked.css.as_ref(), checked.nesting.context)
        })
    };
    for body in [
        // At each vertex, on the elements or inherited.
        "<marker id='m'><g fill='context-fill'>{paths}</g></marker><path d='{line}' fill='url(#p)' marker-mid='url(#m)'/>",
        "<marker id='m' stroke='context-stroke' fill='none'>{paths}</marker><path d='{line}' stroke='url(#p)' marker-mid='url(#m)'/>",
        "<marker id='m'><g style='fill:none; stroke: context-fill '>{paths}</g></marker><g fill='url(#p)' marker-mid='url(#m)'><path d='{line}'/></g>",
        // From a stylesheet, by class or for what a resource draws.
        "<style>.a{fill:context-fill}.b{fill:url(#p);marker-mid:url(#m)}</style><marker id='m'><g class='a'>{paths}</g></marker><path d='{line}' class='b'/>",
        "<style>marker path{fill:context-fill}</style><marker id='m'>{paths}</marker><path d='{line}' fill='url(#p)' marker-mid='url(#m)'/>",
        // For each copy.
        "<defs><g id='g' fill='context-fill'>{paths}</g></defs>{painted}",
        "<defs><g id='g' fill='context-fill'>{paths}</g></defs><g fill='url(#p)'>{uses}</g>",
        "<symbol id='g' fill='none' stroke='context-fill'>{paths}</symbol>{painted}",
        // In each other.
        "<defs><g id='g' fill='context-fill'>{paths}</g><g id='h'>{passed}</g></defs><use href='#h' fill='url(#p)'/>",
        "<defs><g id='g' fill='context-fill'>{paths}</g></defs><marker id='m'><use href='#g' fill='context-fill'/></marker><path d='{line}' fill='url(#p)' marker-mid='url(#m)'/>",
        "<defs><g id='g'><path d='{line}' fill='context-fill' marker-mid='url(#m)'/></g></defs><marker id='m' fill='context-fill'>{paths}</marker><use href='#g' fill='url(#p)'/>",
        "<marker id='n' fill='context-fill'>{paths}</marker><marker id='m'><path d='{line}' fill='context-fill' marker-mid='url(#n)'/></marker><path d='M1 1h9' fill='url(#p)' marker-end='url(#m)'/>",
        "<mask id='k' fill='context-fill'>{paths}</mask><defs><g id='g'><path d='M0 0h9v9z' mask='url(#k)'/></g></defs>{painted}",
    ] {
        for (server, few, many) in [("pattern", 40, 110), ("linearGradient", 110, 300)] {
            let paints = |n| counted(&context_paints(n, server, body));
            assert_eq!(paints(few), Ok(false), "{server} {body}");
            assert_eq!(paints(many), Err(Error::TooManyNodes), "{server} {body}");
            // It is the copies that count.
            let colors = body.replace("context-fill", "red");
            let colors = context_paints(many, server, &colors.replace("context-stroke", "red"));
            assert_eq!(counted(&colors), Ok(false), "{server} {body}");
        }
        let doc = context_paints(110, "pattern", body);
        assert_eq!(size(doc.as_bytes()), Err(Error::TooManyNodes), "{body}");
        assert_eq!(rasterize(doc.as_bytes(), 32), Err(Error::TooManyNodes));
        assert_eq!(super::drawing(&doc).err(), Some(Error::TooManyNodes));
        let doc = context_paints(4, "pattern", body);
        let drawn = rasterize(doc.as_bytes(), 32).unwrap();
        assert!(drawn.pixels.iter().any(|&byte| byte != 0), "{body}");
    }
}

/// A fill and a stroke are a copy each.
#[test]
fn svg_safety_both_context_paints_of_an_element_are_counted() {
    for (paints, n, expected) in [
        ("fill='context-fill'", 90, Ok(false)),
        (
            "fill='context-fill' stroke='context-fill'",
            90,
            Err(Error::TooManyNodes),
        ),
        ("fill='context-fill' stroke='context-stroke'", 90, Ok(false)),
    ] {
        let body = format!("<defs><g id='g' {paints}>{{paths}}</g></defs>{{painted}}");
        let doc = context_paints(n, "pattern", &body);
        assert_eq!(size(doc.as_bytes()).map(|_| false), expected, "{paints}");
    }
}

/// The spans of a text have a copy each, and its decorations.
#[test]
fn svg_safety_context_paints_of_text_are_counted() {
    let doc = |n: usize, paint: &str| {
        let texts = format!("<text fill='{paint}'>ab</text>").repeat(n);
        context_paints(
            n,
            "pattern",
            &format!("<defs><g id='g'>{texts}</g></defs>{{painted}}"),
        )
    };
    let counted = |doc: &str| {
        guarded(doc.as_bytes(), |checked, _| {
            check_text(&checked.doc, checked.css.as_ref(), checked.nesting.context)
        })
    };
    assert_eq!(counted(&doc(20, "context-fill")), Ok(true));
    assert_eq!(counted(&doc(60, "context-fill")), Err(Error::TooManyNodes));
    assert_eq!(counted(&doc(60, "red")), Ok(true));
}

/// A character in a copied pattern may be a glyph and three lines.
#[test]
fn svg_safety_text_in_copies_of_a_context_paint_is_counted() {
    let doc = |n: usize| {
        let places: String = (0..100).map(|at| format!("{at} ")).collect();
        let text = format!(
            "<pattern id='t' width='9' height='9' patternUnits='userSpaceOnUse'><text x='{places}' text-decoration='underline overline line-through'>{}</text></pattern>",
            "a".repeat(100)
        );
        let body = "<defs><g id='g' fill='context-fill'>{paths}</g></defs>{painted}";
        context_paints(n, "pattern", &(text + body)).replace("fill='url(#p)'", "fill='url(#t)'")
    };
    assert!(size(doc(20).as_bytes()).is_ok());
    assert_eq!(size(doc(40).as_bytes()), Err(Error::TooManyNodes));
}

/// Nothing overflows where rules and vertices that are not known multiply.
#[test]
fn svg_context_paints_with_markers_from_rules_do_not_overflow() {
    let markers: String = (0..30)
        .map(|at| format!("<marker id='m{at}'><circle r='50%' fill='context-stroke'/></marker>"))
        .collect();
    let body = format!(
        "<style>.a{{marker-mid:url(#m0)}}</style>{markers}<path class='a' d='M1 1h9v9' stroke='red'/><path d='M1 1h9v9' stroke='red' marker-mid='url(#m1)'/>"
    );
    assert!(size(context_paints(3, "pattern", &body).as_bytes()).is_ok());
}

/// usvg draws more markers on a large arc than on a small one, each with its own copy.
#[test]
fn svg_context_paints_in_markers_on_large_arcs_are_bounded() {
    let taken = |radius: &str| {
        let marker = "<marker id='m'><path d='M0 0h1v1z' fill='context-fill'/></marker>";
        let path = arcs(radius, 150);
        let body = format!("{marker}{path} fill='url(#p)' marker-mid='url(#m)'/>");
        size(context_paints(30, "pattern", &body).as_bytes()).is_ok()
    };
    assert!(taken("100"));
    assert!(!taken("9e13"));
}

/// Few elements have few copies, whatever they are of: only many of them are counted
/// once more.
#[test]
fn svg_context_paints_are_only_counted_where_they_may_be_large() {
    let arrow = "<marker id='m'><path d='M0 0L4 2L0 4z' fill='context-stroke'/></marker><path d='M1 1h9' stroke='red' marker-end='url(#m)'/>";
    for (n, server, body, runs) in [
        (30, "pattern", arrow.to_owned(), 0),
        (30, "linearGradient", arrow.to_owned(), 0),
        (30, "pattern", arrow.repeat(400), 0),
        // What no `<use>` and no shape with a marker has is the paint around none.
        (
            300,
            "pattern",
            arrow.repeat(900) + "<path d='M0 0h9v9z' fill='url(#p)'/>",
            0,
        ),
        (
            300,
            "pattern",
            arrow.repeat(900) + "<path d='M1 1h9' stroke='url(#p)' marker-end='url(#m)'/>",
            1,
        ),
        (
            300,
            "pattern",
            arrow.repeat(900) + "<path d='M1 1h9' style='stroke:url(#p);marker:url(#m)'/>",
            1,
        ),
        (
            300,
            "pattern",
            arrow.repeat(900) + "<g stroke='url(#p)'><path d='M1 1h9' marker-end='url(#m)'/></g>",
            1,
        ),
        (
            300,
            "pattern",
            arrow.repeat(900) + "<g marker-end='url(#m)'><path d='M1 1h9' stroke='url(#p)'/></g>",
            1,
        ),
        (
            300,
            "pattern",
            arrow.repeat(900)
                + "<defs><path id='g' d='M1 1h9'/></defs><use href='#g' fill='url(#p)'/>",
            1,
        ),
        (300, "linearGradient", arrow.repeat(900), 0),
        (
            300,
            "pattern",
            arrow.repeat(900).replace("context-stroke", "red"),
            0,
        ),
    ] {
        let doc = context_paints(n, server, &body);
        // It may be on a thread of its own, which counts its own.
        let ran = guarded(doc.as_bytes(), |checked, _| {
            let before = exact::RUNS.get();
            check_text(&checked.doc, checked.css.as_ref(), checked.nesting.context)?;
            Ok(exact::RUNS.get() - before)
        });
        assert_eq!(ran, Ok(runs), "{n} {server} {}", &body[body.len() - 80..]);
    }
}

/// What rules add to a pattern that is copied counts for each copy.
#[test]
fn svg_safety_context_paints_count_what_rules_add() {
    let counted = |doc: &str| {
        guarded(doc.as_bytes(), |checked, _| {
            check_text(&checked.doc, checked.css.as_ref(), checked.nesting.context)
        })
    };
    let marker = |id: &str, body: &str| {
        format!("<marker id='{id}' markerWidth='9' markerHeight='9'>{body}</marker>")
    };
    let pattern = |body: &str| {
        format!(
            "<pattern id='p' width='9' height='9' patternUnits='userSpaceOnUse'>{body}</pattern>"
        )
    };
    let open = format!("<svg xmlns='{SVG_NS}' width='32' height='32'>");
    let in_pattern = |elements: usize, paint: &str| {
        let asks = format!("<path d='M0 0h1' fill='{paint}' stroke='{paint}'/>").repeat(elements);
        format!(
            "{open}<style>.a{{marker-start:url(#n)}}</style>{}{}{}<path d='M1 1{}' fill='url(#p)' stroke='url(#p)' marker-mid='url(#q)'/></svg>",
            pattern(&"<path class='a' d='M1 1h1'/>".repeat(6)),
            marker("n", &"<path d='M0 0h1'/>".repeat(20)),
            marker("q", &asks),
            "h1".repeat(109),
        )
    };
    // The first two bounds differ for some of these.
    for elements in 104..112 {
        let doc = in_pattern(elements, "context-fill");
        assert_eq!(counted(&doc), Err(Error::TooManyNodes), "{elements}");
        assert_eq!(counted(&in_pattern(elements, "red")), Ok(false));
    }
    assert_eq!(counted(&in_pattern(4, "context-fill")), Ok(false));
}

/// Many arrows with a class are not counted exactly, whatever in a head or in a hatch has
/// one too, but for a pattern that is around a context paint.
#[test]
fn svg_context_paints_by_rules_are_only_counted_where_they_may_be_large() {
    let ran = |rules: &str, hatch: &str, part: &str, more: &str, around: &str| {
        let hatch = format!("<path {hatch} d='M0 0h9'/>").repeat(5);
        let lines = format!("<path class='l' d='M1 1h9' {around}/>").repeat(4000);
        let doc = format!(
            "<svg xmlns='{SVG_NS}' width='32' height='32'><style>.l{{marker-end:url(#m)}}{rules}</style><pattern id='p' width='9' height='9' patternUnits='userSpaceOnUse'>{hatch}</pattern><marker id='m'><path d='M0 0L4 2L0 4z' fill='context-stroke'/>{part}</marker>{more}{lines}</svg>"
        );
        guarded(doc.as_bytes(), |checked, _| {
            let before = exact::RUNS.get();
            let result = check_text(&checked.doc, checked.css.as_ref(), checked.nesting.context);
            Ok((result.is_ok(), exact::RUNS.get() - before))
        })
        .unwrap()
    };
    let part = "<path class='h' d='M0 0h1v1z'/>";
    let dot = "<marker id='d'><path d='M0 0h1'/></marker>";
    let red = "stroke='red'";
    let cheap = (true, 0);
    assert_eq!(ran(".h{fill:url(#p)}", "", part, "", red), cheap);
    assert_eq!(ran(".h{marker-start:url(#d)}", "", part, dot, red), cheap);
    assert_eq!(
        ran(".h{marker-start:url(#d)}", "class='h'", "", dot, red),
        cheap
    );
    assert_eq!(ran(".k{stroke:gray}", "class='k'", "", "", red), cheap);
    assert_eq!(
        ran(".h{fill:url(#p)}.k{fill:inherit}", "", part, "", red),
        cheap
    );
    // Each line has a copy of the hatch, which a class makes larger.
    let painted = "stroke='url(#p)'";
    assert_eq!(ran("", "", "", "", painted), cheap);
    let many = format!(
        "<marker id='d'>{}</marker>",
        "<path d='M0 0h1'/>".repeat(200)
    );
    let (is_taken, runs) = ran(".h{marker-start:url(#d)}", "class='h'", "", &many, painted);
    assert_eq!((is_taken, runs), (false, 1));
}

/// Shapes with a pattern may be many beside many arrows. Only where a shape may have both
/// is the document counted exactly.
#[test]
fn svg_context_paints_beside_many_patterns_are_not_counted_exactly() {
    let ran_with = |hatch: usize, rules: &str, body: &str| {
        let hatch = "<path d='M0 0h9'/>".repeat(hatch);
        let doc = format!(
            "<svg xmlns='{SVG_NS}' width='32' height='32'><style>.l{{marker-end:url(#m)}}.h{{fill:url(#p)}}{rules}</style><pattern id='p' width='9' height='9' patternUnits='userSpaceOnUse'>{hatch}</pattern><marker id='d'><path d='M0 0h1' fill='context-fill'/></marker>{body}</svg>"
        );
        guarded(doc.as_bytes(), |checked, _| {
            let before = exact::RUNS.get();
            check_text(&checked.doc, checked.css.as_ref(), checked.nesting.context)?;
            Ok(exact::RUNS.get() - before)
        })
    };
    // With fewer shapes in the hatch, each line may have a copy.
    let ran = |rules: &str, body: &str| ran_with(300, rules, body);
    let marker = |part: &str| {
        format!("<marker id='m'><path d='M0 0L4 2L0 4z' fill='context-stroke'/>{part}</marker>")
    };
    let many = |attributes: &str| format!("<path {attributes} d='M1 1h9'/>").repeat(4000);
    let head = marker("");
    let (line, arrow) = (many("class='l'"), many("marker-end='url(#m)'"));
    let (hatch, filled) = (many("class='h'"), many("fill='url(#p)'"));
    let group = |attributes: &str, body: &str| format!("<g {attributes}>{body}</g>");
    let titled = |attributes: &str| {
        format!("<path {attributes} d='M1 1h9'><title>a</title></path>").repeat(4000)
    };
    for body in [
        format!("{line}{hatch}"),
        format!("{line}{filled}"),
        format!("{arrow}{hatch}"),
        format!("{arrow}{filled}"),
        format!("{line}{}", many("style='fill:url(#p)'")),
        format!("{arrow}{}", group("class='h'", &many(""))),
        format!("{}{filled}", group("class='l'", &many(""))),
        format!("{}{hatch}", group("marker-end='url(#m)'", &many(""))),
        // The paint is not around what is copied.
        format!(
            "{line}{hatch}<defs class='h'><path id='g' class='l' d='M1 1h9'/></defs><use href='#g'/>"
        ),
        // These name no pattern.
        format!("{line}{}", many("class='l' fill='url(#none)'")),
        // What is in these does not have the other.
        format!("{line}{}", titled("class='h'")),
        format!("{line}{}", titled("fill='url(#p)'")),
        format!("{arrow}{}", titled("style='fill:url(#p)'")),
        format!("{}{hatch}", titled("class='l'")),
        format!("{line}{}", group("class='h'", &many("class='c'"))),
        format!("{hatch}{}", group("class='l'", &many("class='c'"))),
        format!("{line}{}", group("class='c h'", &titled("class='h'"))),
        format!("{line}{}", group("class='h'", &group("class='c'", &filled))),
        format!(
            "{}{}",
            group("marker-end='url(#m)'", &many("class='c'")),
            group("class='c'", &hatch)
        ),
        format!("{line}{hatch}<text class='h' y='9'>a</text>"),
        format!("{line}{hatch}<defs><path id='g' class='l' d='M1 1h9'/></defs><use href='#g'/>"),
    ] {
        let doc = format!("{head}{body}");
        assert_eq!(ran("", &doc), Ok(0), "{}", &body[..60]);
    }
    // A rule looks at what is around an element, but none of these is in one of them.
    let doc = format!(
        "{head}{}{line}<defs class='c'><path id='g' d='M1 1h9'/></defs><use href='#g'/>",
        group("class='k'", &many(""))
    );
    assert_eq!(ran(".k path{fill:url(#p)}", &doc), Ok(0));
    let all = format!("{line}{hatch}");
    for (rules, more) in [
        ("", "<path class='l h' d='M1 1h9'/>".to_owned()),
        ("", "<path class='l' fill='url(#p)' d='M1 1h9'/>".to_owned()),
        (
            "",
            "<path class='h' marker-mid='url(#d)' d='M1 1h9'/>".to_owned(),
        ),
        (
            "",
            "<path fill='url(#p)' marker-end='url(#m)' d='M1 1h9'/>".to_owned(),
        ),
        (
            "",
            "<path style='marker:url(#m);fill:url(#p)' d='M1 1h9'/>".to_owned(),
        ),
        ("", group("class='h'", "<path class='l' d='M1 1h9'/>")),
        (
            "",
            group("class='h'", &group("class='c'", "<path class='l' d='M1 1h9'/>")),
        ),
        // Of the same class as the element before it.
        (
            "",
            format!(
                "<path class='l' d='M1 1h9'/>{}",
                group("fill='url(#p)'", "<path class='l' d='M1 1h9'/>")
            ),
        ),
        (
            "",
            "<g class='c' x:class='h' xmlns:x='x'><path class='l' d='M1 1h9'/></g>".to_owned(),
        ),
        (
            "",
            "<use class='h' x:class='c' href='#g' xmlns:x='x'/><defs><path id='g' class='l' d='M1 1h9'/></defs>"
                .to_owned(),
        ),
        (
            "",
            group(
                "class='h'",
                "<path d='M1 1h9'><title>a</title></path><use href='#d'/>",
            ),
        ),
        // What is in it may have been read before it.
        (
            "",
            "<defs><g id='g' class='h'><path id='i' class='l' d='M1 1h9'/></g></defs><use href='#i'/><use href='#i'/><use href='#g'/>"
                .to_owned(),
        ),
        (
            "",
            "<defs><g id='g' fill='url(#p)'><path id='i' class='l' d='M1 1h9'/></g></defs><use href='#i'/><use href='#i'/><use href='#g'/>"
                .to_owned(),
        ),
        // Which of them is the class is not looked at.
        (
            "",
            "<path class='h' x:class='y' marker-end='url(#m)' d='M1 1h9' xmlns:x='x'/>".to_owned(),
        ),
        // A rule looks at what is around an element where it is written.
        (
            ".k path{marker-end:url(#m)}",
            "<defs class='k'><g id='g'><path fill='url(#p)' d='M1 1h9'/></g></defs><use href='#g'/>"
                .to_owned(),
        ),
        ("", group("class='l'", "<path fill='url(#p)' d='M1 1h9'/>")),
        ("", group("fill='url(#p)'", "<path class='l' d='M1 1h9'/>")),
        (
            ".k path{fill:url(#p)}",
            group("class='k'", "<path class='l' d='M1 1h9'/>"),
        ),
        (
            "",
            group(
                "fill='url(#p)'",
                "<path fill='inherit' class='l' d='M1 1h9'/>",
            ),
        ),
        (
            "",
            "<defs><path id='g' d='M1 1h9'/></defs><use href='#g' class='h'/>".to_owned(),
        ),
        (
            "",
            "<defs><path id='g' class='l' d='M1 1h9'/></defs><use href='#g' fill='url(#p)'/>"
                .to_owned(),
        ),
    ] {
        let doc = format!("{head}{all}{more}");
        assert_eq!(ran(rules, &doc), Ok(1), "{rules} {more}");
    }
    // What is around a marker is not drawn, but the shapes in it inherit that.
    let part = marker("<path d='M0 0h1' marker-end='url(#d)'/>");
    for around in ["class='h'", "fill='url(#p)'", "style='fill:url(#p)'"] {
        let doc = format!("<defs {around}>{part}</defs>{all}");
        assert_eq!(ran_with(100, "", &doc), Ok(1), "{around}");
    }
}

/// Rules that are not for a class are compared with the elements that have a pattern or a
/// marker already, and with what is in each resource.
#[test]
fn svg_context_paints_by_rules_for_tags_are_only_counted_where_they_may_be_large() {
    const LINE: &str = "<path class='l' d='M1 1h9' stroke='red'/>";
    let ran = |rules: &str, lines: &str| {
        let shapes = |count: usize| "<path d='M0 0h9'/>".repeat(count);
        let (hatch, dots) = (shapes(200), shapes(50));
        let doc = format!(
            "<svg xmlns='{SVG_NS}' width='32' height='32'><style>.l{{marker-end:url(#m)}}{rules}</style><pattern id='p' width='9' height='9' patternUnits='userSpaceOnUse'>{hatch}</pattern><marker id='m'><path d='M0 0L4 2L0 4z' fill='context-stroke'/></marker><marker id='d'>{dots}</marker><rect width='9' height='9' fill='url(#p)'/>{lines}</svg>"
        );
        guarded(doc.as_bytes(), |checked, _| {
            let before = exact::RUNS.get();
            let result = check_text(&checked.doc, checked.css.as_ref(), checked.nesting.context);
            Ok((result, exact::RUNS.get() - before))
        })
        .unwrap()
    };
    let lines = LINE.repeat(1000);
    for (selector, exact) in [
        ("pattern path", 0),
        ("pattern>path", 0),
        ("#p path", 0),
        ("#p > *", 0),
        ("pattern path, #none", 0),
        ("[id=\"p\"] path", 0),
        // The shape that has the hatch gets a marker by this one.
        ("[width]", 1),
    ] {
        let rule = format!("{selector}{{marker-end:url(#d)}}");
        assert_eq!(ran(&rule, &lines), (Ok(false), exact), "{selector}");
    }
    // Each line has a copy of the hatch with its dots: few lines may.
    let tag = "pattern path{marker-end:url(#d)}";
    let painted = |count: usize| LINE.replace("red", "url(#p)").repeat(count);
    assert_eq!(ran(tag, &painted(40)), (Ok(false), 0));
    assert_eq!(ran(tag, &painted(400)), (Err(Error::TooManyNodes), 1));
    // All of these have a pattern by a rule, or from what is around them.
    let plain = LINE.replace("stroke='red'", "").repeat(400);
    for (rules, lines) in [
        ("path{stroke:url(#p)}", plain.clone()),
        ("svg>path{stroke:url(#p)}", plain.clone()),
        ("g{stroke:url(#p)}", format!("<g>{plain}</g>")),
        ("svg{fill:red}", format!("<g stroke='url(#p)'>{plain}</g>")),
        ("g g{stroke:url(#p)}", format!("<g><g>{plain}</g></g>")),
    ] {
        let rules = format!("{tag}{rules}");
        assert_eq!(
            ran(&rules, &lines),
            (Err(Error::TooManyNodes), 1),
            "{rules}"
        );
    }
    // Here none has one.
    for rules in ["g{stroke:url(#p)}", "rect{fill:url(#p)}"] {
        let rules = format!("{tag}{rules}");
        assert_eq!(ran(&rules, &lines), (Ok(false), 0), "{rules}");
    }
}

/// A paint that a rule makes a copy is not among those that the elements say.
#[test]
fn svg_safety_context_paints_by_rules_for_tags_are_counted() {
    let counted = |rule: &str, head: &str| {
        // The copies are more than is taken only if each line has both.
        let lines = "<path d='M1 1h9' stroke='url(#p)' marker-end='url(#m)'/>".repeat(60);
        let doc = format!(
            "<svg xmlns='{SVG_NS}' width='32' height='32'><style>pattern path{{marker-end:url(#d)}}{rule}</style><pattern id='p' width='9' height='9' patternUnits='userSpaceOnUse'>{}</pattern><marker id='m'><path d='M0 0h1' {head}/><path d='M0 0h1' {head}/></marker><marker id='d'>{}</marker>{lines}</svg>",
            "<path d='M0 0h9'/>".repeat(200),
            "<path d='M0 0h9'/>".repeat(50),
        );
        guarded(doc.as_bytes(), |checked, _| {
            check_text(&checked.doc, checked.css.as_ref(), checked.nesting.context)
        })
    };
    assert_eq!(counted("", ""), Ok(false));
    assert_eq!(
        counted("", "fill='context-stroke'"),
        Err(Error::TooManyNodes)
    );
    let rule = "marker path{fill:context-stroke}";
    assert_eq!(counted(rule, ""), Err(Error::TooManyNodes));
}

/// Each element that is compared with the rules goes through all names of these, of which one
/// value may have millions.
#[test]
fn svg_safety_context_paints_and_many_names_are_not_compared_for_each_element() {
    let ran = |names: usize| {
        let hatch = "<path d='M0 0h9'/>".repeat(500);
        let filters = "url(#f)".repeat(names);
        let others = "<path id='a'/><path id='b'/><path id='c'/>";
        let lines = "<path d='M1 1h9' stroke='red'/>".repeat(3000);
        let doc = format!(
            "<svg xmlns='{SVG_NS}' width='32' height='32'><style>b{{filter:{filters}}}a{{marker-end:url(#m);fill:url(#p)}}</style><pattern id='p' width='9' height='9' patternUnits='userSpaceOnUse'>{hatch}</pattern><filter id='f'><feFlood/></filter><marker id='m'><path d='M0 0h1' fill='context-fill'/></marker>{others}{lines}</svg>"
        );
        guarded(doc.as_bytes(), |checked, _| {
            let before = exact::RUNS.get();
            let result = check_text(&checked.doc, checked.css.as_ref(), checked.nesting.context);
            Ok((result, exact::RUNS.get() - before))
        })
        .unwrap()
    };
    assert_eq!(ran(1000), (Ok(false), 0));
    assert_eq!(ran(100_000), (Ok(false), 1));
}
