//! Test-only: a native component that shows a mini app in an [`AppView`] of
//! its own, for the instrumentation of `run.py`.
#![cfg(target_os = "android")]

use std::{
    path::PathBuf,
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

use nsh::{
    AppView, Bundle, ComponentContext, Components, NativeComponent, SurfaceOptions,
    jni::{
        JNIEnv,
        objects::{GlobalRef, JClass},
        sys::{jboolean, jint},
    },
};
use nsh_core::{
    JsonValue,
    geometry::{Edges, px},
};

/// How often the mini app said it still runs.
static TICKS: AtomicUsize = AtomicUsize::new(0);

struct MiniApp {
    app: AppView,
}

impl MiniApp {
    fn new(context: &ComponentContext) -> MiniApp {
        let options = SurfaceOptions::default();
        options.host.handle("greet", |call| {
            let name = call.data()["name"].as_str().unwrap_or_default();
            let greeting = format!("hello {name}, from Rust");
            call.resolve(greeting.into());
        });
        let outer = context.clone();
        options.host.handle("greeted", move |mut call| {
            outer.emit("greeted", call.take_data());
        });
        options.host.handle("tick", |_| {
            TICKS.fetch_add(1, Ordering::Relaxed);
        });
        let app = context
            .with_env(|env| {
                let app = AppView::new(env, context.android_context().as_obj(), options)?;
                app.set_font_scale(env, Some(1.5))?;
                let insets = Edges {
                    bottom: px(24.),
                    ..Edges::default()
                };
                app.set_additional_safe_area_insets(env, insets)?;
                Ok(app)
            })
            .expect("an AppView");
        app.set_theme_overrides(Some(
            r##"{ "cssVars": { "light": { "primary": "#1d4ed8" } } }"##,
        ))
        .expect("a theme");
        MiniApp { app }
    }
}

impl NativeComponent for MiniApp {
    fn view(&self) -> &GlobalRef {
        self.app.view()
    }

    fn set_prop(&mut self, env: &mut JNIEnv<'_>, name: &str, value: Option<&JsonValue>) {
        let text = value.and_then(JsonValue::as_str);
        match name {
            "locale" => {
                let locale = text.and_then(nsh::Locale::parse);
                self.app.set_locale(env, locale).expect("a locale");
            }
            "bundle" => {
                let path = PathBuf::from(text.unwrap_or_default());
                self.app.load(Bundle::read(&path).expect("a bundle"));
            }
            _ => {}
        }
    }
}

nsh::components!(|components: &Components| {
    components.register(
        "test.mini-app",
        Rc::new(|context: ComponentContext| -> Box<dyn NativeComponent> {
            Box::new(MiniApp::new(&context))
        }),
    );
});

#[unsafe(no_mangle)]
extern "system" fn Java_com_longbridge_nsh_AppViewRegression_ticks(
    _: JNIEnv<'_>,
    _: JClass<'_>,
) -> jint {
    TICKS.load(Ordering::Relaxed) as jint
}

/// A Java caller of the app's Rust proxy must get null on either failure,
/// and the same proxy must still answer the next call.
#[unsafe(no_mangle)]
extern "system" fn Java_com_longbridge_nsh_AppViewRegression_proxyCalls(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
) -> jboolean {
    let calls = AtomicUsize::new(0);
    let proxy = nsh::proxy::implement(
        &mut env,
        &["java.util.concurrent.Callable"],
        move |env, _, _| {
            let value = env.new_global_ref(env.new_string("ok")?)?;
            let call = calls.fetch_add(1, Ordering::Relaxed);
            if call < 2 {
                env.throw_new("java/lang/IllegalStateException", "from the proxy")?;
                if call == 0 {
                    panic!("handler panicked with a pending exception");
                }
            }
            Ok(Some(value))
        },
    );
    let Ok(proxy) = proxy else { return 0 };
    for expect_null in [true, true, false] {
        let result = env.call_method(proxy.as_obj(), "call", "()Ljava/lang/Object;", &[]);
        if !result
            .and_then(|value| value.l())
            .is_ok_and(|value| value.is_null() == expect_null)
        {
            return 0;
        }
    }
    1
}
