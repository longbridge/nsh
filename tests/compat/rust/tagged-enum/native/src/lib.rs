//! A native module exercising `#[derive(JsObject)]` tagged enums across the
//! Rust ↔ TypeScript boundary.

use nsh_core::prelude::*;

#[native_module("app/native")]
fn native(registry: &mut Registry) {
    registry.module::<Changes>();
}

/// A tagged change event passed between TSX and Rust.
#[derive(Debug, Clone, PartialEq, JsObject)]
#[prop(tag = "kind", exact)]
pub enum RowChange {
    /// Updates a row's note and version.
    #[prop(alias = "edit")]
    Update {
        /// Row identifier.
        id: u32,
        /// Optional note omitted when `None`.
        #[prop(skip_none)]
        note: Option<String>,
        /// Version number, defaulting to 1.
        #[prop(default = 1)]
        version: u32,
    },
    /// Clears all rows.
    Reset,
}

/// Native module bridging [`RowChange`] values.
#[module]
pub struct Changes;

#[module]
impl Changes {
    /// Echoes a tagged enum value back to JS.
    pub fn echo(change: RowChange) -> RowChange {
        change
    }

    /// Formats a tagged enum value as a short summary string.
    pub fn describe(change: RowChange) -> String {
        match change {
            RowChange::Update { id, note, version } => {
                format!(
                    "update:{id}:{}:v{version}",
                    note.as_deref().unwrap_or("none")
                )
            }
            RowChange::Reset => "reset".to_owned(),
        }
    }
}
