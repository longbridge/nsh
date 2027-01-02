//! `fixture.fill`: clears its view's box to its `color` prop (`#rrggbb`) and
//! emits `drawn` with the color of each frame it renders. `fixture.settle`
//! does too, and takes a few more frames after each change, which it only
//! asks for while rendering. `fixture.corner` draws a square in the top left
//! quarter of its view and leaves the rest clear, then emits `drawn`.
//! `fixture.storage` needs a storage buffer, which WebGL 2 does not have.

use nsh_core::{JsonValue, prelude::*};
use nsh_gpu::{GpuFrame, GpuRegistry, GpuRenderer, wgpu};

#[native_module("fixture/native")]
fn native(registry: &mut Registry) {
    registry.gpu_renderer("fixture.fill", Fill::default);
    registry.gpu_renderer("fixture.settle", Settle::default);
    registry.gpu_renderer("fixture.corner", || Pipeline::new(CORNER));
    registry.gpu_renderer("fixture.storage", || Pipeline::new(STORAGE));
}

/// The renderer: its color.
struct Fill {
    color: String,
}

impl Default for Fill {
    fn default() -> Self {
        Self {
            color: "#000000".into(),
        }
    }
}

impl GpuRenderer for Fill {
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        if name == "color" {
            self.color = value
                .and_then(JsonValue::as_str)
                .unwrap_or("#000000")
                .to_owned();
        }
    }

    fn render(&mut self, frame: &mut GpuFrame<'_>) {
        clear(frame, &self.color);
        let color = self.color.clone();
        frame.emit("drawn", serde_json::json!({ "color": color }));
    }
}

/// Frames [`Settle`] renders for each change.
const SETTLE_FRAMES: u32 = 4;

/// Starts to animate while it renders a change, not when the prop is set.
#[derive(Default)]
struct Settle {
    color: String,
    changed: bool,
    remaining: u32,
}

impl GpuRenderer for Settle {
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        if name == "color" {
            self.color = value
                .and_then(JsonValue::as_str)
                .unwrap_or("#000000")
                .to_owned();
            self.changed = true;
        }
    }

    fn animating(&self) -> bool {
        self.remaining > 0
    }

    fn render(&mut self, frame: &mut GpuFrame<'_>) {
        if std::mem::take(&mut self.changed) {
            self.remaining = SETTLE_FRAMES;
        }
        self.remaining = self.remaining.saturating_sub(1);
        clear(frame, &self.color);
        frame.emit(
            "drawn",
            serde_json::json!({ "color": self.color, "remaining": self.remaining }),
        );
    }
}

/// A blue square from the top left corner to the middle.
const CORNER: &str = "
@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let at = array(vec2f(-1.0, 1.0), vec2f(0.0, 1.0), vec2f(-1.0, 0.0), vec2f(0.0, 0.0));
    return vec4f(at[i], 0.0, 1.0);
}
@fragment fn fragment() -> @location(0) vec4f { return vec4f(0.0, 0.0, 1.0, 1.0); }
";

/// The same, its color read from a storage buffer.
const STORAGE: &str = "
@group(0) @binding(0) var<storage, read> color: array<vec4f>;
@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let at = array(vec2f(-1.0, 1.0), vec2f(0.0, 1.0), vec2f(-1.0, 0.0), vec2f(0.0, 0.0));
    return vec4f(at[i], 0.0, 1.0);
}
@fragment fn fragment() -> @location(0) vec4f { return color[0]; }
";

/// Draws the four vertices of its shader.
struct Pipeline {
    shader: &'static str,
    made: Option<(wgpu::RenderPipeline, Option<wgpu::BindGroup>)>,
}

impl Pipeline {
    fn new(shader: &'static str) -> Self {
        Pipeline { shader, made: None }
    }

    fn make(&self, frame: &GpuFrame<'_>) -> (wgpu::RenderPipeline, Option<wgpu::BindGroup>) {
        let device = frame.device();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(self.shader.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: None,
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: None,
                compilation_options: Default::default(),
                targets: &[Some(frame.format().into())],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let group = (self.shader == STORAGE).then(|| {
            let color = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 16,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: color.as_entire_binding(),
                }],
            })
        });
        (pipeline, group)
    }
}

impl GpuRenderer for Pipeline {
    fn render(&mut self, frame: &mut GpuFrame<'_>) {
        if self.made.is_none() {
            self.made = Some(self.make(frame));
        }
        let Some((pipeline, group)) = &self.made else {
            return;
        };
        let target = frame.target().clone();
        let mut pass = frame
            .encoder()
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        pass.set_pipeline(pipeline);
        if let Some(group) = group {
            pass.set_bind_group(0, group, &[]);
        }
        pass.draw(0..4, 0..1);
        drop(pass);
        frame.emit("drawn", serde_json::json!({}));
    }
}

/// Clears the frame to `color` (`#rrggbb`).
fn clear(frame: &mut GpuFrame<'_>, color: &str) {
    let channel = |i: usize| {
        color
            .get(1 + 2 * i..3 + 2 * i)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .map_or(0.0, |c| f64::from(c) / 255.0)
    };
    let (r, g, b) = (channel(0), channel(1), channel(2));
    let target = frame.target().clone();
    frame
        .encoder()
        .begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
}
