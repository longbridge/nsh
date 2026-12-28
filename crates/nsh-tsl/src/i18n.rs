//! `nsh/i18n` (`runtime/i18n.ts`): the app's translations and the language
//! it shows, as nsh-js's `i18n`. What the app ships (its `locales/`, the
//! data of its languages and time zones) is read with it
//! ([`crate::manifest`]) and taken in before its code runs.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use nsh_core::{
    Op,
    element::{RustCall, RustOp},
    i18n::Translations,
};
use ts_lite::{HostError, HostModule};

use crate::Shared;

type Texts = HashMap<String, HashMap<String, String>>;

/// The op running `run` in the core.
fn core_op(run: impl FnOnce(&mut nsh_core::element::ModuleCx) + Send + 'static) -> Op {
    Op::Rust(RustOp {
        call: 0,
        run: RustCall::Op(Box::new(move |module| {
            run(module);
            Ok(Box::new(()))
        })),
    })
}

/// Takes in `json`: `{"translations": {...}, "languages": {...},
/// "zones": [...]}`, as `nsh_i18n::bundle_json` writes it. The core gets
/// the translations too (its components' `t!`).
pub(crate) fn setup(shared: &Rc<RefCell<Shared>>, json: &str) {
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct Bundle {
        translations: Texts,
        languages: serde_json::Map<String, serde_json::Value>,
        zones: Vec<serde_json::Value>,
    }
    let bundle: Bundle = match serde_json::from_str(json) {
        Ok(bundle) => bundle,
        Err(e) => {
            log::warn!("locales: {e}");
            return;
        }
    };
    let mut s = shared.borrow_mut();
    (s.intl.borrow_mut()).add(bundle.languages, bundle.zones);
    let translations = Translations::from_map(bundle.translations);
    s.translations = translations.clone();
    s.ops
        .push(core_op(move |module| module.set_translations(translations)));
}

/// The host functions of `runtime/i18n.ts`.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let module = HostModule::new("native:nsh-i18n");
    let s = shared.clone();
    let module = module.func("setup", move |json: String| setup(&s, &json));
    // `t`: the text of `key` in `locale` (`null`: the first of the user's
    // languages the app has, else its locale), `args` (names and values in
    // turn) in it.
    let s = shared.clone();
    let module = module.func(
        "translate",
        move |key: String, args: Vec<String>, locale: Option<String>| -> String {
            let s = s.borrow();
            let locale = locale.unwrap_or_else(|| {
                (s.translations.pick(s.env.locale_settings.languages.iter()))
                    .unwrap_or(s.env.locale)
                    .to_string()
            });
            let args: Vec<(&str, String)> = args
                .as_chunks::<2>()
                .0
                .iter()
                .map(|[name, value]| (name.as_str(), value.clone()))
                .collect();
            s.translations.translate(&locale, &key, &args)
        },
    );
    // `setLocale`: at once here, and kept by the engine over what the
    // platform reports (`null`: the user's again).
    let s = shared.clone();
    let module = module.func(
        "showLocale",
        move |tag: Option<String>| -> Result<(), HostError> {
            let locale = match tag {
                None => None,
                Some(tag) => Some(nsh_core::platform::Locale::parse(&tag).ok_or_else(|| {
                    HostError::range_error(
                        "setLocale: expected a BCP 47 language tag (\"zh-CN\") or null",
                    )
                })?),
            };
            let mut s = s.borrow_mut();
            if let Some(locale) = locale
                && s.env.locale != locale
            {
                s.env.locale = locale;
                s.env.locale_settings.languages =
                    s.env.locale_settings.languages.preferring(locale);
            }
            s.ops.push(core_op(move |module| module.set_locale(locale)));
            Ok(())
        },
    );
    let s = shared.clone();
    let module = module.func("locales", move || -> Vec<String> {
        s.borrow().translations.locales().to_vec()
    });
    let s = shared.clone();
    module.func("extend", move |json: String| {
        let texts: Texts = serde_json::from_str(&json).unwrap_or_default();
        let mut s = s.borrow_mut();
        s.translations = s.translations.extend(texts.clone());
        s.ops
            .push(core_op(move |module| module.add_translations(texts)));
    })
}
