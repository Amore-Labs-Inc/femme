//! What the runner draws itself when the app is shown inside its window (`--inside`).
//!
//! FEMME's desktop draws its own window with wgpu and puts the app in a rectangle of it. To
//! stand in for that, the runner has to do the same two things at once: draw on its window
//! with a wgpu of its own, while the app draws on a surface inside that window with the
//! wgpu inside its library. This file is the first half: a few flat rectangles (a side bar,
//! a top bar, something that overlaps the app the way a menu would), no text.

use std::sync::Arc;
use wgpu::util::DeviceExt;
use winit::window::Window;

/// A rectangle in the window's physical pixels. The colour is written as it is, alpha too
/// (nothing is blended): a rectangle with alpha 0 is a hole in the window.
#[derive(Debug, Clone, Copy)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub colour: [f32; 4],
}

const SHADER: &str = "
struct Corner {
    @builtin(position) at: vec4<f32>,
    @location(0) colour: vec4<f32>,
};
@vertex fn vs(@location(0) at: vec2<f32>, @location(1) colour: vec4<f32>) -> Corner {
    var corner: Corner;
    corner.at = vec4<f32>(at, 0.0, 1.0);
    corner.colour = colour;
    return corner;
}
@fragment fn fs(corner: Corner) -> @location(0) vec4<f32> {
    return corner.colour;
}
";

/// Six numbers a corner: where it is, and its colour.
const CORNER: u64 = 6 * 4;

pub struct Chrome {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    /// Whether a hole in what we draw shows what is under the window.
    pub see_through: bool,
}

impl Chrome {
    /// Sets up drawing on `window`. With `see_through`, asks for a surface whose transparent
    /// pixels show what is under it (the app, when it is placed below).
    pub fn new(window: Arc<Window>, see_through: bool) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(window.clone()),
        ));
        let size = window.inner_size();
        let surface = instance
            .create_surface(window)
            .map_err(|e| format!("no surface for the runner's own drawing: {e}"))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| format!("no graphics adapter for the runner's own drawing: {e}"))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .map_err(|e| format!("no graphics device for the runner's own drawing: {e}"))?;

        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("the adapter cannot draw on the runner's window")?;
        let offered = surface.get_capabilities(&adapter).alpha_modes;
        let wanted = wgpu::CompositeAlphaMode::PreMultiplied;
        let see_through = see_through && offered.contains(&wanted);
        if see_through {
            config.alpha_mode = wanted;
        }
        surface.configure(&device, &config);

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("runner chrome"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("runner chrome"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: CORNER,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4],
                })],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                // No blending: a later rectangle replaces what is under it, alpha included.
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        Ok(Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            see_through,
        })
    }

    /// Follows the window's size, in physical pixels.
    pub fn resize(&mut self, width: u32, height: u32) {
        if (self.config.width, self.config.height) != (width.max(1), height.max(1)) {
            self.config.width = width.max(1);
            self.config.height = height.max(1);
            self.surface.configure(&self.device, &self.config);
        }
    }

    /// Draws one frame: `back` everywhere, then the rectangles in order.
    ///
    /// This is also what commits the window's surface, and a region inside the window moves
    /// only when its window commits: after moving a region, paint.
    pub fn paint(&mut self, back: [f32; 4], rects: &[Rect]) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
            // Hidden, or the window system is slow: there will be another frame.
            _ => return,
        };
        let (width, height) = (self.config.width as f32, self.config.height as f32);
        let mut corners = Vec::with_capacity(rects.len() * 6 * CORNER as usize);
        for rect in rects {
            let (left, right) = (
                rect.x / width * 2.0 - 1.0,
                (rect.x + rect.w) / width * 2.0 - 1.0,
            );
            let (top, bottom) = (
                1.0 - rect.y / height * 2.0,
                1.0 - (rect.y + rect.h) / height * 2.0,
            );
            for (x, y) in [
                (left, top),
                (left, bottom),
                (right, top),
                (right, top),
                (left, bottom),
                (right, bottom),
            ] {
                for number in [x, y].into_iter().chain(rect.colour) {
                    corners.extend_from_slice(&number.to_ne_bytes());
                }
            }
        }
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("runner chrome"),
                contents: &corners,
                usage: wgpu::BufferUsages::VERTEX,
            });

        let view = frame.texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("runner chrome"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: back[0] as f64,
                            g: back[1] as f64,
                            b: back[2] as f64,
                            a: back[3] as f64,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            if !rects.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..rects.len() as u32 * 6, 0..1);
            }
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(frame);
    }
}
