//! The prompt of headless runs (`nsh test`): the fake
//! `"nsh-extra/local_auth"` ([`nsh_core::fake`]), which the headless
//! driver installs as the module's backend before the app starts. Until a
//! test enrolls the device, nothing confirms the user: `available()`
//! resolves `false` and `authenticate` answers `"not-available"`, as on a
//! platform without a prompt. A test calls it by name (TS
//! `app.fake("nsh-extra/local_auth", method, args)`, Rust
//! `Headless::call_fake`):
//!
//! - `enroll` `[biometry]`: the device confirms the user from now on, with
//!   `"face"`, `"fingerprint"`, `"iris"` or `"none"` (the passcode only),
//!   and the user passes every prompt.
//! - `answer` `[result]`: the user answers every prompt from now on with
//!   `"success"` or a failure's name (`"cancelled"`, `"failed"`,
//!   `"lockout"`, ...). A device not enrolled yet is enrolled with no
//!   biometrics.
//! - `requests` `[]`: the prompts the app showed, in order:
//!   `[{ reason, deviceCredential, cancelLabel }]`.
//!
//! A prompt asking for biometrics only on a device without them answers
//! `"not-available"`, as the platforms do.

use std::sync::{Arc, Mutex, MutexGuard};

use nsh_core::{JsonValue, fake::Fake};

use super::{AuthFailure, AuthFuture, AuthRequest, Biometry, LocalAuthBackend};

/// The name tests call the fake by.
pub(crate) const NAME: &str = "nsh-extra/local_auth";

#[derive(Default)]
struct Device {
    /// The device's biometrics, `None` until the test enrolls it.
    enrolled: Option<Biometry>,
    /// How the user answers; `Ok` passes.
    answer: Option<Result<(), AuthFailure>>,
    requests: Vec<AuthRequest>,
}

/// The fake prompt the test answers.
#[derive(Clone, Default)]
pub(crate) struct FakeLocalAuth(Arc<Mutex<Device>>);

impl FakeLocalAuth {
    fn device(&self) -> MutexGuard<'_, Device> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl LocalAuthBackend for FakeLocalAuth {
    fn available(&self) -> bool {
        self.device().enrolled.is_some()
    }

    fn biometry(&self) -> Biometry {
        self.device().enrolled.unwrap_or_default()
    }

    fn authenticate(&self, request: AuthRequest) -> AuthFuture {
        let mut device = self.device();
        let biometrics_only = !request.device_credential;
        device.requests.push(request);
        let result = match device.enrolled {
            None => Err(AuthFailure::NotAvailable),
            Some(Biometry::None) if biometrics_only => Err(AuthFailure::NotAvailable),
            Some(_) => device.answer.unwrap_or(Ok(())),
        };
        Box::pin(std::future::ready(result))
    }
}

fn name(args: &[JsonValue], what: &str) -> Result<String, String> {
    args.first()
        .and_then(JsonValue::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("{what} must be a string"))
}

impl Fake for FakeLocalAuth {
    fn install(&self) {
        // A new app: an earlier one's device and prompts are gone.
        *self.device() = Device::default();
        super::set_backend(Some(Arc::new(self.clone())));
    }

    fn call(&self, method: &str, args: &[JsonValue]) -> Result<JsonValue, String> {
        match method {
            "enroll" => {
                let name = name(args, "the biometry")?;
                let biometry = Biometry::from_name(&name).ok_or_else(|| {
                    format!("no biometry {name:?} (face, fingerprint, iris, none)")
                })?;
                let mut device = self.device();
                device.enrolled = Some(biometry);
                device.answer = Some(Ok(()));
                Ok(JsonValue::Null)
            }
            "answer" => {
                let name = name(args, "the result")?;
                let answer = match name.as_str() {
                    "success" => Ok(()),
                    _ => Err(AuthFailure::from_name(&name)
                        .ok_or_else(|| format!("no result {name:?}"))?),
                };
                let mut device = self.device();
                device.enrolled.get_or_insert(Biometry::None);
                device.answer = Some(answer);
                Ok(JsonValue::Null)
            }
            "requests" => Ok(JsonValue::Array(
                self.device()
                    .requests
                    .iter()
                    .map(|request| {
                        JsonValue::from_iter([
                            ("reason", JsonValue::from(request.reason.clone())),
                            (
                                "deviceCredential",
                                JsonValue::Bool(request.device_credential),
                            ),
                            ("cancelLabel", JsonValue::from(request.cancel_label.clone())),
                        ])
                    })
                    .collect(),
            )),
            _ => Err(format!(
                "the fake {NAME:?} has no method {method:?} (enroll, answer, requests)"
            )),
        }
    }
}
