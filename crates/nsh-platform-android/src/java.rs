//! Cached Java classes and method ids.
//!
//! Classes are looked up once in `JNI_OnLoad`: threads created by Rust (the
//! engine thread) only see the system class loader, which cannot find the
//! app's classes.

use std::{borrow::Cow, sync::OnceLock};

use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JClass, JMethodID, JObject, JStaticMethodID, JValue},
    signature::ReturnType,
};

/// Everything Rust calls in Java.
pub(crate) struct Java {
    pub(crate) vm: JavaVM,
    /// `com.longbridge.nsh.TextLayouts`: text typesetting (engine thread).
    pub(crate) text: GlobalRef,
    pub(crate) text_prepare: JStaticMethodID,
    pub(crate) text_measure: JStaticMethodID,
    pub(crate) text_layout: JStaticMethodID,
    pub(crate) text_lines: JStaticMethodID,
    pub(crate) text_attachments: JStaticMethodID,
    pub(crate) text_hit_test: JStaticMethodID,
    pub(crate) text_caret_rect: JStaticMethodID,
    pub(crate) text_range_rects: JStaticMethodID,
    pub(crate) text_register_font: JStaticMethodID,
    pub(crate) text_word_at: JStaticMethodID,
    /// `com.longbridge.nsh.Net`: HTTP (any thread).
    pub(crate) net: GlobalRef,
    pub(crate) net_fetch: JStaticMethodID,
    pub(crate) net_send: JStaticMethodID,
    pub(crate) net_finish: JStaticMethodID,
    pub(crate) net_pause: JStaticMethodID,
    pub(crate) net_cancel: JStaticMethodID,
    /// `com.longbridge.nsh.Permissions`: runtime permissions (any thread;
    /// a request asks on the UI thread).
    pub(crate) permissions: GlobalRef,
    pub(crate) permissions_states: JStaticMethodID,
    pub(crate) permissions_request: JStaticMethodID,
    /// `com.longbridge.nsh.Activities`: activities started for a result
    /// (any thread; they start on the UI thread).
    pub(crate) activities: GlobalRef,
    pub(crate) activities_start: JStaticMethodID,
    pub(crate) activities_can_start: JStaticMethodID,
    pub(crate) activities_output_file: JStaticMethodID,
    pub(crate) activities_content_uri: JStaticMethodID,
    /// `com.longbridge.nsh.Picker`: the decoding and encoding of the
    /// picker's image preparation (any thread).
    pub(crate) picker: GlobalRef,
    pub(crate) picker_probe: JStaticMethodID,
    pub(crate) picker_encode: JStaticMethodID,
    /// `com.longbridge.nsh.NativeProxy`: Java interfaces implemented in
    /// Rust ([`crate::proxy`]; any thread).
    pub(crate) proxy: GlobalRef,
    pub(crate) proxy_create: JStaticMethodID,
    /// `com.longbridge.nsh.NativeReceiver`: broadcasts received in Rust
    /// ([`crate::receiver`]; any thread).
    pub(crate) receiver: GlobalRef,
    pub(crate) receiver_register: JStaticMethodID,
    pub(crate) receiver_unregister: JStaticMethodID,
    /// `com.longbridge.nsh.NshView` instance methods.
    pub(crate) view_submit: JMethodID,
    pub(crate) view_report_error: JMethodID,
    pub(crate) view_read_asset: JMethodID,
    pub(crate) view_request_frame: JMethodID,
    /// `runMainThreadTasks()`: posts `Native.runMainThreadTasks` to the UI
    /// thread, after the batches before it.
    pub(crate) view_run_main_thread_tasks: JMethodID,
    /// `keyboardSettled()`: posts the keyboard's settling to the UI thread,
    /// after the batches before it.
    pub(crate) view_keyboard_settled: JMethodID,
    /// `nativeView(int)`: the view of a node, or null (UI thread;
    /// [`crate::native_view`]).
    pub(crate) view_native_view: JMethodID,
    /// `presentingActivity()`: the activity the view shows in, or null
    /// (UI thread; [`crate::presenting_activity`]).
    pub(crate) view_presenting_activity: JMethodID,
    /// `shaderFrame(int, ByteBuffer, int, int, boolean, float)`: a shader
    /// view's new frame, whether it replaces the view's children and the
    /// pixels it overflows by (UI thread).
    pub(crate) view_shader_frame: JMethodID,
    /// `shadersInSight(int[])`: which of these shader views can be seen
    /// (UI thread).
    pub(crate) view_shaders_in_sight: JMethodID,
    /// `gpuReady()`: asks for a frame on the UI thread, for a GPU view's
    /// renderer that has frames or events while none is asked for (any
    /// thread; [`crate::gpu`]).
    pub(crate) view_gpu_ready: JMethodID,
    pub(crate) view_app_stopped: JMethodID,
    pub(crate) view_host_message: JMethodID,
    pub(crate) view_open_url_message: JMethodID,
    #[cfg_attr(not(feature = "dev"), allow(dead_code))]
    pub(crate) view_dev_status: JMethodID,
    #[cfg_attr(not(feature = "dev"), allow(dead_code))]
    pub(crate) view_dev_error: JMethodID,
    /// `com.longbridge.nsh.TestAgent`: the test agent's platform part
    /// (any thread; it does its work on the UI thread).
    #[cfg(feature = "dev")]
    pub(crate) test_agent: GlobalRef,
    /// `java.lang.Class` and `Class.forName(String, boolean, ClassLoader)`:
    /// class lookup through the application's class loader on any thread
    /// ([`crate::find_class`]).
    pub(crate) java_class: GlobalRef,
    pub(crate) class_for_name: JStaticMethodID,
    /// `NshView.class.getClassLoader()`: cached in `JNI_OnLoad` so
    /// [`crate::class_loader`] and [`crate::find_class`] work on any thread
    /// once `libnsh.so` is loaded (superseded by `Application.getClassLoader()`
    /// once [`crate::context::init`] runs, if they differ).
    pub(crate) class_loader: GlobalRef,
}

static JAVA: OnceLock<Java> = OnceLock::new();
/// `Application.getClassLoader()`, stored when it differs from
/// `NshView.class.getClassLoader()`.
static APP_CLASS_LOADER: OnceLock<GlobalRef> = OnceLock::new();

/// The cached classes; panics before `JNI_OnLoad`.
pub(crate) fn java() -> &'static Java {
    JAVA.get()
        .expect("libnsh loaded through System.loadLibrary")
}

pub(crate) fn init(vm: JavaVM) -> jni::errors::Result<()> {
    let mut env = vm.get_env()?;
    let class = |env: &mut JNIEnv<'_>, name: &str| -> jni::errors::Result<GlobalRef> {
        let class = env.find_class(name)?;
        let global = non_null_global_ref(env, &class, "cached Java class");
        let _ = env.delete_local_ref(class);
        global
    };
    let text = class(&mut env, "com/longbridge/nsh/TextLayouts")?;
    let net = class(&mut env, "com/longbridge/nsh/Net")?;
    let view = class(&mut env, "com/longbridge/nsh/NshView")?;
    let java_class = class(&mut env, "java/lang/Class")?;
    let java_class_ref: &JClass<'_> = java_class.as_obj().into();
    let class_loader = {
        let loader = env
            .call_method(
                view.as_obj(),
                "getClassLoader",
                "()Ljava/lang/ClassLoader;",
                &[],
            )?
            .l()?;
        let global = non_null_global_ref(&env, &loader, "nsh class loader");
        let _ = env.delete_local_ref(loader);
        global?
    };
    let permissions = class(&mut env, "com/longbridge/nsh/Permissions")?;
    let text_class: &JClass<'_> = text.as_obj().into();
    let net_class: &JClass<'_> = net.as_obj().into();
    let permissions_class: &JClass<'_> = permissions.as_obj().into();
    let activities = class(&mut env, "com/longbridge/nsh/Activities")?;
    let activities_class: &JClass<'_> = activities.as_obj().into();
    let picker = class(&mut env, "com/longbridge/nsh/Picker")?;
    let picker_class: &JClass<'_> = picker.as_obj().into();
    let proxy = class(&mut env, "com/longbridge/nsh/NativeProxy")?;
    let proxy_class: &JClass<'_> = proxy.as_obj().into();
    let receiver = class(&mut env, "com/longbridge/nsh/NativeReceiver")?;
    let receiver_class: &JClass<'_> = receiver.as_obj().into();
    let view_class: &JClass<'_> = view.as_obj().into();
    let java = Java {
        text_prepare: env.get_static_method_id(
            text_class,
            "prepare",
            "(Ljava/lang/String;[I[F[Ljava/lang/String;IIIFFIFFF[FLjava/lang/String;IZFF)Ljava/lang/Object;",
        )?,
        text_measure: env.get_static_method_id(text_class, "measure", "(Ljava/lang/Object;F)J")?,
        text_layout: env.get_static_method_id(
            text_class,
            "layout",
            "(Ljava/lang/Object;FF)Ljava/lang/Object;",
        )?,
        text_lines: env.get_static_method_id(text_class, "lines", "(Ljava/lang/Object;F)[F")?,
        text_attachments: env.get_static_method_id(
            text_class,
            "attachments",
            "(Ljava/lang/Object;F)[F",
        )?,
        text_hit_test: env.get_static_method_id(
            text_class,
            "hitTest",
            "(Ljava/lang/Object;FFF)J",
        )?,
        text_caret_rect: env.get_static_method_id(
            text_class,
            "caretRect",
            "(Ljava/lang/Object;IZF)[F",
        )?,
        text_range_rects: env.get_static_method_id(
            text_class,
            "rangeRects",
            "(Ljava/lang/Object;IIF)[F",
        )?,
        text_register_font: env.get_static_method_id(
            text_class,
            "registerFont",
            "(Ljava/lang/String;[BIIZ)Ljava/lang/String;",
        )?,
        text_word_at: env.get_static_method_id(text_class, "wordAt", "(Ljava/lang/String;I)J")?,
        net_fetch: env.get_static_method_id(
            net_class,
            "fetch",
            "(JLjava/lang/String;Ljava/lang/String;[Ljava/lang/String;[BZZ)V",
        )?,
        net_send: env.get_static_method_id(net_class, "send", "(J[B)V")?,
        net_finish: env.get_static_method_id(net_class, "finish", "(J)V")?,
        net_pause: env.get_static_method_id(net_class, "pause", "(JZ)V")?,
        net_cancel: env.get_static_method_id(net_class, "cancel", "(J)V")?,
        permissions_states: env.get_static_method_id(
            permissions_class,
            "states",
            "([Ljava/lang/String;)[Ljava/lang/String;",
        )?,
        permissions_request: env.get_static_method_id(
            permissions_class,
            "request",
            "([Ljava/lang/String;J)V",
        )?,
        activities_start: env.get_static_method_id(
            activities_class,
            "start",
            "(Landroid/content/Intent;J)V",
        )?,
        activities_can_start: env.get_static_method_id(
            activities_class,
            "canStart",
            "(Landroid/content/Intent;)Z",
        )?,
        activities_output_file: env.get_static_method_id(
            activities_class,
            "outputFile",
            "(Ljava/lang/String;)[Ljava/lang/Object;",
        )?,
        activities_content_uri: env.get_static_method_id(
            activities_class,
            "contentUri",
            "(Ljava/lang/String;)[Ljava/lang/Object;",
        )?,
        picker_probe: env.get_static_method_id(picker_class, "probe", "([B)[Ljava/lang/Object;")?,
        picker_encode: env.get_static_method_id(
            picker_class,
            "encode",
            "([BIIIZF)[Ljava/lang/Object;",
        )?,
        proxy_create: env.get_static_method_id(
            proxy_class,
            "create",
            "([Ljava/lang/String;J)Ljava/lang/Object;",
        )?,
        receiver_register: env.get_static_method_id(
            receiver_class,
            "register",
            "(Ljava/lang/String;J)Ljava/lang/Object;",
        )?,
        receiver_unregister: env.get_static_method_id(
            receiver_class,
            "unregister",
            "(Ljava/lang/Object;)V",
        )?,
        view_submit: env.get_method_id(view_class, "submit", "([B[Ljava/lang/Object;J)V")?,
        view_report_error: env.get_method_id(view_class, "reportError", "(Ljava/lang/String;)V")?,
        view_read_asset: env.get_method_id(view_class, "readAsset", "(Ljava/lang/String;)[B")?,
        view_request_frame: env.get_method_id(view_class, "requestJsFrame", "()V")?,
        view_run_main_thread_tasks: env.get_method_id(view_class, "runMainThreadTasks", "()V")?,
        view_keyboard_settled: env.get_method_id(view_class, "keyboardSettled", "()V")?,
        view_native_view: env.get_method_id(view_class, "nativeView", "(I)Landroid/view/View;")?,
        view_presenting_activity: env.get_method_id(
            view_class,
            "presentingActivity",
            "()Landroid/app/Activity;",
        )?,
        view_shader_frame: env.get_method_id(
            view_class,
            "shaderFrame",
            "(ILjava/nio/ByteBuffer;IIZF)V",
        )?,
        view_shaders_in_sight: env.get_method_id(view_class, "shadersInSight", "([I)[Z")?,
        view_gpu_ready: env.get_method_id(view_class, "gpuReady", "()V")?,
        view_app_stopped: env.get_method_id(view_class, "appStopped", "()V")?,
        view_host_message: env.get_method_id(
            view_class,
            "hostMessage",
            "(Ljava/lang/String;Ljava/lang/String;J)V",
        )?,
        view_open_url_message: env.get_method_id(
            view_class,
            "openUrlMessage",
            "(Ljava/lang/String;J)V",
        )?,
        view_dev_status: env.get_method_id(view_class, "devStatus", "(Ljava/lang/String;)V")?,
        view_dev_error: env.get_method_id(
            view_class,
            "devError",
            "(Ljava/lang/String;Ljava/lang/String;Z)V",
        )?,
        #[cfg(feature = "dev")]
        test_agent: class(&mut env, "com/longbridge/nsh/TestAgent")?,
        class_for_name: env.get_static_method_id(
            java_class_ref,
            "forName",
            "(Ljava/lang/String;ZLjava/lang/ClassLoader;)Ljava/lang/Class;",
        )?,
        java_class,
        class_loader,
        text,
        net,
        permissions,
        activities,
        picker,
        proxy,
        receiver,
        vm,
    };
    let _ = JAVA.set(java);
    Ok(())
}

/// Runs `f` with the JNI env of the current thread (attaching it for good:
/// the engine thread calls into Java all the time), inside a local frame so
/// local references never pile up on long-lived native threads.
pub(crate) fn with_env<R: Default>(f: impl FnOnce(&mut JNIEnv<'_>) -> jni::errors::Result<R>) -> R {
    try_with_env(f).unwrap_or_else(|err| {
        log::error!("JNI call failed: {err}");
        R::default()
    })
}

/// Promotes `obj` to a `GlobalRef`, rejecting null input and null global refs.
fn non_null_global_ref(
    env: &JNIEnv<'_>,
    obj: &JObject<'_>,
    what: &'static str,
) -> jni::errors::Result<GlobalRef> {
    if obj.is_null() {
        return Err(jni::errors::Error::NullPtr(what));
    }
    let global = env.new_global_ref(obj)?;
    if global.as_obj().is_null() {
        return Err(jni::errors::Error::NullPtr(what));
    }
    Ok(global)
}

/// Runs `f` with the current thread's JNI env (attaching the thread to the
/// VM for good), inside a local frame: its result, or why it failed. A
/// Java exception is described to the log and cleared, so later calls work.
pub(crate) fn try_with_env<R>(
    f: impl FnOnce(&mut JNIEnv<'_>) -> jni::errors::Result<R>,
) -> jni::errors::Result<R> {
    let Some(java) = JAVA.get() else {
        return Err(jni::errors::Error::NullPtr("nsh JNI state not initialized"));
    };
    let mut env = java.vm.attach_current_thread_permanently()?;
    let result = env.with_local_frame(32, |env| f(env));
    // Whatever `f` returned: a call that failed and was mapped to `Ok` by
    // the caller still leaves its exception pending on this thread.
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    result
}

/// Caches `application`'s `ClassLoader` when it differs from the loader that
/// loaded `NshView` (for example, a custom `Application` subclass or split
/// loader). Called once from [`crate::context::init`].
pub(crate) fn cache_application_class_loader(env: &mut JNIEnv<'_>, application: &JObject<'_>) {
    if application.is_null() {
        return;
    }
    let loader = env
        .call_method(
            application,
            "getClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )
        .and_then(|value| value.l());
    let loader = match loader {
        Ok(loader) if !loader.is_null() => loader,
        Ok(_) => return,
        Err(err) => {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_describe();
                let _ = env.exception_clear();
            }
            log::warn!("nsh: cannot read Application ClassLoader: {err}");
            return;
        }
    };
    let same = JAVA.get().is_some_and(|java| {
        env.is_same_object(&loader, java.class_loader.as_obj())
            .unwrap_or(false)
    });
    if !same {
        match non_null_global_ref(env, &loader, "application class loader") {
            Ok(global) => {
                let _ = APP_CLASS_LOADER.set(global);
            }
            Err(err) => {
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_describe();
                    let _ = env.exception_clear();
                }
                log::warn!("nsh: cannot cache Application ClassLoader: {err}");
            }
        }
    }
    let _ = env.delete_local_ref(loader);
}

/// The cached application `ClassLoader` (`Application.getClassLoader()` once
/// [`crate::context::init`] has run and differs, else
/// `NshView.class.getClassLoader()` cached in `JNI_OnLoad`), or `None` if
/// Android JNI state has not been initialized.
pub(crate) fn class_loader() -> Option<&'static GlobalRef> {
    APP_CLASS_LOADER
        .get()
        .or_else(|| JAVA.get().map(|java| &java.class_loader))
        .filter(|loader| !loader.as_obj().is_null())
}

/// Converts a JNI internal class name (`com/example/Foo`, `[Lcom/example/Foo;`)
/// to the Java binary name `Class.forName` takes, borrowing unchanged when the
/// name already uses dots.
pub(crate) fn binary_class_name(name: &str) -> Cow<'_, str> {
    if name.contains('/') {
        Cow::Owned(name.replace('/', "."))
    } else {
        Cow::Borrowed(name)
    }
}

/// Loads `name` through [`class_loader`] via `Class.forName(name, false, loader)`.
pub(crate) fn find_class<'local>(
    env: &mut JNIEnv<'local>,
    name: &str,
) -> jni::errors::Result<JClass<'local>> {
    let Some(java) = JAVA.get() else {
        return Err(jni::errors::Error::NullPtr("nsh JNI state not initialized"));
    };
    let Some(loader) = class_loader() else {
        return Err(jni::errors::Error::NullPtr("nsh class loader"));
    };
    let binary = binary_class_name(name);
    let class_name = env.new_string(binary.as_ref())?;
    // SAFETY: the signature checked in `java::init`.
    let loaded = unsafe {
        env.call_static_method_unchecked(
            <&JClass<'_>>::from(java.java_class.as_obj()),
            java.class_for_name,
            ReturnType::Object,
            &[
                JValue::Object(&class_name).as_jni(),
                JValue::Bool(false.into()).as_jni(),
                JValue::Object(loader.as_obj()).as_jni(),
            ],
        )
    };
    let _ = env.delete_local_ref(class_name);
    let class = loaded?.l()?;
    if class.is_null() {
        return Err(jni::errors::Error::NullPtr("loaded class"));
    }
    Ok(JClass::from(class))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_names_are_borrowed_unchanged() {
        for name in [
            "",
            "Bridge",
            "com.example.Bridge",
            "com.example.Outer$Inner",
            "java.lang.String",
            "[B",
            "[[I",
            "[Lcom.example.Bridge;",
        ] {
            let converted = binary_class_name(name);
            assert!(matches!(converted, Cow::Borrowed(_)));
            assert_eq!(converted.as_ref(), name);
        }
    }

    #[test]
    fn jni_internal_names_replace_slashes_with_dots() {
        for (input, expected) in [
            ("com/example/Bridge", "com.example.Bridge"),
            ("com/example/Outer$Inner", "com.example.Outer$Inner"),
            ("java/lang/String", "java.lang.String"),
            ("[Lcom/example/Bridge;", "[Lcom.example.Bridge;"),
            ("[[Ljava/lang/String;", "[[Ljava.lang.String;"),
        ] {
            let converted = binary_class_name(input);
            assert!(matches!(converted, Cow::Owned(_)));
            assert_eq!(converted.as_ref(), expected);
        }
    }

    #[test]
    fn class_loader_is_none_before_init() {
        assert!(class_loader().is_none());
        assert!(crate::class_loader().is_none());
    }

    #[test]
    fn try_with_env_returns_error_before_init() {
        let err = try_with_env(|_| Ok(())).unwrap_err();
        assert!(matches!(err, jni::errors::Error::NullPtr(_)));
        let err = crate::with_env(|_| Ok(())).unwrap_err();
        assert!(matches!(err, jni::errors::Error::NullPtr(_)));
    }

    #[test]
    fn find_class_and_null_ref_guard_return_error_before_touching_env() {
        let ptr = std::ptr::NonNull::<jni::sys::JNIEnv>::dangling().as_ptr();
        // SAFETY: `JNIEnv::from_raw` only performs a non-null check without
        // dereferencing `ptr`, and both calls below return early before
        // invoking any JNI function on `env`.
        let mut env = unsafe { JNIEnv::from_raw(ptr) }.expect("dangling ptr is non-null");
        assert!(matches!(
            crate::find_class(&mut env, "com.example.Bridge"),
            Err(jni::errors::Error::NullPtr(_))
        ));
        assert!(matches!(
            non_null_global_ref(&env, &JObject::null(), "null test"),
            Err(jni::errors::Error::NullPtr("null test"))
        ));
    }

    #[test]
    #[ignore = "requires an Android JVM with libnsh loaded via JNI_OnLoad"]
    fn attached_thread_loads_app_class_and_recovers_from_missing_class() {
        let loader = crate::class_loader().expect("class loader cached in JNI_OnLoad");
        assert!(!loader.is_null());

        std::thread::spawn(|| {
            let loaded = crate::with_env(|env| {
                let by_dot = crate::find_class(env, "com.longbridge.nsh.NshView")?;
                let by_slash = crate::find_class(env, "com/longbridge/nsh/NshView")?;
                let array = crate::find_class(env, "[Ljava/lang/String;")?;
                assert!(env.is_same_object(&by_dot, &by_slash)?);
                assert!(!array.is_null());
                env.new_global_ref(by_dot)
            });
            assert!(loaded.is_ok());

            let missing = crate::with_env(|env| {
                let _ = crate::find_class(env, "com.example.DoesNotExist")?;
                Ok(())
            });
            assert!(matches!(missing, Err(jni::errors::Error::JavaException)));

            // `with_env` clears the pending `ClassNotFoundException`, so
            // subsequent lookups on the same attached thread succeed.
            let recovered = crate::with_env(|env| {
                let class = crate::find_class(env, "java.lang.String")?;
                Ok(!class.is_null())
            });
            assert_eq!(recovered.ok(), Some(true));
        })
        .join()
        .expect("worker thread completed");
    }
}
