//! `nsh`'s `runtimeInfo`: which NSH runtime runs the app, and on which JS
//! engine. The engine that starts the app says so ([`RuntimeInfo::js`]), so
//! it is what runs, whatever the command that built the app was told.

use crate::element::{JsObject, PropEnum, engine_context, module};

/// A JS engine that runs apps. More may come: handle a name you do not
/// know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PropEnum)]
#[non_exhaustive]
pub enum JsEngine {
    /// QuickJS, the default.
    #[prop(rename = "quickjs")]
    QuickJs,
    /// nshs, which compiles the app's TypeScript ahead (experimental).
    Nshs,
    /// The browser's own engine, on the web.
    Browser,
}

/// The runtime that runs the app (`runtimeInfo()`).
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[non_exhaustive]
pub struct RuntimeInfo {
    /// The version of the NSH runtime.
    pub version: String,
    /// The JS engine that runs the app's code; `null` in an app without
    /// any.
    #[prop(nullable)]
    pub engine: Option<JsEngine>,
    /// The JS engine's own version; `null` where it is not known: in
    /// browsers.
    #[prop(nullable)]
    pub engine_version: Option<String>,
}

impl Default for RuntimeInfo {
    /// This runtime, without a JS engine.
    fn default() -> Self {
        RuntimeInfo {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            engine: None,
            engine_version: None,
        }
    }
}

impl RuntimeInfo {
    /// This runtime with the JS engine that runs the app, for the engine's
    /// context ([`crate::element::EngineContext::with`]).
    #[doc(hidden)]
    pub fn js(engine: JsEngine, engine_version: Option<String>) -> Self {
        RuntimeInfo {
            engine: Some(engine),
            engine_version,
            ..RuntimeInfo::default()
        }
    }
}

/// The runtime that runs the app (TS: `runtimeInfo()`): the version of NSH,
/// and the JS engine with its version (`None` in an app in Rust alone).
///
/// It reads in components and in native module functions, on the engine's
/// thread and in the work it gives to [`crate::element::blocking`]; other
/// threads know no engine.
///
/// ```ignore
/// let runtime = runtime_info();
/// log::info!("NSH {} on {:?}", runtime.version, runtime.engine);
/// ```
pub fn runtime_info() -> RuntimeInfo {
    engine_context::<RuntimeInfo>().map_or_else(RuntimeInfo::default, |info| (*info).clone())
}

/// The runtime that runs the app.
#[module]
pub(crate) struct Runtime;

#[module(flat)]
impl Runtime {
    /// The runtime that runs the app: the version of NSH, and the JS engine
    /// with its version. It says what runs the app now, whichever command
    /// built or started it: name it in bug reports and logs. `appInfo()`
    /// reports the app's own version.
    pub(crate) fn runtime_info() -> RuntimeInfo {
        runtime_info()
    }
}

#[cfg(test)]
mod tests {
    use super::{JsEngine, RuntimeInfo, runtime_info};
    use crate::element::EngineContext;

    #[test]
    fn runtime_info_follows_the_entered_engine() {
        assert_eq!(runtime_info(), RuntimeInfo::default());
        let info = RuntimeInfo::js(JsEngine::Nshs, Some("1.2.3".to_owned()));
        {
            let _entered = EngineContext::default().with(info.clone()).enter();
            assert_eq!(runtime_info(), info);
        }
        assert_eq!(runtime_info().engine, None);
    }
}
