//! The gutter's line numbers ([`EditorLineNumbers`]): the editor's own, or
//! texts the app's function gives, asked only for the lines whose rows are
//! made, and the width that holds them.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    fmt,
    rc::Rc,
};

use nsh_core::{
    element::{
        Arg, Callback, IntoProp, JsHost, JsIn, JsKind, JsOwned, JsValue, PropError, Reactive,
        TsTypes, measure_text,
    },
    geometry::{Points, px},
    prelude::*,
};

use super::controller::{Ed, text_width};

/// An `Editor`'s line numbers (`lineNumbers`): `true` the lines from 1,
/// `false` none, a function the text it gives each line.
///
/// The function takes the line as the editor counts it, from 0
/// (`onLineNumberPress`), and is called for the lines in and around the
/// view, the first and the last, and again when a signal it read changes. It
/// only reads: one that writes a signal it reads is asked again and again.
#[derive(Clone, Default)]
#[non_exhaustive]
pub enum EditorLineNumbers {
    /// None (`false`).
    None,
    /// The lines from 1 (`true`).
    #[default]
    Lines,
    /// The app's JS function.
    Js(Callback<u32, SharedString>),
    /// A Rust function ([`EditorLineNumbers::from_fn`]).
    Rust(Rc<dyn Fn(u32) -> SharedString>),
}

impl EditorLineNumbers {
    /// The text `f` gives each line, counted from 0 (Rust).
    pub fn from_fn<S: Into<SharedString>>(f: impl Fn(u32) -> S + 'static) -> Self {
        EditorLineNumbers::Rust(Rc::new(move |line| f(line).into()))
    }

    /// Whether the gutter has line numbers.
    pub(super) fn shown(&self) -> bool {
        !matches!(self, EditorLineNumbers::None)
    }

    /// Whether a function gives the texts.
    fn custom(&self) -> bool {
        matches!(self, EditorLineNumbers::Js(_) | EditorLineNumbers::Rust(_))
    }
}

impl From<bool> for EditorLineNumbers {
    fn from(shown: bool) -> Self {
        if shown {
            EditorLineNumbers::Lines
        } else {
            EditorLineNumbers::None
        }
    }
}

impl fmt::Debug for EditorLineNumbers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            EditorLineNumbers::None => "None",
            EditorLineNumbers::Lines => "Lines",
            EditorLineNumbers::Js(_) => "Js",
            EditorLineNumbers::Rust(_) => "Rust",
        })
    }
}

/// The same Rust function; a JS function set again is asked again
/// (`TickFormat`).
impl PartialEq for EditorLineNumbers {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (EditorLineNumbers::None, EditorLineNumbers::None)
            | (EditorLineNumbers::Lines, EditorLineNumbers::Lines) => true,
            (EditorLineNumbers::Rust(a), EditorLineNumbers::Rust(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// TS: `boolean | ((line: number) => string)`.
impl JsValue for EditorLineNumbers {
    fn ts_type(_types: &mut TsTypes) -> String {
        "boolean | ((line: number) => string)".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        if value.is_nullish() {
            return Ok(EditorLineNumbers::default());
        }
        if let Some(shown) = value.as_bool() {
            return Ok(shown.into());
        }
        match value.kind() {
            JsKind::Function => {
                <Callback<u32, SharedString> as Arg>::from_js(value).map(EditorLineNumbers::Js)
            }
            _ => Err(value.expected("a boolean or a function of a line")),
        }
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Ok(match self {
            EditorLineNumbers::None => JsOwned::new(host, host.new_bool(false)),
            EditorLineNumbers::Lines => JsOwned::new(host, host.new_bool(true)),
            // A function stays the app's: it is not handed back.
            EditorLineNumbers::Js(_) | EditorLineNumbers::Rust(_) => {
                JsOwned::new(host, host.undefined())
            }
        })
    }
}

/// How a handle of a `bool` is this prop (`.line_numbers(shown)`), as it
/// was while the prop was a `bool`.
#[doc(hidden)]
pub struct PropShown(());

macro_rules! shown_handles {
    ($($handle:ident),*) => {$(
        impl IntoProp<EditorLineNumbers, PropShown> for $handle<bool> {
            fn into_prop(self) -> Reactive<EditorLineNumbers> {
                Reactive::Bound(Rc::new(move || self.get().into()))
            }
        }
    )*};
}

shown_handles!(Signal, ReadSignal, Memo, Prop);

impl IntoProp<EditorLineNumbers, PropShown> for Reactive<bool> {
    fn into_prop(self) -> Reactive<EditorLineNumbers> {
        match self {
            Reactive::Static(shown) => Reactive::Static(shown.into()),
            Reactive::Bound(shown) => Reactive::Bound(Rc::new(move || shown().into())),
        }
    }
}

/// The texts of lines, by line.
type Texts = Rc<HashMap<u32, SharedString>>;

/// What the gutter shows for its lines.
#[derive(Clone, Copy)]
pub(super) struct LineNumbers {
    /// The texts the app's function gave; `None` for the editor's own.
    texts: Memo<Option<Texts>>,
    /// The width of the numbers (0: none).
    pub(super) width: Memo<Points>,
}

impl LineNumbers {
    pub(super) fn new(ed: &Ed) -> Self {
        let texts = texts(ed);
        let numbers = ed.props.line_numbers;
        // Counts the functions set: how wide one's texts are says nothing
        // of the next one's.
        let count = Cell::new(0_u32);
        let function = computed(move || {
            numbers.with(|_| ());
            count.set(count.get().wrapping_add(1));
            count.get()
        });
        let ed = ed.clone();
        let ruler = RefCell::new(Ruler::default());
        let widest = RefCell::new(Widest::default());
        let width = computed(move || {
            ed.text_rev.get();
            if !numbers.with(EditorLineNumbers::shown) {
                return px(0.0);
            }
            let function = function.get();
            let st = ed.st.borrow();
            let mut ruler = ruler.borrow_mut();
            ruler.set_font(st.font.css());
            let lines = st.buffer.line_count().max(1);
            let two_digits = ruler.zero * 2.0;
            let width = texts.with(|texts| match texts {
                Some(texts) if !texts.is_empty() => {
                    widest.borrow_mut().of(texts, function, lines, &mut ruler)
                }
                _ => ruler.zero * (lines.ilog10() + 1) as f32,
            });
            let width = width.max(two_digits);
            // Whole points: the text engines of AppKit, UIKit and Win32 round
            // a measured width up, so a number laid out in the exact width
            // of its digits is a fraction too wide and shows as "…".
            width.ceil()
        });
        Self { texts, width }
    }

    /// The text of the line numbered `number` (from 1; tracked). Empty
    /// while the app's JS function has not answered for it yet.
    pub(super) fn text(&self, number: usize) -> SharedString {
        self.texts.with(|texts| match texts {
            None => number.to_string().into(),
            Some(texts) => texts.get(&(number as u32 - 1)).cloned().unwrap_or_default(),
        })
    }
}

/// The width of the widest text of one function, which only grows while the
/// text has as many lines and they have the same texts: the lines asked are
/// those in and around the view, so a width following them would move the
/// text sideways as a wide one scrolls away, and with soft wrap each width
/// wraps other lines into the view, back and forth.
#[derive(Default)]
struct Widest {
    texts: Texts,
    /// Which function's they are.
    function: u32,
    lines: usize,
    css: String,
    zero: Points,
    width: Points,
}

impl Widest {
    fn of(&mut self, texts: &Texts, function: u32, lines: usize, ruler: &mut Ruler) -> Points {
        let same = |(line, text): (&u32, &SharedString)| {
            self.texts.get(line).is_none_or(|before| before == text)
        };
        let grows = self.function == function
            && self.lines == lines
            && self.css == ruler.css
            && self.zero == ruler.zero
            && texts.iter().all(same);
        let now = texts.values().map(|text| ruler.width(text));
        let now = now.fold(px(0.0), Points::max);
        self.width = if grows { self.width.max(now) } else { now };
        self.function = function;
        self.lines = lines;
        self.css.clone_from(&ruler.css);
        self.zero = ruler.zero;
        self.texts = texts.clone();
        self.width
    }
}

/// How wide texts are in the editor's font.
#[derive(Default)]
struct Ruler {
    css: String,
    /// The width of a digit.
    zero: Points,
    /// The font is monospaced: its texts are as wide as their characters
    /// are many, measured none.
    monospaced: bool,
    /// The texts measured, for the other fonts and characters.
    measured: HashMap<SharedString, Points>,
}

impl Ruler {
    /// The most texts `measured` holds.
    const MEASURED: usize = 4096;

    /// The texts are measured in `css` from now on. The digit is measured
    /// each time: a font registered late gives the same `css` other widths.
    fn set_font(&mut self, css: String) {
        let zero = text_width(&css, "0");
        if self.css == css && self.zero == zero {
            return;
        }
        self.zero = zero;
        let same = |text: &str| (text_width(&css, text) - self.zero).0.abs() < 0.05;
        self.monospaced = same("i") && same("W");
        self.measured.clear();
        self.css = css;
    }

    fn width(&mut self, text: &SharedString) -> Points {
        let plain = |c: char| c.is_ascii_graphic() || matches!(c, ' ' | '\u{a0}');
        if self.monospaced && text.chars().all(plain) {
            return self.zero * text.chars().count() as f32;
        }
        if let Some(&width) = self.measured.get(text) {
            return width;
        }
        if self.measured.len() >= Self::MEASURED {
            self.measured.clear();
        }
        let width = measure_text(&self.css, text);
        self.measured.insert(text.clone(), width);
        width
    }
}

/// The texts the app's function gives the lines [`asked_lines`]: at once
/// for a Rust function, in the next JS turn for a JS one. `None` without a
/// function.
fn texts(ed: &Ed) -> Memo<Option<Texts>> {
    let numbers = ed.props.line_numbers;
    let lines = {
        let ed = ed.clone();
        computed(move || match numbers.with(EditorLineNumbers::custom) {
            true => asked_lines(&ed),
            false => Vec::new(),
        })
    };
    let answers = ask_js(numbers, lines);
    computed(move || match numbers.get() {
        EditorLineNumbers::None | EditorLineNumbers::Lines => None,
        EditorLineNumbers::Rust(f) => Some(lines.with(|lines| {
            let texts = lines.iter().map(|&line| (line, f(line)));
            Rc::new(texts.collect())
        })),
        EditorLineNumbers::Js(_) => Some(lines.with(|lines| Rc::new(answers.of(lines)))),
    })
}

/// The lines a function is asked for (tracked): those of the rows made,
/// and the first and the last, which most often have the widest texts (the
/// highest number, the furthest from the caret), so the width holds from
/// the start.
fn asked_lines(ed: &Ed) -> Vec<u32> {
    ed.text_rev.get();
    let rows = ed.visible_rows();
    let st = ed.st.borrow();
    let last = st.buffer.line_count().saturating_sub(1);
    let mut lines: Vec<u32> = rows
        .map(|row| st.display.row(row))
        .filter(|row| row.first)
        .map(|row| row.line as u32)
        .chain([0, last as u32])
        .collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

/// What the app's JS function answered for the lines wanted.
#[derive(Clone, Copy)]
struct Answers {
    texts: Stored<HashMap<u32, SharedString>>,
    /// Set as new ones come.
    came: Signal<()>,
}

impl Answers {
    /// Those for `lines` (tracked).
    fn of(&self, lines: &[u32]) -> HashMap<u32, SharedString> {
        self.came.get();
        let text = |texts: &HashMap<u32, SharedString>, line: &u32| {
            texts.get(line).map(|text| (*line, text.clone()))
        };
        self.texts
            .with(|texts| lines.iter().filter_map(|line| text(texts, line)).collect())
    }
}

/// Which question asks about each line wanted. A line has one: the question
/// it came with. It is asked again when it comes back, so there are never
/// more questions than lines.
#[derive(Default)]
struct Questions {
    count: usize,
    of: HashMap<u32, usize>,
}

impl Questions {
    /// The lines wanted are `lines` now: the number of a new question, and
    /// its lines (none: nothing to ask).
    fn want(&mut self, lines: &[u32]) -> (usize, Vec<u32>) {
        self.count += 1;
        let before = std::mem::take(&mut self.of);
        let mut new = Vec::new();
        for &line in lines {
            let question = before.get(&line).copied().unwrap_or_else(|| {
                new.push(line);
                self.count
            });
            self.of.insert(line, question);
        }
        (self.count, new)
    }

    /// The questions that still ask about a line.
    fn open(&self) -> HashSet<usize> {
        self.of.values().copied().collect()
    }
}

/// Asks the app's JS function about the lines it was not asked about yet,
/// all in the next JS turn, and follows what it reads for the lines wanted:
/// another value, as another function, asks about all of them again. A line
/// keeps the text it has until its answer comes.
fn ask_js(numbers: Prop<EditorLineNumbers>, lines: Memo<Vec<u32>>) -> Answers {
    let answers = Answers {
        texts: stored(HashMap::new()),
        came: signal_with((), SignalEquals::Never),
    };
    // Set when what the function read changes.
    let stale = signal_with((), SignalEquals::Never);
    effect(move || {
        stale.get();
        let EditorLineNumbers::Js(f) = numbers.get() else {
            answers.texts.with(HashMap::clear);
            return;
        };
        let questions = stored(Questions::default());
        let tasks = stored(HashMap::<usize, Spawned<()>>::new());
        // A question outlives this run of the effect below.
        let owner = Owner::current();
        effect(move || {
            let (question, new) = lines.with(|lines| questions.with(|q| q.want(lines)));
            let gone: Vec<_> = questions.with(|questions| {
                // A line that left has no text to come back with.
                let wanted = |line: &u32| questions.of.contains_key(line);
                answers.texts.with(|t| t.retain(|line, _| wanted(line)));
                let open = questions.open();
                tasks.with(|tasks| tasks.extract_if(|q, _| !open.contains(q)).collect())
            });
            for (_, task) in gone {
                task.cancel();
            }
            if new.is_empty() {
                return;
            }
            let mut calls = f.call_tracked(new.iter().copied());
            let task = owner.run(|| {
                spawn(async move {
                    let results = calls.results().await;
                    let mut failed = None;
                    for (line, text) in new.into_iter().zip(results) {
                        let text = text.unwrap_or_else(|error| {
                            failed.get_or_insert((line, error));
                            SharedString::default()
                        });
                        if questions.with(|q| q.of.get(&line) == Some(&question)) {
                            answers.texts.with(|texts| texts.insert(line, text));
                        }
                    }
                    // One for them all: a function that always throws would
                    // fill the log.
                    if let Some((line, error)) = failed {
                        log::error!(target: "js", "`lineNumbers` of line {line}: {error}");
                    }
                    answers.came.set(());
                    calls.changed().await;
                    stale.set(());
                })
            });
            tasks.with(|tasks| tasks.insert(question, task));
        });
    });
    answers
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Folding hides a few lines at a time and showing them asks again: the
    /// questions before keep some of their lines, but not those that came
    /// back, so they go as the last of theirs has.
    #[test]
    fn there_are_never_more_questions_than_lines() {
        let all: Vec<u32> = (0..41).collect();
        let mut questions = Questions::default();
        assert_eq!(questions.want(&all), (1, all.clone()));
        for a in (1..41).step_by(2) {
            for b in (a + 2..41).step_by(2) {
                let shown: Vec<u32> = all.iter().copied().filter(|&l| l != a && l != b).collect();
                assert_eq!(questions.want(&shown).1, Vec::<u32>::new());
                assert_eq!(questions.want(&all).1, [a, b]);
                assert!(questions.open().len() <= all.len());
            }
        }
    }

    #[test]
    fn a_line_that_comes_back_is_the_new_questions() {
        let mut questions = Questions::default();
        questions.want(&[0, 1, 2, 9]);
        assert_eq!(questions.want(&[0, 2, 3, 9]), (2, vec![3]));
        assert_eq!(questions.want(&[0, 1, 2, 9]), (3, vec![1]));
        assert_eq!(questions.open(), HashSet::from([1, 3]));
    }
}
