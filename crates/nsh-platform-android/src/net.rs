//! `fetch` on Java's `HttpURLConnection` (`Net.java`), which honors the
//! system's proxy and trust store settings. Java reports each request's
//! head, body chunks, end or failure (and, for a streamed body, when it
//! wants the next chunk) to the natives here, on its pooled threads.

use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicI64, Ordering},
};

use jni::{
    JNIEnv,
    objects::{JByteArray, JClass, JObject, JObjectArray, JString, JValue},
    signature::{Primitive, ReturnType},
    sys::{jboolean, jint, jlong},
};
use nsh_core::pieces::Pieces;
use nsh_engine::{
    FetchEvent, FetchEvents, FetchTask, HttpBody, HttpCache, HttpHead, HttpRequest, Network,
};
use rustc_hash::FxHashMap;

use crate::java::{java, with_env};

/// Where the requests in flight report, by key.
static PENDING: Mutex<Option<FxHashMap<i64, FetchEvents>>> = Mutex::new(None);
static NEXT: AtomicI64 = AtomicI64::new(1);

/// Bodies Java asks for in parts as it sends them ([`HttpBody::Shared`] and
/// [`HttpBody::Pieces`]), by the key of their request: a Java array of a whole
/// one would have to fit the app's heap, which a video does not.
static BODIES: Mutex<Option<FxHashMap<i64, Pieces>>> = Mutex::new(None);

/// A shared body up to this long goes to Java as one array: one part.
const BODY_PART: usize = 64 * 1024;

pub(crate) fn network() -> Arc<dyn Network> {
    static NETWORK: OnceLock<Arc<JavaNetwork>> = OnceLock::new();
    NETWORK.get_or_init(|| Arc::new(JavaNetwork)).clone()
}

struct JavaNetwork;

/// Reports `event` of request `key` (dropped once the request is done or
/// cancelled).
fn report(key: i64, event: FetchEvent) {
    let mut pending = PENDING.lock().expect("pending");
    let Some(map) = pending.as_mut() else { return };
    let done = matches!(event, FetchEvent::End | FetchEvent::Failed(_));
    if let Some(events) = map.get_mut(&key) {
        events(event);
    }
    if done {
        map.remove(&key);
        drop(pending);
        forget_body(key);
    }
}

/// Request `key` sends no more of its body.
fn forget_body(key: i64) {
    let body = (BODIES.lock().expect("bodies").as_mut()).and_then(|map| map.remove(&key));
    // Dropped after the lock: it may unmap a file.
    drop(body);
}

/// Calls static `Net` method `method` with `args` (references that live
/// until the call: the local frame of `with_env` frees them).
fn call_net(
    env: &mut JNIEnv<'_>,
    method: jni::objects::JStaticMethodID,
    args: &[jni::sys::jvalue],
) -> jni::errors::Result<()> {
    let j = java();
    // SAFETY: each caller passes the arguments of the signature checked in
    // `java::init`.
    unsafe {
        env.call_static_method_unchecked(
            <&JClass<'_>>::from(j.net.as_obj()),
            method,
            ReturnType::Primitive(Primitive::Void),
            args,
        )
    }
    .map(|_| ())
}

struct Task {
    key: i64,
}

impl FetchTask for Task {
    fn send(&mut self, chunk: Vec<u8>) {
        let key = self.key;
        with_env(|env| {
            let bytes = env.byte_array_from_slice(&chunk)?;
            let args = [JValue::Long(key).as_jni(), JValue::Object(&bytes).as_jni()];
            call_net(env, java().net_send, &args)
        });
    }

    fn finish(&mut self) {
        let key = self.key;
        with_env(|env| call_net(env, java().net_finish, &[JValue::Long(key).as_jni()]));
    }

    fn pause(&mut self, paused: bool) {
        let key = self.key;
        with_env(|env| {
            let args = [
                JValue::Long(key).as_jni(),
                JValue::Bool(paused.into()).as_jni(),
            ];
            call_net(env, java().net_pause, &args)
        });
    }

    fn cancel(self: Box<Self>) {
        // Dropping the callback: late events are ignored.
        if let Some(map) = PENDING.lock().expect("pending").as_mut() {
            map.remove(&self.key);
        }
        let key = self.key;
        forget_body(key);
        with_env(|env| call_net(env, java().net_cancel, &[JValue::Long(key).as_jni()]));
    }
}

impl Network for JavaNetwork {
    fn fetch(&self, request: HttpRequest, events: FetchEvents) -> Box<dyn FetchTask> {
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        PENDING
            .lock()
            .expect("pending")
            .get_or_insert_with(FxHashMap::default)
            .insert(key, events);
        // No HTTP cache here: nothing can answer from it.
        if request.cache == HttpCache::OnlyIfCached {
            report(
                key,
                FetchEvent::Failed("no cached response (`cache: \"only-if-cached\"`)".into()),
            );
            return Box::new(Task { key });
        }
        // The length of a body Java asks for in parts, or -1.
        let mut length = -1;
        let parts = match &request.body {
            HttpBody::Shared(bytes) if bytes.len() > BODY_PART => {
                Some(Pieces::memory(bytes.clone()))
            }
            HttpBody::Pieces(pieces) => Some(pieces.clone()),
            _ => None,
        };
        if let Some(parts) = parts {
            length = parts.len() as i64;
            (BODIES.lock().expect("bodies"))
                .get_or_insert_with(FxHashMap::default)
                .insert(key, parts);
        }
        let started = with_env(|env| {
            let j = java();
            let method = env.new_string(&request.method)?;
            let url = env.new_string(&request.url)?;
            let headers = env.new_object_array(
                (request.headers.len() * 2) as i32,
                "java/lang/String",
                JObject::null(),
            )?;
            for (i, (k, v)) in request.headers.iter().enumerate() {
                let k = env.new_string(k)?;
                let v = env.new_string(v)?;
                env.set_object_array_element(&headers, (i * 2) as i32, k)?;
                env.set_object_array_element(&headers, (i * 2 + 1) as i32, v)?;
            }
            let body = match request.body.as_bytes() {
                Some(bytes) if !bytes.is_empty() && length < 0 => {
                    JObject::from(env.byte_array_from_slice(bytes)?)
                }
                _ => JObject::null(),
            };
            let streamed = request.body == HttpBody::Stream;
            // SAFETY: matches the signature checked in `java::init`.
            unsafe {
                env.call_static_method_unchecked(
                    <&JClass<'_>>::from(j.net.as_obj()),
                    j.net_fetch,
                    ReturnType::Primitive(Primitive::Void),
                    &[
                        JValue::Long(key).as_jni(),
                        JValue::Object(&method).as_jni(),
                        JValue::Object(&url).as_jni(),
                        JValue::Object(&headers).as_jni(),
                        JValue::Object(&body).as_jni(),
                        JValue::Long(length).as_jni(),
                        JValue::Bool(streamed.into()).as_jni(),
                        JValue::Bool(request.follow_redirects.into()).as_jni(),
                    ],
                )
            }
            .map(|_| true)
        });
        // Java has no request to report on (`with_env` logged why).
        if !started {
            report(
                key,
                FetchEvent::Failed("the request could not start".into()),
            );
        }
        Box::new(Task { key })
    }
}

/// `Net.nativeHead`: the response's status and headers.
#[unsafe(no_mangle)]
extern "system" fn Java_com_longbridge_nsh_Net_nativeHead(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    key: jlong,
    status: jint,
    status_text: JString<'_>,
    url: JString<'_>,
    redirected: jboolean,
    headers: JObjectArray<'_>,
) {
    let head = (|| -> jni::errors::Result<HttpHead> {
        let status_text = String::from(env.get_string(&status_text)?);
        let url = String::from(env.get_string(&url)?);
        let count = env.get_array_length(&headers)?;
        let mut pairs = Vec::with_capacity(count as usize / 2);
        for i in (0..count - 1).step_by(2) {
            let k: JString<'_> = env.get_object_array_element(&headers, i)?.into();
            let v: JString<'_> = env.get_object_array_element(&headers, i + 1)?.into();
            pairs.push((
                String::from(env.get_string(&k)?),
                String::from(env.get_string(&v)?),
            ));
        }
        Ok(HttpHead {
            status: status as u16,
            status_text,
            url,
            redirected: redirected != 0,
            headers: pairs,
        })
    })();
    report(
        key,
        match head {
            Ok(head) => FetchEvent::Head(head),
            Err(e) => FetchEvent::Failed(e.to_string()),
        },
    );
}

/// `Net.nativeData`: bytes of the response body.
#[unsafe(no_mangle)]
extern "system" fn Java_com_longbridge_nsh_Net_nativeData(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    key: jlong,
    data: JByteArray<'_>,
) {
    match env.convert_byte_array(&data) {
        Ok(bytes) => report(key, FetchEvent::Data(bytes)),
        Err(e) => report(key, FetchEvent::Failed(e.to_string())),
    }
}

/// `Net.nativeEnd`: the body is complete.
#[unsafe(no_mangle)]
extern "system" fn Java_com_longbridge_nsh_Net_nativeEnd(_: JNIEnv<'_>, _: JClass<'_>, key: jlong) {
    report(key, FetchEvent::End);
}

/// `Net.nativeFail`: the request failed.
#[unsafe(no_mangle)]
extern "system" fn Java_com_longbridge_nsh_Net_nativeFail(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    key: jlong,
    message: JString<'_>,
) {
    let message = env
        .get_string(&message)
        .map(String::from)
        .unwrap_or_default();
    report(key, FetchEvent::Failed(message));
}

/// `Net.nativeBodyWanted`: send the next chunk of the streamed body.
#[unsafe(no_mangle)]
extern "system" fn Java_com_longbridge_nsh_Net_nativeBodyWanted(
    _: JNIEnv<'_>,
    _: JClass<'_>,
    key: jlong,
) {
    report(key, FetchEvent::BodyWanted);
}

/// `Net.nativeBodyPart`: copies the bytes at `at` of the request's body into
/// `into`, as many as fit and are in one place. How many, or -1 without the
/// body: the request was cancelled, or it failed as the bytes could not be read.
#[unsafe(no_mangle)]
extern "system" fn Java_com_longbridge_nsh_Net_nativeBodyPart(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    key: jlong,
    at: jlong,
    into: JByteArray<'_>,
) -> jint {
    // Held while copying, without the lock: a cancel does not wait for it.
    let body = (BODIES.lock().expect("bodies").as_ref()).and_then(|map| map.get(&key).cloned());
    let Some(body) = body else { return -1 };
    let (at, mut read) = (at as u64, Vec::new());
    let copied = (|| -> jni::errors::Result<usize> {
        let fits = env.get_array_length(&into)? as usize;
        let part = match body.memory_at(at) {
            Some(rest) => &rest[..rest.len().min(fits)],
            None => {
                read.resize(fits, 0);
                match body.read_at(at, &mut read) {
                    Ok(n) => &read[..n],
                    Err(e) => {
                        report(key, FetchEvent::Failed(e.to_string()));
                        &[]
                    }
                }
            }
        };
        // SAFETY: `i8` and `u8` have the same size and alignment.
        let part = unsafe { std::slice::from_raw_parts(part.as_ptr().cast::<i8>(), part.len()) };
        env.set_byte_array_region(&into, 0, part)?;
        Ok(part.len())
    })();
    copied.map_or(-1, |n| n as jint)
}
