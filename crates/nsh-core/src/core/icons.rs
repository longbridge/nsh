//! The icons a batch shows ([`Core::mounted_icons`]), for a platform that
//! has them decoded before it shows the batch: a decode asked for as the
//! views are mounted hands an icon over a frame or more after the text
//! beside it is on screen.

use super::{Core, Kind, ui_scale};
use crate::{
    image::{
        Frames, Request, Want,
        loader::{Context, Priority},
    },
    mount::{MountBatch, MountItem},
    ops::ImageSource,
    text::TextEngine,
};

/// The most bytes an icon's drawing takes.
const MAX_BYTES: usize = 4096;
/// The longest side, in device pixels, an icon is shown at.
const MAX_SIDE: f32 = 128.0;

/// Whether `source` is an icon an app carries in its source: a small vector
/// drawing whose bytes are in memory. The first bytes tell: a pixel buffer's
/// would be encoded to be read.
fn is_drawing(source: &ImageSource) -> bool {
    source.data.as_ref().is_some_and(|data| {
        data.rgba().is_none() && data.len() <= MAX_BYTES && data.first() == Some(&b'<')
    })
}

impl<M: TextEngine> Core<M> {
    /// The icons (small vector drawings in memory, shown small) of the image
    /// views `batch`, the last commit's, gives a source or a size, as the
    /// platform asks for them.
    #[doc(hidden)]
    pub fn mounted_icons(&self, batch: &MountBatch) -> Vec<Request> {
        let mut views: Vec<_> = batch
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Image { id, .. } | MountItem::Frame { id, .. } => self.key(*id).ok(),
                _ => None,
            })
            .filter(|&key| self.nodes[key as usize].kind == Kind::Image)
            .collect();
        // A new view has both.
        views.sort_unstable();
        views.dedup();
        let scale = self.components.environment.pixel_ratio;
        let mut icons = Vec::new();
        for key in views {
            let node = &self.nodes[key as usize];
            let Some(image) = &node.rare().image else {
                continue;
            };
            let size = ui_scale::platform_frame(node.frame, self.ui_scale, scale).size;
            let side = size.width.0.max(size.height.0) * scale;
            if !(side > 0.0 && side <= MAX_SIDE) {
                continue;
            }
            let sources = [image.source.as_ref(), image.options.placeholder.as_ref()];
            for source in sources.into_iter().flatten().filter(|s| is_drawing(s)) {
                let context = Context::default();
                let Some(location) = context.locate(source) else {
                    continue;
                };
                icons.push(Request {
                    location,
                    context,
                    declared: source.size,
                    want: Want {
                        size,
                        scale,
                        mode: node.rare().image_fit.object_fit.unwrap_or_default(),
                    },
                    frames: Frames::All,
                    priority: Priority::Visible,
                    progress: None,
                });
            }
        }
        icons
    }
}
