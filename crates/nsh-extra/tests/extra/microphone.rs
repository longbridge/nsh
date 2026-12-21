//! `Microphone`'s fake (`"nsh-extra/microphone"`) in headless apps: the
//! test records into it, and the app's capture gets the frames in the
//! format it asked for, converted as a real microphone's are.

use std::task::{Context, Poll, Waker};

use nsh_core::{JsonValue, prelude::*};
use nsh_engine::EngineConfig;
use nsh_extra::microphone::{self, CaptureError, CaptureEvent, CaptureRequest};
use nsh_testing::Headless;
use serde_json::json;

const FAKE: &str = "nsh-extra/microphone";

#[component]
fn Blank() -> impl IntoElement {
    view()
}

/// An app that records from the start: its Rust code starts a capture on
/// the engine's thread and takes its frames until it ends.
#[component]
fn Recording() -> impl IntoElement {
    drop(spawn(async {
        let mut capture = microphone::capture(CaptureRequest::default());
        while capture.next().await.is_some() {}
    }));
    view()
}

/// Every event `capture` reported so far, without waiting.
fn events(capture: &mut microphone::Capture) -> Vec<CaptureEvent> {
    let mut cx = Context::from_waker(Waker::noop());
    let mut out = Vec::new();
    while let Poll::Ready(Some(event)) = capture.poll_next(&mut cx) {
        out.push(event);
    }
    out
}

/// `n` samples of `value`, as JSON.
fn samples(value: f64, n: usize) -> JsonValue {
    JsonValue::Array(vec![JsonValue::from(value); n])
}

#[test]
fn the_fake_records_frames_in_the_format_asked_for() {
    let mut app = Headless::start(EngineConfig {
        ui_sets: vec![nsh_extra::registry()],
        ..EngineConfig::new(nsh_testing::windowed_root::<Blank>())
    })
    .expect("the engine starts");
    app.first_render().expect("the app renders");

    let mut capture = microphone::capture(CaptureRequest::default());
    assert_eq!(events(&mut capture), [CaptureEvent::Start]);
    assert_eq!(
        app.call_fake(FAKE, "requests", &[]).unwrap(),
        json!([{ "sampleRate": 16000, "channels": 1, "format": "i16", "frameMs": 20 }])
    );

    // 30 ms of a 48 kHz stereo device at half scale: one 20 ms frame of
    // 16 kHz mono 16-bit PCM, the rest waiting for the next.
    app.call_fake(
        FAKE,
        "record",
        &[samples(0.5, 48 * 30 * 2), 48_000.into(), 2.into()],
    )
    .expect("the capture records");
    let frames = events(&mut capture);
    let [CaptureEvent::Frame { pcm, level }] = frames.as_slice() else {
        panic!("one frame, not {frames:?}");
    };
    assert_eq!(pcm.len(), 16 * 20 * 2);
    assert!((level - 0.5).abs() < 0.01, "{level}");

    // Ending it as the user stopping does: what is left of the last frame
    // comes first, then the end.
    app.call_fake(FAKE, "end", &[]).expect("the capture ends");
    let rest = events(&mut capture);
    assert!(
        matches!(rest.as_slice(), [CaptureEvent::Frame { pcm, .. }, CaptureEvent::End { error: None }] if !pcm.is_empty() && pcm.len() < 640),
        "{rest:?}"
    );
    assert_eq!(
        app.call_fake(FAKE, "record", &[samples(0.0, 320)]),
        Err("no microphone capture records".to_string())
    );
}

#[test]
fn a_capture_ends_when_its_app_stops() {
    // One registry: the app left running shares the fakes and sees the
    // capture of the one that stops.
    let sets = vec![nsh_extra::registry()];
    let mut recording = Headless::start(EngineConfig {
        ui_sets: sets.clone(),
        ..EngineConfig::new(nsh_testing::windowed_root::<Recording>())
    })
    .expect("the recording app starts");
    recording.first_render().expect("the recording app renders");
    let mut other = Headless::start(EngineConfig {
        ui_sets: sets.clone(),
        ..EngineConfig::new(nsh_testing::windowed_root::<Blank>())
    })
    .expect("the other app starts");
    other.first_render().expect("the other app renders");
    other
        .call_fake(FAKE, "record", &[samples(0.1, 320)])
        .expect("the recording app's capture records");

    // Its engine stops: the capture ends with it, so the microphone goes
    // off, though no engine is left to tell.
    drop(recording);
    assert_eq!(
        other.call_fake(FAKE, "record", &[samples(0.1, 320)]),
        Err("no microphone capture records".to_string())
    );
    // A failure the test gives needs a capture too.
    assert_eq!(
        other.call_fake(FAKE, "end", &[CaptureError::AudioCapture.as_str().into()]),
        Err("no microphone capture records".to_string())
    );
}
