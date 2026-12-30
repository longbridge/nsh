//! One type for the tests' text engines.
//!
//! [`Core`] is generic over its engine, and the compiler builds all of it,
//! layout included, once more for each engine type a test creates a core
//! with. Two dozen of them made this crate's tests take 12 GB to compile.
//! [`Core::any`] takes any engine and is always the same type.

use std::{any::Any, rc::Rc};

use super::*;
use crate::{
    AttachmentAlignments, TextOptions,
    text::{PrepareRequest, TextLine, TextPosition},
};

/// Any text engine behind one type ([`Core::any`]).
pub(crate) struct AnyEngine {
    engine: Rc<dyn TextEngine<Prepared = Box<dyn Any>>>,
    /// The engine itself, for [`AnyEngine::get`].
    inner: Rc<dyn Any>,
}

impl AnyEngine {
    fn new<T: TextEngine<Prepared: 'static> + 'static>(engine: T) -> Self {
        let inner = Rc::new(engine);
        Self {
            engine: Rc::new(Erased(inner.clone())),
            inner,
        }
    }

    /// The engine the core was created with, a `T`: its counters.
    #[track_caller]
    pub(crate) fn get<T: 'static>(&self) -> &T {
        self.inner.downcast_ref().expect("the engine's type")
    }
}

impl Core<AnyEngine> {
    /// [`Core::new`] with an engine only a few tests use.
    pub(crate) fn any(
        engine: impl TextEngine<Prepared: 'static> + 'static,
        viewport: Size<Points>,
    ) -> Self {
        Self::new(AnyEngine::new(engine), viewport)
    }
}

/// An engine whose typesetting state is behind one type too.
struct Erased<T>(Rc<T>);

impl<T: TextEngine<Prepared: 'static>> Erased<T> {
    fn wrap(prepared: T::Prepared) -> Box<dyn Any> {
        Box::new(prepared)
    }

    fn wrap_all(prepared: Vec<T::Prepared>) -> Vec<Box<dyn Any>> {
        prepared.into_iter().map(Self::wrap).collect()
    }

    fn unwrap(prepared: &Box<dyn Any>) -> &T::Prepared {
        (**prepared).downcast_ref().expect("this engine's state")
    }
}

/// Every method of [`TextEngine`], handed to `self.$engine`, so that what an
/// engine overrides still counts.
macro_rules! forward {
    ($engine:tt, $wrap:expr, $wrap_all:expr, $unwrap:expr) => {
        type Prepared = Box<dyn Any>;

        fn prepare(&self, text: &AttributedText) -> Self::Prepared {
            $wrap(self.$engine.prepare(text))
        }

        fn prepare_aligned(
            &self,
            text: &AttributedText,
            alignments: &AttachmentAlignments,
        ) -> Self::Prepared {
            $wrap(self.$engine.prepare_aligned(text, alignments))
        }

        fn prepare_with(
            &self,
            text: &AttributedText,
            alignments: &AttachmentAlignments,
            options: &TextOptions,
        ) -> Self::Prepared {
            $wrap(self.$engine.prepare_with(text, alignments, options))
        }

        fn prepare_batch(&self, texts: &[PrepareRequest<'_>]) -> Vec<Self::Prepared> {
            $wrap_all(self.$engine.prepare_batch(texts))
        }

        fn prepare_batch_for_widths(
            &self,
            texts: &[PrepareRequest<'_>],
            widths: &[Option<Points>],
        ) -> Vec<Self::Prepared> {
            $wrap_all(self.$engine.prepare_batch_for_widths(texts, widths))
        }

        fn prepares_in_batches(&self) -> bool {
            self.$engine.prepares_in_batches()
        }

        fn measure(&self, prepared: &Self::Prepared, max_width: Option<Points>) -> Size<Points> {
            self.$engine.measure($unwrap(prepared), max_width)
        }

        fn measure_advance(&self, prepared: &Self::Prepared) -> Points {
            self.$engine.measure_advance($unwrap(prepared))
        }

        fn first_baseline(&self, prepared: &Self::Prepared, width: Points) -> Option<Points> {
            self.$engine.first_baseline($unwrap(prepared), width)
        }

        fn uniform_input_line_height(&self) -> bool {
            self.$engine.uniform_input_line_height()
        }

        fn supports_input_font_features(&self) -> bool {
            self.$engine.supports_input_font_features()
        }

        fn round_input_line_height(&self, line_height: Points) -> Points {
            self.$engine.round_input_line_height(line_height)
        }

        fn breaks_lines_greedily(&self) -> bool {
            self.$engine.breaks_lines_greedily()
        }

        fn draws_colors_from_text(&self) -> bool {
            self.$engine.draws_colors_from_text()
        }

        fn shapes_across_paint_spans(&self) -> bool {
            self.$engine.shapes_across_paint_spans()
        }

        fn layout(&self, prepared: &Self::Prepared, size: Size<Points>) -> TextLayout {
            self.$engine.layout($unwrap(prepared), size)
        }

        fn lines(&self, layout: &TextLayout) -> Vec<TextLine> {
            self.$engine.lines(layout)
        }

        fn attachments(&self, layout: &TextLayout) -> Vec<Option<Point<Points>>> {
            self.$engine.attachments(layout)
        }

        fn hit_test(&self, layout: &TextLayout, point: Point<Points>) -> TextPosition {
            self.$engine.hit_test(layout, point)
        }

        fn caret_rect(
            &self,
            layout: &TextLayout,
            position: TextPosition,
        ) -> Option<Bounds<Points>> {
            self.$engine.caret_rect(layout, position)
        }

        fn range_rects(
            &self,
            layout: &TextLayout,
            range: std::ops::Range<u32>,
            out: &mut Vec<Bounds<Points>>,
        ) {
            self.$engine.range_rects(layout, range, out);
        }

        fn register_font(&self, data: &[u8]) -> Result<(), String> {
            self.$engine.register_font(data)
        }

        fn register_font_file(
            &self,
            resolve: &mut dyn FnMut() -> Option<std::path::PathBuf>,
        ) -> Result<bool, String> {
            self.$engine.register_font_file(resolve)
        }
    };
}

impl<T: TextEngine<Prepared: 'static>> TextEngine for Erased<T> {
    forward!(0, Self::wrap, Self::wrap_all, Self::unwrap);
}

impl TextEngine for AnyEngine {
    forward!(
        engine,
        std::convert::identity,
        std::convert::identity,
        std::convert::identity
    );
}
