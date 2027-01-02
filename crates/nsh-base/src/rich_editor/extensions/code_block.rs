//! The key bindings of Tiptap's `CodeBlock`: `Mod-Alt-c` toggles a code
//! block; Backspace at the very start or in an empty block turns it back
//! into a paragraph; a third Enter at the end leaves it; ArrowDown at its
//! end and ArrowUp at the start of a first block leave it; Tab and
//! Shift-Tab indent when enabled. Ported from
//! `@tiptap/extension-code-block`.

use std::sync::Arc;

use serde_json::Value;

use super::helpers::{Step, chain, clear_nodes, insert_default_block};
use crate::rich_editor::{
    commands::{BoxCommand, Dispatch, command, exit_code, tiptap},
    model::NodeType,
    state::{EditorState, Plugin, PluginKey, PluginSpec, Selection, TextSelection},
};

/// The key of [`code_block_highlight_plugin`].
pub const CODE_BLOCK_HIGHLIGHT: &str = "codeBlockHighlight";

/// The options of the `codeBlockHighlight` extension
/// (`kit::code_block_highlight_with`): the language a code block that
/// names none is colored as. It is the view's, never written to the
/// document. A block's own `language` comes first, then
/// `detect_language`, then `default_language`; with neither, such a block
/// stays plain.
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct CodeBlockHighlightOptions {
    /// The language of a block that names none and that `detect_language`
    /// gives none for (Tiptap's `defaultLanguage`; default none).
    pub default_language: Option<String>,
    /// Names the language of a block that names none, from its code, as
    /// Tiptap's `CodeBlockLowlight` guesses one with `highlightAuto` (the
    /// app's own guess). Called on the engine thread while the block is
    /// drawn, once each time such a block's code changes; `None` falls
    /// back to `default_language`. Default none.
    // Spelled out rather than behind a public alias: the options are the
    // extension's only public surface.
    #[allow(clippy::type_complexity)]
    pub detect_language: Option<Arc<dyn Fn(&str) -> Option<String> + Send + Sync>>,
}

impl std::fmt::Debug for CodeBlockHighlightOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeBlockHighlightOptions")
            .field("default_language", &self.default_language)
            .field("detect_language", &self.detect_language.is_some())
            .finish()
    }
}

struct CodeBlockHighlight {
    options: CodeBlockHighlightOptions,
}

impl PluginSpec for CodeBlockHighlight {
    fn key(&self) -> PluginKey {
        PluginKey::new(CODE_BLOCK_HIGHLIGHT)
    }

    // The options, where the view reads them.
    fn init_state(
        &self,
        _: &crate::rich_editor::state::EditorStateConfig,
        _: &EditorState,
    ) -> Option<crate::rich_editor::state::PluginState> {
        Some(Arc::new(self.options.clone()))
    }
}

/// The plugin of the `codeBlockHighlight` extension: a view whose state
/// has it colors its code blocks' code by their `language`, as `TextView`
/// colors fenced code (feature `highlight`; without it code stays plain).
/// It changes nothing in the document: the colors are the view's.
pub fn code_block_highlight_plugin() -> Plugin {
    code_block_highlight_plugin_with(CodeBlockHighlightOptions::default())
}

// The plugin, with the language of blocks that name none.
pub(crate) fn code_block_highlight_plugin_with(options: CodeBlockHighlightOptions) -> Plugin {
    Arc::new(CodeBlockHighlight { options })
}

// The options of `state`'s `codeBlockHighlight` plugin, if it has one.
pub(crate) fn code_block_highlight_options(
    state: &EditorState,
) -> Option<Arc<CodeBlockHighlightOptions>> {
    PluginKey::new(CODE_BLOCK_HIGHLIGHT).get_state::<CodeBlockHighlightOptions>(state)
}

/// Whether `state` has [`code_block_highlight_plugin`].
pub fn highlights_code_blocks(state: &EditorState) -> bool {
    state
        .plugins()
        .iter()
        .any(|p| p.key().name() == CODE_BLOCK_HIGHLIGHT)
}

/// The options of [`code_block_keymap`], with Tiptap's defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CodeBlockOptions {
    /// Whether a third Enter at the end (after two line breaks) leaves the
    /// block (default true).
    pub exit_on_triple_enter: bool,
    /// Whether ArrowDown at the end leaves the block (default true).
    pub exit_on_arrow_down: bool,
    /// Whether ArrowUp at the start of the document's first block puts a
    /// paragraph before it (default true).
    pub exit_on_arrow_up: bool,
    /// Whether Tab and Shift-Tab indent and outdent lines (default false).
    pub enable_tab_indentation: bool,
    /// The spaces of an indentation (default 4).
    pub tab_size: usize,
}

impl Default for CodeBlockOptions {
    fn default() -> Self {
        Self {
            exit_on_triple_enter: true,
            exit_on_arrow_down: true,
            exit_on_arrow_up: true,
            enable_tab_indentation: false,
            tab_size: 4,
        }
    }
}

/// The bindings of Tiptap's code block for the code block type `ty`, its
/// toggle going back to `paragraph`.
pub fn code_block_keymap(
    ty: &NodeType,
    paragraph: Option<NodeType>,
    options: &CodeBlockOptions,
) -> Vec<(String, BoxCommand)> {
    let mut keys = Vec::new();
    if let Some(paragraph) = paragraph {
        keys.push((
            "Mod-Alt-c".into(),
            tiptap::toggle_node(ty.clone(), paragraph, Default::default()),
        ));
    }
    let t = ty.clone();
    keys.push((
        "Backspace".into(),
        command(move |state, dispatch| backspace(state, dispatch, &t)),
    ));
    if options.enable_tab_indentation {
        let (t, size) = (ty.clone(), options.tab_size);
        keys.push((
            "Tab".into(),
            command(move |state, dispatch| indent(state, dispatch, &t, size)),
        ));
        let t = ty.clone();
        keys.push((
            "Shift-Tab".into(),
            command(move |state, dispatch| outdent(state, dispatch, &t, size)),
        ));
    }
    if options.exit_on_triple_enter {
        let t = ty.clone();
        keys.push((
            "Enter".into(),
            command(move |state, dispatch| triple_enter(state, dispatch, &t)),
        ));
    }
    if options.exit_on_arrow_up {
        let t = ty.clone();
        keys.push((
            "ArrowUp".into(),
            command(move |state, dispatch| arrow_up(state, dispatch, &t)),
        ));
    }
    if options.exit_on_arrow_down {
        let t = ty.clone();
        keys.push((
            "ArrowDown".into(),
            command(move |state, dispatch| arrow_down(state, dispatch, &t)),
        ));
    }
    keys
}

// The cursor, when the selection is one in a block of `ty`.
fn cursor_in<'a>(
    state: &'a EditorState,
    ty: &NodeType,
) -> Option<&'a crate::rich_editor::model::ResolvedPos> {
    let selection = state.selection();
    let from = selection.resolved_from();
    (selection.empty() && from.parent().ty() == ty).then_some(from)
}

fn backspace(state: &EditorState, dispatch: Dispatch<'_>, ty: &NodeType) -> bool {
    let Some(at) = cursor_in(state, ty) else {
        return false;
    };
    if at.pos == 1 || at.parent().text_content().is_empty() {
        return clear_nodes(state, dispatch);
    }
    false
}

fn triple_enter(state: &EditorState, dispatch: Dispatch<'_>, ty: &NodeType) -> bool {
    let Some(at) = cursor_in(state, ty) else {
        return false;
    };
    let at_end = at.parent_offset == at.parent().content().size();
    if !at_end || !at.parent().text_content().ends_with("\n\n") {
        return false;
    }
    let pos = at.pos;
    let delete = move |state: &EditorState, dispatch: Dispatch<'_>| {
        let mut tr = state.tr();
        if tr.delete(pos - 2, pos).is_err() {
            return false;
        }
        if let Some(dispatch) = dispatch {
            dispatch(tr);
        }
        true
    };
    let steps: [Step<'_>; 2] = [&delete, &exit_code];
    chain(state, dispatch, &steps)
}

fn arrow_up(state: &EditorState, dispatch: Dispatch<'_>, ty: &NodeType) -> bool {
    let Some(at) = cursor_in(state, ty) else {
        return false;
    };
    if at.parent_offset != 0 || at.before(at.depth) > 0 {
        return false;
    }
    insert_default_block(state, 0, dispatch)
}

fn arrow_down(state: &EditorState, dispatch: Dispatch<'_>, ty: &NodeType) -> bool {
    let Some(at) = cursor_in(state, ty) else {
        return false;
    };
    if at.parent_offset != at.parent().content().size() {
        return false;
    }
    let after = at.after(at.depth);
    if state.doc().node_at(after).is_some() {
        let Ok(after) = state.doc().resolve(after) else {
            return false;
        };
        if let Some(dispatch) = dispatch {
            let mut tr = state.tr();
            tr.set_selection(Selection::near(&after, 1));
            dispatch(tr);
        }
        return true;
    }
    exit_code(state, dispatch)
}

fn indent(state: &EditorState, dispatch: Dispatch<'_>, ty: &NodeType, size: usize) -> bool {
    let selection = state.selection();
    let from = selection.resolved_from();
    if from.parent().ty() != ty || !from.same_parent(selection.resolved_to()) {
        return false;
    }
    let indent = " ".repeat(size);
    if let Some(dispatch) = dispatch {
        let mut tr = state.tr();
        if selection.empty() {
            tr.insert_text(&indent, None, None);
        } else {
            let (from, to) = (selection.from(), selection.to());
            let text = state.doc().text_between(from, to, Some("\n"), Some("\n"));
            let lines: Vec<String> = text.split('\n').map(|l| format!("{indent}{l}")).collect();
            let node = state.schema().text(&lines.join("\n"), vec![]);
            if tr.replace_with(from, to, node.into()).is_err() {
                return false;
            }
        }
        dispatch(tr);
    }
    true
}

fn outdent(state: &EditorState, dispatch: Dispatch<'_>, ty: &NodeType, size: usize) -> bool {
    let selection = state.selection();
    let from = selection.resolved_from();
    if from.parent().ty() != ty || !from.same_parent(selection.resolved_to()) {
        return false;
    }
    let leading = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let Some(dispatch) = dispatch else {
        return true;
    };
    let mut tr = state.tr();
    if selection.empty() {
        let (start, end) = (from.start(from.depth), from.end(from.depth));
        let text = state.doc().text_between(start, end, Some("\n"), Some("\n"));
        let lines: Vec<&str> = text.split('\n').collect();
        let relative = from.pos - start;
        let mut index = 0;
        let mut count = 0;
        for (i, line) in lines.iter().enumerate() {
            let len = crate::rich_editor::model::utf16_len(line);
            if count + len >= relative {
                index = i;
                break;
            }
            count += len + 1;
        }
        let remove = leading(lines[index]).min(size);
        if remove == 0 {
            return true;
        }
        let line_start = start
            + lines[..index]
                .iter()
                .map(|l| crate::rich_editor::model::utf16_len(l) + 1)
                .sum::<usize>();
        if tr.delete(line_start, line_start + remove).is_err() {
            return false;
        }
        if from.pos - line_start <= remove {
            tr.set_selection(TextSelection::create(tr.doc(), line_start, None));
        }
    } else {
        let (from, to) = (selection.from(), selection.to());
        let text = state.doc().text_between(from, to, Some("\n"), Some("\n"));
        let lines: Vec<&str> = text
            .split('\n')
            .map(|l| &l[leading(l).min(size)..])
            .collect();
        let joined = lines.join("\n");
        let replaced = if joined.is_empty() {
            tr.delete(from, to).is_ok()
        } else {
            let node = state.schema().text(&joined, vec![]);
            tr.replace_with(from, to, node.into()).is_ok()
        };
        if !replaced {
            return false;
        }
    }
    dispatch(tr);
    true
}

/// The language a fence's match names: its first group, when there is one
/// (``` ```rust ``` gives `rust`).
pub(crate) fn fence_language(language: Option<&str>) -> Value {
    language.map_or(Value::Null, Value::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_editor::{
        extensions::starter,
        formats::{DomParser, ParseOptions, doc_to_html},
        state::EditorStateConfig,
    };

    fn state_with(html: &str, from: usize, to: Option<usize>) -> EditorState {
        let schema = starter::schema();
        let doc = DomParser::from_schema(&schema).parse(html, &ParseOptions::default());
        let selection = TextSelection::create(&doc, from, to);
        EditorState::create(EditorStateConfig::new(schema).doc(doc).selection(selection)).unwrap()
    }

    fn tab_command(state: &EditorState, key: &str) -> BoxCommand {
        let schema = state.schema();
        let ty = schema.node_type("codeBlock").unwrap();
        let options = CodeBlockOptions {
            enable_tab_indentation: true,
            ..CodeBlockOptions::default()
        };
        code_block_keymap(&ty, schema.node_type("paragraph"), &options)
            .into_iter()
            .find_map(|(k, cmd)| (k == key).then_some(cmd))
            .unwrap()
    }

    fn run_key(state: &EditorState, key: &str) -> (bool, Option<EditorState>) {
        let cmd = tab_command(state, key);
        let mut out = None;
        let handled = cmd(state, Some(&mut |tr| out = Some(tr)));
        (handled, out.map(|tr| state.apply(tr).unwrap()))
    }

    #[test]
    fn cross_block_selection_rejects_tab_and_shift_tab() {
        let cases = [
            (
                "<pre><code>    let x = 1;</code></pre><p><strong>keep</strong> me</p>",
                5,
                21,
                "paragraph",
            ),
            (
                "<pre><code>    first</code></pre><pre><code>    second</code></pre>",
                5,
                18,
                "codeBlock",
            ),
        ];
        for (html, from, to, end_block) in cases {
            let state = state_with(html, from, Some(to));
            let sel = state.selection();
            assert_eq!(sel.resolved_from().parent().ty().name(), "codeBlock");
            assert_eq!(sel.resolved_to().parent().ty().name(), end_block);
            assert!(!sel.resolved_from().same_parent(sel.resolved_to()));

            let expected_blocks = state.doc().child_count();
            let expected_text = state.doc().text_content();
            for key in ["Tab", "Shift-Tab"] {
                let cmd = tab_command(&state, key);
                assert!(!cmd(&state, None), "{key} dry-run should return false");
                let (handled, next) = run_key(&state, key);
                assert!(!handled, "{key} dispatch should return false");
                assert!(next.is_none(), "{key} should not dispatch a transaction");
                assert_eq!(state.doc().child_count(), expected_blocks);
                assert_eq!(state.doc().text_content(), expected_text);
                assert_eq!(doc_to_html(state.doc()), html);
            }
        }
    }

    #[test]
    fn same_block_caret_and_multiline_selection_indent_and_outdent() {
        let state = state_with("<pre><code>alpha</code></pre>", 1, None);
        assert!(tab_command(&state, "Tab")(&state, None));
        let (handled, indented) = run_key(&state, "Tab");
        assert!(handled);
        let indented = indented.unwrap();
        assert_eq!(
            doc_to_html(indented.doc()),
            "<pre><code>    alpha</code></pre>"
        );

        assert!(tab_command(&indented, "Shift-Tab")(&indented, None));
        let (handled, outdented) = run_key(&indented, "Shift-Tab");
        assert!(handled);
        assert_eq!(
            doc_to_html(outdented.unwrap().doc()),
            "<pre><code>alpha</code></pre>"
        );

        let state = state_with("<pre><code>a\nb</code></pre>", 1, Some(4));
        assert!(tab_command(&state, "Tab")(&state, None));
        let (handled, indented) = run_key(&state, "Tab");
        assert!(handled);
        let indented = indented.unwrap();
        assert_eq!(
            doc_to_html(indented.doc()),
            "<pre><code>    a\n    b</code></pre>"
        );

        let indented = state_with("<pre><code>    a\n    b</code></pre>", 1, Some(12));
        assert!(tab_command(&indented, "Shift-Tab")(&indented, None));
        let (handled, outdented) = run_key(&indented, "Shift-Tab");
        assert!(handled);
        assert_eq!(
            doc_to_html(outdented.unwrap().doc()),
            "<pre><code>a\nb</code></pre>"
        );
    }
}
