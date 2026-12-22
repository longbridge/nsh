//! How Android development hosts reach the server and which local HTTP
//! origins the APK permits for development assets.

use super::{Reverse, Sdk};

#[cfg(test)]
mod tests;

/// The development server as seen from the Android guest. The emulator's
/// host alias reaches the same loopback listener without an ADB transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DevRoute {
    Reverse,
    Emulator,
}

impl DevRoute {
    /// Local Android Emulator instances have an ADB serial of the form
    /// `emulator-<console port>`. Keep USB and network devices on ADB.
    pub(crate) fn for_test(serial: &str) -> Self {
        match serial
            .strip_prefix("emulator-")
            .filter(|port| port.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u16>().ok())
        {
            Some(1..) => Self::Emulator,
            _ => Self::Reverse,
        }
    }

    pub(crate) fn host(self) -> &'static str {
        match self {
            Self::Reverse => "127.0.0.1",
            Self::Emulator => "10.0.2.2",
        }
    }

    /// Own the forward for exactly as long as the app is running.
    pub(crate) fn forward(
        self,
        sdk: &Sdk,
        serial: &str,
        port: u16,
    ) -> anyhow::Result<Option<Reverse>> {
        match self {
            Self::Reverse => Reverse::add(sdk, serial, port).map(Some),
            Self::Emulator => Ok(None),
        }
    }

    /// `NshView.connectDevServer` fetches assets over HTTP from the same
    /// address as the WebSocket. Keep guest loopback available to tests
    /// that forward their own ports.
    pub(super) fn network_security_config(self) -> String {
        let mut domains = format!("<domain>{}</domain>", Self::Reverse.host());
        if self == Self::Emulator {
            domains.push_str(&format!("\n        <domain>{}</domain>", self.host()));
        }
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<network-security-config>
    <base-config cleartextTrafficPermitted="false" />
    <domain-config cleartextTrafficPermitted="true">
        {domains}
    </domain-config>
</network-security-config>
"#
        )
    }
}

/// Only a development host can opt into the server's local addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cleartext {
    Default,
    Any,
    Dev(DevRoute),
}

impl Cleartext {
    /// Preserve existing APK stamps for runs and tests on devices. An
    /// emulator test needs a different APK even with the same ABI.
    pub(crate) fn stamp(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Any => "any",
            Self::Dev(DevRoute::Reverse) => "loopback",
            Self::Dev(route) => route.host(),
        }
    }
}
