//! What a host offers the packages it runs ([`host_profile`]), from the
//! UI sets it serves: the runtime's version, the Rust nshm those sets come
//! from and the optional parts they provide. A host checks a package's
//! needs against it (`nsh_package::HostProfile::check`), or sends it to the
//! service it gets packages from.

use nsh_core::element::Registry;
use nsh_package::{HostProfile, LinkedNshm};

/// Every optional runtime part a host can report: those a package does
/// not load without (importing them fails when the runtime lacks them), as
/// a package's `features` lists them. `nsh/base`'s parts go by their names
/// in `nsh_base::parts` (`rich-editor` for `rich_editor`), the standard
/// modules by theirs (`zlib`), and each module of `nsh-extra` as
/// `extra-<module>`. Parts whose absence only degrades an app (`shader`,
/// `highlight`, `math`, `svg`, `websocket`…) are not reported.
pub const HOST_PARTS: &[&str] = &[
    "editor",
    "diff",
    "rich-editor",
    "plot",
    "term",
    "emoji-picker",
    "zlib",
    "crypto",
    "extra-camera",
    "extra-location",
    "extra-photos",
    "extra-push",
    "extra-share",
    "extra-speech",
];

/// The profile of a host that serves `sets`, the UI sets its engines
/// serve (`EngineConfig::ui_sets`, the runtime's own included or not).
///
/// - Every set made by `#[native_module]` is listed as a linked nshm: the
///   crate that defines it, its version and the specifiers it and its
///   submodules are imported as. Sets of one crate at one version make one
///   entry. The app's own crate (`nsh.json` `"rust"`) is listed too, as
///   the runtime cannot tell it apart; packages do not require it. The
///   runtime's own sets (`nsh`, `nsh/base`) record no crate and are not
///   listed. The source of a crate is not known at run time and is left
///   empty.
/// - The parts are those the sets provide as registered
///   (`Registry::provides`: `nsh/base`'s editor, diff view, rich editor,
///   charts, terminal and emoji picker, and `nsh-extra`'s modules, when
///   this host registers them) and the standard modules this runtime has
///   (`zlib`, `crypto`), only of [`HOST_PARTS`].
pub fn host_profile(sets: &[Registry]) -> HostProfile {
    let mut profile = HostProfile::new(nsh_package::RUNTIME_VERSION);
    for top in sets {
        let parts = top.sets().into_iter().flat_map(|set| set.provided());
        for part in parts.filter(|p| HOST_PARTS.contains(p)) {
            profile = profile.feature(*part);
        }
        let Some(krate) = top.defining_crate() else {
            continue;
        };
        let specifiers = top.sets().into_iter().filter_map(Registry::specifier);
        let at = profile
            .nshm
            .iter()
            .position(|n| n.name == krate.name && n.version == krate.version);
        let entry = match at {
            Some(at) => &mut profile.nshm[at],
            None => {
                profile
                    .nshm
                    .push(LinkedNshm::new(krate.name, krate.version));
                profile.nshm.last_mut().expect("just pushed")
            }
        };
        for specifier in specifiers {
            if !entry.specifiers.iter().any(|s| s == specifier) {
                entry.specifiers.push(specifier.to_owned());
            }
        }
    }
    for part in nsh_js::STANDARD_PARTS {
        profile = profile.feature(*part);
    }
    profile
}

#[cfg(test)]
mod tests {
    use nsh_core::element::{Registry, SetCrate};

    use super::*;

    /// A set of crate `acme-ui` 0.3.1 imported as `specifier`.
    fn acme(specifier: &'static str) -> Registry {
        let mut set = Registry::ui_set(specifier);
        set.defined_by(SetCrate::new("acme-ui", "0.3.1"));
        set
    }

    #[test]
    fn lists_each_linked_crate_once_with_its_specifiers() {
        let mut ui = acme("acme-ui");
        ui.submodule(Registry::ui_set("acme-ui/chart"));
        let mut other = Registry::ui_set("acme-extra");
        other.defined_by(SetCrate::new("acme-extra", "1.2.0"));
        let sets = [nsh_base::registry(), ui, acme("acme-ui/icons"), other];
        let profile = host_profile(&sets);
        assert_eq!(profile.runtime, nsh_package::RUNTIME_VERSION);
        assert_eq!(
            profile.nshm,
            [
                LinkedNshm::new("acme-ui", "0.3.1").specifiers([
                    "acme-ui",
                    "acme-ui/chart",
                    "acme-ui/icons"
                ]),
                LinkedNshm::new("acme-extra", "1.2.0").specifiers(["acme-extra"]),
            ]
        );
    }

    #[test]
    fn a_crate_at_two_versions_is_two_entries() {
        let mut old = Registry::ui_set("acme-ui-old");
        old.defined_by(SetCrate::new("acme-ui", "0.2.0"));
        let profile = host_profile(&[acme("acme-ui"), old]);
        let versions: Vec<&str> = profile.nshm.iter().map(|n| n.version.as_str()).collect();
        assert_eq!(versions, ["0.3.1", "0.2.0"]);
    }

    #[test]
    fn reports_the_parts_the_sets_provide() {
        // nsh-base's dev-dependency has the editors, the charts and the
        // terminal (a workspace build may add the emoji picker).
        let profile = host_profile(&[nsh_base::registry()]);
        for part in ["editor", "diff", "rich-editor", "plot", "term"] {
            assert!(profile.features.contains(part), "{part}");
        }
        for part in nsh_js::STANDARD_PARTS {
            assert!(profile.features.contains(*part), "{part}");
        }
        assert!(
            profile
                .features
                .iter()
                .all(|p| HOST_PARTS.contains(&p.as_str()))
        );
        // A runtime that registers none of nsh/base's optional parts
        // reports none of them, whatever it was built with.
        let core = nsh_base::registry_of([nsh_base::parts::core as nsh_base::parts::Part]);
        let profile = host_profile(&[core]);
        let parts: Vec<&str> = profile.features.iter().map(String::as_str).collect();
        assert_eq!(parts, {
            let mut standard = nsh_js::STANDARD_PARTS.to_vec();
            standard.sort();
            standard
        });
        assert!(profile.nshm.is_empty());
    }

    #[test]
    fn reports_the_modules_of_nsh_extra_it_registers() {
        let mut extra = Registry::ui_set("nsh-extra");
        extra.defined_by(SetCrate::new("nsh-extra", nsh_package::RUNTIME_VERSION));
        extra.provides("extra-camera");
        let profile = host_profile(&[extra]);
        assert!(profile.features.contains("extra-camera"));
        assert!(!profile.features.contains("extra-speech"));
    }

    #[test]
    fn a_part_outside_the_list_is_not_reported() {
        let mut set = acme("acme-ui");
        set.provides("highlight");
        assert!(!host_profile(&[set]).features.contains("highlight"));
    }
}
