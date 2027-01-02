//! What an app reads of the platform and of its own look: `platform`, the
//! environment's facts, the appearance, the theme and its tokens, the
//! performance monitor.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use nsh_core::{
    Op, Prop,
    platform::{ColorScheme, Environment, Idiom},
};
use nshs::{HostModule, Root, TsFunc};

use crate::{App, Shared};

/// A theme file that sets nothing: the default theme's tokens, which an app
/// built without a theme has.
pub(crate) const NO_THEME: &str = r#"{"cssVars":{}}"#;

/// The op laying the surface out from the right (`rtl`) or the left.
pub(crate) fn layout_direction(rtl: bool) -> Op {
    Op::SetProp {
        id: nsh_core::ROOT_ID,
        prop: Prop::LayoutDirection(rtl),
    }
}

impl App {
    /// What the platform reports changed: `colorScheme()` and the rest
    /// follow.
    pub fn set_environment(&mut self, env: &Environment) {
        let changed = {
            let mut s = self.shared.borrow_mut();
            let before = std::mem::replace(&mut s.env, *env);
            // The layout direction follows the user's language.
            if before.rtl != env.rtl {
                s.ops.push(layout_direction(env.rtl));
            }
            before != *env
        };
        if changed {
            self.environment_changed("environment");
        }
    }

    /// Whether the platform's performance monitor measures
    /// (`fpsEnabled()`).
    pub fn set_perf_monitor(&mut self, enabled: bool) {
        let changed =
            std::mem::replace(&mut self.shared.borrow_mut().perf_monitor, enabled) != enabled;
        if changed {
            self.environment_changed("monitor");
        }
    }

    /// What the performance monitor measured last (`perfStats()`; `None`
    /// while it does not measure).
    pub fn set_perf_stats(&mut self, stats: Option<&nsh_core::platform::PerfStats>) {
        let json = stats.map(|st| {
            serde_json::json!({
                "fps": st.fps,
                "refreshRate": st.refresh_rate,
                "dropped": st.dropped.0,
                "memory": st.memory,
            })
            .to_string()
        });
        let changed =
            std::mem::replace(&mut self.shared.borrow_mut().perf_stats, json.clone()) != json;
        if changed {
            self.environment_changed("monitor");
        }
    }

    /// The design tokens the core has (the app's theme's, the embedding
    /// app's over them): `token()` reads them.
    pub fn set_tokens(&mut self, tokens: Arc<nsh_core::element::Tokens>) {
        let changed = {
            let mut s = self.shared.borrow_mut();
            let changed = s.tokens.as_deref() != Some(&*tokens);
            s.tokens = Some(tokens);
            changed
        };
        if changed {
            self.environment_changed("tokens");
        }
    }

    /// The appearance set on the core (Rust's `set_color_scheme`):
    /// `colorScheme()` follows it.
    pub fn set_appearance(&mut self, appearance: nsh_core::platform::Appearance) {
        let changed =
            std::mem::replace(&mut self.shared.borrow_mut().appearance, appearance) != appearance;
        if changed {
            self.environment_changed("environment");
        }
    }

    /// What the user last gave the surface input with (`inputModality()`).
    pub fn set_input_modality(&mut self, modality: nsh_core::platform::InputModality) {
        let name = match modality {
            nsh_core::platform::InputModality::Keyboard => "keyboard",
            nsh_core::platform::InputModality::Pointer => "pointer",
        };
        let changed = self.shared.borrow_mut().input_modality.replace(name) != Some(name);
        if changed {
            self.environment_changed("modality");
        }
    }

    /// Tells the runtime that `what` of the environment changed (a signal of
    /// `runtime/nsh.ts`: `environment`, `tokens`, `monitor`, `modality`).
    fn environment_changed(&mut self, what: &str) {
        let Some(listener) = self.shared.borrow_mut().env_listener.take() else {
            return;
        };
        let result = listener.call(&mut self.vm, (what.to_owned(),));
        self.shared.borrow_mut().env_listener = Some(listener);
        self.settle(result);
    }
}

/// The functions of `native:nsh` for it.
pub(crate) fn natives(module: HostModule, shared: &Rc<RefCell<Shared>>) -> HostModule {
    let s = shared.clone();
    // Whether the platform shows a tab bar of the system's (`nsh/mobile`'s
    // `isAvailable`).
    let module = module.func("tabBarShown", move || {
        use nsh_core::platform::Os;
        let env = &s.borrow().env;
        matches!(env.os, Os::Ios | Os::Android) && env.tab_bar
    });
    // The app's orientations (`nsh/mobile`'s `setSupportedOrientations`),
    // unless one of `names` is none.
    let s = shared.clone();
    let module = module.func("setOrientations", move |names: Vec<String>| {
        use nsh_core::ModalConfig as M;
        let bits = names.iter().try_fold(0, |bits, name| {
            Some(
                bits | match name.as_str() {
                    "portrait" => M::PORTRAIT,
                    "portrait-upside-down" => M::PORTRAIT_UPSIDE_DOWN,
                    "landscape" => M::LANDSCAPE_LEFT | M::LANDSCAPE_RIGHT,
                    "landscape-left" => M::LANDSCAPE_LEFT,
                    "landscape-right" => M::LANDSCAPE_RIGHT,
                    _ => return None,
                },
            )
        });
        if let Some(bits) = bits {
            s.borrow_mut().ops.push(nsh_core::Op::SetProp {
                id: nsh_core::ROOT_ID,
                prop: nsh_core::Prop::Screen(nsh_core::ScreenProp::Orientations(bits)),
            });
        }
        bits.is_some()
    });
    let s = shared.clone();
    let module = module.func("platformJson", move || platform_json(&s.borrow().env));
    let s = shared.clone();
    let module = module.func("environmentJson", move || {
        let s = s.borrow();
        environment_json(&s.env, s.appearance)
    });
    let s = shared.clone();
    let module = module.func("colorScheme", move || {
        let s = s.borrow();
        match s.appearance.resolve(s.env.color_scheme) {
            ColorScheme::Light => "light",
            ColorScheme::Dark => "dark",
        }
        .to_owned()
    });
    // The system's accent color in the shade of the appearance `dark` or not
    // (`""`: none).
    let s = shared.clone();
    let module = module.func("accentIn", move |dark: bool| -> String {
        (s.borrow().env.accent_color).map_or_else(String::new, |color| {
            if dark { color.dark } else { color.light }.to_hex()
        })
    });
    // The design token `name` in the appearance `dark` or not, as JSON
    // (`null`: none).
    let s = shared.clone();
    let module = module.func("tokenJson", move |name: String, dark: bool| {
        use nsh_core::element::Token;
        let value = s.borrow().tokens.as_ref().and_then(|t| t.get(&name));
        match value {
            Some(Token::Color(c)) => {
                let c = nsh_core::Color::from(if dark { c.dark } else { c.light });
                serde_json::Value::from(format!("#{:08x}", c.0)).to_string()
            }
            Some(Token::Number(n)) => serde_json::Value::from(n).to_string(),
            Some(Token::Font(f)) => serde_json::Value::from(&*f).to_string(),
            _ => "null".to_owned(),
        }
    });
    // `setColorScheme`: the root's `appearance` (the core, the platform's
    // controls), and `colorScheme()` at once.
    let s = shared.clone();
    let module = module.func("setAppearance", move |name: String| -> bool {
        use nsh_core::platform::Appearance;
        let appearance = match name.as_str() {
            "system" => Appearance::System,
            "light" => Appearance::Light,
            "dark" => Appearance::Dark,
            _ => return false,
        };
        let mut s = s.borrow_mut();
        s.appearance = appearance;
        s.ops.push(Op::SetProp {
            id: nsh_core::ROOT_ID,
            prop: Prop::Appearance(appearance),
        });
        true
    });
    // `setFontScale`: the engine keeps it over what the platform reports
    // (`null`: the system's again); `fontScale()` reads it at once.
    let s = shared.clone();
    let module = module.func("setAppFontScale", move |scale: Option<f64>| {
        let scale = scale.map(|scale| scale as f32);
        let mut s = s.borrow_mut();
        if let Some(scale) = scale {
            s.env.font_scale = scale;
        }
        s.ops.push(Op::Rust(nsh_core::element::RustOp {
            call: 0,
            run: nsh_core::element::RustCall::Op(Box::new(move |_| {
                nsh_core::element::set_font_scale(scale);
                Ok(Box::new(()))
            })),
        }));
    });
    let s = shared.clone();
    let module = module.func("setSnapMargin", move |points: f64| {
        s.borrow_mut().ops.push(Op::SetProp {
            id: nsh_core::ROOT_ID,
            prop: Prop::SnapToWindowMargin(nsh_core::geometry::Points(points as f32)),
        });
    });
    // `setTheme`: the theme file `json` (`null`: the one the app was built
    // with), read whole or not at all; what it cannot read, else `""`.
    let s = shared.clone();
    let module = module.func("setAppTheme", move |json: Option<String>| -> String {
        let mut s = s.borrow_mut();
        let (json, tokens) = match json {
            None => {
                let json = s.built_theme.clone().unwrap_or_else(|| NO_THEME.to_owned());
                let tokens = s.theme.of(&json);
                (json, tokens)
            }
            Some(json) => match s.theme.checked(&json) {
                Some(Err(what)) => return what.to_string(),
                Some(Ok(tokens)) => (json, Some(tokens)),
                // No UI set reads themes: the core says so.
                None => (json, None),
            },
        };
        s.ops.push(Op::SetProp {
            id: nsh_core::ROOT_ID,
            prop: Prop::UiTheme(json.into()),
        });
        if let Some(tokens) = tokens {
            s.tokens = Some(Arc::new(tokens));
        }
        String::new()
    });
    let s = shared.clone();
    let module = module.func("appInfoJson", move || s.borrow().app_info.clone());
    let s = shared.clone();
    let module = module.func("inputModality", move || {
        s.borrow().input_modality.unwrap_or("").to_owned()
    });
    let s = shared.clone();
    let module = module.func("perfMonitor", move || s.borrow().perf_monitor);
    let s = shared.clone();
    let module = module.func("perfStatsJson", move || {
        s.borrow()
            .perf_stats
            .clone()
            .unwrap_or_else(|| "null".to_owned())
    });
    let s = shared.clone();
    let module = module.func("setPerfMonitor", move |enabled: bool| {
        s.borrow_mut().ops.push(Op::Command {
            id: nsh_core::ROOT_ID,
            command: nsh_core::Command::PerfMonitor(enabled),
        });
    });
    let s = shared.clone();
    let module = module.func("setPerfMonitorMode", move |mode: String| {
        let mode = match mode.as_str() {
            "collapsed" => nsh_core::FpsMode::Collapsed,
            "hidden" => nsh_core::FpsMode::Hidden,
            _ => nsh_core::FpsMode::Expanded,
        };
        s.borrow_mut().ops.push(Op::Command {
            id: nsh_core::ROOT_ID,
            command: nsh_core::Command::PerfMonitorMode(mode),
        });
    });
    let s = shared.clone();
    module.func(
        "setEnvironmentListener",
        move |cx: &mut nshs::HostCx, f: TsFunc<(String,), ()>| {
            s.borrow_mut().env_listener = Some(Root::new(cx, &f));
        },
    )
}

/// The environment's reactive facts `nsh.ts` reads (`windowSize()`,
/// `safeArea()`, ...), as JSON.
pub(crate) fn environment_json(
    env: &Environment,
    appearance: nsh_core::platform::Appearance,
) -> String {
    let edges = |e: &nsh_core::geometry::Edges<nsh_core::geometry::Points>| serde_json::json!({ "top": e.top.0, "right": e.right.0, "bottom": e.bottom.0, "left": e.left.0 });
    // (The system's accent, in the shade of the appearance shown.)
    let accent = env.accent_color.map(|color| {
        match appearance.resolve(env.color_scheme) {
            ColorScheme::Light => color.light,
            ColorScheme::Dark => color.dark,
        }
        .to_hex()
    });
    let regions: Vec<serde_json::Value> = env
        .reserved_regions
        .iter()
        .map(|r| {
            let b = r.bounds;
            serde_json::json!({
                "kind": r.kind.name(),
                "bounds": {
                    "origin": { "x": b.origin.x.0, "y": b.origin.y.0 },
                    "size": { "width": b.size.width.0, "height": b.size.height.0 },
                },
            })
        })
        .collect();
    let settings = &env.locale_settings;
    let languages: Vec<String> = (settings.languages.iter())
        .map(|l| l.as_str().to_owned())
        .collect();
    let network = &env.network;
    serde_json::json!({
        "accentColor": accent,
        "reservedRegions": regions,
        "localeSettings": {
            "languages": languages,
            "timeZone": settings.time_zone.as_str(),
            "hourCycle": settings.hour_cycle.name(),
            "shortDatePattern": settings.short_date_pattern.as_str(),
            "firstDayOfWeek": settings.first_day_of_week.number(),
            "measurementSystem": settings.measurement_system.name(),
            "temperatureUnit": settings.temperature_unit.name(),
        },
        "network": {
            "online": network.online(),
            "kind": network.kind.name(),
            "expensive": network.expensive,
            "constrained": network.constrained,
            "cellularData": network.cellular_data.name(),
        },
        "wakeCount": env.wake_count,
        "shaders": env.shaders,
        "window": { "width": shortest(env.window.width.0), "height": shortest(env.window.height.0) },
        "safeArea": edges(&env.safe_area),
        "keyboard": { "height": shortest(env.keyboard_height.0), "duration": env.keyboard_duration },
        "fontScale": shortest(env.font_scale),
        "pixelRatio": shortest(env.pixel_ratio),
        "locale": env.locale.to_string(),
        "horizontalSizeClass": env.horizontal_size_class().name(),
        "verticalSizeClass": env.vertical_size_class().name(),
        "screenReader": env.screen_reader,
        "lifecycle": env.lifecycle.name(),
    })
    .to_string()
}

/// `v` as the number its shortest digits say (1.3, not 1.2999999523162842).
pub(crate) fn shortest(v: f32) -> f64 {
    v.to_string().parse().unwrap_or(f64::from(v))
}

/// `platform`'s facts, as JSON (nsh-js's `platform`).
pub(crate) fn platform_json(env: &Environment) -> String {
    let (major, minor) = env.os_version;
    let version = if env.os == nsh_core::platform::Os::Android {
        major.to_string()
    } else {
        format!("{major}.{minor}")
    };
    let idiom = match env.reported_idiom() {
        Idiom::Phone => "phone",
        Idiom::Pad => "pad",
        Idiom::Mac => "mac",
        Idiom::Tv => "tv",
        Idiom::Desktop => "desktop",
        Idiom::Terminal => "terminal",
    };
    serde_json::json!({
        "name": env.platform_name(),
        "os": env.os.name(),
        "version": version,
        "idiom": idiom,
        "desktop": env.desktop(),
        "catalyst": env.os.is_catalyst(),
    })
    .to_string()
}
