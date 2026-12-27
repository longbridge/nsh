//! `TextView`: a document of Markdown, HTML or the app's own blocks,
//! shown with the primitives (texts, views, images), styled by the app
//! part by part.

mod cache;
mod common;
pub mod document;
mod extension;
mod formula;
pub(crate) mod highlight;
mod html;
pub(crate) mod markdown;
#[cfg(feature = "math")]
mod math;
mod parts;
mod search;
mod selection;
mod tex_text;
mod view;

/// Makes formulas typeset in a web runtime: the gate of its side module
/// (`nsh_feature_math`), which holds what this reaches and nothing else does.
#[cfg(all(feature = "math", target_arch = "wasm32"))]
#[doc(hidden)]
pub use self::formula::install as install_math;
pub(crate) use self::parts::{merge_styles, state_part_style};
#[doc(hidden)]
pub use self::view::{link_menu_origin, link_menu_shows};
pub use self::{
    document::{
        Alert, Block, CodeBlock, ColumnAlign, CustomNode, Document, Footnote, Image, ImageLength,
        Inline, ListItem, Table, TableCell,
    },
    extension::{
        ConversionId, MarkdownExtension, MarkdownOptions, MarkdownPlugin, MarkdownPlugins,
        ParseContext, Parser, mdast,
    },
    markdown::MarkdownStream,
    parts::{PartStyle, TextViewClasses, TextViewPart, TextViewParts, TextViewStyles},
    search::TextViewRange,
    selection::{TextSelectionFormat, TextSelectionOptions},
    view::{
        CodeHighlighter, TextView, TextViewApi, TextViewCodeAction, TextViewCodeActionEvent,
        TextViewContextMenuSelectEvent, TextViewElement, TextViewEvent, TextViewImageContext,
        TextViewImageLink, TextViewLinkPressEvent, TextViewLinks, TextViewMath, TextViewMenuItem,
        TextViewProps, TextViewSelectionEvent, TextViewTaskPressEvent, text_view,
    },
};
