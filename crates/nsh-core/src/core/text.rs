//! Text inheritance, rebuilding and attachments.

use super::*;
use crate::style::VerticalAlign;

/// How often in a commit a text's views may be fitted to it before a limit
/// that leaves them more room no longer lays them out in that
/// ([`Core::widen_attachments`]).
const WIDENED_AT_MOST: usize = 3;

/// Whether what `style` leaves a text at most depends on the box around it.
fn takes_share(style: &taffy::Style) -> bool {
    style.max_size.width.into_raw().uses_percentage()
        || style.padding.left.into_raw().uses_percentage()
        || style.padding.right.into_raw().uses_percentage()
}

impl<M: TextEngine> Core<M> {
    #[inline]
    pub(super) fn merge_paint_spans(&self) -> bool {
        self.text_engine.shapes_across_paint_spans()
    }

    pub(super) fn text_cx(&mut self, layout: LayoutId) -> &mut TextContext<M::Prepared> {
        match self.layout.get_node_context_mut(layout) {
            Some(LeafContext::Text(cx)) => cx,
            _ => unreachable!("text block without text context"),
        }
    }

    /// The text style `key` inherits from the views around it, as CSS
    /// does: `color` / `text-white` on a container styles the text in it
    /// (React Native views ignore text styles).
    /// The style text inherits at the root: React Native's defaults with
    /// the app's font.
    pub(super) fn base_text_style(&self) -> ResolvedTextStyle {
        ResolvedTextStyle {
            font_family: self.default_font,
            ..ResolvedTextStyle::default()
        }
    }

    /// A native component's `accentColor` style, passed to it as its
    /// `accentColor` prop (`#RRGGBBAA`; removed when unset): the system
    /// control shows its state in it, over the color its props give.
    pub(super) fn sync_accent(&mut self, key: Key) {
        let node = &mut self.nodes[key as usize];
        let accent = node.view_style.accent_color;
        let Some(component) = node.rare.as_deref_mut().and_then(|r| r.component.as_mut()) else {
            return;
        };
        let value = accent.map(|Color(c)| crate::JsonValue::from(format!("#{c:08X}")));
        let at = component
            .props
            .iter()
            .position(|(k, _)| &**k == ACCENT_PROP);
        if at.map(|i| &component.props[i].1) == value.as_ref() {
            return;
        }
        let name: Arc<str> = Arc::from(ACCENT_PROP);
        match (at, value) {
            (Some(i), Some(v)) => component.props[i].1 = v,
            (None, Some(v)) => component.props.push((name.clone(), v)),
            (Some(i), None) => {
                component.props.swap_remove(i);
            }
            (None, None) => return,
        }
        if !component.changed.contains(&name) {
            component.changed.push(name);
        }
        self.mark(key, dirty::COMPONENT);
    }

    /// What `key` passes on to its children when it takes `inherited`: its
    /// text style over it (a text, and a span, passes on its color only, as
    /// `currentColor` reaches an attachment's view: the attachment's font
    /// and line height stay its own, which size the box its line makes room
    /// for), and its wrapping and selection, alignment, indent and paint
    /// properties where it sets them.
    pub(super) fn passed_on(&self, key: Key, inherited: &Inherited) -> Inherited {
        let node = &self.nodes[key as usize];
        let style = if node.kind == Kind::Text {
            ResolvedTextStyle {
                color: node.text_style.color.unwrap_or(inherited.style.color),
                ..inherited.style
            }
        } else if node.text_style == TextStyle::default() {
            inherited.style
        } else {
            inherited.style.inherit(&node.text_style)
        };
        let align = node
            .text_style
            .text_align
            .map(|a| (a, node.text_style.text_align_physical));
        Inherited {
            color: node.text_style.color.or(inherited.color),
            style,
            wrap: wrap_over(node, inherited.wrap),
            align: align.or(inherited.align),
            indent: self.own_indent(key).or(inherited.indent),
            paint: match node.rare().paint.as_deref() {
                Some(own) => own.inherit(&inherited.paint),
                None => inherited.paint.clone(),
            },
            color_transition: if node.text_style.color.is_some() {
                color_transition(&node.view_style)
            } else {
                inherited.color_transition
            },
        }
    }

    /// Whether `key` sets something of what its children inherit: if not,
    /// it passes on what it takes ([`Core::passed_on`]).
    pub(super) fn passes_own(&self, key: Key) -> bool {
        let node = &self.nodes[key as usize];
        if node.rare().paint.is_some()
            || node.class_props.as_deref().is_some_and(|c| {
                c.no_wrap.is_some() || c.selectable.is_some() || c.selection_color.is_some()
            })
            || (!matches!(node.kind, Kind::Text | Kind::Input)
                && node.rare().paragraph.selection_color.is_some())
        {
            return true;
        }
        let style = &node.text_style;
        if style.is_default() {
            return false;
        }
        // A text passes on its color, alignment and indent.
        node.kind != Kind::Text
            || style.color.is_some()
            || style.text_align.is_some()
            || style.text_indent.is_some()
            || style.text_indent_em.is_some()
    }

    /// `key` takes what `parent` passes on ([`Core::inherit`]).
    pub(super) fn take_from(&mut self, key: Key, parent: Key) {
        let node = &self.nodes[key as usize];
        if node.kind == Kind::RawText {
            return;
        }
        let had = &node.inherits;
        let taken = &self.nodes[parent as usize].inherits;
        let shared = self
            .shared_passes
            .as_ref()
            .filter(|(k, t, _)| *k == parent && Rc::ptr_eq(t, taken));
        let inherited = if let Some((_, _, passes)) = shared {
            if Rc::ptr_eq(passes, had) {
                return;
            }
            passes.clone()
        } else if !self.passes_own(parent) {
            if Rc::ptr_eq(taken, had) {
                return;
            }
            taken.clone()
        } else {
            let passes = self.passed_on(parent, taken);
            let passes = if passes == **had {
                had.clone()
            } else {
                Rc::new(passes)
            };
            self.shared_passes = Some((parent, taken.clone(), passes.clone()));
            passes
        };
        self.inherit(key, inherited);
    }

    /// `key` takes `inherited` from its parent ([`Inherited`]). Where it
    /// differs from what it took, its text or input is built again if the
    /// text style, wrapping, alignment or indent changed, its drawing drawn
    /// again if the paint or the color did, and its classes styled again if
    /// they read the color (`currentColor`); and what it passes on goes to
    /// its children, as far as it changes what they take.
    pub(super) fn inherit(&mut self, key: Key, inherited: Rc<Inherited>) {
        let node = &mut self.nodes[key as usize];
        if Rc::ptr_eq(&node.inherits, &inherited) {
            return;
        }
        if *node.inherits == *inherited {
            node.inherits = inherited;
            return;
        }
        let mut stack = std::mem::take(&mut self.inheriting);
        stack.push((key, inherited));
        self.pass_down(stack);
    }

    /// Has the nodes in `stack` take what is queued for them, and passes
    /// what changes on below them ([`Core::inherit`]).
    pub(super) fn pass_down(&mut self, mut stack: Vec<(Key, Rc<Inherited>)>) {
        while let Some((k, inherited)) = stack.pop() {
            let node = &mut self.nodes[k as usize];
            if Rc::ptr_eq(&node.inherits, &inherited) {
                continue;
            }
            if *node.inherits == *inherited {
                // What it passes on is the same too.
                node.inherits = inherited;
                continue;
            }
            let old = std::mem::replace(&mut node.inherits, inherited);
            let new = &node.inherits;
            let text = old.style != new.style
                || old.wrap != new.wrap
                || old.align != new.align
                || old.indent != new.indent;
            // A drawing reads the paint and the text color
            // ([`Core::resolved_paint`]), not the font or the wrapping.
            let paint = old.paint != new.paint || old.style.color != new.style.color;
            let eases = old.color_transition != new.color_transition;
            // Styled again as the commit starts, where the color it was
            // styled with is not the one it inherits then (a subtree built
            // from the inside out passes through several).
            if old.color != new.color
                && !node.color_queued
                && (node.rare().inline_style.reads_current_color()
                    || node
                        .classes
                        .as_ref()
                        .is_some_and(|c| c.deps() & crate::tailwind::deps::CURRENT_COLOR != 0))
            {
                node.color_queued = true;
                self.color_changed.push((k, node.id));
            }
            let node = &self.nodes[k as usize];
            if eases && node.kind == Kind::Text && node.created {
                self.mark(k, dirty::VIEW);
            }
            let node = &self.nodes[k as usize];
            match node.kind {
                Kind::Text if text && !node.inline => self.mark_text_block(k),
                Kind::Input if text => {
                    self.measure_input(k);
                    self.mark(k, dirty::INPUT);
                }
                _ if paint => self.mark_painted(k),
                _ => {}
            }
            self.pass_on(k, &mut stack);
        }
        self.inheriting = stack;
    }

    /// What `key` sets itself, of what its children inherit, changed: they
    /// take what it passes on now ([`Core::inherit`]).
    pub(super) fn repass(&mut self, key: Key) {
        if self.shared_passes.as_ref().is_some_and(|(k, ..)| *k == key) {
            self.shared_passes = None;
        }
        let mut stack = std::mem::take(&mut self.inheriting);
        self.pass_on(key, &mut stack);
        self.pass_down(stack);
    }

    /// Queues `key`'s children in `stack` to take what it passes on. A raw
    /// text takes nothing: its block builds it, with its own style.
    pub(super) fn pass_on(&mut self, key: Key, stack: &mut Vec<(Key, Rc<Inherited>)>) {
        let node = &self.nodes[key as usize];
        if node.children.is_empty() {
            return;
        }
        let passes = if self.passes_own(key) {
            Rc::new(self.passed_on(key, &node.inherits))
        } else {
            node.inherits.clone()
        };
        let children = &self.nodes[key as usize].children;
        stack.extend(
            children
                .iter()
                // Not one released, still listed after a deferred detach.
                .filter(|&&c| {
                    self.nodes
                        .get(c as usize)
                        .is_some_and(|n| n.kind != Kind::RawText)
                })
                .map(|&c| (c, passes.clone())),
        );
    }

    /// The text style the views around `key` pass on to it
    /// ([`Core::passed_on`]).
    pub(super) fn inherited_text_style(&self, key: Key) -> ResolvedTextStyle {
        self.nodes[key as usize].inherits.style
    }

    /// What the classes of `key`, else of the nearest view around it that
    /// says, set for its lines' wrapping, its selection and the
    /// selection's highlight: `whitespace-*` and `select-*` inherit, as
    /// CSS's `white-space` and `user-select: auto` do, and `selection:bg-*`
    /// reaches the texts inside (Tailwind's `& *::selection`), as a view's
    /// own color does (Rust's `Element::selection_color`, over its
    /// classes').
    pub(super) fn inherited_text_props(
        &self,
        key: Key,
    ) -> (Option<bool>, Option<bool>, Option<Color>) {
        let (no_wrap, selectable, highlight, _) = self.inherited_text_wrap(key);
        (no_wrap, selectable, highlight)
    }

    /// [`Core::inherited_text_props`] and whether its lines wrap
    /// `text-pretty`, which inherits with `white-space` (the same classes
    /// set both).
    pub(super) fn inherited_text_wrap(
        &self,
        key: Key,
    ) -> (Option<bool>, Option<bool>, Option<Color>, bool) {
        let node = &self.nodes[key as usize];
        let (no_wrap, selectable, highlight, pretty) = wrap_over(node, node.inherits.wrap);
        (no_wrap, selectable, highlight, pretty.unwrap_or(false))
    }

    /// The nearest `textAlign` set on a view around `key`.
    pub(super) fn inherited_text_align(&self, key: Key) -> Option<(TextAlign, bool)> {
        self.nodes[key as usize].inherits.align
    }

    /// `textIndent` in effect for `key`: its own, else the one it inherits.
    pub(super) fn inherited_text_indent(&self, key: Key) -> Option<Points> {
        self.own_indent(key)
            .or(self.nodes[key as usize].inherits.indent)
    }

    /// The `textIndent` `key` sets, an `em` value resolved against its font
    /// size (an inherited length does not grow with a child's font, as in
    /// CSS).
    pub(super) fn own_indent(&self, key: Key) -> Option<Points> {
        let style = &self.nodes[key as usize].text_style;
        // A node sets one of the two (`textIndent` clears the other).
        match style.text_indent_em {
            Some(em) => Some(Points(self.font_size_at(key) * em)),
            None => style.text_indent,
        }
    }

    /// The font size `key` resolves to: its own (`fontSize`, an `em` or a
    /// percentage of the inherited one), else the one it inherits.
    pub(super) fn font_size_at(&self, key: Key) -> f32 {
        let mut em = 1.0f32;
        let mut k = key;
        loop {
            let style = &self.nodes[k as usize].text_style;
            if let Some(scale) = style.font_size_em {
                em *= scale;
            } else if let Some(size) = style.font_size {
                return size.0 * em;
            }
            let parent = self.nodes[k as usize].parent;
            if parent == NO_KEY {
                return self.base_text_style().font_size.0 * em;
            }
            k = parent;
        }
    }

    /// Text blocks and inputs inside `key` inherit its new text style.
    pub(super) fn mark_inheriting_text(&mut self, key: Key) {
        self.ch_changed(key);
        self.repass(key);
    }

    /// Rebuilds the attributed text of a block. Returns true if it changed.
    ///
    /// Only layout-relevant changes invalidate measurement and layout; a
    /// color change keeps both and just needs a new final layout. Where
    /// only views in it did by what `flags` its node was marked with, the rest of
    /// its text stands.
    pub(super) fn rebuild_text(&mut self, key: Key, flags: u32) -> bool {
        let mut moved = false;
        if flags & dirty::TEXT_BUILD == 0 {
            match self.rebuild_views(key) {
                Ok(changed) => return changed,
                Err(unplaced) => moved = unplaced,
            }
        }
        // Far down a scroll view's content, with no view yet: estimated
        // until it comes near (`cull.rs`).
        let deferred = !self.nodes[key as usize].created && self.cull_scope(key).is_some();
        let node = &self.nodes[key as usize];
        // Its own style's and classes' (`numberOfLines`, `textOverflow`).
        let class = node.class_props.as_deref();
        let explicit_ellipsize = class.and_then(|c| c.ellipsize);
        let ellipsize = explicit_ellipsize.unwrap_or_default();
        let inherited = self.inherited_text_style(key);
        let (no_wrap, selectable, highlight, pretty) = self.inherited_text_wrap(key);
        // As in CSS, a nowrap line that clips and sets an ellipsis is cut
        // at its box, as `truncate` does; `textOverflow` defaults to `clip`.
        let clamps_nowrap = no_wrap == Some(true)
            && node.view_style.overflow_hidden
            && explicit_ellipsize.is_some_and(|mode| mode != crate::EllipsizeMode::Clip);
        let max_lines = match class.and_then(|c| c.number_of_lines) {
            Some(lines) if lines > 0 => lines,
            _ if clamps_nowrap => 1,
            _ => 0,
        };
        let (align, physical) = node
            .text_style
            .text_align
            .map(|align| (align, node.text_style.text_align_physical))
            .or_else(|| self.inherited_text_align(key))
            .unwrap_or_default();
        let base = inherited.inherit(&node.text_style);
        let mut text = AttributedText {
            paragraph_strut: Some(base),
            align: directed_align(align, node.rtl && !physical),
            writing_direction: node.text_style.writing_direction,
            rtl: node.rtl,
            locale: Some(self.components.shaping_locale),
            max_lines,
            ellipsize,
            // A line clamp already keeps lines from wrapping past it, and
            // must ellipsize at the box (`truncate`).
            no_wrap: max_lines == 0 && no_wrap.unwrap_or(false),
            shadow: node.text_style.shadow(),
            selectable,
            selection_color: node
                .rare()
                .paragraph
                .selection_color
                .or(node.text_style.selection_color)
                .or(highlight),
            ..AttributedText::default()
        };
        let multiplier = node
            .rare()
            .paragraph
            .font_multiplier(&self.font_scaling, base.font_size);
        let options = crate::TextOptions::default().indent(
            self.inherited_text_indent(key)
                .map(|indent| indent * multiplier),
        );
        let mut attached = Vec::new();
        self.attachments_of(key, &mut attached);
        // Asked here: few texts have views in them.
        let rare = self.nodes[key as usize].rare.as_deref();
        let has_views = !attached.is_empty() || rare.is_some_and(|r| !r.attached.is_empty());
        let unplaced = has_views && self.update_attachments(key, &attached, false) || moved;
        let in_line = self.attachments_in_line(&attached);
        let mut parts = TextAttachments {
            alignments: crate::AttachmentAlignments::default(),
            spacers: Vec::new(),
            in_line: in_line.iter(),
        };
        self.collect_text(key, base, &mut text, &mut parts, false);
        // Kept for as long as the block shows it: no room past its runs.
        text.spans.shrink_to_fit();
        let TextAttachments {
            alignments,
            spacers,
            ..
        } = parts;
        self.hide_attachments(key, false);
        if self.font_scaling.is_curved() {
            let paragraph = &self.nodes[key as usize].rare().paragraph;
            scale_by_curve(&mut text, paragraph, &self.font_scaling, multiplier);
        } else if multiplier != 1.0 {
            if let Some(strut) = &mut text.paragraph_strut {
                *strut = scaled(*strut, multiplier);
            }
            for span in &mut text.spans {
                span.style = scaled(span.style, multiplier);
            }
        }
        self.watch_cut(key, &text);
        let layout = self.nodes[key as usize]
            .layout
            .expect("text block has layout");
        let colors_at_draw = self.text_engine.draws_colors_from_text();
        let node = &self.nodes[key as usize];
        let restyles = (!self.components.new_items.is_empty()
            || node.prop_bits & super::prop_bit::STILL != 0)
            && (node.view_style.transition.is_some() || node.inherits.color_transition.is_some());
        let cx = self.text_cx(layout);
        cx.deferred = deferred;
        cx.spacers = spacers;
        let pretty_changed = cx.pretty.is_some() != pretty;
        if pretty_changed {
            cx.pretty = pretty.then(|| Box::new(Pretty::new()));
            cx.laid_out = None;
        }
        if *cx.text == text && cx.alignments == alignments && cx.options == options {
            if unplaced {
                // New or moved attachment views: placed with the next final layout.
                cx.laid_out = None;
            }
            return unplaced || pretty_changed;
        }
        let recolored = restyles && cx.text.uniform_color() != text.uniform_color();
        if !cx.text.same_copy(&text) {
            self.selected_texts_changed(key);
        }
        if recolored {
            (self.components.recolored).push(self.nodes[key as usize].id);
        }
        let cx = self.text_cx(layout);
        if !cx.text.metadata_eq(&text)
            && !unplaced
            && cx.alignments == alignments
            && cx.options == options
            && cx.text.rendering_eq(&text)
        {
            cx.text = Arc::new(text);
            cx.metadata_changed = true;
            return true;
        }
        // Only colors or hidden runs changed, and the platform draws them
        // from the text: its typesetting, measurements and final layout all
        // stand; the new text is mounted with the layout drawn (a text
        // shrunk to fit has a layout of its own text, made again).
        if !unplaced
            && cx.alignments == alignments
            && cx.options == options
            && colors_at_draw
            && cx
                .laid_out
                .as_ref()
                .is_none_or(|l| Arc::ptr_eq(&l.text, &cx.text))
            && cx.text.same_but_colors(&text)
        {
            let text = Arc::new(text);
            if let Some(laid) = &mut cx.laid_out {
                laid.text = text.clone();
            }
            cx.text = text;
            cx.metadata_changed = true;
            return true;
        }
        self.take_text(key, layout, Arc::new(text), Some(alignments), options);
        true
    }

    /// [`Self::rebuild_text`] of a block in which only views changed: its text
    /// with them as they are now. An error if it has to be built whole: whether
    /// views are to be placed again ([`Self::update_attachments`]).
    #[inline(never)]
    fn rebuild_views(&mut self, key: Key) -> Result<bool, bool> {
        let node = &self.nodes[key as usize];
        let Some(layout) = node.layout.filter(|_| node.created) else {
            return Err(false);
        };
        let mut attached = Vec::new();
        self.attachments_of(key, &mut attached);
        let cx = self.text_cx(layout);
        // The padding of a span is an attachment too, and no view.
        if cx.deferred || cx.text.attachments.len() != attached.len() {
            return Err(false);
        }
        let unplaced = self.update_attachments(key, &attached, true);
        let (mut built, mut aligned) = (None, false);
        for (i, &a) in attached.iter().enumerate() {
            let l = self.nodes[a as usize].layout.expect("attachment layout");
            let (size, margin) = self.attachment_box(l);
            let width = Points((size.width + margin.horizontal_axis_sum()).max(0.0));
            let height = Points((size.height + margin.vertical_axis_sum()).max(0.0));
            let in_line = InLine {
                key: a,
                content: self.attachment_content(a),
                baseline: None,
            };
            let align = self.attachment_align(&in_line);
            let copies = self.attachment_copy_text(&in_line).is_some();
            let cx = self.text_cx(layout);
            // To be built whole. Those of it that were set are not its own yet.
            let whole = |cx: &mut TextContext<M::Prepared>| {
                if aligned {
                    cx.alignments = Default::default();
                }
                Err(unplaced)
            };
            let was = cx.text.attachments[i];
            // Another alignment or copied text, or one that depends on the font.
            if copies
                || !cx.text.copy_texts.is_empty()
                || is_baseline_shift(align)
                || cx.alignments.get(was.index) != align
                || cx.alignments.shift(was.index) != Points::ZERO
            {
                return whole(self.text_cx(layout));
            }
            let had = cx.alignments.baseline(was.index);
            let baseline = if align == VerticalAlign::Baseline {
                self.first_text_baseline(a, true)
                    .map(|b| b + Points(margin.top))
            } else {
                None
            };
            // A baseline outside its margins is a shift.
            if baseline.is_some() != had.is_some()
                || baseline.is_some() && (margin.top < 0.0 || margin.bottom < 0.0)
            {
                return whole(self.text_cx(layout));
            }
            if (was.width, was.height) == (width, height) && baseline == had {
                continue;
            }
            let cx = self.text_cx(layout);
            let text = built.get_or_insert_with(|| AttributedText::clone(&cx.text));
            (text.attachments[i].width, text.attachments[i].height) = (width, height);
            if baseline.is_some() {
                cx.alignments.set_baseline(was.index, baseline);
                aligned = true;
            }
        }
        let cx = self.text_cx(layout);
        let Some(text) = built else {
            if unplaced {
                cx.laid_out = None;
            }
            return Ok(unplaced);
        };
        let options = cx.options;
        self.take_text(key, layout, Arc::new(text), None, options);
        Ok(true)
    }

    /// Makes `text` that of block `key`, which has another: it is typeset and
    /// laid out again. `alignments` are `None` where it has them already, and is
    /// known to be laid out otherwise, as a view in it has another size.
    #[inline(always)]
    fn take_text(
        &mut self,
        key: Key,
        layout: LayoutId,
        text: Arc<AttributedText>,
        alignments: Option<crate::AttachmentAlignments>,
        options: crate::TextOptions,
    ) {
        let merge_paint_spans = self.text_engine.shapes_across_paint_spans();
        let cx = self.text_cx(layout);
        cx.metadata_changed = false;
        let can_overflow = cx.text.no_wrap || text.no_wrap;
        let same_layout = alignments.as_ref().is_some_and(|alignments| {
            cx.text.layout_eq_for(&text, merge_paint_spans)
                && cx.alignments == *alignments
                && cx.options == options
        });
        let old_options = cx.options;
        if let Some(alignments) = alignments {
            cx.alignments = alignments;
        }
        cx.options = options;
        cx.text = text;
        // Platform typesetting state embeds colors too (unless it draws
        // them from the text, above): rebuild it.
        cx.prepared = None;
        cx.min_content = None;
        // The layout going out may be what another slot asks for in this
        // commit (rows moving by one): it is kept below, newest, with its
        // size, under the hash it was made for.
        let outgoing = match cx.laid_out.take() {
            Some(LaidText {
                layout,
                text,
                shared: Some((hash, box_size)),
                ..
            }) => Some((hash, box_size, text, layout, cx.cache)),
            _ => None,
        };
        if let Some(p) = &mut cx.pretty {
            p.reset();
        }
        if !same_layout {
            cx.layout_hash =
                text_layout_hash(&cx.alignments, &cx.text, &cx.options, merge_paint_spans);
            let measured_in = cx.cache.take().map(|(width, _)| width);
            cx.baseline = NO_BASELINE;
            cx.estimated_at = 0;
            cx.same_lines = None;
            cx.whole = 0.0;
            cx.no_ahead = false;
            // A text that measures as before leaves every layout standing:
            // only the text is mounted again. Attachments are placed by its
            // final layout, laid out again with the rest.
            let aligned = !cx.alignments.is_empty();
            let rare = self.nodes[key as usize].rare.as_deref();
            let attachments = aligned || rare.is_some_and(|r| !r.attached.is_empty());
            // A text sized by its style never resizes its box, unless
            // `no_wrap` changes (or stays set) and alters its scrollable
            // overflow past the box.
            if attachments {
                self.layout.mark_dirty(layout);
                self.needs_layout = true;
            } else if can_overflow || !self.layout.sized_by_style(layout) {
                self.remeasure.push((layout, measured_in));
            }
        }
        if let Some((hash, box_size, text, layout, measured)) = outgoing {
            self.measure_cache
                .insert_laid(hash, box_size, &text, &old_options, layout);
            if let Some((max_width, size)) = measured {
                self.measure_cache.insert(hash, max_width.map(Points), size);
            }
        }
    }

    /// Lays out again the texts [`Self::rebuild_text`] changed whose boxes
    /// their new text resizes. They are measured once all of them are
    /// built, so that those to typeset are prepared together
    /// ([`Self::prepare_texts`]): the rows of a list that take other items
    /// change every text on screen at once.
    pub(super) fn remeasure_changed_texts(&mut self) {
        let changed = std::mem::take(&mut self.remeasure);
        if self.text_engine.prepares_in_batches() {
            let mut unknown: Vec<(LayoutId, Option<Points>)> = Vec::new();
            for &(layout, measured_in) in &changed {
                let Some(LeafContext::Text(cx)) = self.layout.get_node_context_mut(layout) else {
                    continue;
                };
                // A size known for the text (a row moved by one) needs no
                // typesetting; a text far from the screen is estimated.
                let known = measured_in.is_none_or(|width| {
                    self.measure_cache
                        .get(cx.layout_hash, width.map(Points))
                        .is_some()
                });
                if !known && !cx.deferred && cx.prepared.is_none() && !cx.text.text.is_empty() {
                    unknown.push((layout, measured_in.flatten().map(Points)));
                }
            }
            self.prepare_texts_with_widths(unknown);
        }
        for (layout, _) in changed {
            let measure = leaf_measure(&self.text_engine, &mut self.measure_cache);
            if !self.layout.measures_as_before(layout, measure) {
                self.layout.mark_dirty(layout);
                self.needs_layout = true;
            }
        }
    }

    /// The text of `key`'s children into `out`, what it learns of their
    /// attachments into `parts`; `in_press`: inside a span taking presses.
    pub(super) fn collect_text(
        &self,
        key: Key,
        style: ResolvedTextStyle,
        out: &mut AttributedText,
        parts: &mut TextAttachments<'_>,
        in_press: bool,
    ) {
        if let Some(text) = self.folded_text(key) {
            out.push(text, style);
        }
        for &c in &self.nodes[key as usize].children {
            let child = &self.nodes[c as usize];
            if child.is_overlay() {
                continue;
            }
            match child.kind {
                Kind::RawText => out.push(&child.text, style),
                Kind::Text => {
                    let start = out.len_utf16();
                    let mut inner = style.inherit(&child.text_style);
                    // `verticalAlign` (`sub`, `super`, a length) moves
                    // its baseline from its parent's, and the spans inside
                    // it with it, as CSS shifts an inline box.
                    if let Some(shift) = child
                        .rare()
                        .vertical_align
                        .baseline_shift(style.font_size, inner.approx_line_height())
                    {
                        inner.baseline_shift += shift;
                    }
                    if let Some(mut b) = span_background(&child.view_style, child.id) {
                        (b.top, b.bottom) = span_vertical_padding(child);
                        inner.background = Some(b);
                    }
                    // `visibility: "hidden"` on a span hides its characters,
                    // and those of the spans inside it, where they stand.
                    if inner.hidden || child.view_style.hidden {
                        inner = inner.hide();
                    }
                    let press = pressable(child.events);
                    let hinted = child.overlay_watched & overlay::watch::HINT != 0;
                    // Read from the classes, not `tracked`, which may be
                    // updated after this merge in the same commit.
                    let tracked = child.classes.as_ref().map_or(0, |c| c.tracked_states());
                    let hovers = tracked & crate::tailwind::state::HOVERED != 0;
                    // Horizontal padding takes room in the line, as a CSS
                    // inline box's does: an empty attachment at each end in
                    // the span's style, so its background spans it too,
                    // glued to the span's characters by a word joiner on
                    // its inner side, so a line breaks around the padded
                    // span as around its characters, never between them and
                    // their padding (`crate::text::PADDING_GLUE`). Both are
                    // synthetic: offsets for the app skip them.
                    let (first, last) = span_padding(child, out.rtl);
                    let pad =
                        |out: &mut AttributedText, spacers: &mut Vec<u32>, w: f32, start: bool| {
                            if w <= 0.0 {
                                return;
                            }
                            let glue = |out: &mut AttributedText, spacers: &mut Vec<u32>| {
                                spacers.push(out.len_utf16());
                                let mut buf = [0; 4];
                                out.push(crate::text::PADDING_GLUE.encode_utf8(&mut buf), inner);
                            };
                            if !start {
                                glue(out, spacers);
                            }
                            spacers.push(out.len_utf16());
                            out.push_attachment(crate::geometry::size_pt(w, 0.0), inner);
                            if start {
                                glue(out, spacers);
                            }
                        };
                    pad(out, &mut parts.spacers, first, true);
                    self.collect_text(c, inner, out, parts, in_press || press);
                    pad(out, &mut parts.spacers, last, false);
                    // A link with a hint (its URL) hears the pointer come
                    // over its characters and leave them. A span that takes
                    // no presses (a `RichEditor`'s link mark: the editor's
                    // touches place the caret and open it) is one only for
                    // its hint: no press, no stop of Tab. Inside a span that
                    // takes presses it is none, so that span, the innermost
                    // link there, keeps the press of those characters.
                    // Hidden characters take no presses, as CSS's hidden
                    // elements take no pointer events. A span with
                    // `hover:` / `active:` styles hears the pointer and
                    // its presses the same way: it has no view to report
                    // its states, `Self::span_state` takes them from these.
                    if !inner.hidden && (press || ((hinted || hovers) && !in_press)) {
                        let mut events = child.events;
                        if hinted || hovers {
                            events.set(EventKind::MouseEnter, true);
                            events.set(EventKind::MouseLeave, true);
                        }
                        if press && tracked & crate::tailwind::state::PRESSED != 0 {
                            events.set(EventKind::PressDown, true);
                            events.set(EventKind::PressUp, true);
                        }
                        // Where it goes (`TextView`'s links), for platforms
                        // that make it a hyperlink (the web's `<a href>`).
                        if let Some(href) = child.props.as_ref().and_then(|p| p.href.clone()) {
                            out.link_hrefs
                                .push(crate::text::LinkHref::new(out.links.len() as u32, href));
                        }
                        out.links.push(crate::text::TextLink {
                            start,
                            end: out.len_utf16(),
                            node: child.id,
                            events,
                            focus_stop: press
                                && child.props.as_ref().is_none_or(|p| p.focus_stop(true)),
                        });
                    }
                    if let Some(test_id) = child.props.as_ref().and_then(|p| p.test_id.clone()) {
                        out.test_ids.push(crate::text::SpanTestId {
                            start,
                            end: out.len_utf16(),
                            test_id,
                        });
                    }
                }
                // Placed in its root view, not in the text.
                Kind::Overlay => {}
                // An attachment, laid out by `update_attachments`.
                _ => {
                    if let Some(l) = child.layout {
                        self.collect_attachment(c, l, &style, out, parts);
                    }
                }
            }
        }
    }

    /// The attachment `key`, laid out in `l`, as a placeholder in the text
    /// `out`. Apart from [`Self::collect_text`], which every text goes
    /// through: few have views in them.
    #[inline(never)]
    fn collect_attachment(
        &self,
        key: Key,
        l: LayoutId,
        style: &ResolvedTextStyle,
        out: &mut AttributedText,
        parts: &mut TextAttachments<'_>,
    ) {
        let (size, margin) = self.attachment_box(l);
        let size = crate::geometry::size_pt(
            (size.width + margin.horizontal_axis_sum()).max(0.0),
            (size.height + margin.vertical_axis_sum()).max(0.0),
        );
        let in_line = parts.in_line.next().expect("attachment of the text");
        debug_assert_eq!(in_line.key, key);
        if let Some(baseline) = in_line.baseline {
            // From the top of its margin box.
            let baseline = baseline + Points(margin.top);
            parts
                .alignments
                .set_baseline(out.len_utf16(), Some(baseline));
        }
        let align = self.attachment_align(in_line);
        if let Some(copy) = self.attachment_copy_text(in_line) {
            out.copy_texts.push(crate::text::AttachmentCopyText::new(
                out.len_utf16(),
                copy.clone(),
            ));
        }
        // A baseline shift (`sub`, `super`, a length) is
        // resolved here, where the font around it is known,
        // and added to the shift of the spans it is in.
        let shift = align
            .baseline_shift(style.font_size, style.approx_line_height())
            .map(|own| own + style.baseline_shift)
            .unwrap_or(style.baseline_shift);
        let align = if is_baseline_shift(align) {
            crate::style::VerticalAlign::Baseline
        } else {
            align
        };
        // Negative margins can put its own baseline outside
        // its margin box, where engines stop: the rest is a
        // shift.
        let shift = match in_line.baseline {
            Some(b)
                if align == VerticalAlign::Baseline
                    && (margin.top < 0.0 || margin.bottom < 0.0) =>
            {
                let b = b.0 + margin.top;
                shift + Points(b - b.clamp(0.0, size.height.0))
            }
            _ => shift,
        };
        parts.alignments.set_shift(out.len_utf16(), shift);
        // Engines shift it by its alignments' shift alone:
        // its placeholder's run is not shifted again.
        let style = ResolvedTextStyle {
            baseline_shift: Points::ZERO,
            ..*style
        };
        parts.alignments.push(out, size, align, style);
    }

    /// Where attachment `a` sits in its line (`verticalAlign`): as it says
    /// itself, or else as the view it shows does. That is the one an app
    /// styles.
    fn attachment_align(&self, a: &InLine) -> VerticalAlign {
        let own = self.nodes[a.key as usize].rare().vertical_align;
        match a.content {
            Some(content) if own == VerticalAlign::Baseline => {
                self.nodes[content as usize].rare().vertical_align
            }
            _ => own,
        }
    }

    /// What a copy gives in place of attachment `a` (`copyText`), read as its
    /// alignment is. An empty one copies as nothing, as unset.
    fn attachment_copy_text(&self, a: &InLine) -> Option<&Arc<str>> {
        let copy = |key: Key| self.nodes[key as usize].rare().copy_text.as_ref();
        copy(a.key)
            .or_else(|| copy(a.content?))
            .filter(|c| !c.is_empty())
    }

    /// The view that attachment `key` shows, where it only wraps its content
    /// ([`Node::wraps_content`]): the one the app renders for a component
    /// (`renderImage`, `renderCustom`, ...). `None` for any other attachment,
    /// and while there is no such view yet, or more than one.
    fn attachment_content(&self, key: Key) -> Option<Key> {
        let mut around = &self.nodes[key as usize];
        if !around.wraps_content() {
            return None;
        }
        loop {
            let mut shown = around
                .children
                .iter()
                .map(|&c| (c, &self.nodes[c as usize]))
                .filter(|(_, child)| !child.is_overlay());
            let (Some((content, node)), None) = (shown.next(), shown.next()) else {
                return None;
            };
            if !self.is_around_content(node) {
                return Some(content);
            }
            around = node;
        }
    }

    /// Whether `node` stands around the view an attachment shows: it wraps the
    /// view, or it is JS's holder, which is in a render's placeholder and so
    /// never the attachment itself.
    fn is_around_content(&self, node: &Node) -> bool {
        node.wraps_content() || self.is_render_holder(node.id)
    }

    /// How each view of `attached`, a text block's attachments, stands in its
    /// line. One on the baseline stands on it by a baseline of its own: the
    /// first line's of the first text in it, laid out by
    /// [`Core::update_attachments`], as CSS stands an `inline-block` or
    /// `inline-flex` box on the baseline of its first line box. One with
    /// no text in it (an image, a box), or whose engine knows no
    /// baselines, stands on its bottom edge, as a replaced box: that of its
    /// margin box, which is what its line keeps for it.
    fn attachments_in_line(&mut self, attached: &[Key]) -> Vec<InLine> {
        let mut in_line = Vec::with_capacity(attached.len());
        for &key in attached {
            let mut a = InLine {
                key,
                content: self.attachment_content(key),
                baseline: None,
            };
            let align = self.attachment_align(&a);
            if align == VerticalAlign::Baseline || is_baseline_shift(align) {
                a.baseline = self.first_text_baseline(key, true);
            }
            in_line.push(a);
        }
        in_line
    }

    /// How far below `key`'s top the baseline of the first line of text
    /// in it is (`root`: `key` is the box asked about, else its place in
    /// its parent counts too); none without a text.
    pub(super) fn first_text_baseline(&mut self, key: Key, root: bool) -> Option<Points> {
        let node = &self.nodes[key as usize];
        if node.is_overlay() {
            return None;
        }
        let layout = node.layout?;
        // Only what takes part in the box's flow has its baseline: not a
        // `display: none` subtree, which has no box (CSS Display), nor an
        // absolutely positioned one, out of the flow.
        if !root
            && (self.layout.displays_none(layout)
                || self.layout.style(layout).position == Position::Absolute)
        {
            return None;
        }
        let text = node.kind == Kind::Text;
        let l = *self.layout.unrounded_layout(layout);
        let top = if root { 0.0 } else { l.location.y };
        if text {
            let width =
                l.size.width - l.padding.left - l.padding.right - l.border.left - l.border.right;
            let engine = &self.text_engine;
            let Some(LeafContext::Text(cx)) = self.layout.get_node_context_mut(layout) else {
                return None;
            };
            let had_prepared = cx.prepared.is_some();
            let baseline = text_baseline(engine, &mut self.measure_cache, cx, width.max(0.0));
            if !had_prepared && cx.prepared.is_some() {
                self.measure_cache.record_prepared(layout);
            }
            let baseline = baseline?;
            return Some(Points(top + l.border.top + l.padding.top) + baseline);
        }
        let children = self.nodes[key as usize].children.clone();
        children
            .into_iter()
            .find_map(|c| self.first_text_baseline(c, false))
            .map(|inner| Points(top) + inner)
    }

    /// The attachment that shows view `key` in its own place
    /// ([`Core::attachment_content`]), if one does.
    pub(super) fn placed_in_text(&self, key: Key) -> Option<Key> {
        let mut place = self.nodes[key as usize].parent;
        while place != NO_KEY {
            let node = &self.nodes[place as usize];
            if !self.is_around_content(node) {
                break;
            }
            if node.inline {
                return Some(place);
            }
            place = node.parent;
        }
        None
    }

    /// The attachments of text block `key` (views and images inside it,
    /// also inside its spans), in text order.
    pub(super) fn attachments_of(&self, key: Key, out: &mut Vec<Key>) {
        for &c in &self.nodes[key as usize].children {
            let child = &self.nodes[c as usize];
            if child.is_overlay() {
                continue;
            }
            match child.kind {
                Kind::RawText | Kind::Overlay => {}
                Kind::Text => self.attachments_of(c, out),
                _ if child.layout.is_some() => out.push(c),
                _ => {}
            }
        }
    }

    /// The text block an attachment is in, if it is one.
    pub(super) fn attachment_block(&self, key: Key) -> Option<Key> {
        let node = &self.nodes[key as usize];
        if !node.inline || node.layout.is_none() || node.kind == Kind::Text {
            return None;
        }
        let mut k = node.parent;
        while k != NO_KEY {
            let n = &self.nodes[k as usize];
            if !n.inline {
                return (n.kind == Kind::Text).then_some(k);
            }
            k = n.parent;
        }
        None
    }

    /// Lays out `keys`, the attachments of text block `key` (each a layout
    /// root in the block's width, [`attachment_space`]), and keeps their
    /// native views inside the block's. Returns true if views need placing:
    /// they were inserted, or their margins changed, which can move them in
    /// a text that stays the same. `same_text` where only they changed since the
    /// text was built.
    #[inline(never)]
    fn update_attachments(&mut self, key: Key, keys: &[Key], same_text: bool) -> bool {
        let block = &self.nodes[key as usize];
        let (block_id, created, block_layout) = (block.id, block.created, block.layout);
        let hidden = created && self.displays_none(key);
        let (mut width, had_need) = block_layout.map_or((None, f32::INFINITY), |l| {
            let cx = self.text_cx(l);
            let width = Some(cx.attachment_width).filter(|w| !w.is_nan());
            let fits = cx.cut == Cut::Around;
            let need = if fits {
                cx.attachments_need
            } else {
                f32::INFINITY
            };
            (width, need)
        });
        let old = self.nodes[key as usize]
            .rare
            .as_deref_mut()
            .map(|r| std::mem::take(&mut r.attached))
            .unwrap_or_default();
        let mut unplaced = false;
        let (mut need, mut stay, mut anew) = (0.0f32, false, false);
        let (mut cut_from, mut settled) = (f32::NAN, false);
        // The text's own maximum cuts one, and whether all are as wide as they
        // would be without it.
        let (mut limited, mut fit) = (false, true);
        // Whether other views are in it than before, or in another order.
        let mut others = old.len() != keys.len();
        for (i, &a) in keys.iter().enumerate() {
            let id = self.nodes[a as usize].id;
            let there = old.get(i) == Some(&id);
            let new = !there && !old.contains(&id);
            others |= !there;
            if created && new {
                self.ensure_created(a);
                self.mount.push(MountItem::Insert {
                    parent: block_id,
                    child: id,
                    before: None,
                });
                unplaced = true;
            }
            let layout = self.nodes[a as usize].layout.expect("attachment layout");
            let dirty = self.layout.dirty(layout);
            if dirty {
                cut_from = f32::NAN;
                let before = self.layout.unrounded_layout(layout);
                let (before, was_wide) = (before.margin, before.size.width);
                let (mut in_none, mut settles, mut settles_as) = (None, false, Cut::Settles);
                let took = self.layout.took_share(layout);
                let shares = width.is_some() && (took || self.takes_share(a, layout));
                if shares
                    && let Some(l) = block_layout
                    && self.layout.width_from_content(l)
                {
                    // That width came from what the text made of its views
                    // before: it is the same if they are as wide.
                    let had = self.text_cx(l).attachment_cut_from;
                    settles = keys.len() == 1 && !took;
                    if settles && !had.is_nan() && self.layout.same_widths(layout) {
                        cut_from = had;
                    } else {
                        let mut laid = None;
                        let known = if took {
                            None
                        } else {
                            self.width_in_none(layout)
                        };
                        cut_from = known.unwrap_or_else(|| {
                            let none = self.layout_attachment(a, layout, None, None, f32::NAN);
                            laid.insert(none).cut_from
                        });
                        if width.is_some_and(|w| {
                            settles && w < had && w < cut_from && self.was_limit(l, w)
                        }) {
                            // The text's maximum cut it, and does: it is as wide.
                            settles_as = Cut::Told;
                        } else if !settles || cut_from != had {
                            width = (settles && same_text)
                                .then(|| self.width_around(l, cut_from))
                                .flatten();
                            (settles, settles_as) = (width.is_some(), Cut::Told);
                            let cx = self.text_cx(l);
                            cx.attachment_width = width.unwrap_or(f32::NAN);
                            cx.attached_width = f32::NAN;
                            unplaced |= created;
                            if width.is_none() {
                                self.forget_width(a, keys);
                                in_none = laid.or_else(|| {
                                    Some(self.layout_attachment(a, layout, None, None, f32::NAN))
                                });
                            }
                        }
                    }
                }
                // Those of a text sized by them fitted in it: at the width of
                // its content it is as in the text's, or the text gets wider,
                // up to its own maximum.
                let grows = block_layout.filter(|_| width.is_some_and(|w| had_need <= w));
                let text = grows.map(|l| (key, l));
                let fits_later = in_none.is_some() && !took && !hidden;
                let mut laid = in_none.unwrap_or_else(|| {
                    // In no width where that says the same: it knows its content so.
                    let same =
                        settles && width == Some(cut_from) && self.layout.fills_as_in_none(layout);
                    let width = width.filter(|_| !same);
                    self.layout_attachment(a, layout, width, text, cut_from)
                });
                let (mut wider, mut room) = (laid.grown.is_some(), laid.grown.flatten());
                if room.is_some() && laid.needs.is_infinite() {
                    let l = self.layout.unrounded_layout(layout);
                    laid.needs = l.size.width + l.margin.horizontal_axis_sum();
                    fit &= !self.is_squeezed(layout, &laid);
                    limited = true;
                }
                unplaced |= created && self.layout.unrounded_layout(layout).margin != before;
                if !settles
                    && (grows.is_none() || laid.takes_share)
                    && width.is_some()
                    && let Some(l) = block_layout
                    && self.text_cx(l).attachments_fit
                    && self.is_squeezed(layout, &laid)
                    && self.layout.width_from_content(l)
                {
                    laid = self.layout_attachment(a, layout, None, None, f32::NAN);
                    (wider, room) = (true, None);
                }
                if wider && let Some(l) = block_layout {
                    // What is around the text did not cut its views, and the
                    // width it got from what was in it is no limit to what is
                    // in it now: they are fitted again in the one it then has.
                    let cx = self.text_cx(l);
                    (cx.attachment_width, cx.attached_width) = (room.unwrap_or(f32::NAN), f32::NAN);
                    width = room;
                    // Also where the text comes out as it was.
                    unplaced |= created;
                } else if let (Some(width), Some(l)) = (width, block_layout) {
                    let had = self.text_cx(l).attached_width;
                    let laid = self.layout.unrounded_layout(layout);
                    if had < width && laid.size.width + laid.margin.horizontal_axis_sum() > had {
                        // Wider than the text was: the room there is may be
                        // less by now, and the text come out as it was.
                        self.text_cx(l).attached_width = f32::NAN;
                        unplaced |= created;
                    }
                }
                need = need.max(laid.needs);
                anew = true;
                cut_from = laid.cut_from;
                if settles && let Some(l) = block_layout {
                    let fits = !self.is_squeezed(layout, &laid)
                        && !(laid.takes_share && width.is_some_and(|w| is_cut(cut_from, w)));
                    let now = self.layout.unrounded_layout(layout);
                    let as_wide = now.size.width == was_wide && now.margin == before;
                    let cx = self.text_cx(l);
                    // Cut by the text's own maximum as it was, and as wide: all
                    // that is known of that stands.
                    let stands = same_text
                        && !fits
                        && as_wide
                        && cx.cut == Cut::Own
                        && cx.cut_share
                        && !cx.attached_width.is_nan()
                        && width == Some(cx.attachment_width);
                    if !stands {
                        (cx.cut, cx.attachments_fit) = (settles_as, fits);
                        settled = true;
                    }
                }
                if fits_later {
                    // Its frames go out once it is fitted to the text.
                    continue;
                }
            } else if new {
                // Laid out for another text, or for none.
                need = f32::INFINITY;
            } else {
                stay = true;
            }
            if created && (dirty || new) {
                // Its own frame follows the text; its subtree's now.
                self.emit_attachment_frames(a, hidden);
            }
        }
        if let Some(l) = block_layout {
            let cx = self.text_cx(l);
            if !stay || others || keys.len() > 1 {
                let only = keys.len() == 1;
                cx.attachment_cut_from = if only { cut_from } else { f32::NAN };
            }
            if settled {
                cx.attachments_need = f32::INFINITY;
            } else if limited {
                cx.attachments_fit = fit;
                // Those that stay are as they would be in it, if it is no less
                // than they need.
                if width.is_none_or(|room| stay && had_need > room) {
                    // Others were laid out in more room.
                    (cx.attachment_width, cx.attachments_need) = (f32::NAN, f32::INFINITY);
                } else {
                    let need = if stay { need.max(had_need) } else { need };
                    (cx.cut, cx.attachments_need) = (Cut::Widened, need);
                    // What is around it may get wider in the very next layout.
                    let share = takes_share(self.layout.style(l));
                    self.set_cut_by_share(key, share);
                }
            } else if anew && cx.cut == Cut::Widened {
                (cx.cut, cx.attachments_need) = (Cut::Around, f32::INFINITY);
            } else if cx.cut == Cut::Own && !stay && need.is_finite() {
                // Nothing cuts them any longer.
                (cx.cut, cx.attachments_need) = (Cut::Around, need);
            } else if cx.cut == Cut::Around {
                cx.attachments_need = if stay { need.max(had_need) } else { need };
            }
        }
        if !others {
            // As at each change of a text.
            self.nodes[key as usize].set_rare(old, |r| &mut r.attached);
            return unplaced;
        }
        // Views that left the block and were not moved natively elsewhere.
        for &id in &old {
            let Ok(k) = self.key(id) else { continue };
            let n = &self.nodes[k as usize];
            let moved = n.parent != NO_KEY && !n.inline && self.nodes[n.parent as usize].created;
            if n.created && !moved && self.attachment_block(k).is_none() {
                self.mount.push(MountItem::Remove { id });
            }
        }
        let (has, had) = (!keys.is_empty(), !old.is_empty());
        let mut ids = old;
        ids.clear();
        if created {
            ids.extend(keys.iter().map(|&a| self.nodes[a as usize].id));
        }
        self.nodes[key as usize].set_rare(ids, |r| &mut r.attached);
        let blocks = &mut self.attachment_blocks;
        if !has {
            if let Some(at) = blocks.iter().position(|&k| k == key) {
                blocks.remove(at);
            }
        } else if !had && !blocks.contains(&key) {
            // One that had views is among them.
            blocks.push(key);
        }
        unplaced
    }

    /// Whether view `key` in a line of text, or the one it shows, takes a share of
    /// that text's width.
    fn takes_share(&self, key: Key, layout: LayoutId) -> bool {
        self.layout.takes_share(layout)
            || self
                .attachment_content(key)
                .and_then(|content| self.nodes[content as usize].layout)
                .is_some_and(|content| self.layout.has_shares(content))
    }

    /// The width that text `text`, sized by its content, is mounted in with the
    /// one view it holds, which is `view` wide in no width. `None` where only
    /// laying out the text tells.
    fn width_around(&mut self, text: LayoutId, view: f32) -> Option<f32> {
        let style = self.layout.style(text);
        let min = style.min_size.width;
        let shares = takes_share(style);
        if self.layout.grid().is_some()
            || !(min.is_auto() || min.into_raw().value() == 0.0)
            || !self.layout.hugs_in_column(text)
        {
            return None;
        }
        let parent = self.layout.parent(text)?;
        let &[shown] = &self.text_cx(text).text.attachments[..] else {
            return None;
        };
        let alone = self.is_one_view(text);
        if (shares || !alone) && !self.layout.width_from_outside(parent) {
            return None;
        }
        let limit = self.own_limit(text);
        let mut width = view.max(0.0);
        if !alone {
            // What is around the view in its line, if all of it is one line.
            let cx = self.text_cx(text);
            if cx
                .text
                .text
                .contains(['\n', '\r', '\t', '\u{2028}', '\u{2029}'])
                || cx.deferred
            {
                return None;
            }
            let Some(LeafContext::Text(cx)) = self.layout.get_node_context_mut(text) else {
                return None;
            };
            let had_prepared = cx.prepared.is_some();
            let line = measure_text(&self.text_engine, &mut self.measure_cache, cx, None).width;
            if !had_prepared && cx.prepared.is_some() {
                self.measure_cache.record_prepared(text);
            }
            let line = line.0 - shown.width.0 + width;
            let room = self.room_in_parent(text, parent).min(limit);
            if line <= room {
                width = line;
            } else if width < room {
                return None;
            }
        }
        // A text is no narrower than its widest view, whatever room there is,
        // but for its own maximum ([`fit_content_width`]).
        width = width.min(limit);
        // Of another one it is not as wide as the box that is rounded to pixels.
        (snap_to_pixel(Points(width), self.measure_cache.pixel_ratio()).0 == width).then_some(width)
    }

    /// Whether [`Self::width_around`] of `text`, which was `width`, still is, what
    /// is around it laid out since.
    fn is_around(&mut self, text: LayoutId, view: f32, width: f32) -> bool {
        let limit = self.own_limit(text);
        if view > width {
            // Its maximum cut it.
            return self.is_limit(limit, width);
        }
        if self.is_one_view(text) {
            return width == view && width <= limit;
        }
        if view < width
            && let Some(parent) = self.layout.parent(text)
        {
            // All of it in one line.
            return width <= self.room_in_parent(text, parent).min(limit);
        }
        self.width_around(text, view) == Some(width)
    }

    /// Whether `width`, what a text's views were laid out in, is the most that
    /// the text may be, which is `limit`: that to the nearest pixel, as its box
    /// ends on one.
    fn is_limit(&self, limit: f32, width: f32) -> bool {
        (limit - width).abs() * self.measure_cache.pixel_ratio() <= 0.5
    }

    /// Whether text `layout` is a view and nothing else.
    fn is_one_view(&mut self, layout: LayoutId) -> bool {
        let cx = self.text_cx(layout);
        cx.text.text.len() == crate::text::ATTACHMENT_CHAR.len_utf8()
            && cx.options == crate::TextOptions::default()
    }

    /// The most that the maximum of text `layout` leaves its content box, which
    /// is infinite where it has none.
    fn own_limit(&self, layout: LayoutId) -> f32 {
        if self.layout.style(layout).max_size.width.is_auto() {
            return f32::INFINITY;
        }
        self.content_limit(layout)
    }

    /// [`Self::is_limit`] of text `layout`, whose own maximum is taken as it was
    /// when it was found to cut its view: one that is another by now is seen once
    /// the text is laid out ([`Self::queue_if_wider`]).
    fn was_limit(&mut self, layout: LayoutId, width: f32) -> bool {
        let cx = self.text_cx(layout);
        let limit = if cx.cut == Cut::Own {
            cx.attachments_need
        } else {
            self.own_limit(layout)
        };
        self.is_limit(limit, width)
    }

    /// What the last layout of `parent`, the column that text `text` is in, leaves
    /// the text's content box.
    fn room_in_parent(&self, text: LayoutId, parent: LayoutId) -> f32 {
        let around = self.layout.unrounded_layout(parent);
        let laid = self.layout.unrounded_layout(text);
        let edges =
            |l: &taffy::Layout| l.padding.horizontal_axis_sum() + l.border.horizontal_axis_sum();
        around.size.width
            - edges(around)
            - around.scrollbar_size.width
            - edges(laid)
            - laid.margin.horizontal_axis_sum()
    }

    /// How wide the view in a line laid out in `layout` is in no width, its margins
    /// included, where its one text says it: without laying it out.
    fn width_in_none(&mut self, layout: LayoutId) -> Option<f32> {
        if self.text_engine.prepares_in_batches() {
            self.prepare_new_texts(&[layout]);
        }
        let measure = leaf_measure(&self.text_engine, &mut self.measure_cache);
        let width = self.layout.width_in_none(layout, measure)?;
        Some(width + self.margins_in_none(layout))
    }

    /// The margins that the view in a line laid out in `layout` has in no width,
    /// both sides together.
    fn margins_in_none(&self, layout: LayoutId) -> f32 {
        if !self.layout.inline_box(layout).has_margin {
            return 0.0;
        }
        self.inline_margin(layout, None).kept.horizontal_axis_sum()
    }

    /// Whether the only view of text block `key` takes a share of its width.
    fn only_share(&self, key: Key) -> bool {
        let &[id] = &self.nodes[key as usize].rare().attached[..] else {
            return false;
        };
        let Ok(view) = self.key(id) else { return false };
        (self.nodes[view as usize].layout).is_some_and(|layout| self.takes_share(view, layout))
    }

    /// A text takes another width from its attachments `keys`, as `key` has other
    /// content: the others that take a share of it are laid out as when it is
    /// mounted, in none.
    #[inline(never)]
    fn forget_width(&mut self, key: Key, keys: &[Key]) {
        for &a in keys {
            let layout = self.nodes[a as usize].layout.expect("attachment layout");
            if a == key || self.layout.dirty(layout) || !self.takes_share(a, layout) {
                continue;
            }
            self.layout_attachment(a, layout, None, None, f32::NAN);
        }
    }

    /// The width that a maximum of its own leaves the content box of text
    /// `layout` at most, whose width is that of its content: `None` without one,
    /// or where that is a share of a box that gets wider with the text.
    fn own_maximum(&self, layout: LayoutId) -> Option<f32> {
        let tree = &self.layout;
        let style = tree.style(layout);
        let min = style.min_size.width;
        if style.max_size.width.is_auto() || !min.is_auto() && min.into_raw().value() != 0.0 {
            return None;
        }
        if takes_share(style)
            && !tree
                .parent(layout)
                .is_some_and(|p| tree.width_from_outside(p))
        {
            return None;
        }
        let max = self.content_limit(layout);
        // Up to the pixel its box may end on.
        max.is_finite()
            .then(|| ceil_to_pixel(Points(max), self.measure_cache.pixel_ratio()).0)
    }

    /// Lays out the attachments of text block `key`, whose layout is `l`, again
    /// in `width`, its content box's in its final layout, if they were laid out
    /// in another (or none yet). Returns true if one of them changed size, margins or the
    /// baseline it stands on the line by: the block is built again and makes
    /// its final layout with them, in another round of this commit. Kept out of
    /// `flush_text`, which all texts go through: few have views in them.
    #[inline(never)]
    pub(super) fn fit_attachments(&mut self, key: Key, l: LayoutId, width: f32) -> bool {
        let mut cx = self.text_cx(l);
        if cx.cut == Cut::Widens {
            if self.widen_attachments(key, l) {
                return true;
            }
            cx = self.text_cx(l);
        }
        // Of the first view, and known only where there is no other.
        let mut cut_from = cx.attachment_cut_from;
        let last = cx.attachment_width;
        let had = std::mem::replace(&mut cx.attached_width, width);
        if let cut @ (Cut::Settles | Cut::Told) = cx.cut {
            // Its view was laid out in the width the text would have had with
            // all of it, and the text is as wide as what it took of that.
            cx.cut = Cut::Around;
            let fit = cx.attachments_fit;
            // Unless what is around the text was laid out anew as well, or the
            // text was not since then, as its view came out as it was.
            let same = cut == Cut::Settles && had == width && !is_cut(cut_from, last);
            if !same && !self.is_around(l, cut_from, last) {
                self.fit_anew(key, l);
                return true;
            }
            if !fit {
                self.find_cut(key, l, true);
            }
            return false;
        }
        if cx.cut == Cut::Around && cx.attachments_need <= width {
            // They fit as they are.
            (cx.attachments_fit, cx.attachment_width) = (true, width);
            return false;
        }
        if cx.cut == Cut::Widened {
            cx.cut = Cut::Around;
            let widest = std::mem::replace(&mut cx.attachments_need, f32::INFINITY);
            if widest <= width {
                if cx.attachments_fit {
                    cx.attachment_width = width;
                } else {
                    // Cut by the limit they were laid out in, not by the text,
                    // which is as wide as their longest lines.
                    self.find_cut(key, l, false);
                    self.text_cx(l).attachment_width = self.attachment_room(l, last, width);
                }
                return false;
            }
        }
        if had == width && !last.is_nan() {
            return false;
        }
        let bits = &mut self.nodes[key as usize].prop_bits;
        if *bits & prop_bit::FITTED == 0 {
            *bits |= prop_bit::FITTED;
            self.attachments_fitted.push(key);
        } else if !last.is_nan() && !had.is_nan() {
            // Fitted once in this commit, the text took another width from
            // them: sized by its content, its attachments by its width (a
            // cyclic percentage). They settle in it, or each later layout of
            // the text would fit them again and widen it again. Not where a
            // later round let them take their own widths again, or one of them
            // got wider than the text (`update_attachments`).
            let room = if self.only_share(key) && self.layout.width_from_content(l) {
                // What it takes is a share of that, whatever it leaves the text.
                last
            } else {
                self.attachment_room(l, last, width)
            };
            self.text_cx(l).attachment_width = room;
            return false;
        }
        let (mut fit, mut shares, mut need) = (true, false, 0.0f32);
        let mut share = false;
        let (mut resized, mut moved) = (false, false);
        // Most texts with views have one: looked up once for that.
        let attached = &self.nodes[key as usize].rare().attached;
        let (count, mut next) = (attached.len(), attached.first().copied());
        let mut i = 0;
        while let Some(id) = next {
            i += 1;
            next = (i < count).then(|| self.nodes[key as usize].rare().attached[i]);
            let Ok(a) = self.key(id) else { continue };
            let Some(layout) = self.nodes[a as usize].layout else {
                continue;
            };
            if self.layout.fills(layout, width) {
                // As it was laid out in no width, or in this one.
                (shares, share, need) = (true, true, f32::INFINITY);
                cut_from = if i == 1 { cut_from } else { f32::NAN };
                fit &= !is_cut(cut_from, width);
                if self.nodes[a as usize].created && self.layout.stale(layout) {
                    self.emit_attachment_frames(a, false);
                }
                continue;
            }
            let placed = |l: &taffy::Layout| (l.location, l.size);
            let before = placed(self.layout.unrounded_layout(layout));
            let known = if i == 1 && !self.layout.dirty(layout) {
                cut_from
            } else {
                f32::NAN
            };
            let laid = self.layout_attachment(a, layout, Some(width), None, known);
            cut_from = if i == 1 { laid.cut_from } else { f32::NAN };
            let now = placed(self.layout.unrounded_layout(layout));
            fit &= !is_cut(laid.natural_width, now.1.width)
                && !(laid.takes_share && is_cut(cut_from, width));
            shares |= laid.shares;
            share = laid.takes_share;
            need = need.max(laid.needs);
            let size = |(at, size): (_, _), ratio| rounded_size(at, size, ratio);
            if laid.margins_changed
                || now != before && {
                    let ratio = self.frame_ratio();
                    size(now, ratio) != size(before, ratio)
                }
            {
                resized = true;
            } else if laid.shares && self.layout.stale(layout) {
                moved = true;
            } else {
                // The same size lays its content out as before.
                continue;
            }
            if self.nodes[a as usize].created {
                self.emit_attachment_frames(a, false);
            }
        }
        // Cut, but as they were in more room: that is not what cuts them.
        let room = if !fit && !resized && !shares {
            self.attachment_room(l, last, width)
        } else {
            width
        };
        let cx = self.text_cx(l);
        cx.attachments_fit = fit;
        cx.attachment_cut_from = cut_from;
        cx.attachment_width = room;
        if fit || cx.cut == Cut::Around {
            cx.cut = Cut::Around;
            cx.attachments_need = need;
            if !fit {
                self.find_cut(key, l, share && count == 1);
            }
        } else {
            cx.cut_share = share && count == 1;
        }
        resized = resized || moved && self.baselines_moved(key, l);
        if resized {
            // Mounted also where the text comes out equal, as when a view gives
            // its margins what they grew by: its final layout is still to be made.
            self.mark(key, dirty::TEXT_VIEWS | dirty::TEXT_MOUNT);
            self.attachments_resized = true;
        }
        resized
    }

    /// Lays the views of text block `key` out as when it is mounted, in no width,
    /// to be fitted to it in the next round of this commit.
    #[inline(never)]
    fn fit_anew(&mut self, key: Key, layout: LayoutId) {
        let cx = self.text_cx(layout);
        (cx.attachment_width, cx.attached_width) = (f32::NAN, f32::NAN);
        let mut attached = Vec::new();
        self.attachments_of(key, &mut attached);
        for a in attached {
            if let Some(layout) = self.nodes[a as usize].layout {
                self.layout_attachment(a, layout, None, None, f32::NAN);
            }
        }
        self.mark(key, dirty::TEXT_VIEWS | dirty::TEXT_MOUNT);
        self.attachments_resized = true;
    }

    /// Finds what cuts the attachments of text `layout`, which do not fit in it
    /// ([`TextContext::cut`]).
    #[inline(never)]
    fn find_cut(&mut self, key: Key, layout: LayoutId, one_share: bool) {
        let tree = &self.layout;
        let style = tree.style(layout);
        let max = style.max_size.width;
        let share = takes_share(style);
        // Not of one that fills its parent, which its maximum lets be wider, nor
        // a percentage of a box that is itself as wide as what is in it: that
        // gets no wider before the text does.
        let own = styled_content_width(style).is_some()
            || !max.is_auto()
                && tree.hugs_content(layout)
                && !(share && tree.parent(layout).is_some_and(|p| tree.hugs_content(p)));
        self.set_cut_by_share(key, own && share);
        if own {
            let limit = self.content_limit(layout);
            let cx = self.text_cx(layout);
            (cx.cut, cx.attachments_need) = (Cut::Own, limit);
            cx.cut_share = one_share;
        } else {
            self.text_cx(layout).cut = Cut::Around;
        }
    }

    fn set_cut_by_share(&mut self, key: Key, on: bool) {
        let bits = &mut self.nodes[key as usize].prop_bits;
        if on {
            *bits |= prop_bit::CUT_BY_SHARE;
        } else {
            *bits &= !prop_bit::CUT_BY_SHARE;
        }
    }

    /// The width the style of text `layout` leaves its content box at most in
    /// the box it is laid out in: a width in points or its maximum, infinite
    /// without either.
    #[inline(always)]
    fn content_limit(&self, layout: LayoutId) -> f32 {
        use taffy::MaybeResolve as _;
        let style = self.layout.style(layout);
        let around = self.layout.parent(layout).map(|parent| {
            let laid = self.layout.unrounded_layout(parent);
            let mut edges = laid.border.horizontal_axis_sum() + laid.scrollbar_size.width;
            if !style.position.is_out_of_flow() {
                edges += laid.padding.horizontal_axis_sum();
            }
            (laid.size.width - edges).max(0.0)
        });
        let max: Option<f32> = style.max_size.width.maybe_resolve(around, |_, _| 0.0);
        let max = max.map_or(f32::INFINITY, |max| match style.box_sizing {
            taffy::BoxSizing::BorderBox => {
                let laid = self.layout.unrounded_layout(layout);
                let inset = laid.padding.horizontal_axis_sum() + laid.border.horizontal_axis_sum();
                (max - inset).max(0.0)
            }
            taffy::BoxSizing::ContentBox => max,
        });
        styled_content_width(style).map_or(max, |width| width.min(max))
    }

    /// Lays out the attachments of text block `key` in the room that its own
    /// limit leaves them, more than the one that cut them
    /// ([`Self::queue_widened`]). Returns true if that changes them: the block is
    /// built with them and laid out in another round of this commit, as in
    /// [`Self::fit_attachments`].
    #[inline(never)]
    fn widen_attachments(&mut self, key: Key, l: LayoutId) -> bool {
        let sized = self.layout.hugs_content(l);
        let cx = self.text_cx(l);
        let limit = Some(cx.attachment_width).filter(|w| !w.is_nan());
        (cx.cut, cx.attachments_need) = (Cut::Around, f32::INFINITY);
        let again = self.attachments_fitted.iter().filter(|&&k| k == key);
        if !sized || again.count() >= WIDENED_AT_MOST {
            // It is as wide as it is told to be, which they are fitted to. Or
            // its limit gets wider with it, and would each round.
            self.text_cx(l).attached_width = f32::NAN;
            return false;
        }
        self.set_fitted(key);
        if let Some(width) = limit
            && self.only_share(key)
            && let Some(resized) = self.widen_share(key, l, width)
        {
            return resized;
        }
        // Up to the pixel its box may end on, as a text laid out with them
        // uncut has it: they are fitted again where it ends before.
        let mut room = limit.map(|w| ceil_to_pixel(Points(w), self.measure_cache.pixel_ratio()).0);
        let attached = self.nodes[key as usize]
            .rare
            .as_deref_mut()
            .map(|r| std::mem::take(&mut r.attached))
            .unwrap_or_default();
        let size = |core: &Self, l| {
            let laid = core.layout.unrounded_layout(l);
            (laid.size, laid.margin)
        };
        let views: Vec<_> = attached
            .iter()
            .filter_map(|&id| {
                let a = self.key(id).ok()?;
                let layout = self.nodes[a as usize].layout?;
                Some((a, layout, size(self, layout)))
            })
            .collect();
        self.nodes[key as usize].set_rare(attached, |r| &mut r.attached);
        let (mut squeezed, mut shares) = (false, false);
        // Known only of a view that is the only one.
        let cut_from = self.text_cx(l).attachment_cut_from;
        for &(a, layout, _) in &views {
            let known = if self.layout.dirty(layout) {
                f32::NAN
            } else {
                cut_from
            };
            let laid = self.layout_attachment(a, layout, room, None, known);
            if !cut_from.is_nan() {
                self.text_cx(l).attachment_cut_from = laid.cut_from;
            }
            squeezed |= self.is_squeezed(layout, &laid);
            shares |= laid.shares;
        }
        if shares && room.is_some() {
            // Percentages are of the width the text takes from the others.
            room = None;
            for &(a, layout, _) in &views {
                self.layout_attachment(a, layout, None, None, f32::NAN);
            }
        }
        let (mut resized, mut widest) = (false, 0.0f32);
        for &(_, layout, before) in &views {
            let now = size(self, layout);
            resized |= now != before;
            widest = widest.max(now.0.width + now.1.horizontal_axis_sum());
        }
        let cx = self.text_cx(l);
        cx.attachment_width = room.unwrap_or(f32::NAN);
        if resized || room.is_none() {
            cx.attached_width = f32::NAN;
        }
        if resized {
            if room.is_some() {
                let cx = self.text_cx(l);
                (cx.cut, cx.attachments_need) = (Cut::Widened, widest);
                cx.attachments_fit = !squeezed;
            }
            for &(a, _, _) in &views {
                if self.nodes[a as usize].created {
                    self.emit_attachment_frames(a, false);
                }
            }
            self.mark(key, dirty::TEXT_VIEWS | dirty::TEXT_MOUNT);
            self.attachments_resized = true;
        } else {
            self.text_cx(l).attachments_fit = !squeezed;
            if squeezed {
                self.find_cut(key, l, false);
            }
        }
        resized
    }

    /// [`Self::widen_attachments`] of a text whose one view takes a share of it and
    /// is cut in `width` as well, the most that the text may be: it is as wide, and the
    /// view is laid out once. `None` where that is not known.
    fn widen_share(&mut self, key: Key, l: LayoutId, width: f32) -> Option<bool> {
        let cut_from = self.text_cx(l).attachment_cut_from;
        let &[id] = &self.nodes[key as usize].rare().attached[..] else {
            return None;
        };
        let a = self.key(id).ok()?;
        let layout = self.nodes[a as usize].layout?;
        let snapped = snap_to_pixel(Points(width), self.measure_cache.pixel_ratio()).0;
        if !is_cut(cut_from, width) || snapped != width || self.layout.dirty(layout) {
            return None;
        }
        let placed = |core: &Self| {
            let laid = core.layout.unrounded_layout(layout);
            (laid.size, laid.margin)
        };
        let before = placed(self);
        self.layout_attachment(a, layout, Some(width), None, cut_from);
        let cx = self.text_cx(l);
        (cx.cut, cx.attachments_fit) = (Cut::Told, false);
        (cx.attachment_width, cx.attachment_cut_from) = (width, cut_from);
        if placed(self) == before {
            self.find_cut(key, l, true);
            return Some(false);
        }
        self.text_cx(l).attached_width = f32::NAN;
        if self.nodes[a as usize].created {
            self.emit_attachment_frames(a, false);
        }
        self.mark(key, dirty::TEXT_VIEWS | dirty::TEXT_MOUNT);
        self.attachments_resized = true;
        Some(true)
    }

    /// Queues text block `key`, whose attachments its own maximum cut
    /// ([`Cut::Own`]), if it or what is around it was laid out anew and that
    /// leaves them more room than they were laid out in: they are laid out again
    /// in that ([`Self::widen_attachments`]).
    #[inline(never)]
    pub(super) fn queue_widened(&mut self, key: Key, layout: LayoutId) {
        // It may have got another style.
        self.set_cut_by_share(key, takes_share(self.layout.style(layout)));
        self.queue_if_wider(key, layout);
    }

    /// [`Self::queue_widened`] of a text whose style is as it was: at each step
    /// of a window that is resized, which most often changes nothing.
    #[inline(never)]
    pub(super) fn queue_if_wider(&mut self, key: Key, layout: LayoutId) {
        let limit = self.content_limit(layout);
        let mut cx = self.text_cx(layout);
        let had = match cx.cut {
            Cut::Around => return self.set_cut_by_share(key, false),
            // Its view was laid out in the most that the text might be, and the
            // text not with it yet, or it came out as it was.
            cut @ (Cut::Settles | Cut::Told) => {
                let width = cx.attachment_width;
                if !is_cut(cx.attachment_cut_from, width) || self.is_limit(limit, width) {
                    return;
                }
                if limit.is_finite() {
                    self.find_cut(key, layout, true);
                    cx = self.text_cx(layout);
                    if cx.cut != Cut::Own {
                        cx.cut = cut;
                        return;
                    }
                } else {
                    cx = self.text_cx(layout);
                }
                cx.cut = Cut::Widens;
                width
            }
            Cut::Own | Cut::Widens => std::mem::replace(&mut cx.attachments_need, limit),
            Cut::Widened => f32::NEG_INFINITY,
        };
        // Not after it got less and the text, narrower than that, stayed as it
        // was: but for a view that takes a share of it, which takes less of less.
        let more = limit > had;
        if cx.cut == Cut::Widens
            || more == (limit > cx.attachment_width)
                && (more || cx.cut_share && self.takes_less(layout, had))
        {
            let cx = self.text_cx(layout);
            (cx.cut, cx.attachments_need) = (Cut::Widens, limit);
            // As wide as they are where nothing cuts them now.
            cx.attachment_width = if limit.is_finite() { limit } else { f32::NAN };
            self.queue_text(key);
        }
    }

    /// Whether the one view of text `layout` takes a share of the most that the
    /// text may be, which was `had` and got less, and the text has room for it still:
    /// one that has not gets another width, and it is fitted to that.
    #[inline(never)]
    fn takes_less(&mut self, layout: LayoutId, had: f32) -> bool {
        let cx = self.text_cx(layout);
        let limit = cx.attachments_need;
        limit < had && limit < cx.attachment_width && cx.attached_width <= limit
    }

    /// The width to lay out the attachments of text `layout` in from now on,
    /// which came out as they are in a content box `last` wide and leave it
    /// `width`. Where a text sized by its content got narrower that is `last`:
    /// what is around it may leave it as much for others. If it is less by
    /// then, those that come out wider than the text are fitted again
    /// ([`Self::update_attachments`]).
    fn attachment_room(&self, layout: LayoutId, last: f32, width: f32) -> f32 {
        if last > width && self.layout.width_from_content(layout) {
            last
        } else {
            width
        }
    }

    /// Whether the attachments of text block `key` were fitted to its width in
    /// this commit.
    fn was_fitted(&self, key: Key) -> bool {
        self.nodes[key as usize].prop_bits & prop_bit::FITTED != 0
    }

    fn set_fitted(&mut self, key: Key) {
        self.nodes[key as usize].prop_bits |= prop_bit::FITTED;
        self.attachments_fitted.push(key);
    }

    /// Starts a commit: no text's attachments were fitted in it yet.
    pub(super) fn forget_fitted(&mut self) {
        for key in self.attachments_fitted.drain(..) {
            // The text may be gone, and its key another node's, for which the
            // bit is `BEYOND_PROPS`.
            if let Some(node) = self.nodes.get_mut(key as usize)
                && node.kind == Kind::Text
            {
                node.prop_bits &= !prop_bit::FITTED;
            }
        }
    }

    /// Whether an attachment of text block `key` stands on the line by another
    /// baseline of its own than the block was built with.
    #[inline(never)]
    fn baselines_moved(&mut self, key: Key, layout: LayoutId) -> bool {
        let mut attached = Vec::new();
        self.attachments_of(key, &mut attached);
        let now = self.attachments_in_line(&attached);
        let now: Vec<_> = now
            .into_iter()
            .filter_map(|a| {
                let layout = self.nodes[a.key as usize].layout?;
                let top = self.layout.unrounded_layout(layout).margin.top;
                Some(a.baseline? + Points(top))
            })
            .collect();
        !now.into_iter()
            .eq(self.text_cx(layout).alignments.baselines())
    }

    /// Lays out attachment `key` in its text's content width `width`, which
    /// the percentages of the view it shows are of
    /// ([`Self::attachment_content`]): boxes that only wrap that one are as
    /// wide as it is, so of their width a percentage would be nothing. Where
    /// its content is wider than that and `grows`, the text it is in, can get
    /// wider with it, it is laid out in what that leaves it ([`LaidOut::grown`]).
    /// `cut_from` is what it was cut from when it was laid out last, `NAN` where
    /// it is dirty or that is not known ([`LaidOut::cut_from`]).
    fn layout_attachment(
        &mut self,
        key: Key,
        layout: LayoutId,
        mut width: Option<f32>,
        grows: Option<(Key, LayoutId)>,
        cut_from: f32,
    ) -> LaidOut {
        use taffy::MaybeResolve;

        let (mut held, mut takes_share, mut restyled) = (false, false, None);
        if let Some(content) = self.attachment_content(key)
            && let Some(content) = self.nodes[content as usize].layout
        {
            takes_share = self.layout.has_shares(content);
            if let Some(width) = width {
                held = self.layout.has_percent_maximum(content);
                if takes_share {
                    restyled = self.layout.fix_percentages(content, width);
                }
            }
        }
        // Looked up once: every text with views in it comes here.
        let inline = self.layout.inline_box(layout);
        let reads_width = inline.reads_width;
        // Of one in a box around it only the layout of that says how wide it is.
        let inline_share = inline.takes_share;
        takes_share |= inline_share;
        let max_w = inline
            .style
            .max_size
            .width
            .maybe_resolve(width, |_, _| 0.0)
            // `width` at most also where its content does not wrap, as with a
            // maximum of 100% of its own.
            .or(width.filter(|_| held))
            .map(|w| w.max(0.0));
        let auto = inline.style.size.width.is_auto();
        let fits = auto && (width.is_some() || max_w.is_some());
        // Few have margins.
        let margins = inline.has_margin.then(|| {
            let before = self.layout.unrounded_layout(layout).margin;
            (before, self.inline_margin(layout, width))
        });
        let known = if !takes_share {
            cut_from
        } else if inline_share && width.is_some_and(|w| cut_from >= w) {
            if margins.is_some() {
                cut_from - self.margins_in_none(layout)
            } else {
                cut_from
            }
        } else {
            f32::NAN
        };
        let grows = grows.filter(|_| auto && !takes_share);
        let mut content = FittedBox {
            width,
            max_w,
            held,
            natural_width: known,
            whole: false,
            grown: None,
        };
        let fitted =
            fits && self.fit_attachment_box(layout, margins.map(|m| m.1), grows, &mut content);
        let FittedBox {
            natural_width,
            whole,
            grown,
            ..
        } = content;
        width = content.width;
        if !fitted {
            // It takes all that its margins leave: those its line keeps, where
            // the layout takes them between pixels.
            let space = match margins {
                Some((_, now)) if fits => {
                    width.map(|w| w + now.laid_x - now.kept.horizontal_axis_sum())
                }
                _ => width,
            };
            self.layout_root(layout, attachment_space(space));
        }
        if let Some((_, now)) = margins {
            self.layout.set_inline_margin(layout, now);
        }
        let shares = match restyled {
            Some(restyled) => {
                self.layout.restore_style(restyled);
                true
            }
            None => reads_width,
        };
        let mut needs = f32::INFINITY;
        if auto && !takes_share {
            let own = if fits {
                natural_width
            } else {
                self.layout.unrounded_layout(layout).size.width
            };
            let own = own + margins.map_or(0.0, |(_, now)| now.kept.horizontal_axis_sum());
            // One that is held may be cut where it is as wide as the text.
            if width.is_none_or(|width| own < width || own == width && (whole || !held)) {
                needs = own;
            }
        }
        let plain = fits && !takes_share && margins.is_none() && content.max_w.is_none();
        let cut = plain && needs.is_infinite();
        LaidOut {
            shares,
            takes_share: takes_share || !auto,
            margins_changed: margins.is_some_and(|(before, now)| before != now.kept),
            natural_width: if fits { natural_width } else { 0.0 },
            cut_from: if takes_share {
                if width.is_none() {
                    let laid = self.layout.unrounded_layout(layout);
                    laid.size.width + laid.margin.horizontal_axis_sum()
                } else {
                    cut_from
                }
            } else if cut {
                natural_width
            } else {
                f32::NAN
            },
            needs,
            grown,
        }
    }

    /// Whether an attachment is narrower in the width it was laid out in than
    /// its content makes it: a text that wraps is as wide as its longest line,
    /// so it need not fill that width.
    fn is_squeezed(&self, layout: LayoutId, laid: &LaidOut) -> bool {
        is_cut(
            laid.natural_width,
            self.layout.unrounded_layout(layout).size.width,
        )
    }

    /// The size of the box of an attachment, rounded as [`Self::rounded_layout`]
    /// does (it is a layout root), and its margins.
    #[inline]
    pub(super) fn attachment_box(&self, layout: LayoutId) -> (taffy::Size<f32>, taffy::Rect<f32>) {
        debug_assert!(self.positioning_parent(layout).is_none());
        let layout = self.layout.unrounded_layout(layout);
        let size = rounded_size(layout.location, layout.size, self.frame_ratio());
        (size, layout.margin)
    }

    /// [`LayoutTree::inline_margin`], apart from [`Self::layout_attachment`]:
    /// few attachments have margins.
    #[inline(never)]
    fn inline_margin(&self, layout: LayoutId, width: Option<f32>) -> InlineMargin {
        self.layout.inline_margin(layout, width, self.frame_ratio())
    }

    /// What the text `layout` of block `key`, whose attachments fitted in it,
    /// leaves one that no longer does: `None` where it gets no wider with it,
    /// else the width that its own maximum leaves it at most, if it has one.
    fn room_to_grow(&self, key: Key, layout: LayoutId) -> Option<Option<f32>> {
        if !self.layout.width_from_content(layout) {
            return None;
        }
        Some(if self.was_fitted(key) {
            None
        } else {
            self.own_maximum(layout)
        })
    }

    /// Lays out the box of an attachment whose own width is auto to fit its
    /// content, as an `inline-block` does: at its max-content width where that
    /// fits in what its margins leave of its text's content width and in its
    /// maximum. Returns false if it does not fit in the former: its box then
    /// takes all of that, and its content wraps.
    fn fit_attachment_box(
        &mut self,
        layout: LayoutId,
        margin: Option<InlineMargin>,
        grows: Option<(Key, LayoutId)>,
        fitted: &mut FittedBox,
    ) -> bool {
        use taffy::{MaybeResolve, ResolveOrZero};

        let margin_x = margin.map_or(0.0, |m| m.kept.horizontal_axis_sum());
        // The box of a holder is around the margins of what it shows.
        let inside_x = margin.map_or(0.0, |m| if m.inside { m.laid_x } else { 0.0 });
        let known = fitted.natural_width;
        let laid_width = if fitted
            .width
            .is_some_and(|w| known > (w - margin_x).max(0.0))
        {
            known
        } else {
            self.layout_root(layout, attachment_space(None));
            self.layout.unrounded_layout(layout).size.width - inside_x
        };
        fitted.natural_width = laid_width;
        let whole =
            |width: Option<f32>| width.is_none_or(|w| laid_width <= (w - margin_x).max(0.0));
        fitted.whole = whole(fitted.width);
        if !fitted.whole
            && let Some((key, text)) = grows
        {
            let style = self.layout.style(layout);
            let max = style.max_size.width;
            // A maximum of its own, in points, can keep it in that width.
            let own = !max.into_raw().uses_percentage() && (!fitted.held || !max.is_auto());
            let kept = own
                && style.box_sizing == taffy::BoxSizing::BorderBox
                && matches!((fitted.width, fitted.max_w), (Some(w), Some(max)) if max + margin_x <= w);
            if !kept && let Some(room) = self.room_to_grow(key, text) {
                (fitted.width, fitted.grown, fitted.whole) = (room, Some(room), whole(room));
                if !own {
                    fitted.max_w = room;
                }
            }
        }
        let (width, max_w) = (fitted.width, fitted.max_w);
        let available_w = width.map(|w| (w - margin_x).max(0.0));
        if let Some(max_w) = max_w {
            let style = self.layout.style(layout);
            let content_inset = if style.box_sizing == taffy::BoxSizing::ContentBox {
                (style.padding.resolve_or_zero(width, |_, _| 0.0)
                    + style.border.resolve_or_zero(width, |_, _| 0.0))
                .horizontal_axis_sum()
            } else {
                0.0
            };
            let min_w = style
                .min_size
                .width
                .maybe_resolve(width, |_, _| 0.0)
                .map(|w| w.max(0.0));
            let upper = available_w.map_or(max_w, |w| max_w.min((w - content_inset).max(0.0)));
            let cap = min_w.map_or(upper, |min| upper.max(min));
            // No wider than a maximum of its own, which is not the text's.
            if !style.max_size.width.into_raw().uses_percentage() {
                fitted.natural_width =
                    laid_width.min(min_w.map_or(max_w, |min| max_w.max(min)) + content_inset);
            }
            if laid_width >= cap + content_inset {
                self.layout_root_with_width(layout, cap + inside_x, attachment_space(width));
                return true;
            }
        }
        available_w.is_none_or(|w| laid_width <= w)
    }

    /// Text blocks whose attachments' content changed are built again.
    pub(super) fn check_attachments(&mut self) {
        let mut i = 0;
        while i < self.attachment_blocks.len() {
            let key = self.attachment_blocks[i];
            i += 1;
            let Some(node) = self.nodes.get(key as usize) else {
                continue;
            };
            let dirty = node.rare().attached.iter().any(|&id| {
                self.key(id).is_ok_and(|k| {
                    self.nodes[k as usize]
                        .layout
                        .is_some_and(|l| self.layout.dirty(l))
                })
            });
            if dirty {
                self.mark(key, dirty::TEXT_VIEWS);
            }
        }
    }
}

/// Whether what is `from` wide is cut in `width`: by more than additions of
/// its widths were rounded. Not where `from` is not known (`NAN`).
#[inline(always)]
fn is_cut(from: f32, width: f32) -> bool {
    width + 0.01 < from
}
