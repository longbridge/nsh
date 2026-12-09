//! NSH's official modules: features apps install with `nsh add` rather
//! than every app carrying them. `nsh-extra` is an nshm (an ordinary crate
//! with a `#[native_module]` entry) whose TSX specifier is `nsh-extra`, and
//! each module is a Cargo feature of it, off by default, so an app pays the
//! size, the system permissions and the store declarations of only the
//! modules it turns on:
//!
//! ```sh
//! nsh add nsh-extra --features camera
//! ```
//!
//! ```tsx
//! import { Camera } from "nsh-extra";
//!
//! if (await Camera.available()) {
//!   const photo = await Camera.takePhoto({ maxDimension: 2048 });
//! }
//! ```
//!
//! A Rust app depends on the crate with the features it uses and calls the
//! module's functions (`nsh_extra::camera::take_photo`).
//!
//! # Modules
//!
//! | Feature | Rust | TS | What it does |
//! |---|---|---|---|
//! | `camera` | [`camera`] | `Camera` | Photos taken with the system's camera (iOS, Android) |
//! | `image_manipulator` | [`image_manipulator`] | `ImageManipulator` | Images cropped, scaled, rotated, flipped and encoded again as JPEG or PNG, in Rust (every platform) |
//! | `local_auth` | [`local_auth`] | `LocalAuth` | The user confirms it is them with biometrics or the device's passcode (macOS, iOS, Windows) |
//! | `location` | [`location`] | `Location` | The device's position, read once or watched, once the user allows it (macOS, iOS, the web) |
//! | `media_viewer` | [`media_viewer`] | `MediaViewer` | Local files previewed full screen with the system's viewer, Quick Look (iOS) |
//! | `passkeys` | [`passkeys`] | `Passkeys` | Passkeys created and used with WebAuthn's JSON options (the web) |
//! | `photos` | [`photos`] | `Photos`, `PhotosPicker` | The user's recent photos, read once the user allows it, and the system's photo picker embedded in the layout (iOS) |
//! | `purchases` | [`purchases`] | `Purchases` | In-app products sold through the app store, answered by an embedding app's backend or the test's fake |
//! | `push` | [`push`] | `Push` | Remote notifications with any push service (iOS; Android through the service's binding) |
//! | `secure_store` | [`secure_store`] | `SecureStore` | Small secrets kept encrypted by the system: the keychain, the Credential Manager (macOS, iOS, Windows) |
//! | `share` | [`share`] | `Share` | The system's share sheet: text, a link or local files the user sends to another app (iOS, Android, macOS, the web) |
//! | `speech` | [`speech`] | `Speech` | Speech recognized as the user talks, with interim transcripts (macOS, iOS, Android, Windows, the web) |
//!
//! A module is one feature, named as its Rust module (`camera`, `push`);
//! its TS namespace is that name in PascalCase (`Camera`, `Push`); its code
//! is one directory (`src/camera/`: the API in `mod.rs`, each platform's
//! part in its own file, on the platform crates' extension points); what it
//! needs of the packaged app (an `Info.plist` key, a manifest entry) is
//! declared under its feature in `[package.metadata.nsh.features.<name>]`
//! of `Cargo.toml`, which `nsh` merges into the app's when the feature is
//! on.

#[cfg(feature = "camera")]
pub mod camera;
#[cfg(feature = "image_manipulator")]
pub mod image_manipulator;
#[cfg(feature = "local_auth")]
pub mod local_auth;
#[cfg(feature = "location")]
pub mod location;
#[cfg(feature = "media_viewer")]
pub mod media_viewer;
#[cfg(feature = "passkeys")]
pub mod passkeys;
#[cfg(feature = "photos")]
pub mod photos;
#[cfg(feature = "purchases")]
pub mod purchases;
#[cfg(feature = "push")]
pub mod push;
#[cfg(feature = "secure_store")]
pub mod secure_store;
#[cfg(feature = "share")]
pub mod share;
#[cfg(feature = "speech")]
pub mod speech;

use nsh_core::prelude::*;

/// The set apps import from `nsh-extra`: the modules of the features on.
/// It runs on the main thread before the app launches, where a module sets
/// up what the launch already needs (`push` observes the app's delegate).
#[native_module("nsh-extra")]
fn native(registry: &mut Registry) {
    #[cfg(feature = "camera")]
    parts::camera(registry);
    #[cfg(feature = "image_manipulator")]
    parts::image_manipulator(registry);
    #[cfg(feature = "local_auth")]
    parts::local_auth(registry);
    #[cfg(feature = "location")]
    parts::location(registry);
    #[cfg(feature = "media_viewer")]
    parts::media_viewer(registry);
    #[cfg(feature = "passkeys")]
    parts::passkeys(registry);
    #[cfg(feature = "photos")]
    parts::photos(registry);
    #[cfg(feature = "purchases")]
    parts::purchases(registry);
    #[cfg(feature = "push")]
    parts::push(registry);
    #[cfg(feature = "secure_store")]
    parts::secure_store(registry);
    #[cfg(feature = "share")]
    parts::share(registry);
    #[cfg(feature = "speech")]
    parts::speech(registry);
    let _ = registry;
}

/// Each module of the features on, registering what [`native`] registers
/// for it: the prebuilt release runner reaches each through a gate of its
/// own (`nsh_part_extra_<module>`, `crates/nsh-macos-app/src/main.rs`), so
/// `nsh package` links only the modules an app turns on. [`native`]
/// registers through these too.
#[doc(hidden)]
pub mod parts {
    #[allow(unused_imports)]
    use nsh_core::element::Registry;

    #[cfg(feature = "camera")]
    pub fn camera(registry: &mut Registry) {
        registry.module::<super::camera::Camera>();
    }

    #[cfg(feature = "image_manipulator")]
    pub fn image_manipulator(registry: &mut Registry) {
        registry.module::<super::image_manipulator::ImageManipulator>();
    }

    #[cfg(feature = "local_auth")]
    pub fn local_auth(registry: &mut Registry) {
        use super::local_auth;
        registry.module::<local_auth::LocalAuth>().fake(
            local_auth::fake::NAME,
            std::sync::Arc::new(local_auth::FakeLocalAuth::default()),
        );
    }

    #[cfg(feature = "location")]
    pub fn location(registry: &mut Registry) {
        registry.module::<super::location::Location>();
    }

    #[cfg(feature = "media_viewer")]
    pub fn media_viewer(registry: &mut Registry) {
        use super::media_viewer;
        registry.module::<media_viewer::MediaViewer>().fake(
            media_viewer::fake::NAME,
            std::sync::Arc::new(media_viewer::FakeMediaViewer::default()),
        );
    }

    #[cfg(feature = "passkeys")]
    pub fn passkeys(registry: &mut Registry) {
        use super::passkeys;
        registry.module::<passkeys::Passkeys>().fake(
            passkeys::fake::NAME,
            std::sync::Arc::new(passkeys::FakePasskeys::default()),
        );
    }

    #[cfg(feature = "photos")]
    pub fn photos(registry: &mut Registry) {
        registry.module::<super::photos::Photos>();
        registry.register::<super::photos::PhotosPicker>();
    }

    #[cfg(feature = "purchases")]
    pub fn purchases(registry: &mut Registry) {
        use super::purchases;
        registry.module::<purchases::Purchases>().fake(
            purchases::fake::NAME,
            std::sync::Arc::new(purchases::FakePurchases::default()),
        );
    }

    #[cfg(feature = "push")]
    pub fn push(registry: &mut Registry) {
        super::push::install(registry);
        registry.module::<super::push::Push>();
    }

    #[cfg(feature = "secure_store")]
    pub fn secure_store(registry: &mut Registry) {
        use super::secure_store;
        registry.module::<secure_store::SecureStore>().fake(
            secure_store::fake::NAME,
            std::sync::Arc::new(secure_store::FakeSecureStore::default()),
        );
    }

    #[cfg(feature = "share")]
    pub fn share(registry: &mut Registry) {
        use super::share;
        registry.module::<share::Share>().fake(
            share::fake::NAME,
            std::sync::Arc::new(share::FakeShare::default()),
        );
    }

    #[cfg(feature = "speech")]
    pub fn speech(registry: &mut Registry) {
        use super::speech;
        registry.module::<speech::Speech>().fake(
            speech::fake::NAME,
            std::sync::Arc::new(speech::FakeSpeech::default()),
        );
    }
}

/// The native components of the features on, registered for each view the
/// hosts nsh builds make: the system's photo picker ([`photos::PhotosPicker`]).
#[cfg(feature = "photos")]
#[native_components(ios)]
fn components(components: &nsh_platform_ios::Components) {
    photos::register_components(components);
}
