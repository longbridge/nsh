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
mod link_menus;
pub(crate) mod markdown;
mod markup;
#[cfg(feature = "math")]
mod math;
mod parts;
mod search;
mod selection;
mod tex_text;
mod view;

/// Makes formulas typeset where a gate (`nsh_feature_math`) holds what this
/// reaches and nothing else does: a web runtime's side module, and a native
/// link kit (`crate::gates`).
#[cfg(all(feature = "math", any(target_arch = "wasm32", feature = "link-gates")))]
#[doc(hidden)]
pub use self::formula::install as install_math;
pub(crate) use self::parts::{merge_styles, state_part_style};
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
#[cfg(target_arch = "wasm32")]
pub(crate) use self::{markup::install as install_markup, view::PageFunctions};
