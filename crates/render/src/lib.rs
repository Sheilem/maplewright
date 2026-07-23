//! GPU sprite renderer.
//!
//! Everything this engine draws is a textured axis-aligned rectangle: map tiles, character layers,
//! mobs, UI. So the renderer is deliberately one thing done well - an instanced quad batcher over a
//! texture atlas - rather than a general 2D library.
//!
//! The shape of it is taken from what the real client actually does, which we now know rather than
//! assume, having read its own draw list (see `docs/ui-coordinates-plan.md`):
//!
//! - Sprites are drawn back to front with no depth test, so **order is meaning** and instances are
//!   never sorted. A batch continues only while the atlas page and blend mode are unchanged.
//! - Each sprite carries a straight-alpha colour multiplier. That is the client's per-vertex
//!   diffuse, and it is how everything fades: the login clouds arrive as one texture drawn with
//!   `col=21ffffff`, then `66ffffff`, then `70ffffff` on successive frames.
//! - Two blend modes are enough. The capture shows `sb=5 db=6` throughout - `SRCALPHA` over
//!   `INVSRCALPHA` - and the WZ's `blend = 1` sprites need `SRCALPHA` over `ONE`.
//!
//! It runs headless as well as on a window, because a renderer that can only be checked by looking
//! at it cannot be checked automatically.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};

pub const ATLAS_SIZE: u32 = 2048;

/// Where a sprite ended up in the atlas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TexId {
    pub page: usize,
    pub uv: [f32; 4],
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Blend {
    Normal,
    /// The WZ's `blend = 1`: light shafts, glows, sparkles.
    Additive,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    dst: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    screen: [f32; 2],
    _pad: [f32; 2],
}

/// A shelf-packed atlas page.
struct Page {
    texture: wgpu::Texture,
    bind: wgpu::BindGroup,
    /// Shelf packer cursor: current x, the shelf's top y, and the shelf's height.
    x: u32,
    y: u32,
    shelf_h: u32,
}

/// A run of instances that can go out in one draw call.
struct Batch {
    page: usize,
    blend: Blend,
    start: u32,
    count: u32,
}

pub struct Renderer {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    format: wgpu::TextureFormat,

    pipeline_normal: wgpu::RenderPipeline,
    pipeline_add: wgpu::RenderPipeline,
    globals_bind: wgpu::BindGroup,
    globals_buf: wgpu::Buffer,
    page_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,

    pages: Vec<Page>,
    instances: Vec<Instance>,
    batches: Vec<Batch>,
    instance_buf: wgpu::Buffer,
    instance_cap: u64,

    width: u32,
    height: u32,
    /// Sprites uploaded under a name, so callers can look one up instead of tracking ids.
    named: HashMap<String, TexId>,
}

impl Renderer {
    /// Create a renderer with no surface. Useful on its own for tests and for baking, and the
    /// same object drives a window once one is attached.
    pub async fn headless(width: u32, height: u32) -> Result<Renderer, String> {
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
            })
            .await
            .ok_or("no GPU adapter")?;
        let (device, queue) = adapter
            .request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("maple-engine"),
                    // Stay inside WebGL2's limits so the browser path needs no second code path.
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                        .using_resolution(adapter.limits()),
                    memory_hints: wgpu::MemoryHints::Performance,
                },
                None,
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(Self::with_device(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb, width, height))
    }

    pub fn with_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Renderer {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sprite"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let page_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("atlas page"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });

        // Nearest filtering: the art is pixel art at a fixed logical resolution, and any
        // interpolation shows up immediately as softened edges against the original.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sprite"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sprite"),
            bind_group_layouts: &[&globals_layout, &page_layout],
            push_constant_ranges: &[],
        });

        let attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 2,
            },
        ];
        let vbl = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Instance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &attrs,
        };

        let make = |blend: wgpu::BlendState, label: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: "vs",
                    buffers: std::slice::from_ref(&vbl),
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: "fs",
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        };

        let normal = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };

        let instance_cap = 4096u64;
        let instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances"),
            size: instance_cap * std::mem::size_of::<Instance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Renderer {
            pipeline_normal: make(normal, "sprite-normal"),
            pipeline_add: make(additive, "sprite-additive"),
            globals_bind,
            globals_buf,
            page_layout,
            sampler,
            device,
            queue,
            format,
            pages: Vec::new(),
            instances: Vec::new(),
            batches: Vec::new(),
            instance_buf,
            instance_cap,
            width,
            height,
            named: HashMap::new(),
        }
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
    }

    // -----------------------------------------------------------------------
    // Atlas
    // -----------------------------------------------------------------------

    fn new_page(&mut self) -> usize {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas page"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("atlas page"),
            layout: &self.page_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        self.pages.push(Page { texture, bind, x: 0, y: 0, shelf_h: 0 });
        self.pages.len() - 1
    }

    /// Put a straight-alpha RGBA image into the atlas.
    ///
    /// A one-pixel gutter is left around each sprite: without it a neighbour's edge texels bleed
    /// in at the seams, which is the classic atlas artefact.
    pub fn upload(&mut self, rgba: &[u8], w: u32, h: u32) -> Option<TexId> {
        if w == 0 || h == 0 || w + 2 > ATLAS_SIZE || h + 2 > ATLAS_SIZE {
            return None;
        }
        if (rgba.len() as u32) < w * h * 4 {
            return None;
        }
        let (pw, ph) = (w + 2, h + 2);
        let mut page_idx = None;
        for (i, p) in self.pages.iter_mut().enumerate() {
            if p.x + pw > ATLAS_SIZE {
                p.x = 0;
                p.y += p.shelf_h;
                p.shelf_h = 0;
            }
            if p.y + ph <= ATLAS_SIZE {
                page_idx = Some(i);
                break;
            }
        }
        let i = match page_idx {
            Some(i) => i,
            None => self.new_page(),
        };
        let (x, y) = {
            let p = &mut self.pages[i];
            let at = (p.x + 1, p.y + 1);
            p.x += pw;
            p.shelf_h = p.shelf_h.max(ph);
            at
        };
        self.queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &self.pages[i].texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &rgba[..(w * h * 4) as usize],
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let s = ATLAS_SIZE as f32;
        Some(TexId {
            page: i,
            uv: [x as f32 / s, y as f32 / s, (x + w) as f32 / s, (y + h) as f32 / s],
            w,
            h,
        })
    }

    pub fn upload_named(&mut self, name: &str, rgba: &[u8], w: u32, h: u32) -> Option<TexId> {
        let id = self.upload(rgba, w, h)?;
        self.named.insert(name.to_string(), id);
        Some(id)
    }

    pub fn get(&self, name: &str) -> Option<TexId> {
        self.named.get(name).copied()
    }

    pub fn pages(&self) -> usize {
        self.pages.len()
    }

    // -----------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------

    pub fn begin(&mut self) {
        self.instances.clear();
        self.batches.clear();
    }

    /// Queue one sprite. `color` is straight-alpha ARGB, `0xFFFFFFFF` for untouched.
    pub fn sprite(&mut self, tex: TexId, x: f32, y: f32, color: u32, blend: Blend) {
        self.sprite_scaled(tex, x, y, tex.w as f32, tex.h as f32, color, blend);
    }

    pub fn sprite_scaled(
        &mut self,
        tex: TexId,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: u32,
        blend: Blend,
    ) {
        let c = [
            ((color >> 16) & 0xFF) as f32 / 255.0,
            ((color >> 8) & 0xFF) as f32 / 255.0,
            (color & 0xFF) as f32 / 255.0,
            ((color >> 24) & 0xFF) as f32 / 255.0,
        ];
        // Order is meaning in a painter's-algorithm renderer, so a batch only continues while the
        // page and blend mode are unchanged. Never sort.
        let extend =
            matches!(self.batches.last(), Some(b) if b.page == tex.page && b.blend == blend);
        if extend {
            if let Some(b) = self.batches.last_mut() {
                b.count += 1;
            }
        } else {
            self.batches.push(Batch {
                page: tex.page,
                blend,
                start: self.instances.len() as u32,
                count: 1,
            });
        }
        self.instances.push(Instance { dst: [x, y, w, h], uv: tex.uv, color: c });
    }

    /// Queue part of a sprite: `s*` is the source rectangle in the sprite's own pixels.
    ///
    /// Needed all over the place - cropping the front-end backdrop to one scene, taking a frame
    /// out of an animation strip, clipping a sprite to a window.
    #[allow(clippy::too_many_arguments)]
    pub fn sprite_sub(
        &mut self,
        tex: TexId,
        sx: f32,
        sy: f32,
        sw: f32,
        sh: f32,
        dx: f32,
        dy: f32,
        color: u32,
        blend: Blend,
    ) {
        if tex.w == 0 || tex.h == 0 {
            return;
        }
        let (uw, vh) = (tex.uv[2] - tex.uv[0], tex.uv[3] - tex.uv[1]);
        let sub = TexId {
            page: tex.page,
            uv: [
                tex.uv[0] + uw * (sx / tex.w as f32),
                tex.uv[1] + vh * (sy / tex.h as f32),
                tex.uv[0] + uw * ((sx + sw) / tex.w as f32),
                tex.uv[1] + vh * ((sy + sh) / tex.h as f32),
            ],
            w: sw as u32,
            h: sh as u32,
        };
        self.sprite_scaled(sub, dx, dy, sw, sh, color, blend);
    }

    /// (sprites, draw calls) queued this frame.
    pub fn queued(&self) -> (usize, usize) {
        (self.instances.len(), self.batches.len())
    }

    /// Draw everything queued into `target`, clearing it first.
    pub fn end(&mut self, target: &wgpu::TextureView, clear: wgpu::Color) {
        self.queue.write_buffer(
            &self.globals_buf,
            0,
            bytemuck::bytes_of(&Globals {
                screen: [self.width as f32, self.height as f32],
                _pad: [0.0; 2],
            }),
        );
        if self.instances.len() as u64 > self.instance_cap {
            self.instance_cap = (self.instances.len() as u64).next_power_of_two();
            self.instance_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("instances"),
                size: self.instance_cap * std::mem::size_of::<Instance>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !self.instances.is_empty() {
            self.queue
                .write_buffer(&self.instance_buf, 0, bytemuck::cast_slice(&self.instances));
        }

        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sprites"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &self.globals_bind, &[]);
            pass.set_vertex_buffer(0, self.instance_buf.slice(..));
            for b in &self.batches {
                pass.set_pipeline(match b.blend {
                    Blend::Normal => &self.pipeline_normal,
                    Blend::Additive => &self.pipeline_add,
                });
                pass.set_bind_group(1, &self.pages[b.page].bind, &[]);
                pass.draw(0..4, b.start..b.start + b.count);
            }
        }
        self.queue.submit([enc.finish()]);
    }

    /// Read a rendered texture back to RGBA, for headless verification.
    pub fn read_back(&self, texture: &wgpu::Texture, w: u32, h: u32) -> Vec<u8> {
        // Copy rows must be a multiple of 256 bytes, so the staging buffer is padded and the
        // padding stripped after mapping.
        let padded = (w * 4).div_ceil(256) * 256;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (padded * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &buf,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);

        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::Maintain::Wait);
        let data = slice.get_mapped_range();
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h {
            let s = (row * padded) as usize;
            out.extend_from_slice(&data[s..s + (w * 4) as usize]);
        }
        drop(data);
        buf.unmap();
        out
    }
}
