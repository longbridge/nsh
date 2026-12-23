//! `cargo xtask visual`: compares what a platform draws with what the web
//! draws. The same cases (`tests/visual/cases.json`) run on the web target
//! (the reference) and on each native target through `nsh test --target`;
//! every case gives a picture and its layout tree per appearance, and the
//! report in `target/visual/` shows both side by side with
//!
//! - the **views** whose frame differs, named where the difference starts
//!   (a text a point too short is the cause; the views under it that moved
//!   up only follow), and
//! - the **pixels** that differ, over the pixels either picture draws on
//!   (blank page around a small control does not raise its score).
//!
//! See `tests/visual/README.md`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context as _, bail, ensure};
use image::{Rgba, RgbaImage};
use serde_json::{Value, json};

use crate::{android::root, term};

/// The target native ones are held to.
const REFERENCE: &str = "web";
const SCHEMES: [&str; 2] = ["light", "dark"];
/// What precedes a layout tree in a run's output.
const TREE: &str = "@visual ";
/// A frame may be off by this many points: platforms round text differently.
const FRAME_TOLERANCE: f64 = 1.0;
/// From this many points on a difference is listed: a point too few in each
/// line of text adds up below it.
const FRAME_NOTICED: f64 = 0.75;
/// The color distance (0 to 1, YIQ) from which two pixels differ.
const COLOR_THRESHOLD: f64 = 0.1;
/// A case passes from this similarity on, with every frame in place.
const PASS: f64 = 0.95;

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Native targets to compare with the web.
    #[arg(long, value_delimiter = ',', default_value = "linux")]
    target: Vec<String>,
    /// Only the cases whose id contains this (repeatable).
    #[arg(long)]
    case: Vec<String>,
    /// `nsh test` processes at once per target.
    #[arg(long, default_value_t = 6)]
    jobs: usize,
    /// Compare the pictures of the last run again, without taking new ones.
    #[arg(long)]
    no_capture: bool,
}

struct Case {
    id: String,
    entry: PathBuf,
    /// Selectors pressed, in order, before the picture.
    press: Vec<String>,
    width: u32,
    height: u32,
}

pub(crate) fn visual(args: &Args) -> anyhow::Result<()> {
    let root = root();
    let out = crate::cargo::target_dir()?.join("visual");
    let cases = cases(&root, &args.case)?;
    ensure!(!cases.is_empty(), "no case matches");
    let targets: Vec<&str> = std::iter::once(REFERENCE)
        .chain(args.target.iter().map(String::as_str))
        .collect();
    if !args.no_capture {
        term::cargo(
            crate::cargo::command("build")
                .current_dir(&root)
                .args(["-p", "nsh-cli"]),
            "nsh",
        )?;
        std::fs::create_dir_all(&out)?;
        let fonts = font_config(&out)?;
        std::thread::scope(|scope| {
            let runs: Vec<_> = targets
                .iter()
                .map(|target| {
                    let (root, out, cases, fonts) = (&root, &out, &cases, &fonts);
                    scope.spawn(move || capture(root, out, target, cases, args.jobs, fonts))
                })
                .collect();
            runs.into_iter()
                .try_for_each(|run| run.join().expect("a capture thread panicked"))
        })?;
    }
    let mut pairs = Vec::new();
    for target in &args.target {
        for case in &cases {
            pairs.extend(SCHEMES.map(|scheme| (target.as_str(), case, scheme)));
        }
    }
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let results = std::thread::scope(|scope| {
        let runs: Vec<_> = pairs
            .chunks(pairs.len().div_ceil(threads))
            .map(|pairs| {
                let out = &out;
                scope.spawn(move || {
                    pairs
                        .iter()
                        .map(|(target, case, scheme)| compare(out, target, case, scheme))
                        .collect::<anyhow::Result<Vec<_>>>()
                })
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("a comparison thread panicked"))
            .collect::<anyhow::Result<Vec<_>>>()
    })?
    .concat();
    report(&out, &results)
}

fn cases(root: &Path, only: &[String]) -> anyhow::Result<Vec<Case>> {
    let file = root.join("tests/visual/cases.json");
    let list: Vec<Value> = serde_json::from_slice(&std::fs::read(&file)?)
        .with_context(|| format!("{}", file.display()))?;
    let mut cases = Vec::new();
    for case in list {
        let text = |key: &str| {
            case[key]
                .as_str()
                .with_context(|| format!("a case without `{key}`"))
        };
        let id = text("id")?.to_owned();
        if !only.is_empty() && !only.iter().any(|part| id.contains(part.as_str())) {
            continue;
        }
        let side = |key: &str, default| case[key].as_u64().map_or(default, |v| v as u32);
        cases.push(Case {
            entry: root.join(text("entry")?),
            press: case["press"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect(),
            width: side("width", 390),
            height: side("height", 844),
            id,
        });
    }
    Ok(cases)
}

/// Fontconfig's configuration for the runs on Linux, over the system's own
/// (whose rules scale bitmap emoji): the system font and the
/// generic families are the same files for Chrome and for GTK, rasterized the
/// same way, so a difference is the renderer's and not the machine's. Hinting
/// is slight, a desktop's default: without any, Pango no longer rounds a
/// font's metrics and every line is up to a point shorter than Chrome's.
fn font_config(out: &Path) -> anyhow::Result<PathBuf> {
    let mut rules = String::new();
    for (names, font) in [
        (
            &[
                "system-ui",
                "sans-serif",
                "sans",
                "Adwaita Sans",
                "Cantarell",
            ][..],
            "Liberation Sans",
        ),
        (&["serif"], "Liberation Serif"),
        (
            &["monospace", "ui-monospace", "Adwaita Mono"],
            "Liberation Mono",
        ),
    ] {
        for name in names {
            write!(
                rules,
                r#"<match target="pattern"><test qual="any" name="family"><string>{name}</string></test><edit name="family" mode="assign" binding="strong"><string>{font}</string></edit></match>"#
            )?;
        }
    }
    let file = out.join("fonts.conf");
    std::fs::write(
        &file,
        format!(
            r#"<?xml version="1.0"?><!DOCTYPE fontconfig SYSTEM "fonts.dtd"><fontconfig><include>/etc/fonts/fonts.conf</include><cachedir>{}</cachedir>{rules}<match target="font"><edit name="antialias"><bool>true</bool></edit><edit name="hinting"><bool>true</bool></edit><edit name="hintstyle"><const>hintslight</const></edit><edit name="rgba"><const>none</const></edit></match></fontconfig>"#,
            out.join("fontconfig-cache").display()
        ),
    )?;
    Ok(file)
}

/// Takes every case's pictures and trees on `target`, `jobs` runs at once.
fn capture(
    root: &Path,
    out: &Path,
    target: &str,
    cases: &[Case],
    jobs: usize,
    fonts: &Path,
) -> anyhow::Result<()> {
    let dir = out.join(target);
    std::fs::create_dir_all(&dir)?;
    // A case that fails now must not show the last run's picture.
    for case in cases {
        for scheme in SCHEMES {
            for kind in ["png", "json"] {
                let _ = std::fs::remove_file(dir.join(format!("{}.{scheme}.{kind}", case.id)));
            }
        }
    }
    let nsh = crate::cargo::target_dir()?
        .join("debug")
        .join(format!("nsh{}", std::env::consts::EXE_SUFFIX));
    // The first run may build the target's host: alone, so the others find it.
    let (first, rest) = cases.split_at(1);
    let step = term::Step::start(format!("Capturing on {target}"));
    shard(
        root,
        &dir,
        target,
        &first.iter().collect::<Vec<_>>(),
        0,
        &nsh,
        fonts,
    )?;
    let mut shards: Vec<Vec<&Case>> = vec![Vec::new(); jobs.max(1)];
    for (n, case) in rest.iter().enumerate() {
        shards[n % jobs.max(1)].push(case);
    }
    std::thread::scope(|scope| {
        let runs: Vec<_> = shards
            .iter()
            .enumerate()
            .filter(|(_, cases)| !cases.is_empty())
            .map(|(n, cases)| {
                let (dir, nsh) = (&dir, &nsh);
                scope.spawn(move || shard(root, dir, target, cases, n + 1, nsh, fonts))
            })
            .collect();
        runs.into_iter()
            .try_for_each(|run| run.join().expect("a capture thread panicked"))
    })?;
    step.done(format!("Captured {} cases on {target}", cases.len()));
    Ok(())
}

/// One `nsh test` process over `cases`. A case that fails leaves no picture,
/// which the report shows as missing; its error is in the shard's log.
fn shard(
    root: &Path,
    dir: &Path,
    target: &str,
    cases: &[&Case],
    n: usize,
    nsh: &Path,
    fonts: &Path,
) -> anyhow::Result<()> {
    let mut code = String::from("import { open, test } from \"nsh/test\";\n");
    for case in cases {
        let entry = serde_json::to_string(&case.entry)?;
        // A desktop everywhere: the browser would take a narrow page for a
        // phone's. The clock is the test's, so dates and timers are the same.
        write!(
            code,
            "test({id}, async () => {{\n  const app = await open({entry}, {{ width: {w}, height: {h}, platform: \"macos\", colorScheme: \"light\", reducedMotion: true, clock: {{ time: Date.UTC(2026, 0, 15, 12) }} }});\n  await app.wait(1000);\n",
            id = json!(case.id),
            w = case.width,
            h = case.height,
        )?;
        for selector in &case.press {
            writeln!(code, "  await app.press({});", json!(selector))?;
        }
        for scheme in SCHEMES {
            let picture = dir.join(format!("{}.{scheme}.png", case.id));
            write!(
                code,
                "  await app.setColorScheme(\"{scheme}\");\n  await app.wait(500);\n  await app.screenshot({picture});\n  console.log(\"{TREE}{id}.{scheme} \" + JSON.stringify(app.layoutTree()));\n",
                picture = serde_json::to_string(&picture)?,
                id = case.id,
            )?;
        }
        code.push_str("});\n");
    }
    // In the app of `tests/visual/`, whose theme the cases take, where NSH
    // keeps generated files; a directory per run, as `nsh test` keeps what it
    // builds beside the file.
    let work = root
        .join("tests/visual/.nsh/visual")
        .join(format!("{target}-{n}"));
    std::fs::create_dir_all(&work)?;
    let file = work.join("capture.test.ts");
    std::fs::write(&file, code)?;
    let log_file = dir.join(format!("shard-{n}.log"));
    let mut command = Command::new(nsh);
    command
        .current_dir(root)
        .arg("test")
        .arg(&file)
        .args(["--target", target])
        .env("FONTCONFIG_FILE", fonts)
        .stdin(Stdio::null());
    if target != REFERENCE {
        command.arg("--headless");
    }
    let output = command.output().context("run nsh test")?;
    let mut log = String::new();
    // The app's console goes to standard error, the trees with it.
    let printed = [output.stdout, output.stderr].map(|s| String::from_utf8_lossy(&s).into_owned());
    for line in printed.iter().flat_map(|s| s.lines()) {
        match line
            .split_once(TREE)
            .and_then(|(_, tree)| tree.split_once(' '))
        {
            Some((name, tree)) => std::fs::write(dir.join(format!("{name}.json")), tree)?,
            None => writeln!(log, "{line}")?,
        }
    }
    std::fs::write(&log_file, log)?;
    if !output.status.success() {
        term::warn(format!(
            "some {target} cases failed: {}",
            log_file.display()
        ));
    }
    Ok(())
}

fn compare(out: &Path, target: &str, case: &Case, scheme: &str) -> anyhow::Result<Value> {
    let name = format!("{}.{scheme}", case.id);
    let file = |target: &str, kind: &str| out.join(target).join(format!("{name}.{kind}"));
    let mut result = json!({ "id": case.id, "scheme": scheme, "target": target });
    let pictures = [file(REFERENCE, "png"), file(target, "png")];
    let trees = [file(REFERENCE, "json"), file(target, "json")];
    let absent: Vec<&str> = [REFERENCE, target]
        .into_iter()
        .enumerate()
        .filter(|(n, _)| !pictures[*n].exists() || !trees[*n].exists())
        .map(|(_, target)| target)
        .collect();
    if !absent.is_empty() {
        result["status"] = json!("missing");
        result["absent"] = json!(absent);
        return Ok(result);
    }
    let read = |path: &PathBuf| -> anyhow::Result<RgbaImage> {
        Ok(image::open(path)
            .with_context(|| format!("{}", path.display()))?
            .to_rgba8())
    };
    let (similarity, diff) = pixels(&read(&pictures[0])?, &read(&pictures[1])?);
    let dir = out.join(format!("diff-{target}"));
    std::fs::create_dir_all(&dir)?;
    diff.save(dir.join(format!("{name}.png")))?;
    // The app's root views (the page, dialogs), as the children of one.
    let tree = |path: &PathBuf| -> anyhow::Result<Value> {
        let roots = serde_json::from_slice(&std::fs::read(path)?)
            .with_context(|| format!("{}", path.display()))?;
        Ok(json!({ "type": "app", "children": pages(roots) }))
    };
    let views = findings(&tree(&trees[0])?, &tree(&trees[1])?, "", [0.; 2]);
    result["status"] = json!(if !views.iter().any(|v| v.off) && similarity >= PASS {
        "pass"
    } else {
        "different"
    });
    result["similarity"] = json!(similarity);
    result["views"] = views
        .iter()
        .map(|v| {
            json!({ "path": v.path, "fault": v.fault, "what": v.what, "web": v.web, "native": v.native, "cause": v.cause })
        })
        .collect();
    Ok(result)
}

/// The root views that show something. A desktop puts the page in a window's
/// root, beside a page root left empty; the web has the page itself.
fn pages(mut roots: Vec<Value>) -> Vec<Value> {
    let empty = |root: &Value| {
        root["children"].as_array().is_none_or(Vec::is_empty)
            && (root["frame"]["width"].as_f64() == Some(0.)
                || root["frame"]["height"].as_f64() == Some(0.))
    };
    let windowed = roots.first().is_some_and(empty);
    roots.retain(|root| !empty(root));
    if windowed && !roots.is_empty() {
        let window = roots.remove(0);
        let page = window["children"].as_array().cloned().unwrap_or_default();
        roots.splice(0..0, page);
    }
    roots
}

/// A view whose frame, relative to its parent's, is not the reference's.
struct Finding {
    path: String,
    /// The kind of view and what is off, without its place: the same for
    /// the same fault in any case.
    fault: String,
    what: String,
    web: [f64; 4],
    native: [f64; 4],
    /// Whether the difference starts here; else the view moved or stretched
    /// with one that does.
    cause: bool,
    /// Whether it is off by more than rounding.
    off: bool,
}

fn number(node: &Value, key: &str) -> f64 {
    node["frame"][key].as_f64().unwrap_or(0.)
}

fn frame(node: &Value) -> [f64; 4] {
    ["x", "y", "width", "height"].map(|key| number(node, key))
}

fn kind(node: &Value) -> &str {
    node["type"].as_str().unwrap_or("?")
}

/// The findings below `a` (the reference's view) and `b`, whose own size is
/// off by `size`.
fn findings(a: &Value, b: &Value, path: &str, size: [f64; 2]) -> Vec<Finding> {
    let none = Vec::new();
    let (ca, cb) = (
        a["children"].as_array().unwrap_or(&none),
        b["children"].as_array().unwrap_or(&none),
    );
    let differs = |path: String, fault: String, a: &Value, b: &Value| Finding {
        path,
        what: fault.clone(),
        fault,
        web: frame(a),
        native: frame(b),
        cause: true,
        off: true,
    };
    if ca.len() != cb.len() {
        let fault = format!("{} children → {}", ca.len(), cb.len());
        return vec![differs(path.to_owned(), fault, a, b)];
    }
    let (origin_a, origin_b) = (frame(a), frame(b));
    let mut found: Vec<Vec<Finding>> = Vec::new();
    let mut own = Vec::new();
    for (n, (a, b)) in ca.iter().zip(cb).enumerate() {
        let mut path = format!("{path}[{n}]/{}", kind(a));
        if let Some(id) = a["testID"].as_str() {
            let _ = write!(path, "#{id}");
        }
        if kind(a) != kind(b) {
            let fault = format!("{} is a {}", kind(a), kind(b));
            found.push(vec![differs(path, fault, a, b)]);
            own.push([0.; 4]);
            continue;
        }
        let (fa, fb) = (frame(a), frame(b));
        let delta = [
            (fb[0] - origin_b[0]) - (fa[0] - origin_a[0]),
            (fb[1] - origin_b[1]) - (fa[1] - origin_a[1]),
            fb[2] - fa[2],
            fb[3] - fa[3],
        ];
        found.push(findings(a, b, &path, [delta[2], delta[3]]));
        own.push(delta);
        let last = found.len() - 1;
        if delta.iter().any(|d| d.abs() >= FRAME_NOTICED) {
            let mut what = Vec::new();
            let mut fault = Vec::new();
            // Its size when that is off, as its place follows from it.
            let sized = delta[2].abs() >= FRAME_NOTICED || delta[3].abs() >= FRAME_NOTICED;
            for (k, name) in ["x", "y", "width", "height"].into_iter().enumerate() {
                if delta[k].abs() >= FRAME_NOTICED {
                    let from = if k < 2 { fa[k] - origin_a[k] } else { fa[k] };
                    what.push(format!("{name} {from:.1} → {:.1}", from + delta[k]));
                    if k >= 2 || !sized {
                        fault.push(format!("{name} {:+.0}", delta[k]));
                    }
                }
            }
            found[last].insert(
                0,
                Finding {
                    path,
                    fault: format!("{} {}", kind(a), fault.join(", ")),
                    what: what.join(", "),
                    web: fa,
                    native: fb,
                    cause: false,
                    off: delta.iter().any(|d| d.abs() > FRAME_TOLERANCE),
                },
            );
        }
    }
    // Where it starts: a text of another size always; another view when
    // nothing in it, beside it or around it explains its size, or its place.
    let resized = |d: &[f64; 4]| d[2].abs() >= FRAME_NOTICED || d[3].abs() >= FRAME_NOTICED;
    let around = size.iter().any(|d| d.abs() >= FRAME_NOTICED);
    let beside = own.iter().any(resized);
    let started: Vec<bool> = found.iter().map(|f| f.iter().any(|f| f.cause)).collect();
    let texts = ca
        .iter()
        .zip(&own)
        .any(|(node, d)| kind(node) == "text" && resized(d));
    for (n, delta) in own.iter().enumerate() {
        if delta.iter().all(|d| d.abs() < FRAME_NOTICED) {
            continue;
        }
        let cause = if resized(delta) {
            kind(&ca[n]) == "text" || !(around || texts || started.iter().any(|s| *s))
        } else {
            !around && !beside
        };
        found[n][0].cause = cause;
    }
    found.into_iter().flatten().collect()
}

/// How alike two pictures are (0 to 1) over the pixels either draws on, and
/// a picture of the differences: red on the faded reference, antialiasing
/// (not counted) in yellow.
fn pixels(a: &RgbaImage, b: &RgbaImage) -> (f64, RgbaImage) {
    let (w, h) = (a.width().max(b.width()), a.height().max(b.height()));
    let page = background(a);
    let mut diff = RgbaImage::new(w, h);
    let (mut drawn, mut wrong) = (0u64, 0u64);
    for (x, y, out) in diff.enumerate_pixels_mut() {
        let (pa, pb) = (a.get_pixel_checked(x, y), b.get_pixel_checked(x, y));
        let (Some(pa), Some(pb)) = (pa, pb) else {
            (drawn, wrong) = (drawn + 1, wrong + 1);
            *out = Rgba([255, 0, 0, 255]);
            continue;
        };
        let differs = distance(*pa, *pb) > COLOR_THRESHOLD;
        if differs || distance(*pa, page) > 0.01 || distance(*pb, page) > 0.01 {
            drawn += 1;
        }
        *out = if !differs {
            let gray = luma(*pa);
            let faded = (255. - (255. - gray) * 0.2) as u8;
            Rgba([faded, faded, faded, 255])
        } else if smoothed(a, b, x, y) || smoothed(b, a, x, y) {
            Rgba([255, 205, 0, 255])
        } else {
            wrong += 1;
            Rgba([230, 0, 30, 255])
        };
    }
    (1. - wrong as f64 / drawn.max(1) as f64, diff)
}

/// The color most of the picture has.
fn background(picture: &RgbaImage) -> Rgba<u8> {
    let mut counts = BTreeMap::<[u8; 4], u32>::new();
    for pixel in picture.pixels() {
        *counts.entry(pixel.0).or_default() += 1;
    }
    let most = counts.into_iter().max_by_key(|(_, count)| *count);
    Rgba(most.map_or([255; 4], |(color, _)| color))
}

fn luma(p: Rgba<u8>) -> f64 {
    0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
}

/// The perceived distance of two colors, 0 to 1 (black to white).
fn distance(a: Rgba<u8>, b: Rgba<u8>) -> f64 {
    let d = [0, 1, 2].map(|n| f64::from(a[n]) - f64::from(b[n]));
    let y = 0.29889531 * d[0] + 0.58662247 * d[1] + 0.11448223 * d[2];
    let i = 0.59597799 * d[0] - 0.27417610 * d[1] - 0.32180189 * d[2];
    let q = 0.21147017 * d[0] - 0.52261711 * d[1] + 0.31114694 * d[2];
    ((0.5053 * y * y + 0.299 * i * i + 0.1957 * q * q) / 32857.).sqrt()
}

/// Whether `a`'s pixel is an edge's smoothing that `b` has too, at most a
/// pixel away: between its neighbors in brightness, and close to a pixel of
/// `b` around the same place.
fn smoothed(a: &RgbaImage, b: &RgbaImage, x: u32, y: u32) -> bool {
    let near = |picture: &RgbaImage| {
        let mut found = Vec::with_capacity(9);
        for ny in y.saturating_sub(1)..=y + 1 {
            for nx in x.saturating_sub(1)..=x + 1 {
                if let Some(p) = picture.get_pixel_checked(nx, ny) {
                    found.push(*p);
                }
            }
        }
        found
    };
    let here = *a.get_pixel(x, y);
    let light = luma(here);
    let around = near(a);
    let darker = around.iter().any(|p| luma(*p) < light - 1.);
    let lighter = around.iter().any(|p| luma(*p) > light + 1.);
    darker
        && lighter
        && near(b)
            .iter()
            .any(|p| distance(*p, here) <= COLOR_THRESHOLD)
}

fn report(out: &Path, results: &[Value]) -> anyhow::Result<()> {
    let count = |status: &str| results.iter().filter(|r| r["status"] == status).count();
    let scores: Vec<f64> = results
        .iter()
        .filter_map(|r| r["similarity"].as_f64())
        .collect();
    if scores.is_empty() {
        bail!(
            "no case was captured on both sides: see {}/*/shard-*.log",
            out.display()
        );
    }
    // The same fault in many cases is one thing to fix: most cases first.
    let mut faults = BTreeMap::<(&str, &str), BTreeSet<&str>>::new();
    for result in results {
        for view in result["views"].as_array().into_iter().flatten() {
            if view["cause"] == true {
                faults
                    .entry((
                        result["target"].as_str().unwrap_or_default(),
                        view["fault"].as_str().unwrap_or_default(),
                    ))
                    .or_default()
                    .insert(result["id"].as_str().unwrap_or_default());
            }
        }
    }
    let mut faults: Vec<_> = faults.into_iter().collect();
    faults.sort_by_key(|(_, cases)| std::cmp::Reverse(cases.len()));
    let faults: Vec<Value> = faults
        .into_iter()
        .map(|((target, fault), cases)| json!({ "target": target, "fault": fault, "cases": cases }))
        .collect();
    let summary = json!({
        "faults": faults,
        "pass": count("pass"),
        "different": count("different"),
        "missing": count("missing"),
        "similarity": scores.iter().sum::<f64>() / scores.len() as f64,
        "results": results,
    });
    std::fs::write(
        out.join("results.json"),
        serde_json::to_vec_pretty(&summary)?,
    )?;
    // `<` would end the script element early in a case's text.
    let data = summary.to_string().replace('<', "\\u003c");
    std::fs::write(
        out.join("index.html"),
        include_str!("visual.html").replace("__RESULTS__", &data),
    )?;
    term::note(format!(
        "{} pass, {} different, {} missing, {:.1}% alike: {}",
        count("pass"),
        count("different"),
        count("missing"),
        summary["similarity"].as_f64().unwrap_or(0.) * 100.,
        out.join("index.html").display()
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(ink: impl Fn(u32, u32) -> bool) -> RgbaImage {
        RgbaImage::from_fn(40, 40, |x, y| {
            Rgba(if ink(x, y) { [0, 0, 0, 255] } else { [255; 4] })
        })
    }

    #[test]
    fn the_blank_page_does_not_count() {
        let square = picture(|x, y| x < 10 && y < 10);
        assert_eq!(pixels(&square, &square).0, 1.);
        // Half of what is drawn is missing: half alike, however large the page.
        let half = picture(|x, y| x < 5 && y < 10);
        assert!((pixels(&square, &half).0 - 0.5).abs() < 0.01);
    }

    /// A column of a text `text` points tall and a box under it.
    fn column(text: f64) -> Value {
        let view = |kind: &str, y: f64, height: f64, children: Value| json!({ "type": kind, "frame": { "x": 0, "y": y, "width": 100, "height": height }, "children": children });
        view(
            "view",
            0.,
            200.,
            json!([view(
                "view",
                10.,
                text + 30.,
                json!([
                    view("text", 10., text, json!([])),
                    view("view", 10. + text, 30., json!([])),
                ])
            )]),
        )
    }

    #[test]
    fn a_difference_is_named_where_it_starts() {
        let found = findings(&column(16.), &column(14.), "", [0.; 2]);
        let causes: Vec<_> = found.iter().filter(|f| f.cause).collect();
        assert_eq!(causes.len(), 1);
        assert_eq!(causes[0].path, "[0]/view[0]/text");
        assert_eq!(causes[0].fault, "text height -2");
        // The box under the text and the column around both only follow.
        assert_eq!(found.len(), 3);
    }

    #[test]
    fn equal_trees_have_no_findings() {
        assert!(findings(&column(16.), &column(16.), "", [0.; 2]).is_empty());
    }

    #[test]
    fn a_moved_view_is_its_own_cause() {
        let mut moved = column(16.);
        moved["children"][0]["children"][1]["frame"]["x"] = json!(5);
        let found = findings(&column(16.), &moved, "", [0.; 2]);
        assert_eq!(found.len(), 1);
        assert!(found[0].cause && found[0].off);
        assert_eq!(found[0].what, "x 0.0 → 5.0");
    }
}
