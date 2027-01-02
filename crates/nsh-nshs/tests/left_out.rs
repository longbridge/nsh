//! A package runs with fewer parts of `nsh/base` than it was compiled with:
//! `nsh package --nshs` compiles an app against all of them and leaves those
//! it does not import out of its runner.

use nsh_core::element::Registry;
use nsh_nshs::{App, Error, Options, Package};

/// Compiles the app `source` with every part, and starts it with the common
/// controls alone.
fn start(name: &str, source: &str) -> Result<App, Error> {
    let dir = std::env::temp_dir().join(format!("nsh-nshs-left-out-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("App.tsx").to_string_lossy().replace('\\', "/");
    std::fs::write(&path, source).unwrap();
    let package = App::package(&path, source, &[nsh_base::registry()], None).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let package = Package::from_bytes(package.to_bytes()).unwrap();
    let core: Registry = nsh_base::registry_of([nsh_base::parts::core as nsh_base::parts::Part]);
    let sets = [core];
    let options = Options {
        ui_sets: &sets,
        ..Options::default()
    };
    App::start_package(&package, options)
}

fn error(name: &str, source: &str) -> String {
    match start(name, source) {
        Ok(_) => panic!("the app started without what it uses"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn an_app_runs_without_the_parts_it_does_not_use() {
    let source = r#"
import { mount, Text, View } from "nsh";
import { Button, Editor, Menu, TextView, ToastManager } from "nsh/base";

// Nothing calls these.
export const Unused = () => <View><Editor /><Menu><Text>m</Text></Menu><TextView>t</TextView></View>;
export function unused(): unknown[] { return [TextView.parse("t"), new ToastManager()]; }

mount(() => <View><Button onPress={() => {}}>Save</Button></View>);
"#;
    start("unused", source).unwrap();
}

#[test]
fn a_part_left_out_is_named_where_it_is_used() {
    let component = error(
        "component",
        r#"
import { mount, View } from "nsh";
import { Editor } from "nsh/base";
mount(() => <View><Editor /></View>);
"#,
    );
    assert!(
        component.contains("`nsh package` left it out"),
        "{component}"
    );
    assert!(component.to_lowercase().contains("editor"), "{component}");
    let function = error(
        "function",
        r#"
import { mount, View } from "nsh";
import { TextView } from "nsh/base";
TextView.parse("t");
mount(() => <View />);
"#,
    );
    assert!(
        function.contains("TextView.parse is not in this app"),
        "{function}"
    );
    let class = error(
        "class",
        r#"
import { mount, View } from "nsh";
import { ToastManager } from "nsh/base";
new ToastManager();
mount(() => <View />);
"#,
    );
    assert!(class.contains("ToastManager is not in this app"), "{class}");
}
