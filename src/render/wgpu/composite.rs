use super::{WgpuLive2dRenderer, WgpuTexture, live2d_blend_state};
use crate::moc3::Moc3DrawableBlendMode;
use wgpu::util::DeviceExt;

pub(super) struct CompositeMaterial {
    buffer: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    values: [f32; 32],
}

impl CompositeMaterial {
    pub fn update(&mut self, queue: &wgpu::Queue, values: [f32; 32]) {
        if self.values != values {
            let mut bytes = [0u8; 128];
            for (chunk, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(values) {
                chunk.copy_from_slice(&value.to_ne_bytes());
            }
            queue.write_buffer(&self.buffer, 0, &bytes);
            self.values = values;
        }
    }
}

pub(super) struct Compositor {
    pub blend: wgpu::RenderPipeline,
    pub present: wgpu::RenderPipeline,
    material_layout: wgpu::BindGroupLayout,
}

impl Compositor {
    pub fn new(
        device: &wgpu::Device,
        renderer: &WgpuLive2dRenderer,
        output: wgpu::TextureFormat,
    ) -> Self {
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mocari.composite.material"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(128),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mocari.composite.layout"),
            bind_group_layouts: &[
                Some(renderer.texture_bind_group_layout()),
                Some(renderer.texture_bind_group_layout()),
                Some(renderer.texture_bind_group_layout()),
                Some(&material_layout),
            ],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mocari.composite.shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/composite.wgsl").into()),
        });
        let pipeline = |format, entry, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            blend: pipeline(wgpu::TextureFormat::Rgba8Unorm, "fs_main", None),
            present: pipeline(
                output,
                "fs_present",
                Some(live2d_blend_state(Moc3DrawableBlendMode::Normal)),
            ),
            material_layout,
        }
    }

    pub fn material(&self, device: &wgpu::Device) -> CompositeMaterial {
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mocari.composite.params"),
            contents: &[0u8; 128],
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mocari.composite.params"),
            layout: &self.material_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        CompositeMaterial {
            buffer,
            bind_group,
            values: [0.0; 32],
        }
    }
}

pub(super) fn render_target(
    device: &wgpu::Device,
    renderer: &WgpuLive2dRenderer,
    width: u32,
    height: u32,
) -> WgpuTexture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mocari.composite.target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = renderer.create_texture_bind_group(device, &view);
    WgpuTexture {
        texture,
        view,
        bind_group,
        width,
        height,
    }
}

pub(super) fn render_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    clear: Option<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("mocari.model.pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}
