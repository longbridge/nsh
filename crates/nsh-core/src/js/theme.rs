//! The app's theme sources, shared by QuickJS and the browser. A patch
//! edits the source so references still resolve in the theme reader and
//! an embedding app's overrides never become part of the app's theme.

use crate::{
    JsonValue,
    element::{ThemeTokens, Tokens},
};

/// The theme the entry installed and the latest replacement, per surface.
/// Resolved tokens alone lose references, units and appearance fallbacks.
#[derive(Default)]
#[non_exhaustive]
pub struct ThemeFiles {
    built: Option<String>,
    current: Option<String>,
}

impl ThemeFiles {
    /// The theme given to the entry's `setup`.
    pub fn load(&mut self, json: String) {
        self.built = Some(json);
        self.current = None;
    }

    /// The original theme, or the defaults when the app has no theme file.
    fn original(&self) -> &str {
        self.built.as_deref().unwrap_or(r#"{"cssVars":{}}"#)
    }

    /// Records a successful change after validation and queuing its op.
    /// `None` gives back the original theme.
    pub fn applied(&mut self, json: Option<String>) {
        self.current = json;
    }

    /// Prepares the new source and its tokens without changing the theme.
    /// A replacement of `None` restores the built theme, including its
    /// original handling of any warnings. The core reports a missing reader.
    pub fn prepare(
        &self,
        reader: Option<&ThemeTokens>,
        value: Option<JsonValue>,
        patch: bool,
    ) -> Result<(String, Option<Tokens>), String> {
        let Some(value) = value else {
            if patch {
                return Err("patchTheme: expected a theme ({ cssVars })".into());
            }
            let json = self.original();
            return Ok((json.to_owned(), reader.and_then(|t| t.of(json))));
        };
        let json = if patch {
            self.patched(value)
                .map_err(|what| format!("patchTheme: {what}"))?
        } else {
            value.to_string()
        };
        let tokens = reader
            .and_then(|t| t.checked(&json))
            .transpose()
            .map_err(|what| {
                let name = if patch { "patchTheme" } else { "setTheme" };
                format!("{name}: {what}")
            })?;
        Ok((json, tokens))
    }

    /// Applies the patch to a copy of the active source. The same reader
    /// that checks `setTheme` then checks the combined file, so a patch may
    /// refer to tokens in the active theme.
    fn patched(&self, mut patch: JsonValue) -> Result<String, String> {
        let vars = patch
            .get_mut("cssVars")
            .and_then(JsonValue::as_object_mut)
            .ok_or("expected a theme ({ cssVars })")?;
        let source = self.current.as_deref().unwrap_or_else(|| self.original());
        let mut theme: JsonValue = serde_json::from_str(source).map_err(|e| e.to_string())?;
        let active = theme
            .get_mut("cssVars")
            .and_then(JsonValue::as_object_mut)
            .ok_or("the current theme has no cssVars object")?;
        for (name, section) in std::mem::take(vars) {
            if !matches!(name.as_str(), "theme" | "light" | "dark") {
                return Err(format!("unknown cssVars section: {name}"));
            }
            if !section.is_object() {
                return Err(format!("cssVars.{name}: expected an object"));
            }
            merge(active.entry(name).or_insert(JsonValue::Null), section)?;
        }
        Ok(theme.to_string())
    }
}

/// Object-valued groups (such as syntax highlighting) keep omitted fields.
/// Reject nulls in a patch: unlike an omitted field they would erase a
/// token that the theme reader skips when it sees null.
fn merge(target: &mut JsonValue, patch: JsonValue) -> Result<(), String> {
    match patch {
        JsonValue::Object(fields) => {
            if !target.is_object() {
                *target = JsonValue::Object(Default::default());
            }
            for (key, value) in fields {
                merge(&mut target[key], value)?;
            }
        }
        JsonValue::String(_) | JsonValue::Number(_) => *target = patch,
        _ => return Err("expected a CSS value or a group of tokens".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn patching_without_a_theme_file_keeps_nested_definitions_until_reset() {
        let mut files = ThemeFiles::default();
        let first = files
            .patched(json!({"cssVars": {"theme": {"syntax": {
                "keyword": {"color": "#123456", "font_weight": 600}
            }}}}))
            .unwrap();
        files.applied(Some(first));
        let patch = json!({"cssVars": {"theme": {"syntax": {
            "keyword": {"color": "#654321"}
        }}}});
        let next = files.patched(patch.clone()).unwrap();
        let theme: JsonValue = serde_json::from_str(&next).unwrap();
        assert_eq!(
            theme["cssVars"]["theme"]["syntax"]["keyword"],
            json!({"color": "#654321", "font_weight": 600})
        );
        files.applied(None);
        let reset = files.patched(patch.clone()).unwrap();
        assert_eq!(serde_json::from_str::<JsonValue>(&reset).unwrap(), patch);
    }
}
