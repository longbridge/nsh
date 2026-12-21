use std::{
    future::Future,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering},
    },
    task::{Context, Wake, Waker},
};

use nsh_core::{
    JsonValue,
    access::{Access, Capabilities},
    fake::Fake,
};

use super::*;

/// The backend and the capture are process-wide: the tests that use them
/// take turns.
static CAPTURE_TESTS: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    CAPTURE_TESTS.lock().unwrap_or_else(|e| e.into_inner())
}

struct Count(AtomicU32);

impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// The events `capture` reported so far, without waiting.
fn events(capture: &mut Capture) -> Vec<CaptureEvent> {
    let mut cx = Context::from_waker(Waker::noop());
    let mut out = Vec::new();
    while let Poll::Ready(Some(event)) = capture.poll_next(&mut cx) {
        out.push(event);
    }
    out
}

fn end(error: Option<CaptureError>) -> CaptureEvent {
    CaptureEvent::End { error }
}

/// The frames among `events`: their bytes and levels.
fn frames(events: &[CaptureEvent]) -> Vec<(Vec<u8>, f32)> {
    events
        .iter()
        .filter_map(|event| match event {
            CaptureEvent::Frame { pcm, level } => Some((pcm.clone(), *level)),
            _ => None,
        })
        .collect()
}

fn i16s(pcm: &[u8]) -> Vec<i16> {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect()
}

#[test]
fn errors_have_their_js_names() {
    for &error in CaptureError::ALL {
        assert_eq!(CaptureError::from_name(error.as_str()), Some(error));
    }
    assert_eq!(CaptureError::NotAllowed.as_str(), "not-allowed");
    assert_eq!(CaptureError::AudioCapture.as_str(), "audio-capture");
    assert_eq!(CaptureError::from_name("aborted"), None);
}

#[test]
fn requests_are_checked() {
    let request = CaptureRequest::default();
    assert_eq!(request.sample_rate, 16_000);
    assert_eq!(request.channels, 1);
    assert_eq!(request.format, SampleFormat::I16);
    assert_eq!(request.frame_ms, 20);
    assert!(request.check().is_ok());
    // 320 samples of 2 bytes.
    assert_eq!(request.frame_bytes(), 640);
    let stereo_float = CaptureRequest {
        sample_rate: 48_000,
        channels: 2,
        format: SampleFormat::F32,
        frame_ms: 10,
    };
    assert_eq!(stereo_float.frame_bytes(), 480 * 2 * 4);
    for bad in [
        CaptureRequest {
            sample_rate: 7_999,
            ..Default::default()
        },
        CaptureRequest {
            sample_rate: 96_000,
            ..Default::default()
        },
        CaptureRequest {
            channels: 0,
            ..Default::default()
        },
        CaptureRequest {
            channels: 3,
            ..Default::default()
        },
        CaptureRequest {
            frame_ms: 5,
            ..Default::default()
        },
        CaptureRequest {
            frame_ms: 1_001,
            ..Default::default()
        },
    ] {
        assert!(bad.check().is_err(), "{bad:?}");
    }
}

#[test]
fn options_make_requests() {
    let request = MicrophoneOptions {
        sample_rate: Some(24_000),
        channels: Some(2),
        format: Some(MicrophoneFormat::F32),
        frame_ms: Some(40),
    }
    .request()
    .unwrap();
    assert_eq!(
        request,
        CaptureRequest {
            sample_rate: 24_000,
            channels: 2,
            format: SampleFormat::F32,
            frame_ms: 40,
        }
    );
    assert_eq!(
        MicrophoneOptions::default().request().unwrap(),
        CaptureRequest::default()
    );
    for options in [
        MicrophoneOptions {
            sample_rate: Some(100),
            ..Default::default()
        },
        MicrophoneOptions {
            channels: Some(70_000),
            ..Default::default()
        },
        MicrophoneOptions {
            frame_ms: Some(0),
            ..Default::default()
        },
    ] {
        assert!(matches!(options.request(), Err(JsError::Range(_))));
    }
}

/// Events come in order, wake the receiver, and stop at the end.
#[test]
fn nothing_comes_after_the_end() {
    let (sink, mut events) = channel(CaptureRequest::default());
    let count = Arc::new(Count(AtomicU32::new(0)));
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    assert_eq!(events.poll_next(&mut cx), Poll::Pending);
    // From another thread, as a platform reports.
    let from = sink.clone();
    std::thread::spawn(move || from.start()).join().unwrap();
    assert_eq!(count.0.load(Ordering::SeqCst), 1);
    assert!(sink.frame(vec![1, 2], 0.5));
    assert!(sink.clone().end(Some(CaptureError::AudioCapture)));
    assert!(sink.is_ended());
    assert!(!sink.frame(vec![3, 4], 0.5));
    assert!(!sink.end(None));
    assert_eq!(
        events.poll_next(&mut cx),
        Poll::Ready(Some(CaptureEvent::Start))
    );
    assert_eq!(
        events.poll_next(&mut cx),
        Poll::Ready(Some(CaptureEvent::Frame {
            pcm: vec![1, 2],
            level: 0.5
        }))
    );
    assert_eq!(
        events.poll_next(&mut cx),
        Poll::Ready(Some(end(Some(CaptureError::AudioCapture))))
    );
    assert_eq!(events.poll_next(&mut cx), Poll::Ready(None));
}

/// An app that does not take its frames keeps the latest
/// [`MAX_QUEUED_MS`] of them; the start and the end are never dropped.
#[test]
fn a_stalled_app_keeps_the_latest_frames() {
    let request = CaptureRequest {
        frame_ms: 1_000,
        ..Default::default()
    };
    let (sink, mut events) = channel(request);
    sink.start();
    let max = (MAX_QUEUED_MS / 1_000) as u8;
    for n in 0..max + 3 {
        sink.frame(vec![n], 0.0);
    }
    sink.end(None);
    let mut cx = Context::from_waker(Waker::noop());
    let mut got = Vec::new();
    while let Poll::Ready(Some(event)) = events.poll_next(&mut cx) {
        got.push(event);
    }
    assert_eq!(got.first(), Some(&CaptureEvent::Start));
    assert_eq!(got.last(), Some(&end(None)));
    let kept: Vec<u8> = frames(&got).into_iter().map(|(pcm, _)| pcm[0]).collect();
    assert_eq!(kept, (3..max + 3).collect::<Vec<_>>());
}

/// A writer turns a device's audio into the request's frames.
#[test]
fn a_writer_makes_the_requests_frames() {
    let (sink, mut events) = channel(CaptureRequest::default());
    // A 48 kHz stereo device: 20 ms are 960 frames of 2 samples.
    let mut writer = sink.writer(48_000, 2);
    assert!(writer.write_f32(&[0.25; 960 * 2]));
    assert!(writer.write_f32(&[0.25; 960 * 2]));
    writer.flush();
    sink.end(None);
    let mut cx = Context::from_waker(Waker::noop());
    let mut got = Vec::new();
    while let Poll::Ready(Some(event)) = events.poll_next(&mut cx) {
        got.push(event);
    }
    let frames = frames(&got);
    assert!(frames.len() >= 2, "{} frames", frames.len());
    // Whole frames are 16 kHz mono 20 ms; the flushed one is shorter.
    for (pcm, _) in &frames[..frames.len() - 1] {
        assert_eq!(pcm.len(), 640);
    }
    assert!(frames.last().unwrap().0.len() <= 640);
    // Past the resampler's start, a constant a quarter of full scale.
    let (pcm, level) = &frames[1];
    let samples = i16s(pcm);
    assert!(
        samples[100..].iter().all(|&s| (s - 8192).abs() < 200),
        "{:?}",
        &samples[100..110]
    );
    assert!((level - 0.25).abs() < 0.02, "{level}");
    assert!(!writer.write_f32(&[0.25; 2]), "the capture ended");
}

struct TestControl {
    sink: CaptureSink,
    stopped: Arc<AtomicU32>,
    aborted: Arc<AtomicU32>,
}

impl CaptureControl for TestControl {
    fn stop(&mut self) {
        self.stopped.fetch_add(1, Ordering::SeqCst);
        self.sink.frame(vec![9], 0.0);
        self.sink.end(None);
    }

    fn abort(&mut self) {
        self.aborted.fetch_add(1, Ordering::SeqCst);
    }
}

/// Reports a frame `[1]` at start.
#[derive(Default)]
struct TestMicrophone {
    stopped: Arc<AtomicU32>,
    aborted: Arc<AtomicU32>,
    asked: Mutex<Vec<CaptureRequest>>,
}

impl MicrophoneBackend for TestMicrophone {
    fn start(&self, sink: CaptureSink) -> Box<dyn CaptureControl> {
        self.asked.lock().unwrap().push(sink.request().clone());
        sink.start();
        sink.frame(vec![1], 0.0);
        Box::new(TestControl {
            sink,
            stopped: self.stopped.clone(),
            aborted: self.aborted.clone(),
        })
    }
}

fn frame(byte: u8) -> CaptureEvent {
    CaptureEvent::Frame {
        pcm: vec![byte],
        level: 0.0,
    }
}

/// Installs a fresh [`TestMicrophone`] as the backend.
fn test_backend() -> Arc<TestMicrophone> {
    let backend = Arc::new(TestMicrophone::default());
    set_backend(Some(backend.clone()));
    backend
}

#[test]
fn a_backend_runs_captures_in_place_of_the_platform() {
    let _turn = turn();
    let backend = test_backend();
    let request = CaptureRequest {
        sample_rate: 24_000,
        ..Default::default()
    };
    let mut capture = super::capture(request.clone());
    assert_eq!(events(&mut capture), [CaptureEvent::Start, frame(1)]);
    assert_eq!(backend.asked.lock().unwrap()[0], request);
    capture.stop();
    assert_eq!(backend.stopped.load(Ordering::SeqCst), 1);
    assert_eq!(events(&mut capture), [frame(9), end(None)]);
    // Ended: stopping or dropping it reaches the backend no more.
    capture.stop();
    drop(capture);
    assert_eq!(backend.stopped.load(Ordering::SeqCst), 1);
    assert_eq!(backend.aborted.load(Ordering::SeqCst), 0);
    assert!(running().is_none());
    set_backend(None);
}

#[test]
fn a_request_out_of_range_fails_and_ends_nothing() {
    let _turn = turn();
    let backend = test_backend();
    let mut first = super::capture(CaptureRequest::default());
    let mut bad = super::capture(CaptureRequest {
        channels: 6,
        ..Default::default()
    });
    assert_eq!(events(&mut bad), [end(Some(CaptureError::Failed))]);
    assert_eq!(events(&mut first), [CaptureEvent::Start, frame(1)]);
    assert_eq!(backend.aborted.load(Ordering::SeqCst), 0);
    assert_eq!(backend.asked.lock().unwrap().len(), 1);
    set_backend(None);
}

#[test]
fn a_new_capture_ends_the_one_running() {
    let _turn = turn();
    let backend = test_backend();
    let mut first = super::capture(CaptureRequest::default());
    let mut second = super::capture(CaptureRequest::default());
    // The first one ended without an error, its microphone off.
    assert_eq!(
        events(&mut first),
        [CaptureEvent::Start, frame(1), end(None)]
    );
    assert_eq!(backend.aborted.load(Ordering::SeqCst), 1);
    // Its stop reaches nothing: the second capture runs.
    first.stop();
    assert_eq!(backend.stopped.load(Ordering::SeqCst), 0);
    assert_eq!(events(&mut second), [CaptureEvent::Start, frame(1)]);
    second.stop();
    assert_eq!(backend.stopped.load(Ordering::SeqCst), 1);
    set_backend(None);
}

/// Another engine (another app or `AppView`) taking the microphone ends
/// the capture running with `audio-capture`; its own engine, without.
#[test]
fn another_engines_capture_ends_the_one_running_with_audio_capture() {
    let _turn = turn();
    let backend = test_backend();
    let (app_a, app_b) = (
        nsh_core::element::Runtime::default(),
        nsh_core::element::Runtime::default(),
    );
    let mut first = {
        let _entered = app_a.enter();
        super::capture(CaptureRequest::default())
    };
    let mut second = {
        let _entered = app_b.enter();
        super::capture(CaptureRequest::default())
    };
    assert_eq!(
        events(&mut first),
        [
            CaptureEvent::Start,
            frame(1),
            end(Some(CaptureError::AudioCapture))
        ]
    );
    assert_eq!(backend.aborted.load(Ordering::SeqCst), 1);
    // App B replacing its own capture: no error.
    let third = {
        let _entered = app_b.enter();
        super::capture(CaptureRequest::default())
    };
    assert_eq!(
        events(&mut second),
        [CaptureEvent::Start, frame(1), end(None)]
    );
    drop(third);
    set_backend(None);
}

#[test]
fn aborting_or_dropping_a_capture_ends_it_at_once() {
    let _turn = turn();
    let backend = test_backend();
    let mut capture = super::capture(CaptureRequest::default());
    capture.abort();
    assert_eq!(backend.aborted.load(Ordering::SeqCst), 1);
    assert_eq!(
        events(&mut capture),
        [CaptureEvent::Start, frame(1), end(None)]
    );
    let dropped = super::capture(CaptureRequest::default());
    drop(dropped);
    assert_eq!(backend.aborted.load(Ordering::SeqCst), 2);
    // Nothing runs any more: a later abort tells no one.
    capture.abort();
    assert_eq!(backend.aborted.load(Ordering::SeqCst), 2);
    assert!(running().is_none());
    set_backend(None);
}

#[test]
fn availability_is_the_backends() {
    struct Silent;
    impl MicrophoneBackend for Silent {
        fn available(&self) -> bool {
            false
        }
        fn start(&self, events: CaptureSink) -> Box<dyn CaptureControl> {
            events.end(Some(CaptureError::Unavailable));
            Box::new(TestControl {
                sink: events,
                stopped: Arc::default(),
                aborted: Arc::default(),
            })
        }
    }
    let _turn = turn();
    set_backend(Some(Arc::new(Silent)));
    fn ready(future: impl Future<Output = bool>) -> bool {
        let mut future = std::pin::pin!(future);
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(available) => available,
            Poll::Pending => panic!("availability waited"),
        }
    }
    assert!(!ready(available()));
    test_backend();
    assert!(ready(available()));
    set_backend(None);
}

/// Where NSH captures no audio, without a backend.
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    target_os = "windows",
    target_arch = "wasm32"
)))]
#[test]
fn captures_end_unavailable_where_nothing_captures() {
    let _turn = turn();
    set_backend(None);
    let mut capture = super::capture(CaptureRequest::default());
    assert_eq!(events(&mut capture), [end(Some(CaptureError::Unavailable))]);
}

#[test]
fn the_js_face_needs_the_capability() {
    let mut sys = System::default();
    assert!(granted(&sys).is_ok(), "an app without capabilities has all");
    sys.access = Arc::new(Access {
        declared: Capabilities::from_json(&serde_json::json!({})).unwrap(),
        granted: None,
    });
    let error = granted(&sys).unwrap_err();
    assert_eq!(error.code(), Some("ERR_ACCESS_DENIED"));
    // `speech` is another capability: it does not grant the raw audio.
    sys.access = Arc::new(Access {
        declared: Capabilities::from_json(&serde_json::json!({ "speech": true })).unwrap(),
        granted: None,
    });
    assert!(granted(&sys).is_err());
    sys.access = Arc::new(Access {
        declared: Capabilities::from_json(&serde_json::json!({ "microphone": true })).unwrap(),
        granted: None,
    });
    assert!(granted(&sys).is_ok());
    // The embedder's grant limits the declaration.
    sys.access = Arc::new(Access {
        declared: Capabilities::from_json(&serde_json::json!({ "microphone": true })).unwrap(),
        granted: Some(Capabilities::from_json(&serde_json::json!({})).unwrap()),
    });
    assert!(granted(&sys).is_err());
}

#[test]
fn the_fake_records_what_the_test_gives() {
    let _turn = turn();
    let fake = FakeMicrophone::default();
    fake.install();
    let call = |method: &str, args: &[JsonValue]| fake.call(method, args);
    let samples = |value: f64, n: usize| JsonValue::Array(vec![value.into(); n]);
    assert_eq!(
        call("record", &[samples(0.0, 1)]).unwrap_err(),
        "no microphone capture records"
    );
    let mut capture = super::capture(CaptureRequest::default());
    assert_eq!(events(&mut capture), [CaptureEvent::Start]);
    // At the capture's own format: a frame and a half of half scale.
    call("record", &[samples(0.5, 480)]).unwrap();
    let got = events(&mut capture);
    let whole = frames(&got);
    assert_eq!(whole.len(), 1);
    assert_eq!(whole[0].0.len(), 640);
    assert!(i16s(&whole[0].0).iter().all(|&s| (s - 16384).abs() <= 1));
    assert!((whole[0].1 - 0.5).abs() < 1e-3, "{}", whole[0].1);
    // The app stops: the half frame, then the end.
    capture.stop();
    let got = events(&mut capture);
    assert_eq!(got.last(), Some(&end(None)));
    assert_eq!(frames(&got)[0].0.len(), 320);

    // At a device's format: 48 kHz stereo silence, converted.
    let mut device = super::capture(CaptureRequest::default());
    call(
        "record",
        &[samples(0.0, 960 * 2 * 2), 48_000.into(), 2.into()],
    )
    .unwrap();
    let got = events(&mut device);
    assert!(
        frames(&got)
            .iter()
            .all(|(pcm, level)| pcm.len() == 640 && *level == 0.0)
    );
    assert!(!frames(&got).is_empty());
    assert!(call("record", &[samples(0.0, 3), 48_000.into(), 2.into()]).is_err());
    assert!(call("record", &[samples(0.0, 2), 7.into(), 2.into()]).is_err());

    // The test's error ends it.
    call("end", &["audio-capture".into()]).unwrap();
    assert_eq!(
        events(&mut device).last(),
        Some(&end(Some(CaptureError::AudioCapture)))
    );
    assert!(call("end", &["aborted".into()]).is_err());
    assert!(call("shout", &[]).is_err());
    assert_eq!(
        call("requests", &[]).unwrap(),
        serde_json::json!([
            { "sampleRate": 16000, "channels": 1, "format": "i16", "frameMs": 20 },
            { "sampleRate": 16000, "channels": 1, "format": "i16", "frameMs": 20 }
        ])
    );

    // Aborted: the fake records no more.
    let aborted = super::capture(CaptureRequest::default());
    aborted.abort();
    assert_eq!(
        call("record", &[samples(0.0, 1)]).unwrap_err(),
        "no microphone capture records"
    );

    // A new app starts with no requests.
    fake.install();
    assert_eq!(call("requests", &[]).unwrap(), serde_json::json!([]));
    set_backend(None);
}

#[test]
fn the_module_gives_its_fake_to_headless_runs() {
    let fakes = crate::registry().fakes();
    assert!(fakes.iter().any(|(name, _)| *name == fake::NAME));
}
