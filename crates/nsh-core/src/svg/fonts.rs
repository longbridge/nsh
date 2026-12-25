//! The fonts of an SVG's text: usvg's own choice of them, with what it finds
//! out about the installed faces remembered.
//!
//! For a character the text's font lacks, usvg opens every installed face and
//! reads its character map until one has it, again for each piece of text
//! (about 5 ms with 750 faces). A map with 600 Chinese labels in a Latin font
//! took 1.5 s, and a small file of characters no font has took several.
//! [`Fonts`] picks the same face, but goes through the installed ones only a
//! few times in a process, whatever the documents ask for.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use resvg::usvg::{
    Font, FontData, FontKey, FontResolver, FontdbResolver,
    fontdb::{Database, FaceInfo, ID},
};
use skrifa::{FontRef, charmap::Charmap};

/// How often the faces may be gone through for single characters before
/// [`Coverage`] is made. Making it takes as long as about five times, which a
/// document with an emoji or an arrow in it should not pay.
const SEARCHES: usize = 4;

/// Selects fonts as [`FontdbResolver`] does, for every document of the
/// process.
pub(super) struct Fonts {
    load: fn() -> Arc<Database>,
    /// Picks the face of a font description, and gives out the font files.
    usvg: FontdbResolver,
    searches: Mutex<Searches>,
    /// Which characters each face has, once the searches are used up.
    coverage: OnceLock<Coverage>,
}

/// The first fallbacks, looked for one at a time.
#[derive(Default)]
struct Searches {
    /// The character, the faces already used and the face found.
    known: Vec<(char, Vec<FontKey>, Option<FontKey>)>,
    /// The faces read and remembered so far, which bounds `known`.
    spent: usize,
}

impl Fonts {
    /// Fonts of the database `load` returns, always the same one, asked for
    /// when text first needs a font.
    pub(super) fn new(load: fn() -> Arc<Database>) -> Self {
        Self {
            load,
            usvg: FontdbResolver::new(load),
            searches: Mutex::default(),
            coverage: OnceLock::new(),
        }
    }

    /// The faces' characters, or the fallback for `c` while it may still be
    /// searched for.
    fn coverage_or_search(
        &self,
        db: &Database,
        c: char,
        used: &[FontKey],
    ) -> Result<&Coverage, Option<FontKey>> {
        if let Some(coverage) = self.coverage.get() {
            return Ok(coverage);
        }
        // Held while searching: another thread most likely asks the same.
        let mut searches = self.searches.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&(.., found)) = searches.known.iter().find(|k| k.0 == c && k.1 == used)
            && found.is_none_or(|key| {
                face(db, key).is_some_and(|face| has_char(db, face.id, c) == Some(true))
            })
        {
            return Err(found);
        }
        if self.coverage.get().is_none() && searches.spent < SEARCHES * db.len() {
            searches.spent += used.len();
            let mut all_read = true;
            let found = candidates(db, used).find(|(_, face)| {
                searches.spent += 1;
                let has = has_char(db, face.id, c);
                all_read &= has.is_some();
                has == Some(true)
            });
            let found = found.map(|(key, _)| key);
            // A file that cannot be read now may be readable later.
            if all_read {
                searches.known.push((c, used.to_vec(), found));
            }
            return Err(found);
        }
        let coverage = self.coverage.get_or_init(|| Coverage::new(db));
        searches.known = Vec::new();
        Ok(coverage)
    }
}

impl FontResolver for Fonts {
    fn select_font(&self, font: &Font) -> Option<FontKey> {
        self.usvg.select_font(font)
    }

    fn select_fallback(&self, c: char, _: &Font, used: &[FontKey]) -> Option<FontKey> {
        let db = &*(self.load)();
        match self.coverage_or_search(db, c, used) {
            // The file is read again: it may be another one, or gone.
            Ok(coverage) => candidates(db, used)
                .find(|(key, face)| {
                    coverage.may_have(*key, c) && has_char(db, face.id, c) == Some(true)
                })
                .map(|(key, _)| key),
            Err(found) => found,
        }
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        self.usvg.load(key)
    }
}

/// The faces usvg 0.51 tries after those in `used`, in its order
/// (`FontdbResolver::select_fallback`; a test compares the choices): each
/// other one that shares something of the first one's style.
fn candidates<'a>(
    db: &'a Database,
    used: &'a [FontKey],
) -> impl Iterator<Item = (FontKey, &'a FaceInfo)> {
    let base = used.first().and_then(|key| face(db, *key));
    db.faces()
        .enumerate()
        .map(|(i, face)| (FontKey(i as u64), face))
        .filter(move |(key, face)| {
            base.is_some_and(|base| {
                base.style == face.style
                    || base.weight == face.weight
                    || base.stretch == face.stretch
            }) && !used.contains(key)
        })
}

/// The face usvg gave `key` to: a [`FontdbResolver`]'s keys count the
/// database's faces.
fn face(db: &Database, key: FontKey) -> Option<&FaceInfo> {
    db.faces().nth(usize::try_from(key.0).ok()?)
}

/// Whether a face has `c`, read from its file; `None` if it cannot be read.
fn has_char(db: &Database, id: ID, c: char) -> Option<bool> {
    with_charmap(db, id, |charmap| charmap.map(c).is_some())
}

fn with_charmap<T>(db: &Database, id: ID, f: impl FnOnce(&Charmap) -> T) -> Option<T> {
    db.with_face_data(id, |data, index| {
        let font = FontRef::from_index(data, index).ok()?;
        Some(f(&Charmap::new(&font)))
    })?
}

/// The characters each installed face has. Its size depends on the fonts
/// alone (about 100 KB for 750 faces, most of which share a set with others:
/// the weights of a family), so nothing in it is ever dropped.
///
/// It lists what a font's character map does in order and for glyphs the font
/// has. A malformed map may answer for more, which text then does without.
struct Coverage {
    /// The index in `sets` of each face, in the database's order. `None`: its
    /// file could not be read, so it is tried each time.
    faces: Vec<Option<u32>>,
    sets: Vec<CharSet>,
}

/// Characters as the 256-character pages that have some, in order, a bit for
/// each character.
type CharSet = Box<[(u32, [u32; 8])]>;

impl Coverage {
    fn new(db: &Database) -> Self {
        let mut indices = HashMap::<CharSet, u32>::new();
        let faces = db
            .faces()
            .map(|face| {
                let set = with_charmap(db, face.id, char_set)?;
                let next = indices.len() as u32;
                Some(*indices.entry(set).or_insert(next))
            })
            .collect();
        let mut sets = vec![CharSet::default(); indices.len()];
        for (set, index) in indices {
            sets[index as usize] = set;
        }
        Self { faces, sets }
    }

    fn may_have(&self, face: FontKey, c: char) -> bool {
        let Some(set) = self.faces[face.0 as usize] else {
            return true;
        };
        let (c, set) = (c as u32, &self.sets[set as usize]);
        set.binary_search_by_key(&(c >> 8), |(page, _)| *page)
            .is_ok_and(|i| set[i].1[(c >> 5 & 7) as usize] & 1 << (c & 31) != 0)
    }
}

/// The characters `charmap` maps.
fn char_set(charmap: &Charmap) -> CharSet {
    let mut pages = BTreeMap::<u32, [u32; 8]>::new();
    let mut add = |page, bits: [u32; 8]| {
        let all = pages.entry(page).or_default();
        all.iter_mut()
            .zip(bits)
            .for_each(|(all, bits)| *all |= bits);
    };
    // A symbol font's characters answer for the first 256 too, which its
    // mappings do not list.
    let symbols = if charmap.is_symbol() { 0..256 } else { 0..0 };
    let symbols = symbols.filter(|&c| charmap.map(c).is_some());
    // They come in order: a page is added once it is complete.
    let (mut page, mut bits) = (0, [0; 8]);
    for c in charmap.mappings().map(|(c, _)| c).chain(symbols) {
        if c >> 8 != page {
            add(page, bits);
            (page, bits) = (c >> 8, [0; 8]);
        }
        bits[(c >> 5 & 7) as usize] |= 1 << (c & 31);
    }
    add(page, bits);
    pages
        .into_iter()
        .filter(|(_, bits)| *bits != [0; 8])
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::{
        LazyLock,
        atomic::{AtomicUsize, Ordering::Relaxed},
    };

    use resvg::usvg::{
        self,
        fontdb::{Language, Source, Stretch, Style, Weight},
    };

    use super::*;

    /// A font with a character map alone: `ranges` in a Unicode subtable, or
    /// in a symbol one.
    fn font_file(symbol: bool, ranges: &[(u32, u32)]) -> Vec<u8> {
        let mut font = Vec::new();
        let length = 12 + 16 + 12 + 16 + 12 * ranges.len() as u32;
        let u16s = |font: &mut Vec<u8>, values: &[u16]| {
            font.extend(values.iter().flat_map(|v| v.to_be_bytes()));
        };
        let u32s = |font: &mut Vec<u8>, values: &[u32]| {
            font.extend(values.iter().flat_map(|v| v.to_be_bytes()));
        };
        u32s(&mut font, &[0x0001_0000]);
        u16s(&mut font, &[1, 16, 0, 0]);
        font.extend(b"cmap");
        u32s(&mut font, &[0, 28, length - 28]);
        u16s(&mut font, &[0, 1, 3, if symbol { 0 } else { 10 }]);
        u32s(&mut font, &[12]);
        u16s(&mut font, &[12, 0]);
        u32s(&mut font, &[length - 40, 0, ranges.len() as u32]);
        for &(first, last) in ranges {
            u32s(&mut font, &[first, last, 1]);
        }
        assert_eq!(font.len() as u32, length);
        font
    }

    fn add_face(db: &mut Database, source: Source, style: Style, weight: Weight, stretch: Stretch) {
        db.push_face_info(FaceInfo {
            id: ID::dummy(),
            source,
            index: 0,
            families: vec![("Test".into(), Language::English_UnitedStates)],
            post_script_name: "Test".into(),
            style,
            weight,
            stretch,
            monospaced: false,
        });
    }

    /// A font description, which only usvg can make: a document's.
    fn description() -> Font {
        struct Capture(Mutex<Option<Font>>);
        impl FontResolver for Capture {
            fn select_font(&self, font: &Font) -> Option<FontKey> {
                *self.0.lock().unwrap() = Some(font.clone());
                None
            }
            fn select_fallback(&self, _: char, _: &Font, _: &[FontKey]) -> Option<FontKey> {
                None
            }
            fn load(&self, _: FontKey) -> Option<FontData> {
                None
            }
        }
        let capture = Capture(Mutex::default());
        let resolvers = usvg::Resolvers {
            font: &capture,
            ..usvg::Resolvers::default()
        };
        let doc = r#"<svg xmlns="http://www.w3.org/2000/svg"><text>a</text></svg>"#;
        usvg::Tree::from_str(doc, &usvg::Options::default(), &resolvers).unwrap();
        let font = capture.0.lock().unwrap().take();
        font.expect("the text asks for a font")
    }

    fn random(state: &mut u32) -> u32 {
        *state ^= *state << 13;
        *state ^= *state >> 17;
        *state ^= *state << 5;
        *state
    }

    #[test]
    fn svg_font_fallback_picks_the_face_usvg_picks() {
        static DB: LazyLock<Arc<Database>> = LazyLock::new(|| {
            let mut db = Database::new();
            let mut state = 7;
            for i in 0..80 {
                // Ranges in one page, over pages, and symbols (U+F000 on).
                let symbol = i % 8 == 3;
                let mut first = if symbol { 0xF000 } else { 0 };
                let ranges: Vec<_> = (0..random(&mut state) % 6)
                    .map(|_| {
                        let start = first + random(&mut state) % 400;
                        let end = start + random(&mut state) % 300;
                        first = end + 1;
                        (start, end)
                    })
                    .collect();
                let pick = random(&mut state) as usize;
                add_face(
                    &mut db,
                    Source::Binary(Arc::new(font_file(symbol, &ranges))),
                    [Style::Normal, Style::Italic, Style::Oblique][pick % 3],
                    [Weight::NORMAL, Weight::BOLD, Weight::THIN][pick / 3 % 3],
                    [Stretch::Normal, Stretch::Condensed][pick / 9 % 2],
                );
            }
            Arc::new(db)
        });
        let font = &description();
        let fonts = Fonts::new(|| DB.clone());
        let usvg = FontdbResolver::new(|| DB.clone());
        let mut state = 11;
        let mut found = 0;
        for i in 0..20_000 {
            let c = random(&mut state) % 0x900 + if i % 9 == 0 { 0xF000 } else { 0 };
            let c = char::from_u32(c).unwrap();
            let used: Vec<_> = (0..1 + random(&mut state) % 8)
                .map(|_| FontKey(u64::from(random(&mut state) % 80)))
                .collect();
            let face = usvg.select_fallback(c, font, &used);
            assert_eq!(
                fonts.select_fallback(c, font, &used),
                face,
                "{c:?} after {used:?}"
            );
            found += usize::from(face.is_some());
        }
        assert!((5_000..19_000).contains(&found), "{found} have a face");
        assert_eq!(fonts.select_fallback('a', font, &[]), None);
    }

    #[test]
    fn svg_safety_font_fallback_reads_the_faces_a_bounded_number_of_times() {
        const FACES: usize = 50;
        static READS: AtomicUsize = AtomicUsize::new(0);
        struct Counted(Vec<u8>);
        impl AsRef<[u8]> for Counted {
            fn as_ref(&self) -> &[u8] {
                READS.fetch_add(1, Relaxed);
                &self.0
            }
        }
        static DB: LazyLock<Arc<Database>> = LazyLock::new(|| {
            let mut db = Database::new();
            for i in 0..FACES as u32 {
                let file = font_file(false, &[(0x4E00 + i, 0x4E00 + i)]);
                add_face(
                    &mut db,
                    Source::Binary(Arc::new(Counted(file))),
                    Style::Normal,
                    Weight::NORMAL,
                    Stretch::Normal,
                );
            }
            Arc::new(db)
        });
        let font = &description();
        let fonts = Fonts::new(|| DB.clone());
        let reads = |c: char| {
            let before = READS.load(Relaxed);
            let found = fonts.select_fallback(c, font, &[FontKey(0)]);
            (found, READS.load(Relaxed) - before)
        };
        let last = '\u{4E31}';
        // No face has it: all but the used one are read, once.
        assert_eq!(reads('\u{E000}'), (None, FACES - 1));
        assert_eq!(reads('\u{E000}'), (None, 0));
        // One has it: later it alone is read, in case its file is gone.
        assert_eq!(reads(last), (Some(FontKey(49)), FACES - 1));
        assert_eq!(reads(last), (Some(FontKey(49)), 1));
        // Whatever comes next, the other faces are read a few times in all.
        let before = READS.load(Relaxed);
        for c in '\u{F0000}'..'\u{F4000}' {
            assert_eq!(reads(c).0, None);
        }
        assert!(READS.load(Relaxed) - before <= (SEARCHES + 1) * FACES);
        assert_eq!(reads(last), (Some(FontKey(49)), 1));
    }

    #[test]
    fn svg_font_fallback_passes_over_a_font_file_that_is_gone() {
        static FILE: LazyLock<std::path::PathBuf> = LazyLock::new(|| {
            std::env::temp_dir().join(format!("nsh-svg-fallback-{}.ttf", std::process::id()))
        });
        static DB: LazyLock<Arc<Database>> = LazyLock::new(|| {
            let mut db = Database::new();
            let han = font_file(false, &[(0x4E00, 0x9FFF)]);
            std::fs::write(&*FILE, &han).unwrap();
            for source in [
                Source::Binary(Arc::new(font_file(false, &[(0x20, 0x7E)]))),
                Source::File(FILE.clone()),
                Source::Binary(Arc::new(han)),
            ] {
                add_face(
                    &mut db,
                    source,
                    Style::Normal,
                    Weight::NORMAL,
                    Stretch::Normal,
                );
            }
            Arc::new(db)
        });
        let font = &description();
        // One that remembers a search, and one that knows all characters.
        let few = Fonts::new(|| DB.clone());
        let many = Fonts::new(|| DB.clone());
        let find = |fonts: &Fonts, c| fonts.select_fallback(c, font, &[FontKey(0)]);
        assert_eq!(find(&few, '中'), Some(FontKey(1)));
        for c in ('\u{4E00}'..).take(20) {
            assert_eq!(find(&many, c), Some(FontKey(1)));
        }
        assert!(few.coverage.get().is_none() && many.coverage.get().is_some());
        std::fs::remove_file(&*FILE).unwrap();
        assert_eq!(find(&few, '中'), Some(FontKey(2)));
        assert_eq!(find(&many, '中'), Some(FontKey(2)));
        // Neither remembers a file that is away for a while as an empty one.
        let (few_late, many_late) = (Fonts::new(|| DB.clone()), Fonts::new(|| DB.clone()));
        assert_eq!(find(&few_late, '中'), Some(FontKey(2)));
        for c in ('\u{E000}'..).take(20).chain(['中']) {
            find(&many_late, c);
        }
        assert!(few_late.coverage.get().is_none() && many_late.coverage.get().is_some());
        std::fs::write(&*FILE, font_file(false, &[(0x4E00, 0x9FFF)])).unwrap();
        for fonts in [&few, &many, &few_late, &many_late] {
            assert_eq!(find(fonts, '中'), Some(FontKey(1)));
        }
        std::fs::remove_file(&*FILE).unwrap();
    }

    /// On this machine's fonts: text in scripts the preferred font lacks is
    /// drawn as usvg alone draws it.
    #[test]
    fn svg_font_fallback_draws_the_pixels_usvg_draws() {
        let mut doc = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300" font-size="14">"#,
        );
        let texts = [
            "中文地图",
            "漢字かな",
            "한국어",
            "مرحبا بالعالم",
            "שלום",
            "नमस्ते",
            "😀👍🏽👨‍👩‍👧",
            "a中b文c",
            "→⇒∀∑",
            "中\u{E999}文",
        ];
        for (i, text) in texts.iter().enumerate() {
            let y = 20 + 28 * i;
            for (x, attributes) in [
                (0, r#"font-family="Arial""#),
                (130, r#"font-family="serif" font-weight="700""#),
                (260, r#"font-family="monospace" font-style="italic""#),
            ] {
                doc += &format!(r#"<text x="{x}" y="{y}" {attributes}>{text}</text>"#);
            }
        }
        doc += "</svg>";
        let draw = |font: &dyn FontResolver| {
            let resolvers = usvg::Resolvers {
                font,
                ..super::super::resolvers(false)
            };
            let options = usvg::Options::default();
            let tree = super::super::parse_with(doc.as_bytes(), &options, &resolvers).unwrap();
            super::super::draw(&tree, 800.0, super::super::MAX_SIDE)
                .unwrap()
                .pixels
        };
        let usvg = FontdbResolver::new(|| super::super::SYSTEM_FONTS.clone());
        let fonts = Fonts::new(|| super::super::SYSTEM_FONTS.clone());
        assert!(draw(&fonts) == draw(&usvg), "the drawings differ");
    }
}
