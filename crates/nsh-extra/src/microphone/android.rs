//! Microphone capture on Android: `android.media.AudioRecord`, the API
//! Android documents for reading the microphone's PCM, with the
//! `VOICE_RECOGNITION` source (tuned for speech recognition: no automatic
//! gain or noise suppression a speech service would have to undo), 16-bit
//! samples, read on a thread of its own. A blocking `read` returns each
//! period; the thread converts it ([`super::FrameWriter`]) and reads again, so
//! nothing of the module's runs on the system's audio threads.
//!
//! A capture asks for `RECORD_AUDIO` first (`nsh::permissions`, which
//! answers at once once the user decided, and refuses while the app is in
//! the background, where Android gives no microphone); a refusal ends it
//! with `not-allowed`. The recorder opens at the request's rate and
//! channels where the device takes them (16 kHz mono on every device that
//! records speech), else at 44.1 kHz mono, which every device must take,
//! and the module converts. A microphone another app holds, or one that
//! goes (a headset unplugged mid-read), ends the capture with
//! `audio-capture`. The manifest needs `RECORD_AUDIO`, which the crate's
//! metadata declares.

#[cfg(target_os = "android")]
pub(super) use device::{available, start};

use super::CaptureError;

/// How much each `read` takes, in milliseconds.
const READ_MS: u32 = 20;

#[cfg(target_os = "android")]
mod device {
    use std::{
        sync::{
            Arc, Mutex,
            atomic::{AtomicU8, Ordering},
        },
        time::Duration,
    };

    use nsh::{
        jni::{
            JNIEnv,
            errors::Result as JniResult,
            objects::{GlobalRef, JShortArray, JValue},
        },
        permissions::{self, Permission, PermissionError},
    };

    use super::{READ_MS, Read, read_len, read_outcome};
    use crate::{
        android::block_on,
        microphone::{CaptureControl, CaptureError, CaptureRequest, CaptureSink, FrameWriter},
    };

    const RECORD_AUDIO: &str = "android.permission.RECORD_AUDIO";

    /// `MediaRecorder.AudioSource.VOICE_RECOGNITION`.
    const VOICE_RECOGNITION: i32 = 6;
    /// `AudioFormat.CHANNEL_IN_MONO`, `CHANNEL_IN_STEREO`.
    const CHANNEL_IN_MONO: i32 = 16;
    const CHANNEL_IN_STEREO: i32 = 12;
    /// `AudioFormat.ENCODING_PCM_16BIT`.
    const ENCODING_PCM_16BIT: i32 = 2;
    /// `AudioRecord.STATE_INITIALIZED`.
    const STATE_INITIALIZED: i32 = 1;
    /// `AudioRecord.RECORDSTATE_RECORDING`.
    const RECORDSTATE_RECORDING: i32 = 3;
    /// The rate every Android device records at (`AudioRecord`'s docs).
    const GUARANTEED_RATE: u32 = 44_100;

    /// What the module asked of the capture's thread.
    const RUN: u8 = 0;
    const STOP: u8 = 1;
    const ABORT: u8 = 2;

    /// Held by the thread recording: a capture that replaces another waits
    /// for its recorder to be released, as the microphone is one.
    static MICROPHONE: Mutex<()> = Mutex::new(());

    pub(in crate::microphone) async fn available() -> bool {
        nsh::with_env(has_microphone).unwrap_or(false)
    }

    /// `PackageManager.hasSystemFeature(FEATURE_MICROPHONE)`.
    fn has_microphone(env: &mut JNIEnv<'_>) -> JniResult<bool> {
        let context = crate::android::context();
        let manager = env
            .call_method(
                &context,
                "getPackageManager",
                "()Landroid/content/pm/PackageManager;",
                &[],
            )?
            .l()?;
        let feature = env.new_string("android.hardware.microphone")?;
        env.call_method(
            &manager,
            "hasSystemFeature",
            "(Ljava/lang/String;)Z",
            &[JValue::Object(&feature)],
        )?
        .z()
    }

    pub(in crate::microphone) fn start(events: CaptureSink) -> Box<dyn CaptureControl> {
        let control = Control(Arc::new(AtomicU8::new(RUN)));
        let asked = control.0.clone();
        match permissions::state(RECORD_AUDIO) {
            Ok(Permission::Granted) => spawn(events, asked),
            Ok(Permission::Default) => {
                // The prompt answers later: waited for off the caller's thread.
                let asking = permissions::request(&[RECORD_AUDIO]);
                spawn_named(move || match block_on(asking) {
                    Ok(states) if states.first() == Some(&Permission::Granted) => {
                        run(&events, &asked);
                    }
                    Ok(_) => refused(&events),
                    Err(error) => {
                        events.end(Some(permission_error(&error)));
                    }
                });
            }
            Ok(Permission::Undeclared) => {
                log::error!(
                    "capturing the microphone needs {RECORD_AUDIO} in the app's manifest: \
                     turn nsh-extra's `microphone` feature on through `nsh`, which declares it"
                );
                events.end(Some(CaptureError::NotAllowed));
            }
            Ok(_) => refused(&events),
            Err(error) => {
                events.end(Some(permission_error(&error)));
            }
        }
        Box::new(control)
    }

    fn spawn(events: CaptureSink, asked: Arc<AtomicU8>) {
        spawn_named(move || run(&events, &asked));
    }

    fn spawn_named(f: impl FnOnce() + Send + 'static) {
        if let Err(error) = std::thread::Builder::new()
            .name("nsh-microphone".into())
            .spawn(f)
        {
            log::error!("microphone: no thread to record on: {error}");
        }
    }

    fn refused(events: &CaptureSink) {
        log::info!("microphone: the user does not let the app use the microphone");
        events.end(Some(CaptureError::NotAllowed));
    }

    /// What a permission request that failed means to the capture: the app in
    /// the background has no microphone.
    fn permission_error(error: &PermissionError) -> CaptureError {
        log::warn!("microphone: the microphone was not asked for: {error}");
        match error {
            PermissionError::NoActivity(_) => CaptureError::NotAllowed,
            _ => CaptureError::Failed,
        }
    }

    /// A capture as the module controls it, from any thread: what it asks the
    /// capture's thread, which looks between reads.
    struct Control(Arc<AtomicU8>);

    impl CaptureControl for Control {
        fn stop(&mut self) {
            // An abort that came first stays one.
            _ = self
                .0
                .compare_exchange(RUN, STOP, Ordering::AcqRel, Ordering::Acquire);
        }

        fn abort(&mut self) {
            self.0.store(ABORT, Ordering::Release);
        }
    }

    /// Records for `sink` until the module stops or aborts it, or the
    /// microphone fails. On the capture's thread.
    fn run(sink: &CaptureSink, asked: &AtomicU8) {
        // The capture this one replaced releases its recorder first.
        let _microphone = MICROPHONE.lock().unwrap_or_else(|e| e.into_inner());
        match asked.load(Ordering::Acquire) {
            ABORT => return,
            STOP => {
                sink.end(None);
                return;
            }
            _ => {}
        }
        if sink.is_ended() {
            return;
        }
        let outcome = nsh::with_env(|env| record(env, sink, asked));
        match outcome {
            Ok(Ok(())) => {}
            Ok(Err(error)) => _ = sink.end(Some(error)),
            Err(error) => {
                log::warn!("microphone: the recorder failed: {error}");
                sink.end(Some(CaptureError::AudioCapture));
            }
        }
    }

    /// An `AudioRecord` opened for capturing, and its format.
    struct Recorder {
        record: GlobalRef,
        rate: u32,
        channels: u16,
    }

    /// Opens, records and releases the recorder: `Ok(Err(_))` for a capture
    /// that ended with an error, `Ok(Ok(()))` for one ended without (its end
    /// reported) or aborted.
    fn record(
        env: &mut JNIEnv<'_>,
        sink: &CaptureSink,
        asked: &AtomicU8,
    ) -> JniResult<Result<(), CaptureError>> {
        let Some(recorder) = open(env, sink.request())? else {
            return Ok(Err(CaptureError::AudioCapture));
        };
        let result = read_until_asked(env, &recorder, sink, asked);
        // Released whatever happened: the microphone goes back to the system.
        let _ = env.call_method(&recorder.record, "stop", "()V", &[]);
        let _ = env.call_method(&recorder.record, "release", "()V", &[]);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        result
    }

    /// The recorder for `request`: at its rate and channels when the device
    /// takes them, else at the rate every device takes, mono. `None` when no
    /// recorder opens (another app holds the microphone).
    fn open(env: &mut JNIEnv<'_>, request: &CaptureRequest) -> JniResult<Option<Recorder>> {
        let wanted = (request.sample_rate, request.channels);
        let mut formats = vec![wanted];
        if request.channels == 2 {
            formats.push((request.sample_rate, 1));
        }
        if request.sample_rate != GUARANTEED_RATE {
            formats.push((GUARANTEED_RATE, 1));
        }
        for (rate, channels) in formats {
            if let Some(record) = open_at(env, rate, channels)? {
                return Ok(Some(Recorder {
                    record,
                    rate,
                    channels,
                }));
            }
        }
        log::warn!("microphone: no recorder opens (another app may hold the microphone)");
        Ok(None)
    }

    /// An initialized `AudioRecord` at `rate` Hz and `channels` channels.
    fn open_at(env: &mut JNIEnv<'_>, rate: u32, channels: u16) -> JniResult<Option<GlobalRef>> {
        let mask = if channels == 2 {
            CHANNEL_IN_STEREO
        } else {
            CHANNEL_IN_MONO
        };
        let min = env
            .call_static_method(
                "android/media/AudioRecord",
                "getMinBufferSize",
                "(III)I",
                &[
                    JValue::Int(rate as i32),
                    JValue::Int(mask),
                    JValue::Int(ENCODING_PCM_16BIT),
                ],
            )?
            .i()?;
        if min <= 0 {
            // The device does not record this format.
            return Ok(None);
        }
        // Room for a few reads, so a late thread does not lose audio.
        let read = read_len(rate, channels) * 2;
        let size = min.max(read as i32 * 4);
        let record = match env.new_object(
            "android/media/AudioRecord",
            "(IIIII)V",
            &[
                JValue::Int(VOICE_RECOGNITION),
                JValue::Int(rate as i32),
                JValue::Int(mask),
                JValue::Int(ENCODING_PCM_16BIT),
                JValue::Int(size),
            ],
        ) {
            Ok(record) => record,
            Err(_) => {
                // An `IllegalArgumentException`: not this format.
                if env.exception_check()? {
                    env.exception_clear()?;
                }
                return Ok(None);
            }
        };
        let state = env.call_method(&record, "getState", "()I", &[])?.i()?;
        if state != STATE_INITIALIZED {
            env.call_method(&record, "release", "()V", &[])?;
            return Ok(None);
        }
        Ok(Some(env.new_global_ref(record)?))
    }

    /// Reads until the module asks the thread to stop or abort, or the
    /// recorder fails.
    fn read_until_asked(
        env: &mut JNIEnv<'_>,
        recorder: &Recorder,
        sink: &CaptureSink,
        asked: &AtomicU8,
    ) -> JniResult<Result<(), CaptureError>> {
        env.call_method(&recorder.record, "startRecording", "()V", &[])?;
        let state = env
            .call_method(&recorder.record, "getRecordingState", "()I", &[])?
            .i()?;
        if state != RECORDSTATE_RECORDING {
            // Another app records (Android 9 and earlier give the microphone to
            // one app at a time).
            log::warn!(
                "microphone: the recorder does not record (another app may hold the microphone)"
            );
            return Ok(Err(CaptureError::AudioCapture));
        }
        sink.start();
        let len = read_len(recorder.rate, recorder.channels);
        // Allocated once: each read fills them again.
        let array: JShortArray<'_> = env.new_short_array(len as i32)?;
        let mut samples = vec![0i16; len];
        let mut writer: FrameWriter = sink.writer(recorder.rate, recorder.channels);
        loop {
            match asked.load(Ordering::Acquire) {
                ABORT => return Ok(Ok(())),
                STOP => {
                    writer.flush();
                    sink.end(None);
                    return Ok(Ok(()));
                }
                _ => {}
            }
            let read = env
                .call_method(
                    &recorder.record,
                    "read",
                    "([SII)I",
                    &[
                        JValue::Object(&array),
                        JValue::Int(0),
                        JValue::Int(len as i32),
                    ],
                )?
                .i()?;
            match read_outcome(read, recorder.channels) {
                Read::Samples(n) => {
                    env.get_short_array_region(&array, 0, &mut samples[..n])?;
                    if !writer.write_i16(&samples[..n]) {
                        // Ended meanwhile (replaced, aborted).
                        return Ok(Ok(()));
                    }
                }
                Read::Again => std::thread::sleep(Duration::from_millis(u64::from(READ_MS / 2))),
                Read::Failed(error) => {
                    log::warn!("microphone: AudioRecord.read failed ({read})");
                    return Ok(Err(error));
                }
            }
        }
    }
}

/// Samples (all channels) one read takes.
fn read_len(rate: u32, channels: u16) -> usize {
    (rate * READ_MS / 1000) as usize * usize::from(channels)
}

/// What one `AudioRecord.read` returned.
#[derive(Debug, PartialEq, Eq)]
enum Read {
    /// This many samples, whole frames of every channel.
    Samples(usize),
    /// Nothing yet.
    Again,
    /// The recorder failed: the capture ends.
    Failed(CaptureError),
}

/// What `read`, `AudioRecord.read`'s answer, means: a count of samples or
/// an `AudioRecord.ERROR_*` code.
fn read_outcome(read: i32, channels: u16) -> Read {
    match read {
        0 => Read::Again,
        n if n > 0 => {
            // Whole frames only: a short read of stereo stays aligned.
            let n = n as usize;
            Read::Samples(n - n % usize::from(channels))
        }
        // `ERROR_DEAD_OBJECT`: the microphone went (a headset unplugged,
        // the audio server restarted).
        -6 => Read::Failed(CaptureError::AudioCapture),
        // `ERROR_INVALID_OPERATION`: not recording any more (another app
        // took the microphone).
        -3 => Read::Failed(CaptureError::AudioCapture),
        // `ERROR_BAD_VALUE`, `ERROR`.
        _ => Read::Failed(CaptureError::Failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_mean_samples_or_the_end() {
        assert_eq!(read_outcome(320, 1), Read::Samples(320));
        assert_eq!(read_outcome(321, 2), Read::Samples(320));
        assert_eq!(read_outcome(0, 1), Read::Again);
        assert_eq!(
            read_outcome(-6, 1),
            Read::Failed(CaptureError::AudioCapture)
        );
        assert_eq!(
            read_outcome(-3, 1),
            Read::Failed(CaptureError::AudioCapture)
        );
        assert_eq!(read_outcome(-2, 1), Read::Failed(CaptureError::Failed));
        assert_eq!(read_outcome(-1, 1), Read::Failed(CaptureError::Failed));
    }

    #[test]
    fn a_read_is_twenty_milliseconds() {
        assert_eq!(read_len(16_000, 1), 320);
        assert_eq!(read_len(44_100, 2), 1764);
    }
}
