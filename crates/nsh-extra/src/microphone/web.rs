//! Microphone capture on the web: `getUserMedia` into an `AudioWorklet`,
//! the Web Audio API's way to read a stream's samples (the older
//! `ScriptProcessorNode` is deprecated), reached through wasm-bindgen, as
//! any crate of an app reaches the browser. It talks to the browser
//! directly, also when the page that runs the app answers `nsh/host`.
//!
//! A capture makes an `AudioContext` at once, in the call (an app starts it
//! in a click or key handler, where the browser lets audio run; Safari
//! keeps a context made elsewhere suspended), then asks for the microphone
//! (`getUserMedia`, the browser's prompt), loads its worklet processor from
//! a `blob:` URL and connects the microphone to it. The processor runs on
//! the browser's audio rendering thread: it only copies each 128-sample
//! quantum into a buffer and posts the buffer, every 20 ms, to the page,
//! transferring it (no copy); the page converts it ([`super::FrameWriter`]).
//! The node mixes the stream to the request's channels (the browser's own
//! up- and down-mixing); the module resamples from the context's rate.
//!
//! The browser's errors are mapped by name ([`capture_error`]): a refusal
//! ends the capture with `not-allowed`, no microphone or one another app
//! holds with `audio-capture`, and so does a microphone that goes (its
//! track ends). Without `getUserMedia` or `AudioWorklet` (an insecure
//! context: `http:` other than localhost) [`available`] is false and a
//! capture ends with `unavailable`. A page whose content security policy
//! refuses `blob:` workers fails to load the processor: the capture ends
//! with `failed`.
//!
//! The part that needs no browser (error names, the processor's source)
//! builds on every target, for the module's tests.

use super::CaptureError;

/// The name the processor registers as.
const PROCESSOR: &str = "nsh-microphone-capture";

/// The worklet processor: copies its input's quanta, interleaved, into a
/// buffer of `processorOptions.size` frames and posts each full one to the
/// page, transferred. It allocates one buffer per post, which the page
/// takes; that is all it does on the rendering thread.
const PROCESSOR_SOURCE: &str = r#"
class NshMicrophoneCapture extends AudioWorkletProcessor {
  constructor(options) {
    super();
    this.size = options.processorOptions.size;
    this.channels = options.channelCount;
    this.buffer = new Float32Array(this.size * this.channels);
    this.filled = 0;
  }
  process(inputs) {
    const input = inputs[0];
    if (input.length === 0) return true;
    const channels = this.channels;
    const length = input[0].length;
    for (let i = 0; i < length; i++) {
      const at = this.filled * channels;
      for (let c = 0; c < channels; c++) {
        this.buffer[at + c] = (input[c] || input[0])[i];
      }
      this.filled++;
      if (this.filled === this.size) {
        this.port.postMessage(this.buffer, [this.buffer.buffer]);
        this.buffer = new Float32Array(this.size * channels);
        this.filled = 0;
      }
    }
    return true;
  }
}
registerProcessor("nsh-microphone-capture", NshMicrophoneCapture);
"#;

/// How much audio the processor posts at once, in milliseconds.
const POST_MS: u32 = 20;

/// The frames the processor posts at once for a context of `rate` Hz.
fn post_frames(rate: u32) -> u32 {
    (rate * POST_MS / 1000).max(128)
}

/// What the browser's error `name` (a `DOMException`'s, `getUserMedia`'s
/// rejection) means to the capture.
pub(super) fn capture_error(name: &str) -> CaptureError {
    match name {
        // The user or a permission policy refused; an insecure context.
        "NotAllowedError" | "SecurityError" => CaptureError::NotAllowed,
        // No microphone, one another app holds, or none matching.
        "NotFoundError" | "NotReadableError" | "OverconstrainedError" | "AbortError" => {
            CaptureError::AudioCapture
        }
        // `navigator.mediaDevices` missing (an insecure context).
        "TypeError" => CaptureError::Unavailable,
        _ => CaptureError::Failed,
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) use self::browser::{available, start};

#[cfg(target_arch = "wasm32")]
mod browser {
    use std::{
        cell::RefCell,
        sync::atomic::{AtomicU64, Ordering},
    };

    use wasm_bindgen::{JsCast, JsValue, closure::Closure};
    use web_sys::{
        AudioContext, AudioWorkletNode, AudioWorkletNodeOptions, Blob, BlobPropertyBag, Event,
        MediaDevices, MediaStream, MediaStreamAudioSourceNode, MediaStreamConstraints,
        MediaStreamTrack, MessageEvent, Url,
    };

    use super::{PROCESSOR, PROCESSOR_SOURCE, capture_error, post_frames};
    use crate::microphone::{CaptureControl, CaptureError, CaptureSink, FrameWriter};

    nsh_core::pooled_thread_local! {
        /// The capture running. The page has one thread: the module's
        /// calls and the browser's events all come on it.
        static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    }

    /// The capture running.
    struct Session {
        id: u64,
        sink: CaptureSink,
        context: AudioContext,
        /// Once the user allowed the microphone.
        stream: Option<MediaStream>,
        /// Once the processor loaded and the microphone is connected.
        graph: Option<Graph>,
        /// `stop()` came before the microphone was on.
        stopping: bool,
    }

    /// The microphone connected to the processor, and its handlers, alive
    /// as long as the capture.
    struct Graph {
        source: MediaStreamAudioSourceNode,
        node: AudioWorkletNode,
        writer: FrameWriter,
        /// The buffer posted samples are copied into, reused.
        samples: Vec<f32>,
        _message: Closure<dyn FnMut(MessageEvent)>,
        _ended: Closure<dyn FnMut(Event)>,
    }

    fn global(name: &str) -> Option<JsValue> {
        js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str(name))
            .ok()
            .filter(|value| !value.is_undefined() && !value.is_null())
    }

    /// `navigator.mediaDevices`, which only a secure context has.
    fn media_devices() -> Option<MediaDevices> {
        let navigator = global("navigator")?;
        let devices = js_sys::Reflect::get(&navigator, &JsValue::from_str("mediaDevices")).ok()?;
        devices
            .is_object()
            .then(|| devices.unchecked_into::<MediaDevices>())
    }

    fn supported() -> bool {
        global("AudioWorkletNode").is_some_and(|c| c.is_function())
            && media_devices().is_some_and(|devices| {
                js_sys::Reflect::get(&devices, &JsValue::from_str("getUserMedia"))
                    .is_ok_and(|f| f.is_function())
            })
    }

    pub(in crate::microphone) async fn available() -> bool {
        supported()
    }

    pub(in crate::microphone) fn start(events: CaptureSink) -> Box<dyn CaptureControl> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let control = Box::new(Control { id });
        // The module ended the one running before; one left here goes now
        // all the same: the microphone is one.
        if let Some(old) = SESSION.with(|s| s.borrow_mut().take()) {
            teardown(old);
        }
        let Some(devices) = media_devices().filter(|_| supported()) else {
            events.end(Some(CaptureError::Unavailable));
            return control;
        };
        // Made in the call, inside the app's gesture, so the browser lets
        // it run.
        let context = match AudioContext::new() {
            Ok(context) => context,
            Err(error) => {
                log::warn!("microphone: no AudioContext: {error:?}");
                events.end(Some(CaptureError::Unavailable));
                return control;
            }
        };
        if let Ok(resumed) = context.resume() {
            // A refusal shows as a context that stays suspended.
            settle(&resumed, JsValue::UNDEFINED, ignore());
        }
        let constraints = MediaStreamConstraints::new();
        constraints.set_audio(&JsValue::TRUE);
        let asked = match devices.get_user_media_with_constraints(&constraints) {
            Ok(asked) => asked,
            Err(error) => {
                let _ = context.close();
                events.end(Some(error_of(&error)));
                return control;
            }
        };
        SESSION.with(|s| {
            *s.borrow_mut() = Some(Session {
                id,
                sink: events,
                context,
                stream: None,
                graph: None,
                stopping: false,
            })
        });
        settle(
            &asked,
            Closure::once_into_js(move |stream: JsValue| granted(id, stream.unchecked_into())),
            Closure::once_into_js(move |error: JsValue| finish(id, Some(error_of(&error)))),
        );
        control
    }

    /// Calls `fulfilled` or `rejected` when `promise` settles: functions
    /// `Closure::once_into_js` made, each freeing itself when called (the
    /// one never called stays, a few bytes per capture).
    fn settle(promise: &js_sys::Promise, fulfilled: JsValue, rejected: JsValue) {
        let then = js_sys::Reflect::get(promise, &JsValue::from_str("then"))
            .ok()
            .and_then(|then| then.dyn_into::<js_sys::Function>().ok());
        if let Some(then) = then {
            let _ = then.call2(promise, &fulfilled, &rejected);
        }
    }

    /// A rejection handler that ignores the rejection.
    fn ignore() -> JsValue {
        Closure::once_into_js(|_: JsValue| {})
    }

    /// What a rejection or a thrown error means to the capture.
    fn error_of(error: &JsValue) -> CaptureError {
        let name = js_sys::Reflect::get(error, &JsValue::from_str("name"))
            .ok()
            .and_then(|name| name.as_string())
            .unwrap_or_default();
        let error = capture_error(&name);
        log::warn!("microphone: the browser refused the capture ({name}): {error}");
        error
    }

    /// The user allowed the microphone for capture `id`: load the processor.
    fn granted(id: u64, stream: MediaStream) {
        let loading = SESSION.with(|s| {
            let mut s = s.borrow_mut();
            let session = s.as_mut().filter(|s| s.id == id)?;
            session.stream = Some(stream.clone());
            if session.stopping {
                return None;
            }
            Some(load(&session.context))
        });
        let Some(loading) = loading else {
            // Stopped while the user was asked, or replaced: its microphone
            // goes off, and a stopped capture ends without an error.
            stop_tracks(&stream);
            finish(id, None);
            return;
        };
        match loading {
            Ok(loaded) => settle(
                &loaded,
                Closure::once_into_js(move |_: JsValue| connect(id)),
                Closure::once_into_js(move |error: JsValue| {
                    log::warn!(
                        "microphone: the capture processor did not load (a content security policy refusing `blob:`?): {error:?}"
                    );
                    finish(id, Some(CaptureError::Failed));
                }),
            ),
            Err(error) => {
                log::warn!("microphone: the capture processor did not load: {error:?}");
                finish(id, Some(CaptureError::Failed));
            }
        }
    }

    /// Adds the processor to `context`, from a `blob:` URL revoked once
    /// read.
    fn load(context: &AudioContext) -> Result<js_sys::Promise, JsValue> {
        let parts = js_sys::Array::of1(&JsValue::from_str(PROCESSOR_SOURCE));
        let options = BlobPropertyBag::new();
        options.set_type("text/javascript");
        let blob = Blob::new_with_str_sequence_and_options(&parts, &options)?;
        let url = Url::create_object_url_with_blob(&blob)?;
        let loaded = context.audio_worklet()?.add_module(&url);
        match &loaded {
            Ok(loaded) => {
                let revoke = |url: String| {
                    Closure::once_into_js(move |_: JsValue| {
                        let _ = Url::revoke_object_url(&url);
                    })
                };
                settle(loaded, revoke(url.clone()), revoke(url));
            }
            Err(_) => {
                let _ = Url::revoke_object_url(&url);
            }
        }
        loaded
    }

    /// Connects the microphone to the processor for capture `id`: the
    /// microphone is on.
    fn connect(id: u64) {
        let connected = SESSION.with(|s| {
            let mut s = s.borrow_mut();
            let session = s.as_mut().filter(|s| s.id == id)?;
            if session.stopping {
                return Some(Ok(false));
            }
            let stream = session.stream.clone()?;
            Some(graph(id, session, &stream).map(|graph| {
                session.graph = Some(graph);
                true
            }))
        });
        match connected {
            None => {}
            Some(Ok(true)) => {
                let sink = SESSION.with(|s| s.borrow().as_ref().map(|s| s.sink.clone()));
                if let Some(sink) = sink {
                    sink.start();
                }
            }
            Some(Ok(false)) => finish(id, None),
            Some(Err(error)) => {
                log::warn!("microphone: the microphone could not be connected: {error:?}");
                finish(id, Some(CaptureError::AudioCapture));
            }
        }
    }

    fn graph(id: u64, session: &Session, stream: &MediaStream) -> Result<Graph, JsValue> {
        let request = session.sink.request();
        let channels = request.channels;
        let rate = session.context.sample_rate() as u32;
        let options = AudioWorkletNodeOptions::new();
        options.set_number_of_inputs(1);
        // A sink node: the browser renders it with no output to pull it.
        options.set_number_of_outputs(0);
        options.set_channel_count(u32::from(channels));
        js_sys::Reflect::set(&options, &"channelCountMode".into(), &"explicit".into())?;
        js_sys::Reflect::set(
            &options,
            &"channelInterpretation".into(),
            &"speakers".into(),
        )?;
        let processor = js_sys::Object::new();
        js_sys::Reflect::set(&processor, &"size".into(), &post_frames(rate).into())?;
        options.set_processor_options(Some(&processor));
        let node = AudioWorkletNode::new_with_options(&session.context, PROCESSOR, &options)?;
        let source = session.context.create_media_stream_source(stream)?;
        let message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            posted(id, event.data())
        });
        node.port()?
            .set_onmessage(Some(message.as_ref().unchecked_ref()));
        // A microphone that goes (unplugged, taken by the system) ends the
        // capture.
        let ended = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            log::warn!("microphone: the microphone went");
            finish(id, Some(CaptureError::AudioCapture));
        });
        for track in stream.get_audio_tracks() {
            track
                .unchecked_into::<MediaStreamTrack>()
                .set_onended(Some(ended.as_ref().unchecked_ref()));
        }
        source.connect_with_audio_node(&node)?;
        Ok(Graph {
            source,
            node,
            writer: session.sink.writer(rate, channels),
            samples: Vec::new(),
            _message: message,
            _ended: ended,
        })
    }

    /// The processor posted `data`, a `Float32Array` of interleaved samples.
    fn posted(id: u64, data: JsValue) {
        let Ok(samples) = data.dyn_into::<js_sys::Float32Array>() else {
            return;
        };
        SESSION.with(|s| {
            let mut s = s.borrow_mut();
            let Some(graph) = s
                .as_mut()
                .filter(|s| s.id == id)
                .and_then(|s| s.graph.as_mut())
            else {
                return;
            };
            graph.samples.resize(samples.length() as usize, 0.0);
            samples.copy_to(&mut graph.samples);
            graph.writer.write_f32(&graph.samples);
        });
    }

    fn stop_tracks(stream: &MediaStream) {
        for track in stream.get_tracks() {
            track.unchecked_into::<MediaStreamTrack>().stop();
        }
    }

    /// Turns the capture's microphone off and frees what it holds.
    fn teardown(session: Session) {
        if let Some(graph) = &session.graph {
            if let Ok(port) = graph.node.port() {
                port.set_onmessage(None);
            }
            let _ = graph.source.disconnect();
        }
        if let Some(stream) = &session.stream {
            for track in stream.get_audio_tracks() {
                track.unchecked_ref::<MediaStreamTrack>().set_onended(None);
            }
            stop_tracks(stream);
        }
        if let Ok(closed) = session.context.close() {
            settle(&closed, JsValue::UNDEFINED, ignore());
        }
    }

    /// Ends capture `id`, with `error` when it failed; a stopped one first
    /// reports what was recorded of its last frame.
    fn finish(id: u64, error: Option<CaptureError>) {
        let Some(mut session) = SESSION.with(|s| s.borrow_mut().take_if(|s| s.id == id)) else {
            return;
        };
        if error.is_none()
            && let Some(graph) = &mut session.graph
        {
            graph.writer.flush();
        }
        session.sink.end(error);
        teardown(session);
    }

    /// A capture as the module controls it.
    struct Control {
        id: u64,
    }

    impl CaptureControl for Control {
        fn stop(&mut self) {
            let id = self.id;
            let on = SESSION.with(|s| {
                let mut s = s.borrow_mut();
                let session = s.as_mut().filter(|s| s.id == id)?;
                session.stopping = true;
                Some(session.graph.is_some())
            });
            // Once the microphone is on, it stops now; before, when the
            // browser answers.
            if on == Some(true) {
                finish(id, None);
            }
        }

        fn abort(&mut self) {
            let id = self.id;
            if let Some(session) = SESSION.with(|s| s.borrow_mut().take_if(|s| s.id == id)) {
                teardown(session);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browsers_errors_map_by_name() {
        assert_eq!(capture_error("NotAllowedError"), CaptureError::NotAllowed);
        assert_eq!(capture_error("SecurityError"), CaptureError::NotAllowed);
        for name in [
            "NotFoundError",
            "NotReadableError",
            "OverconstrainedError",
            "AbortError",
        ] {
            assert_eq!(capture_error(name), CaptureError::AudioCapture, "{name}");
        }
        assert_eq!(capture_error("TypeError"), CaptureError::Unavailable);
        assert_eq!(capture_error(""), CaptureError::Failed);
        assert_eq!(capture_error("SomethingNew"), CaptureError::Failed);
    }

    #[test]
    fn the_processor_posts_twenty_milliseconds() {
        assert_eq!(post_frames(48_000), 960);
        assert_eq!(post_frames(44_100), 882);
        // Never less than a render quantum.
        assert_eq!(post_frames(1_000), 128);
    }

    #[test]
    fn the_processor_registers_under_its_name() {
        assert!(PROCESSOR_SOURCE.contains(&format!("registerProcessor(\"{PROCESSOR}\"")));
    }
}
