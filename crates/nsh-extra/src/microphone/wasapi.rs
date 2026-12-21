//! Microphone capture on Windows: WASAPI's capture client
//! (`IAudioClient` and `IAudioCaptureClient`), the API Windows documents for
//! reading an endpoint's PCM, on the default capture device in shared mode,
//! event-driven. Each capture runs on a thread of its own in the
//! multithreaded apartment: the audio engine signals an event each period,
//! the thread drains the packets and converts them
//! ([`super::FrameWriter`]), so nothing of the module's runs on the audio
//! engine's own threads.
//!
//! The stream is opened as 32-bit floats at the device's mix rate and
//! channels (`AUTOCONVERTPCM` lets the engine hand floats whatever the
//! device's own format), and the module mixes and resamples to the request.
//! While the microphone's privacy setting (Settings > Privacy & security >
//! Microphone) keeps desktop apps from it, a capture ends with
//! `not-allowed`; without a microphone, or when it goes mid-capture
//! (unplugged, the default device changed), with `audio-capture`.
//! Unpackaged apps, as `nsh package` makes them, declare nothing for it.

use super::CaptureError;

/// `E_ACCESSDENIED`: the microphone's privacy setting keeps the app from it.
const ACCESS_DENIED: u32 = 0x8007_0005;
/// `HRESULT_FROM_WIN32(ERROR_NOT_FOUND)`: no capture endpoint.
const NOT_FOUND: u32 = 0x8007_0490;
/// `AUDCLNT_E_DEVICE_INVALIDATED`: the endpoint went (unplugged, disabled).
const DEVICE_INVALIDATED: u32 = 0x8889_0004;
/// `AUDCLNT_E_DEVICE_IN_USE`: another app holds it exclusively.
const DEVICE_IN_USE: u32 = 0x8889_000A;
/// `AUDCLNT_E_SERVICE_NOT_RUNNING`: the Windows Audio service is off.
const SERVICE_NOT_RUNNING: u32 = 0x8889_0010;

/// What a failed call's `HRESULT` means to the capture.
fn hresult_error(code: i32) -> CaptureError {
    match code as u32 {
        ACCESS_DENIED => {
            log::warn!(
                "microphone: the microphone's privacy settings keep the app from it \
                 (Settings > Privacy & security > Microphone)"
            );
            CaptureError::NotAllowed
        }
        NOT_FOUND | DEVICE_INVALIDATED | DEVICE_IN_USE => CaptureError::AudioCapture,
        SERVICE_NOT_RUNNING => CaptureError::Unavailable,
        _ => CaptureError::Failed,
    }
}

#[cfg(target_os = "windows")]
pub(super) use self::platform::{available, start};

#[cfg(target_os = "windows")]
mod platform {
    use std::sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    };

    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Media::{
            Audio::{
                AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
                IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture,
                eConsole,
            },
            Multimedia::WAVE_FORMAT_IEEE_FLOAT,
        },
        System::{
            Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
                CoUninitialize,
            },
            Threading::{CreateEventW, WaitForSingleObject},
        },
    };

    use super::hresult_error;
    use crate::microphone::{CaptureControl, CaptureError, CaptureSink};

    /// The shared-mode buffer asked for, in 100-nanosecond units: 200 ms,
    /// room for the thread to be late without losing audio.
    const BUFFER: i64 = 2_000_000;
    /// How long the thread waits for a period's event before it checks
    /// whether it was told to end, in milliseconds.
    const WAIT_MS: u32 = 100;

    /// What the module told a capture's thread.
    const RUN: u8 = 0;
    const STOP: u8 = 1;
    const ABORT: u8 = 2;

    /// The thread's COM apartment, the multithreaded one, left when it
    /// goes.
    struct Apartment(bool);

    impl Apartment {
        fn enter() -> Self {
            // SAFETY: the thread is new and its own; every COM object of it
            // is gone before the matching `CoUninitialize`.
            Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
        }
    }

    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: pairs the `CoInitializeEx` above.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// The default capture endpoint.
    fn default_device() -> windows::core::Result<IMMDevice> {
        // SAFETY: documented COM calls in the thread's apartment.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            enumerator.GetDefaultAudioEndpoint(eCapture, eConsole)
        }
    }

    /// Asks on a short-lived thread of its own, in the multithreaded
    /// apartment, whether there is a default capture endpoint; it asks the
    /// user nothing.
    pub(in crate::microphone) async fn available() -> bool {
        let (sender, answer) = tokio::sync::oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("nsh-microphone-available".into())
            .spawn(move || {
                let apartment = Apartment::enter();
                let found = default_device().is_ok();
                drop(apartment);
                let _ = sender.send(found);
            });
        if let Err(error) = spawned {
            log::error!("microphone: cannot tell whether one is there: {error}");
            return false;
        }
        answer.await.unwrap_or(false)
    }

    pub(in crate::microphone) fn start(events: CaptureSink) -> Box<dyn CaptureControl> {
        let told = Arc::new(AtomicU8::new(RUN));
        let control = Box::new(Control { told: told.clone() });
        let sink = events.clone();
        let spawned = std::thread::Builder::new()
            .name("nsh-microphone".into())
            .spawn(move || {
                let _apartment = Apartment::enter();
                let error = match run(&sink, &told) {
                    Ok(()) => None,
                    Err(error) => {
                        log::warn!("microphone: the capture failed: {error}");
                        Some(hresult_error(error.code().0))
                    }
                };
                if told.load(Ordering::Acquire) != ABORT {
                    sink.end(error);
                }
            });
        if let Err(error) = spawned {
            log::error!("microphone: the capture cannot start: {error}");
            events.end(Some(CaptureError::Failed));
        }
        control
    }

    /// An event handle, closed when it goes.
    struct Event(HANDLE);

    impl Drop for Event {
        fn drop(&mut self) {
            // SAFETY: the handle is this guard's, open until now.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// The device's mix format, freed when it goes.
    struct MixFormat(*mut WAVEFORMATEX);

    impl Drop for MixFormat {
        fn drop(&mut self) {
            // SAFETY: `GetMixFormat` allocated it with the COM allocator.
            unsafe { CoTaskMemFree(Some(self.0.cast())) };
        }
    }

    /// Captures until the module tells the thread to end, or a call
    /// fails.
    fn run(sink: &CaptureSink, told: &AtomicU8) -> windows::core::Result<()> {
        let device = default_device()?;
        // SAFETY: documented WASAPI calls in the thread's apartment, each
        // pointer valid for the call; the buffer `GetBuffer` lends is read
        // only before its `ReleaseBuffer`.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let (rate, channels) = {
                let mix = MixFormat(client.GetMixFormat()?);
                ((*mix.0).nSamplesPerSec, (*mix.0).nChannels)
            };
            let block = channels * 4;
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
                nChannels: channels,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * u32::from(block),
                nBlockAlign: block,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER,
                0,
                &format,
                None,
            )?;
            let event = Event(CreateEventW(None, false, false, None)?);
            client.SetEventHandle(event.0)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            let mut writer = sink.writer(rate, channels);
            client.Start()?;
            sink.start();
            let silent = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
            // Silence the device flags as such, written as zeros.
            let mut zeros = Vec::new();
            let result = loop {
                match told.load(Ordering::Acquire) {
                    RUN => {}
                    STOP => {
                        writer.flush();
                        break Ok(());
                    }
                    _ => break Ok(()),
                }
                if WaitForSingleObject(event.0, WAIT_MS) != WAIT_OBJECT_0 {
                    continue;
                }
                let drained: windows::core::Result<()> = (|| {
                    while capture.GetNextPacketSize()? > 0 {
                        let mut data = std::ptr::null_mut();
                        let mut frames = 0;
                        let mut flags = 0;
                        capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                        let len = frames as usize * usize::from(channels);
                        if flags & silent != 0 || data.is_null() {
                            zeros.resize(len, 0.0);
                            writer.write_f32(&zeros);
                        } else {
                            // The engine hands floats of the format asked
                            // for, `frames` of `channels` each.
                            let samples = std::slice::from_raw_parts(data.cast::<f32>(), len);
                            writer.write_f32(samples);
                        }
                        capture.ReleaseBuffer(frames)?;
                    }
                    Ok(())
                })();
                if let Err(error) = drained {
                    break Err(error);
                }
            };
            let _ = client.Stop();
            result
        }
    }

    /// A capture as the module controls it, from any thread: its thread
    /// sees what it was told within a period.
    struct Control {
        told: Arc<AtomicU8>,
    }

    impl CaptureControl for Control {
        fn stop(&mut self) {
            let _ = self
                .told
                .compare_exchange(RUN, STOP, Ordering::AcqRel, Ordering::Acquire);
        }

        fn abort(&mut self) {
            self.told.store(ABORT, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hresults_map_to_capture_errors() {
        assert_eq!(
            hresult_error(0x8007_0005_u32 as i32),
            CaptureError::NotAllowed
        );
        for code in [0x8007_0490_u32, 0x8889_0004, 0x8889_000A] {
            assert_eq!(
                hresult_error(code as i32),
                CaptureError::AudioCapture,
                "{code:#x}"
            );
        }
        assert_eq!(
            hresult_error(0x8889_0010_u32 as i32),
            CaptureError::Unavailable
        );
        assert_eq!(hresult_error(0x8000_4005_u32 as i32), CaptureError::Failed);
    }
}
