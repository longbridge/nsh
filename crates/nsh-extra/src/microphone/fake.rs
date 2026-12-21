//! The microphone of headless runs (`nsh test`): the fake
//! `"nsh-extra/microphone"` ([`nsh_core::fake`]), which the headless driver
//! installs as the module's backend before the app starts. A test calls it
//! by name (TS `app.fake("nsh-extra/microphone", method, args)`, Rust
//! `Headless::call_fake`): `record` `[samples]` records interleaved float
//! samples (`-1` to `1`) at the capture's own rate and channels, or
//! `[samples, sampleRate, channels]` at a device's, which the module
//! converts as it converts a real microphone's; `end` `[]` / `[error]`
//! ends the capture (what was recorded of the last frame comes first when
//! it ends without an error); and `requests` `[]` lists what the captures
//! asked for (`[{ sampleRate, channels, format, frameMs }]`). The app's
//! captures start at once, as if the user allowed the microphone. The
//! website's `Microphone` section documents the methods for apps.

use std::sync::{Arc, Mutex, MutexGuard};

use nsh_core::{JsonValue, fake::Fake};

use super::{
    CaptureControl, CaptureError, CaptureRequest, CaptureSink, FrameWriter, MicrophoneBackend,
};

/// The name tests call the fake by.
pub(crate) const NAME: &str = "nsh-extra/microphone";

/// What the fake microphone records and runs.
#[derive(Default)]
struct Captures {
    /// The capture recording, with its writer at the device's format.
    running: Option<Running>,
    /// What every capture asked for, in order.
    requests: Vec<CaptureRequest>,
    /// Captures started, for their ids.
    started: u64,
}

struct Running {
    id: u64,
    sink: CaptureSink,
    /// The writer of the last device format recorded:
    /// `(rate, channels, writer)`.
    writer: Option<(u32, u16, FrameWriter)>,
}

impl Running {
    /// The writer for audio of `rate` Hz and `channels` channels; a new
    /// one when the format changes (a device change).
    fn writer(&mut self, rate: u32, channels: u16) -> &mut FrameWriter {
        if !matches!(&self.writer, Some((r, c, _)) if *r == rate && *c == channels) {
            self.writer = Some((rate, channels, self.sink.writer(rate, channels)));
        }
        &mut self.writer.as_mut().expect("just set").2
    }
}

/// The fake microphone the test records into.
#[derive(Clone, Default)]
pub(crate) struct FakeMicrophone(Arc<Mutex<Captures>>);

impl FakeMicrophone {
    fn captures(&self) -> MutexGuard<'_, Captures> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records `samples` (interleaved, `-1.0..=1.0`) of `rate` Hz and
    /// `channels` channels (the capture's own when `None`).
    fn record(&self, samples: &[f32], format: Option<(u32, u16)>) -> Result<(), String> {
        let mut captures = self.captures();
        let running = captures
            .running
            .as_mut()
            .ok_or("no microphone capture records")?;
        let (rate, channels) = format.unwrap_or_else(|| {
            let request = running.sink.request();
            (request.sample_rate, request.channels)
        });
        if !samples.len().is_multiple_of(usize::from(channels)) {
            return Err(format!(
                "the samples must be whole frames of {channels} channels"
            ));
        }
        running.writer(rate, channels).write_f32(samples);
        Ok(())
    }

    /// Ends the capture recording: with `error`, or (`None`) as when the
    /// app stops it: what was recorded of the last frame, then the end.
    fn end(&self, error: Option<CaptureError>) -> Result<(), String> {
        let running = self
            .captures()
            .running
            .take()
            .ok_or("no microphone capture records")?;
        finish(running, error);
        Ok(())
    }
}

fn finish(mut running: Running, error: Option<CaptureError>) {
    if error.is_none()
        && let Some((_, _, writer)) = &mut running.writer
    {
        writer.flush();
    }
    running.sink.end(error);
}

fn number(args: &[JsonValue], n: usize, what: &str) -> Result<f64, String> {
    args.get(n)
        .and_then(JsonValue::as_f64)
        .ok_or_else(|| format!("{what} must be a number"))
}

impl Fake for FakeMicrophone {
    fn install(&self) {
        // A new app: what an earlier one asked and left is gone.
        *self.captures() = Captures::default();
        super::set_backend(Some(Arc::new(self.clone())));
    }

    fn call(&self, method: &str, args: &[JsonValue]) -> Result<JsonValue, String> {
        match method {
            "requests" => Ok(JsonValue::Array(
                self.captures()
                    .requests
                    .iter()
                    .map(|request| {
                        JsonValue::from_iter([
                            ("sampleRate", JsonValue::from(request.sample_rate)),
                            ("channels", JsonValue::from(request.channels)),
                            ("format", JsonValue::from(request.format.as_str())),
                            ("frameMs", JsonValue::from(request.frame_ms)),
                        ])
                    })
                    .collect(),
            )),
            "record" => {
                let samples = args
                    .first()
                    .and_then(JsonValue::as_array)
                    .and_then(|samples| {
                        samples
                            .iter()
                            .map(|s| s.as_f64().map(|s| s.clamp(-1.0, 1.0) as f32))
                            .collect::<Option<Vec<f32>>>()
                    })
                    .ok_or("the samples must be an array of numbers")?;
                let format = match args.len() {
                    1 => None,
                    3 => {
                        let rate = number(args, 1, "the sample rate")?;
                        let channels = number(args, 2, "the channels")?;
                        if !(1_000.0..=384_000.0).contains(&rate) || rate.fract() != 0.0 {
                            return Err(format!("no sample rate {rate}"));
                        }
                        if !(1.0..=8.0).contains(&channels) || channels.fract() != 0.0 {
                            return Err(format!("no channel count {channels}"));
                        }
                        Some((rate as u32, channels as u16))
                    }
                    _ => {
                        return Err(
                            "`record` takes [samples] or [samples, sampleRate, channels]".into(),
                        );
                    }
                };
                self.record(&samples, format)?;
                Ok(JsonValue::Null)
            }
            "end" => {
                let error = match args.first() {
                    None | Some(JsonValue::Null) => None,
                    Some(JsonValue::String(name)) => Some(
                        CaptureError::from_name(name)
                            .ok_or_else(|| format!("no microphone error {name:?}"))?,
                    ),
                    Some(_) => return Err("the error must be a string".into()),
                };
                self.end(error)?;
                Ok(JsonValue::Null)
            }
            _ => Err(format!(
                "the fake {NAME:?} has no method {method:?} (requests, record, end)"
            )),
        }
    }
}

impl MicrophoneBackend for FakeMicrophone {
    fn start(&self, sink: CaptureSink) -> Box<dyn CaptureControl> {
        let id = {
            let mut captures = self.captures();
            captures.requests.push(sink.request().clone());
            captures.started += 1;
            sink.start();
            captures.running = Some(Running {
                id: captures.started,
                sink,
                writer: None,
            });
            captures.started
        };
        Box::new(Control {
            microphone: self.clone(),
            id,
        })
    }
}

/// One capture of the fake microphone.
struct Control {
    microphone: FakeMicrophone,
    id: u64,
}

impl Control {
    /// The capture, while it is the one recording.
    fn take(&self) -> Option<Running> {
        let mut captures = self.microphone.captures();
        if captures.running.as_ref().is_some_and(|r| r.id == self.id) {
            captures.running.take()
        } else {
            None
        }
    }
}

impl CaptureControl for Control {
    fn stop(&mut self) {
        if let Some(running) = self.take() {
            finish(running, None);
        }
    }

    fn abort(&mut self) {
        self.take();
    }
}
