//! `open`'s `modules`: what an app gets of the stand-ins of its native
//! module's exports, by what they return.

use std::path::Path;

use nsh_core::{JsonValue, element::Registry, prelude::*};
use nsh_testing::{TestRun, compiler, run_file};

/// An app's native module, whose functions run in the call.
#[module]
pub(crate) struct Agents;

#[module]
impl Agents {
    /// Asks the agents.
    pub(crate) fn ask(action: String) -> JsonValue {
        action.into()
    }
    /// Whether they may (`None`: not known).
    pub(crate) fn allowed() -> Option<bool> {
        Some(false)
    }
    /// Their name.
    pub(crate) fn name() -> String {
        "agents".into()
    }
    /// Lets them go, which may fail.
    pub(crate) fn quit() -> Result<(), String> {
        Ok(())
    }
}

/// One of them.
#[class]
pub(crate) struct Agent;

#[class]
impl Agent {
    /// Looks for one.
    pub(crate) fn find(name: String) -> JsonValue {
        name.into()
    }
    /// How many there are.
    pub(crate) fn count() -> u32 {
        0
    }
    /// Forgets those found.
    pub(crate) fn forget() {}
}

fn sets() -> Vec<Registry> {
    let mut agents = Registry::ui_set("test/agents");
    agents.module::<Agents>().class::<Agent>();
    vec![agents]
}

#[test]
fn stand_ins_answer_for_exports_that_answer_at_once() {
    let run = TestRun {
        ui_sets: sets(),
        compile: compiler(sets()),
        ..super::test_run(None)
    };
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/stand-ins/App.test.tsx");
    let results = run_file(&run, &file, &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 6);
}
