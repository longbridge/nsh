//! What an app brings besides its code: its translations (`nsh/i18n`), the
//! languages and time zones of `Intl`, its `nsh.json`; with the source on
//! disk, and compiled into a package that needs none of it. And
//! `nativeModule`, the embedding app's sets by name.

use nsh_core::{Op, element::Registry, prelude::*};

/// A price.
#[class]
pub struct Price {
    amount: f64,
}

#[class]
impl Price {
    /// A price of `amount`.
    pub fn new(amount: f64) -> Self {
        Price { amount }
    }

    /// Its amount.
    #[getter]
    pub fn amount(&self) -> f64 {
        self.amount
    }
}

/// Prices.
#[module]
pub struct Prices;

#[module]
impl Prices {
    /// Half of `n`.
    pub fn half(n: f64) -> f64 {
        n / 2.0
    }
}

/// Counts.
#[module]
pub struct Counts;

#[module]
impl Counts {
    /// Twice `n`.
    pub fn double(n: f64) -> f64 {
        n * 2.0
    }
}

fn sets() -> [Registry; 1] {
    let mut registry = Registry::ui_set("test/shop");
    registry
        .class::<Price>()
        .module::<Prices>()
        .module::<Counts>();
    [registry]
}

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/i18n");

fn text_of(app: &mut nsh_nshs::App) -> String {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops.iter()
        .find_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } if text.contains('\n') => {
                Some(text.clone())
            }
            _ => None,
        })
        .expect("the text")
}

const SHOWN: &str = r##"I18n 1.2.3
en,zh-CN
effect Hello, Ann en-US
3 items | 你好，B | en-US.nothing.there
1,234,567.891 1.234.567,891
-12,50 €
Saturday, December 26, 2026 at 3:05:09 PM EST
2026年12月27日星期日 01:35:09 GMT+5:30
Samstag, 26. Dezember
month=Dec,literal= ,day=26
a、b或c
morgen
aäz -1
de-CH 1
RangeError: Invalid time zone specified: Nowhere/Town (nsh knows the device's zone, UTC, offsets such as +08:00 and the zones nsh.json's timeZones lists)
RangeError: Incorrect locale information provided: not a tag
effect 你好，Ann zh-CN
now zh-CN ¥1,234.50
effect 你好，Ann zh-CN
再见 さようなら en,ja,zh-CN
RangeError: setLocale: expected a BCP 47 language tag ("zh-CN") or null
42 2.5 7 true
ReferenceError: nativeModule: nothing is registered under "test/none"; the embedding app registers its functions as a UI set of that name (`Registry::ui_set("test/none")` in its engines' UI sets)
"##;

fn options(sets: &[Registry]) -> nsh_nshs::Options<'_> {
    nsh_nshs::Options {
        ui_sets: sets,
        ..Default::default()
    }
}

#[test]
fn an_app_has_its_languages() {
    let path = format!("{DIR}/App.tsx");
    let source = std::fs::read_to_string(&path).unwrap();
    let sets = sets();
    let mut app = nsh_nshs::App::start_options(&path, &source, options(&sets)).unwrap();
    assert_shown(&text_of(&mut app));
}

fn assert_shown(shown: &str) {
    assert!(shown == SHOWN.trim_end(), "{shown}");
}

/// Compiled whole, the app needs none of its files.
#[test]
fn a_package_runs_without_its_files() {
    let dir = std::env::temp_dir().join(format!("nsh-nshs-package-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("locales")).unwrap();
    for file in ["App.tsx", "nsh.json", "locales/en.yml", "locales/zh-CN.yml"] {
        std::fs::copy(format!("{DIR}/{file}"), dir.join(file)).unwrap();
    }
    let path = dir.join("App.tsx").to_string_lossy().replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let sets = sets();
    let package = nsh_nshs::App::package(&path, &source, &sets, None).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();

    let bytes = package.to_bytes();
    assert!(nsh_nshs::Package::from_bytes(&bytes[1..]).is_none());
    let package = nsh_nshs::Package::from_bytes(&bytes[..]).unwrap();
    let mut app = nsh_nshs::App::start_package(&package, options(&sets)).unwrap();
    assert_shown(&text_of(&mut app));
}
