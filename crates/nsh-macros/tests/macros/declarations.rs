//! Declaration metadata gating (`nsh_core::element::DECLARATIONS` / `decl!`):
//! when `nsh-core` is built without `declarations`, docs, TypeScript type
//! strings, overloads and declaration generators drop out while every runtime
//! field (names, kinds, decoders, promise flags) stays intact.

#[allow(
    dead_code,
    unreachable_pub,
    reason = "macro fixtures exercised through their generated specs"
)]
mod fixture {
    use nsh_core::element::{
        Children, Event, IntoElement, JsObject, ModuleCx, PropEnum, Props, Renderer, Scope, Slot,
        class, component, methods, module, view,
    };

    /// Visual tone.
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PropEnum)]
    pub enum Tone {
        #[default]
        Primary,
        Muted,
    }

    /// A tagged row change.
    #[derive(Debug, Clone, PartialEq, JsObject)]
    #[prop(tag = "kind")]
    pub enum SampleChange {
        /// Updates a row.
        Update { id: u32 },
        /// Clears all rows.
        Reset,
    }

    /// A labelled range.
    #[derive(Debug, Default, Clone, PartialEq, JsObject)]
    pub struct RangeSpec {
        /// Lower bound.
        pub min: f64,
        /// Upper bound.
        pub max: f64,
    }

    /// Renamed visual tone.
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PropEnum)]
    #[prop(rename = "PublicTone")]
    pub enum InternalTone {
        #[default]
        Warm,
        Cool,
    }

    /// Renamed snapshot with field TS overrides.
    #[derive(Debug, Clone, PartialEq, JsObject)]
    #[prop(rename = "AppDataStore")]
    pub struct StoreSnapshot {
        #[prop(ts = "\"table\" | \"view\" | \"query\"")]
        pub kind: String,
        pub tone: InternalTone,
        #[prop(ts = "Record<string, unknown>")]
        pub meta: nsh_core::JsonValue,
    }

    /// Struct where every field overrides its TS type (verifies no unused `types` warning).
    #[derive(Debug, Clone, PartialEq, JsObject)]
    pub struct AllOverridden {
        #[prop(ts = "\"machine\" | \"master\"")]
        pub mode: String,
    }

    /// Renamed tagged enum with field TS override.
    #[derive(Debug, Clone, PartialEq, JsObject)]
    #[prop(tag = "type", rename = "StreamEvent")]
    pub enum InternalStreamEvent {
        ToolStart {
            call_id: String,
            #[prop(ts = "Record<string, unknown>")]
            arguments: nsh_core::JsonValue,
        },
        Done,
    }

    /// Struct with field-level `#[prop(nullable)]`.
    #[derive(Debug, Clone, PartialEq, JsObject)]
    pub struct FieldNullableSpec {
        #[prop(nullable)]
        pub dataset_id: Option<u64>,
        pub optional_note: Option<String>,
    }

    /// Tagged enum with field-level `#[prop(nullable)]` and `skip_none`.
    #[derive(Debug, Clone, PartialEq, JsObject)]
    #[prop(tag = "type")]
    pub enum NullableStreamEvent {
        ToolResult {
            #[prop(nullable)]
            output: Option<String>,
            #[prop(skip_none)]
            error: Option<String>,
        },
        Done,
    }

    /// Props for [`Sample`].
    #[derive(Clone, PartialEq, Props)]
    pub struct SampleProps {
        /// Visual tone.
        pub tone: Tone,
        /// Value range.
        pub range: RangeSpec,
        /// Custom item renderer.
        pub render_item: Option<Renderer<u32>>,
        /// Optional header slot.
        pub header: Option<Slot>,
        /// Child content.
        pub children: Children,
    }

    /// Events emitted by [`Sample`].
    #[derive(Event)]
    pub enum SampleEvent {
        /// Pressed with no payload.
        Press,
        /// Changed value.
        #[args(next)]
        Change(u32),
        /// Pointer moved.
        Moved { x: f32, y: f32 },
    }

    /// Imperative handle of [`Sample`].
    pub struct SampleApi;

    #[methods]
    impl SampleApi {
        /// Resets state.
        pub fn reset(&self) {}

        /// Reads the current value.
        pub fn value(&self) -> u32 {
            0
        }
    }

    /// A documented sample component.
    #[component(methods = SampleApi)]
    pub fn Sample(_props: SampleProps, _cx: Scope<SampleEvent>) -> impl IntoElement {
        view()
    }

    /// A documented sample module.
    #[module]
    pub struct SampleModule;

    #[module]
    impl SampleModule {
        /// Reads data in two modes.
        #[overload(fn(path: String) -> String)]
        #[overload(fn(path: String, raw: bool) -> Vec<u8>)]
        pub fn read(path: String, raw: Option<bool>) -> String {
            let _ = (path, raw);
            String::new()
        }

        /// Runs a fire-and-forget op.
        pub fn ping(_cx: &mut ModuleCx) {}

        /// Runs an op that resolves a value.
        pub fn status(_cx: &mut ModuleCx) -> u32 {
            200
        }

        /// Echoes a tagged change.
        pub fn echo_change(change: SampleChange) -> SampleChange {
            change
        }

        /// Echoes a renamed store snapshot.
        pub fn echo_store(store: StoreSnapshot) -> StoreSnapshot {
            store
        }

        /// Echoes a renamed stream event.
        pub fn echo_event(event: InternalStreamEvent) -> InternalStreamEvent {
            event
        }

        /// Echoes an all-overridden struct.
        pub fn echo_override(value: AllOverridden) -> AllOverridden {
            value
        }

        /// Echoes a field-nullable struct.
        pub fn echo_field_nullable(value: FieldNullableSpec) -> FieldNullableSpec {
            value
        }

        /// Echoes a nullable tagged enum.
        pub fn echo_nullable_event(event: NullableStreamEvent) -> NullableStreamEvent {
            event
        }
    }

    /// A documented sample class.
    #[class]
    pub struct SampleClass;

    #[class]
    impl SampleClass {
        /// Creates a new instance.
        pub fn new() -> Self {
            Self
        }

        /// Formats a value.
        #[overload(fn(input: String) -> String)]
        pub fn format(&self, input: String) -> String {
            input
        }
    }
}

use fixture::{
    AllOverridden, FieldNullableSpec, InternalStreamEvent, InternalTone, NullableStreamEvent,
    RangeSpec, Sample, SampleChange, SampleClass, SampleModule, StoreSnapshot, Tone,
};
use nsh_core::{
    animation::PRESETS,
    element::{DECLARATIONS, JsValue, PropKind, Registry, TsTypes, declarations},
    js::host::HostProps,
};

#[test]
fn decl_macro_tracks_declarations_flag() {
    if DECLARATIONS {
        assert_eq!(nsh_core::decl!("example"), "example");
        assert_eq!(nsh_core::decl!(["a", "b"]), &["a", "b"]);
    } else {
        assert_eq!(nsh_core::decl!("example"), "");
        assert!(nsh_core::decl!(["a", "b"]).is_empty());
    }
}

#[test]
fn spec_metadata_respects_declarations_while_preserving_runtime_shape() {
    let mut registry = Registry::ui_set("test/sample");
    registry
        .register::<Sample>()
        .module::<SampleModule>()
        .class::<SampleClass>();

    let specs = registry.specs();
    assert_eq!(specs.len(), 1);
    let comp = &specs[0];
    assert_eq!(comp.export, "Sample");

    let prop = |name: &str| comp.props.iter().find(|p| p.name == name).expect(name);
    assert_eq!(prop("tone").kind, PropKind::Value);
    assert!(prop("tone").decode.is_some());
    assert_eq!(prop("renderItem").kind, PropKind::Renderer);
    assert!(prop("renderItem").decode.is_some());
    assert_eq!(prop("header").kind, PropKind::Slot);
    assert_eq!(prop("children").kind, PropKind::Children);

    let event = |name: &str| comp.events.iter().find(|e| e.name == name).expect(name);
    assert_eq!(event("press").name, "press");
    assert_eq!(event("change").name, "change");
    assert_eq!(event("moved").name, "moved");

    let method = |name: &str| comp.methods.iter().find(|m| m.name == name).expect(name);
    assert!(!method("reset").promises());
    assert!(method("value").promises());

    let modules = registry.module_specs();
    assert_eq!(modules.len(), 1);
    let module = &modules[0];
    let func = |name: &str| {
        module
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect(name)
    };
    assert!(!func("read").promises());
    assert!(!func("ping").promises());
    assert!(func("status").promises());

    let classes = registry.class_specs();
    assert_eq!(classes.len(), 1);
    let class = &classes[0];
    let format_member = class
        .members
        .iter()
        .find(|m| m.name == "format")
        .expect("format");

    let mut types = TsTypes::default();
    let tone_ts = Tone::ts_type(&mut types);
    let range_ts = RangeSpec::ts_type(&mut types);
    let change_ts = SampleChange::ts_type(&mut types);
    let internal_tone_ts = InternalTone::ts_type(&mut types);
    let store_ts = StoreSnapshot::ts_type(&mut types);
    let event_ts = InternalStreamEvent::ts_type(&mut types);
    let override_ts = AllOverridden::ts_type(&mut types);

    let mut host_types = TsTypes::default();
    let mut host_specs = Vec::new();
    <nsh_core::Prop as HostProps>::specs(&mut host_types, &mut host_specs);

    if DECLARATIONS {
        assert!(!comp.doc.is_empty());
        assert_eq!(prop("tone").ts, "Tone");
        assert!(!prop("tone").doc.is_empty());
        assert!(prop("renderItem").ts.contains("JSX.Element"));
        assert_eq!(prop("header").ts, "JSX.Element");
        assert_eq!(prop("children").ts, "JSX.Element");
        assert_eq!(event("press").data, "void");
        assert!(!event("press").doc.is_empty());
        assert_eq!(event("change").data, "{ next: number }");
        assert_eq!(event("moved").data, "{ x: number; y: number }");
        assert_eq!(func("read").overloads.len(), 2);
        assert_eq!(format_member.overloads.len(), 1);
        assert_eq!(tone_ts, "Tone");
        assert_eq!(range_ts, "RangeSpec");
        assert_eq!(change_ts, "SampleChange");
        assert_eq!(internal_tone_ts, "PublicTone");
        assert_eq!(store_ts, "AppDataStore");
        assert_eq!(event_ts, "StreamEvent");
        assert_eq!(override_ts, "AllOverridden");
        assert!(!host_specs.is_empty());
        let dts = declarations(&registry, &[]);
        assert!(
            dts.contains("export type SampleChange =")
                && dts.contains(r#"| { kind: "update"; id: number }"#)
                && dts.contains(r#"| { kind: "reset" }"#),
            "{dts}"
        );
        assert!(
            dts.contains(r#"export type PublicTone = "warm" | "cool";"#)
                && !dts.contains("InternalTone")
                && dts.contains("export interface AppDataStore {")
                && !dts.contains("StoreSnapshot")
                && dts.contains(r#"kind: "table" | "view" | "query";"#)
                && dts.contains("tone: PublicTone;")
                && dts.contains("meta: Record<string, unknown>;")
                && dts.contains("export interface AllOverridden {")
                && dts.contains(r#"mode: "machine" | "master";"#)
                && dts.contains("export type StreamEvent =")
                && !dts.contains("InternalStreamEvent")
                && dts.contains(
                    r#"| { type: "toolStart"; callId: string; arguments: Record<string, unknown> }"#
                )
                && dts.contains("export interface FieldNullableSpec {")
                && dts.contains("  datasetId: number | null;")
                && dts.contains("  optionalNote?: string | null;")
                && dts.contains("export type NullableStreamEvent =")
                && dts.contains(
                    r#"| { type: "toolResult"; output: string | null; error?: string | null }"#
                )
                && dts.contains(r#"| { type: "done" }"#),
            "{dts}"
        );
        assert!(!nsh_core::js::host::declarations().is_empty());
        assert!(!nsh_core::js::style::declarations().is_empty());
        assert!(!nsh_core::js::animation::declarations().is_empty());
        assert!(!nsh_core::js::canvas::declarations().is_empty());
        assert!(!nsh_core::desktop::window::declarations().is_empty());
        assert!(!PRESETS[0].doc.is_empty());
    } else {
        assert!(comp.doc.is_empty());
        for p in &comp.props {
            assert!(p.doc.is_empty(), "prop {} leaked doc", p.name);
            assert!(p.ts.is_empty(), "prop {} leaked ts: {}", p.name, p.ts);
        }
        for e in &comp.events {
            assert!(e.doc.is_empty(), "event {} leaked doc", e.name);
            assert!(
                e.data.is_empty(),
                "event {} leaked data: {}",
                e.name,
                e.data
            );
        }
        for m in &comp.methods {
            assert!(m.doc.is_empty(), "method {} leaked doc", m.name);
        }
        assert!(module.doc.is_empty());
        assert!(func("read").overloads.is_empty());
        assert!(class.doc.is_empty());
        assert!(format_member.overloads.is_empty());
        assert!(tone_ts.is_empty());
        assert!(range_ts.is_empty());
        assert!(change_ts.is_empty());
        assert!(internal_tone_ts.is_empty());
        assert!(store_ts.is_empty());
        assert!(event_ts.is_empty());
        assert!(override_ts.is_empty());
        let sample = SampleChange::Update { id: 42 };
        let round_trip = nsh_core::element::from_json::<SampleChange>(
            &nsh_core::element::to_json(&sample).unwrap(),
        )
        .unwrap();
        assert_eq!(round_trip, sample);
        assert!(host_specs.is_empty());
        assert!(declarations(&registry, &[]).is_empty());
        assert!(registry.undocumented().is_empty());
        assert!(nsh_core::js::host::declarations().is_empty());
        assert!(nsh_core::js::style::declarations().is_empty());
        assert!(nsh_core::js::animation::declarations().is_empty());
        assert!(nsh_core::js::canvas::declarations().is_empty());
        assert!(nsh_core::desktop::window::declarations().is_empty());
        assert!(PRESETS.iter().all(|p| p.doc.is_empty()));
    }
}

#[test]
fn container_rename_and_field_ts_preserve_runtime_round_trip() {
    let store = StoreSnapshot {
        kind: "table".into(),
        tone: InternalTone::Cool,
        meta: nsh_core::JsonValue::Object(Default::default()),
    };
    let json = nsh_core::element::to_json(&store).unwrap();
    let decoded = nsh_core::element::from_json::<StoreSnapshot>(&json).unwrap();
    assert_eq!(decoded, store);

    let event = InternalStreamEvent::ToolStart {
        call_id: "call_1".into(),
        arguments: nsh_core::JsonValue::Object(Default::default()),
    };
    let event_json = nsh_core::element::to_json(&event).unwrap();
    let decoded_event = nsh_core::element::from_json::<InternalStreamEvent>(&event_json).unwrap();
    assert_eq!(decoded_event, event);
}

#[test]
fn nullable_preserves_runtime_json_round_trip() {
    let field_spec = FieldNullableSpec {
        dataset_id: None,
        optional_note: Some("ok".into()),
    };
    let json = nsh_core::element::to_json(&field_spec).unwrap();
    assert!(json.get("datasetId").is_some_and(|v| v.is_null()), "{json}");
    let decoded = nsh_core::element::from_json::<FieldNullableSpec>(&json).unwrap();
    assert_eq!(decoded, field_spec);

    // Missing keys still decode to None for ergonomic JS interop.
    let from_empty = nsh_core::element::from_json::<FieldNullableSpec>(
        &nsh_core::JsonValue::Object(Default::default()),
    )
    .unwrap();
    assert_eq!(
        from_empty,
        FieldNullableSpec {
            dataset_id: None,
            optional_note: None,
        }
    );

    let ev = NullableStreamEvent::ToolResult {
        output: None,
        error: None,
    };
    let ejson = nsh_core::element::to_json(&ev).unwrap();
    assert!(ejson.get("output").is_some_and(|v| v.is_null()), "{ejson}");
    assert!(ejson.get("error").is_none(), "{ejson}");
    let edecoded = nsh_core::element::from_json::<NullableStreamEvent>(&ejson).unwrap();
    assert_eq!(edecoded, ev);
}
