//! The passkey prompt of headless runs (`nsh test`): the fake
//! `"nsh-extra/passkeys"` ([`nsh_core::fake`]), which the headless driver
//! installs as the module's backend before the app starts. Until a test
//! answers, there is no prompt: `Passkeys.available()` resolves `false`
//! and requests fail with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`. A test
//! calls it by name (TS `app.fake("nsh-extra/passkeys", method, args)`,
//! Rust `Headless::call_fake`):
//!
//! - `answer` `[credential]`: the user passes every prompt from now on,
//!   which resolves with `credential` (any JSON, the response the test's
//!   server expects).
//! - `fail` `[code]`: every prompt from now on fails with `code`
//!   (`"ERR_NSH_PASSKEY_CANCELLED"`, `"ERR_NSH_PASSKEY_EXISTS"`, ...).
//! - `requests` `[]`: what the app asked, in order: `[{ kind, options }]`
//!   (`kind` `"create"` or `"get"`).

use std::sync::{Arc, Mutex, MutexGuard};

use nsh_core::{JsonValue, fake::Fake};

use super::{PasskeyBackend, PasskeyError, PasskeyFuture, PasskeyRequest};

/// The name tests call the fake by.
pub(crate) const NAME: &str = "nsh-extra/passkeys";

#[derive(Default)]
struct Prompts {
    answer: Option<Result<JsonValue, String>>,
    requests: Vec<PasskeyRequest>,
}

/// The fake prompt the test answers.
#[derive(Clone, Default)]
pub(crate) struct FakePasskeys(Arc<Mutex<Prompts>>);

impl FakePasskeys {
    fn prompts(&self) -> MutexGuard<'_, Prompts> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl PasskeyBackend for FakePasskeys {
    fn available(&self) -> bool {
        self.prompts().answer.is_some()
    }

    fn request(&self, request: PasskeyRequest) -> PasskeyFuture {
        let mut prompts = self.prompts();
        prompts.requests.push(request);
        let result = match prompts.answer.clone() {
            Some(Ok(credential)) => Ok(credential),
            Some(Err(code)) => Err(PasskeyError::new(
                Some(&code),
                format!("passkeys: the test failed the prompt with {code}"),
            )),
            None => Err(super::unavailable()),
        };
        Box::pin(std::future::ready(result))
    }
}

impl Fake for FakePasskeys {
    fn install(&self) {
        // A new app: what an earlier one asked is gone.
        *self.prompts() = Prompts::default();
        super::set_backend(Some(Arc::new(self.clone())));
    }

    fn call(&self, method: &str, args: &[JsonValue]) -> Result<JsonValue, String> {
        match method {
            "answer" => {
                let credential = args.first().cloned().ok_or("give the credential")?;
                self.prompts().answer = Some(Ok(credential));
                Ok(JsonValue::Null)
            }
            "fail" => {
                let code = args
                    .first()
                    .and_then(JsonValue::as_str)
                    .filter(|code| !code.is_empty())
                    .ok_or("the code must be a string")?;
                self.prompts().answer = Some(Err(code.to_owned()));
                Ok(JsonValue::Null)
            }
            "requests" => Ok(JsonValue::Array(
                self.prompts()
                    .requests
                    .iter()
                    .map(|request| {
                        JsonValue::from_iter([
                            ("kind", JsonValue::from(request.kind.as_str())),
                            ("options", request.options.clone()),
                        ])
                    })
                    .collect(),
            )),
            _ => Err(format!(
                "the fake {NAME:?} has no method {method:?} (answer, fail, requests)"
            )),
        }
    }
}
