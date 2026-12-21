//! Microphone capture on macOS and iOS: an `AVAudioEngine` input tap, the
//! API Apple documents for reading the microphone's buffers as they come.
//! AVFoundation is loaded dynamically, as `speech`'s; iOS links AVFAudio
//! for the audio session's notification names.
//!
//! A capture asks for the microphone (the system's prompt, the first time;
//! the app's `Info.plist` must explain it with `NSMicrophoneUsageDescription`,
//! which `nsh` adds from the crate's metadata when the feature is on), then
//! records. Captures start and stop on the main thread, where the module's
//! calls are taken: one at a time, the microphone is one. On iOS the
//! shared `AVAudioSession` is set to record while the capture runs and
//! restored after; an interruption (a call), a route change that takes
//! the input away or the engine's reconfiguration ends the capture with
//! [`CaptureError::AudioCapture`]. On macOS the engine's reconfiguration
//! (the input device changed or went) ends it the same way.
//!
//! The tap's block runs on a thread of the engine's, not on the real-time
//! I/O thread: the buffers are converted there ([`FrameWriter`]), and the
//! main thread takes the writer only to flush it when the capture stops.

use std::{
    cell::{Cell, RefCell},
    ffi::CStr,
    ptr,
    sync::{Arc, LazyLock, Mutex},
};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool},
};
use objc2_foundation::NSString;

use super::{CaptureControl, CaptureError, CaptureSink, FrameWriter};
#[cfg(target_os = "ios")]
use crate::ios_audio as ios;

/// The usage description the system requires before it asks the user.
const USAGE_KEY: &str = "NSMicrophoneUsageDescription";

nsh_core::pooled_thread_local! {
    /// The capture running, on the main thread.
    static CAPTURE: RefCell<Option<Capture>> = const { RefCell::new(None) };
    /// The id the next capture takes, on the main thread.
    static NEXT: Cell<u64> = const { Cell::new(1) };
}

/// The capture running.
struct Capture {
    id: u64,
    sink: CaptureSink,
    /// Set once it records; `None` while the user is asked.
    audio: Option<Audio>,
    /// `stop()` came before it recorded.
    stop_asked: bool,
}

/// What a recording capture holds.
struct Audio {
    // Observers go before the engine, the audio session is restored last.
    #[cfg(target_os = "ios")]
    _observers: ios::Observers,
    #[cfg(target_os = "macos")]
    _observer: Option<macos::Observer>,
    engine: Retained<AnyObject>,
    input: Retained<AnyObject>,
    /// The tap's converter, shared with the tap's thread.
    writer: Arc<Mutex<FrameWriter>>,
    #[cfg(target_os = "ios")]
    _session: ios::AudioSession,
}

/// Whether AVFoundation loads and the device has an audio input. Whether
/// the user allows it is asked when a capture starts.
pub(super) async fn available() -> bool {
    if !frameworks() {
        return false;
    }
    let Some(device) = AnyClass::get(c"AVCaptureDevice") else {
        return false;
    };
    // `AVMediaTypeAudio`'s value.
    let audio = NSString::from_str("soun");
    // SAFETY: AVFoundation's documented class method, taking a media type;
    // it answers without asking the user.
    let default: Option<Retained<AnyObject>> =
        unsafe { msg_send![device, defaultDeviceWithMediaType: &*audio] };
    default.is_some()
}

/// Starts a capture on the main thread, reporting to `events`.
pub(super) fn start(events: CaptureSink) -> Box<dyn CaptureControl> {
    let control = Control::default();
    let id = control.id.clone();
    main(move || {
        let capture = NEXT.with(|next| {
            let capture = next.get();
            next.set(capture + 1);
            capture
        });
        *id.lock().unwrap_or_else(|e| e.into_inner()) = Some(capture);
        begin(capture, events);
    });
    Box::new(control)
}

/// A capture as the module controls it, from any thread: each call is
/// taken to the main thread, after the capture's start.
#[derive(Default)]
struct Control {
    /// The capture's id, once it started on the main thread.
    id: Arc<Mutex<Option<u64>>>,
}

impl Control {
    /// Runs `f` with the capture's id on the main thread.
    fn on_main(&self, f: impl FnOnce(u64) + Send + 'static) {
        let id = self.id.clone();
        main(move || {
            if let Some(id) = *id.lock().unwrap_or_else(|e| e.into_inner()) {
                f(id);
            }
        });
    }
}

impl CaptureControl for Control {
    fn stop(&mut self) {
        self.on_main(stop);
    }

    fn abort(&mut self) {
        self.on_main(abort);
    }
}

fn begin(id: u64, sink: CaptureSink) {
    // Ended before it reached the main thread (aborted, replaced): a stale
    // start must not end the capture running.
    if sink.is_ended() {
        return;
    }
    // The module ended the one running before it started this one; one
    // left here ends now all the same: the microphone is one.
    if let Some(running) = CAPTURE.with(|c| c.borrow().as_ref().map(|c| c.id)) {
        finish(running, None);
    }
    if !frameworks() {
        sink.end(Some(CaptureError::Unavailable));
        return;
    }
    if !usage_described() {
        log::error!(
            "capturing the microphone needs NSMicrophoneUsageDescription in the app's Info.plist"
        );
        sink.end(Some(CaptureError::NotAllowed));
        return;
    }
    let Some(device) = AnyClass::get(c"AVCaptureDevice") else {
        sink.end(Some(CaptureError::Unavailable));
        return;
    };
    CAPTURE.with(|c| {
        *c.borrow_mut() = Some(Capture {
            id,
            sink,
            audio: None,
            stop_asked: false,
        })
    });
    // The handler runs on a queue of the framework's.
    let handler = RcBlock::new(move |granted: Bool| {
        let granted = granted.as_bool();
        main(move || {
            if granted {
                record(id);
            } else {
                finish(id, Some(CaptureError::NotAllowed));
            }
        });
    });
    let audio = NSString::from_str("soun");
    // SAFETY: AVFoundation's documented class method, taking a media type
    // and a block of whether the user granted it.
    unsafe {
        let _: () = msg_send![
            device,
            requestAccessForMediaType: &*audio,
            completionHandler: &*handler
        ];
    }
}

/// Starts recording for capture `id`, once the user allowed it.
fn record(id: u64) {
    let Some((sink, stop_asked)) = CAPTURE.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|c| c.id == id)
            .map(|c| (c.sink.clone(), c.stop_asked))
    }) else {
        return;
    };
    if stop_asked {
        finish(id, None);
        return;
    }
    match open(id, &sink) {
        Ok(audio) => {
            CAPTURE.with(|c| {
                if let Some(capture) = c.borrow_mut().as_mut().filter(|c| c.id == id) {
                    capture.audio = Some(audio);
                }
            });
            sink.start();
        }
        Err(error) => finish(id, Some(error)),
    }
}

/// The engine recording for capture `id`, its frames to `sink`.
fn open(id: u64, sink: &CaptureSink) -> Result<Audio, CaptureError> {
    let engine_class = AnyClass::get(c"AVAudioEngine").ok_or(CaptureError::Unavailable)?;
    #[cfg(target_os = "ios")]
    let session = ios::AudioSession::record().ok_or(CaptureError::AudioCapture)?;
    // SAFETY: AVFAudio's documented API, sent on the main thread; every
    // object is checked before it is used.
    unsafe {
        let engine: Retained<AnyObject> = msg_send![engine_class, new];
        // Engine notifications come on a queue of the engine's: the capture
        // ends on the main thread, where `finish` checks its id.
        let interrupted = move || main(move || finish(id, Some(CaptureError::AudioCapture)));
        #[cfg(target_os = "ios")]
        let observers = session.observe(&engine, interrupted);
        #[cfg(target_os = "macos")]
        let observer = macos::Observer::new(&engine, interrupted);
        let input: Retained<AnyObject> = msg_send![&engine, inputNode];
        let format: Option<Retained<AnyObject>> = msg_send![&input, outputFormatForBus: 0usize];
        let format = format.ok_or(CaptureError::AudioCapture)?;
        let rate: f64 = msg_send![&format, sampleRate];
        let channels: u32 = msg_send![&format, channelCount];
        if rate < 1.0 || channels == 0 {
            // No microphone.
            return Err(CaptureError::AudioCapture);
        }
        let writer = Arc::new(Mutex::new(sink.writer(
            rate.round() as u32,
            channels.min(u32::from(u16::MAX)) as u16,
        )));
        let tap_writer = writer.clone();
        let tap = RcBlock::new(move |buffer: *mut AnyObject, _when: *mut AnyObject| {
            if let Some(buffer) = buffer.as_ref() {
                let mut writer = tap_writer.lock().unwrap_or_else(|e| e.into_inner());
                write(buffer, &mut writer);
            }
        });
        // About 20 ms at 48 kHz: the engine may choose another size.
        let _: () = msg_send![
            &input,
            installTapOnBus: 0usize,
            bufferSize: 1024u32,
            format: &*format,
            block: &*tap
        ];
        let _: () = msg_send![&engine, prepare];
        let mut error: *mut AnyObject = ptr::null_mut();
        let started: bool = msg_send![&engine, startAndReturnError: &mut error];
        if !started {
            let _: () = msg_send![&input, removeTapOnBus: 0usize];
            return Err(CaptureError::AudioCapture);
        }
        Ok(Audio {
            #[cfg(target_os = "ios")]
            _observers: observers,
            #[cfg(target_os = "macos")]
            _observer: observer,
            engine,
            input,
            writer,
            #[cfg(target_os = "ios")]
            _session: session,
        })
    }
}

/// Converts the samples of `buffer` (an `AVAudioPCMBuffer`) into frames.
///
/// # Safety
///
/// `buffer` is an `AVAudioPCMBuffer`, valid while the tap's block runs.
unsafe fn write(buffer: &AnyObject, writer: &mut FrameWriter) {
    // SAFETY: AVAudioPCMBuffer's documented getters; its channel data holds
    // `frameLength` frames at `stride`, one pointer per channel or one
    // interleaved buffer.
    unsafe {
        let frames: u32 = msg_send![buffer, frameLength];
        let stride: usize = msg_send![buffer, stride];
        let format: Retained<AnyObject> = msg_send![buffer, format];
        let interleaved: bool = msg_send![&format, isInterleaved];
        let frames = frames as usize;
        let floats: *const *const f32 = msg_send![buffer, floatChannelData];
        if !floats.is_null() {
            writer.write_with(frames, |f, c| sample(floats, interleaved, stride, f, c));
            return;
        }
        let ints: *const *const i16 = msg_send![buffer, int16ChannelData];
        if !ints.is_null() {
            writer.write_with(frames, |f, c| {
                f32::from(sample(ints, interleaved, stride, f, c)) / 32768.0
            });
        }
    }
}

/// Sample `frame` of `channel` in an `AVAudioPCMBuffer`'s channel data.
///
/// # Safety
///
/// `data` is the buffer's channel data and `frame` / `channel` are within
/// it.
unsafe fn sample<T: Copy>(
    data: *const *const T,
    interleaved: bool,
    stride: usize,
    frame: usize,
    channel: usize,
) -> T {
    // SAFETY: as the caller promises.
    unsafe {
        if interleaved {
            *(*data).add(frame * stride + channel)
        } else {
            *(*data.add(channel)).add(frame * stride)
        }
    }
}

/// Stops capture `id`: what was recorded of the last frame, then the end.
fn stop(id: u64) {
    let recording = CAPTURE.with(|c| {
        let mut c = c.borrow_mut();
        let Some(capture) = c.as_mut().filter(|c| c.id == id) else {
            return false;
        };
        capture.stop_asked = true;
        capture.audio.is_some()
    });
    if recording {
        finish(id, None);
    }
}

/// Ends capture `id` at once; the module already ended its sink.
fn abort(id: u64) {
    if let Some(capture) = take(id) {
        close(&capture);
    }
}

/// Ends capture `id`, reporting its end (with `error`): without an error,
/// what was recorded of the last frame first.
fn finish(id: u64, error: Option<CaptureError>) {
    if let Some(capture) = take(id) {
        close(&capture);
        if error.is_none()
            && let Some(audio) = &capture.audio
        {
            audio
                .writer
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .flush();
        }
        capture.sink.end(error);
    }
}

fn take(id: u64) -> Option<Capture> {
    CAPTURE.with(|c| {
        let mut c = c.borrow_mut();
        if c.as_ref().is_some_and(|c| c.id == id) {
            c.take()
        } else {
            None
        }
    })
}

/// Turns the microphone off: the engine stops and the tap goes, so the
/// writer gets nothing more.
fn close(capture: &Capture) {
    if let Some(audio) = &capture.audio {
        // SAFETY: AVAudioEngine's documented API, on the main thread; the
        // tap was installed once and is removed once.
        unsafe {
            let running: bool = msg_send![&audio.engine, isRunning];
            if running {
                let _: () = msg_send![&audio.engine, stop];
            }
            let _: () = msg_send![&audio.input, removeTapOnBus: 0usize];
        }
    }
}

/// Runs `f` on the main thread, after what was queued there before.
fn main(f: impl FnOnce() + Send + 'static) {
    DispatchQueue::main().exec_async(f);
}

/// Whether AVFoundation is loaded (it is not linked).
fn frameworks() -> bool {
    static LOADED: LazyLock<bool> =
        LazyLock::new(|| load(c"/System/Library/Frameworks/AVFoundation.framework/AVFoundation"));
    *LOADED
}

fn load(framework: &CStr) -> bool {
    // SAFETY: loads a system framework; the handle is never closed.
    let loaded = !unsafe { libc::dlopen(framework.as_ptr(), libc::RTLD_LAZY) }.is_null();
    if !loaded {
        log::error!("cannot load {}", framework.to_string_lossy());
    }
    loaded
}

/// Whether the app's `Info.plist` explains why it records, which the
/// system requires before it asks the user (it ends an app that asks
/// without). An executable without a bundle (the macOS development host)
/// gets a generic explanation: the terminal that runs it is who the system
/// asks for.
fn usage_described() -> bool {
    use objc2_foundation::NSBundle;
    let bundle = NSBundle::mainBundle();
    let key = NSString::from_str(USAGE_KEY);
    if bundle.objectForInfoDictionaryKey(&key).is_some() {
        return true;
    }
    let bare = cfg!(target_os = "macos") && !bundle.bundlePath().to_string().ends_with(".app");
    if !bare {
        return false;
    }
    let Some(info) = bundle.infoDictionary() else {
        return false;
    };
    // SAFETY: `isKindOfClass:` takes any class; `setObject:forKey:` is sent
    // only to a mutable dictionary, with a string key and value.
    unsafe {
        let Some(mutable) = AnyClass::get(c"NSMutableDictionary") else {
            return false;
        };
        let is_mutable: bool = msg_send![&*info, isKindOfClass: mutable];
        if !is_mutable {
            return false;
        }
        let why = NSString::from_str("The app you are developing records the microphone.");
        let _: () = msg_send![&*info, setObject: &*why, forKey: &*key];
    }
    true
}

/// The engine's reconfiguration on macOS, which iOS observes with the
/// audio session's notifications.
#[cfg(target_os = "macos")]
mod macos {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::{
        rc::Retained,
        runtime::{AnyObject, ProtocolObject},
    };
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSObjectProtocol, NSString};

    /// Observes one engine's reconfiguration (its input device changed or
    /// went) until dropped.
    pub(super) struct Observer(Retained<ProtocolObject<dyn NSObjectProtocol>>);

    impl Observer {
        /// `None` when AVFAudio does not name the notification.
        pub(super) fn new(
            engine: &AnyObject,
            changed: impl Fn() + Send + Sync + 'static,
        ) -> Option<Self> {
            let name = name()?;
            let block = RcBlock::new(move |_: NonNull<NSNotification>| changed());
            // SAFETY: the center copies the block, which can run on any
            // posting thread; the token is removed before the engine goes.
            let token = unsafe {
                NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                    Some(name),
                    Some(engine),
                    None,
                    &block,
                )
            };
            Some(Self(token))
        }
    }

    impl Drop for Observer {
        fn drop(&mut self) {
            // SAFETY: the token was returned by this center.
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(self.0.as_ref()) };
        }
    }

    /// `AVAudioEngineConfigurationChangeNotification`, from the loaded
    /// framework (AVFoundation is not linked).
    pub(super) fn name() -> Option<&'static NSString> {
        // SAFETY: AVFAudio exports the name as an `NSString *const`, alive
        // for the process once the framework is loaded.
        unsafe {
            let symbol = libc::dlsym(
                libc::RTLD_DEFAULT,
                c"AVAudioEngineConfigurationChangeNotification".as_ptr(),
            );
            if symbol.is_null() {
                return None;
            }
            (*(symbol as *const *const NSString)).as_ref()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_data_is_read_planar_or_interleaved() {
        let left = [0.1f32, 0.2, 0.3];
        let right = [0.4f32, 0.5, 0.6];
        let planar = [left.as_ptr(), right.as_ptr()];
        let interleaved = [0.1f32, 0.4, 0.2, 0.5, 0.3, 0.6];
        let one = [interleaved.as_ptr()];
        for frame in 0..3 {
            // SAFETY: the frames and channels are within the arrays.
            unsafe {
                assert_eq!(sample(planar.as_ptr(), false, 1, frame, 0), left[frame]);
                assert_eq!(sample(planar.as_ptr(), false, 1, frame, 1), right[frame]);
                assert_eq!(sample(one.as_ptr(), true, 2, frame, 0), left[frame]);
                assert_eq!(sample(one.as_ptr(), true, 2, frame, 1), right[frame]);
            }
        }
    }

    #[test]
    fn the_configuration_change_is_named_once_avfoundation_loads() {
        if frameworks() {
            #[cfg(target_os = "macos")]
            assert!(macos::name().is_some());
        }
    }
}
