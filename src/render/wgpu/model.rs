//! Complete rendering of a model, including nested offscreens and paged masks.

use super::{
    WgpuClipParams, WgpuLive2dRenderer, WgpuMaskParams, WgpuMaskRenderTarget, WgpuMeshBuffers,
    WgpuMeshUpdateError, WgpuRenderError, WgpuTexture, WgpuTextureError, WgpuTransform,
    composite::{CompositeMaterial, Compositor, render_pass, render_target},
};
use crate::{
    ModelRuntime,
    core::Matrix44,
    moc3::{AlphaBlendMode, ColorBlendMode, Moc3BlendMode, Moc3DrawableBlendMode},
    render::common::{
        ClippingLayout, ClippingRect, MaskLayoutMode, clipping_matrices, pack_clipping_layouts,
    },
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy)]
pub struct WgpuModelRendererOptions {
    pub mask_mode: MaskLayoutMode,
    pub mask_size: u32,
}

impl Default for WgpuModelRendererOptions {
    fn default() -> Self {
        Self {
            mask_mode: MaskLayoutMode::Atlas,
            mask_size: 1024,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WgpuModelRenderError {
    #[error(transparent)]
    Texture(#[from] WgpuTextureError),
    #[error(transparent)]
    Mesh(#[from] WgpuMeshUpdateError),
    #[error(transparent)]
    Draw(#[from] WgpuRenderError),
    #[error("model hierarchy or topology does not match the renderer")]
    InvalidScene,
}

struct MaskContext {
    sources: Vec<usize>,
    targets: Vec<usize>,
    clip_matrix: Matrix44,
    layout: ClippingLayout,
    inverted: bool,
    transform: WgpuTransform,
    params: WgpuMaskParams,
    clip: WgpuClipParams,
}

/// A renderer bound to one model's topology. Cloned model instances may share textures.
pub struct WgpuModelRenderer {
    renderer: WgpuLive2dRenderer,
    compositor: Compositor,
    buffers: WgpuMeshBuffers,
    transform: WgpuTransform,
    contexts: Vec<MaskContext>,
    masks: Vec<WgpuMaskRenderTarget>,
    object_masks: Vec<Option<usize>>,
    materials: Vec<CompositeMaterial>,
    groups: Vec<Vec<usize>>,
    object_groups: Vec<usize>,
    render_orders: Vec<i32>,
    layers: Vec<[WgpuTexture; 2]>,
    source: WgpuTexture,
    size: [u32; 2],
    drawable_count: usize,
    direct: bool,
    bounds: Vec<Option<ClippingRect>>,
    group_postorder: Vec<usize>,
}

impl WgpuModelRenderer {
    /// Uses high precision masks for models with offscreens or advanced blend modes.
    pub fn new(
        device: &wgpu::Device,
        runtime: &ModelRuntime,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Result<Self, WgpuModelRenderError> {
        let mut options = WgpuModelRendererOptions::default();
        if !runtime.offscreens().is_empty()
            || runtime
                .meshes()
                .iter()
                .any(|m| legacy_blend(m.composite_blend_mode()).is_none())
        {
            options.mask_mode = MaskLayoutMode::HighPrecision;
        }
        Self::with_options(device, runtime, format, [width, height], options)
    }

    pub fn with_options(
        device: &wgpu::Device,
        runtime: &ModelRuntime,
        format: wgpu::TextureFormat,
        size: [u32; 2],
        options: WgpuModelRendererOptions,
    ) -> Result<Self, WgpuModelRenderError> {
        validate_size(device, size)?;
        validate_size(device, [options.mask_size; 2])?;
        let direct = runtime.offscreens().is_empty()
            && runtime
                .meshes()
                .iter()
                .all(|mesh| legacy_blend(mesh.composite_blend_mode()).is_some());
        let renderer = WgpuLive2dRenderer::new(
            device,
            if direct {
                format
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
        );
        let compositor = Compositor::new(device, &renderer, format);
        let buffers = WgpuMeshBuffers::from_drawables(device, runtime.meshes())
            .ok_or(WgpuModelRenderError::InvalidScene)?;
        let drawable_count = runtime.meshes().len();
        let count = drawable_count + runtime.offscreens().len();
        let mut groups = vec![Vec::new(); runtime.offscreens().len() + 1];
        let mut object_groups = Vec::with_capacity(count);
        let mut object_masks = Vec::with_capacity(count);
        let mut keys = BTreeMap::new();
        let mut mask_specs = Vec::new();
        let mut depth = 1;
        let mut group_postorder = Vec::new();
        for object in 0..count {
            let (parent, masks, inverted) = if object < drawable_count {
                let mesh = &runtime.meshes()[object];
                (
                    runtime.drawable_offscreen_parent(object),
                    mesh.masks(),
                    mesh.is_inverted_mask(),
                )
            } else {
                let node = &runtime.offscreens()[object - drawable_count];
                let mut level = 2;
                let mut ancestor = node.parent();
                while let Some(index) = ancestor {
                    level += 1;
                    if level > runtime.offscreens().len() + 1 {
                        return Err(WgpuModelRenderError::InvalidScene);
                    }
                    ancestor = runtime
                        .offscreens()
                        .get(index)
                        .ok_or(WgpuModelRenderError::InvalidScene)?
                        .parent();
                }
                depth = depth.max(level);
                group_postorder.push((level, object - drawable_count + 1));
                (node.parent(), node.masks(), node.is_inverted_mask())
            };
            let group = parent.map_or(0, |index| index + 1);
            groups
                .get_mut(group)
                .ok_or(WgpuModelRenderError::InvalidScene)?
                .push(object);
            object_groups.push(group);
            if masks.is_empty() {
                object_masks.push(None);
                continue;
            }
            let mut mask_key = masks.to_vec();
            mask_key.sort_unstable();
            mask_key.dedup();
            let key = (mask_key, inverted);
            let index = if let Some(&index) = keys.get(&key) {
                index
            } else {
                let sources = key
                    .0
                    .iter()
                    .map(|&index| {
                        usize::try_from(index)
                            .ok()
                            .filter(|&index| index < drawable_count)
                            .ok_or(WgpuModelRenderError::InvalidScene)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let index = mask_specs.len();
                mask_specs.push((sources, inverted));
                keys.insert(key, index);
                index
            };
            object_masks.push(Some(index));
        }
        let layouts = pack_clipping_layouts(mask_specs.len(), options.mask_mode);
        let mask_count = layouts
            .last()
            .map_or(usize::from(!direct), |layout| layout.texture_index() + 1);
        let masks = (0..mask_count)
            .map(|_| {
                renderer.create_mask_render_target(
                    device,
                    if mask_specs.is_empty() {
                        1
                    } else {
                        options.mask_size
                    },
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let contexts = mask_specs
            .into_iter()
            .zip(layouts)
            .enumerate()
            .map(|(index, ((sources, inverted), layout))| MaskContext {
                sources,
                targets: object_masks
                    .iter()
                    .enumerate()
                    .filter_map(|(object, &context)| (context == Some(index)).then_some(object))
                    .collect(),
                clip_matrix: Matrix44::identity(),
                layout,
                inverted,
                transform: renderer.create_transform(device, &Matrix44::identity()),
                params: renderer.create_mask_params(device, layout),
                clip: renderer.create_clip_params(
                    device,
                    &Matrix44::identity(),
                    layout.channel(),
                    inverted,
                ),
            })
            .collect();
        group_postorder.sort_unstable_by_key(|&(depth, _)| std::cmp::Reverse(depth));
        let allocation_size = if direct { [1, 1] } else { size };
        let layers = (0..depth)
            .map(|_| {
                std::array::from_fn(|_| {
                    render_target(device, &renderer, allocation_size[0], allocation_size[1])
                })
            })
            .collect();
        let source = render_target(device, &renderer, allocation_size[0], allocation_size[1]);
        let materials = (0..if direct { 1 } else { count.max(1) })
            .map(|_| compositor.material(device))
            .collect();
        let transform = renderer.create_transform(device, &Matrix44::identity());
        Ok(Self {
            renderer,
            compositor,
            buffers,
            transform,
            contexts,
            masks,
            object_masks,
            materials,
            groups,
            object_groups,
            render_orders: Vec::new(),
            layers,
            source,
            size,
            drawable_count,
            direct,
            bounds: vec![None; count],
            group_postorder: group_postorder
                .into_iter()
                .map(|(_, group)| group)
                .collect(),
        })
    }

    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<(), WgpuModelRenderError> {
        let size = [width, height];
        validate_size(device, size)?;
        if self.direct {
            self.size = size;
            return Ok(());
        }
        if size != self.size {
            for layer in &mut self.layers {
                *layer =
                    std::array::from_fn(|_| render_target(device, &self.renderer, width, height));
            }
            self.source = render_target(device, &self.renderer, width, height);
            self.size = size;
        }
        Ok(())
    }

    /// Encodes model passes at the configured size into a single-sample destination.
    /// `clear` supplies the background for blending. `None` overlays an isolated model layer.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        runtime: &ModelRuntime,
        textures: &[WgpuTexture],
        transform: &Matrix44,
        target: &wgpu::TextureView,
        clear: Option<wgpu::Color>,
    ) -> Result<(), WgpuModelRenderError> {
        self.prepare(queue, runtime, transform)?;
        self.draw_masks(encoder, textures)?;
        if self.direct {
            let mut pass = render_pass(encoder, target, clear);
            for &index in &self.groups[0] {
                if self.buffers.drawables()[index].is_visible() {
                    let mode = legacy_blend(runtime.meshes()[index].composite_blend_mode())
                        .ok_or(WgpuModelRenderError::InvalidScene)?;
                    self.draw_mesh(&mut pass, textures, index, mode, true)?;
                }
            }
            return Ok(());
        }
        let background = clear.unwrap_or(wgpu::Color::TRANSPARENT);
        let result = self.draw_group(encoder, runtime, textures, 0, 0, background)?;
        let mut pass = render_pass(encoder, target, clear.map(|_| wgpu::Color::TRANSPARENT));
        pass.set_pipeline(&self.compositor.present);
        pass.set_bind_group(0, self.layers[0][result].bind_group(), &[]);
        pass.set_bind_group(1, self.source.bind_group(), &[]);
        pass.set_bind_group(2, self.masks[0].bind_group(), &[]);
        pass.set_bind_group(3, &self.materials[0].bind_group, &[]);
        pass.draw(0..3, 0..1);
        Ok(())
    }

    fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        runtime: &ModelRuntime,
        transform: &Matrix44,
    ) -> Result<(), WgpuModelRenderError> {
        if runtime.meshes().len() != self.drawable_count
            || runtime.offscreens().len() + 1 != self.groups.len()
        {
            return Err(WgpuModelRenderError::InvalidScene);
        }
        self.buffers.update_drawables(queue, runtime.meshes())?;
        self.transform.update_matrix(queue, transform);
        for index in 0..self.drawable_count {
            self.bounds[index] = self.buffers.drawables()[index]
                .is_visible()
                .then(|| self.buffers.drawable_bounds(index))
                .flatten();
        }
        for &group in &self.group_postorder {
            if runtime.offscreens()[group - 1].opacity() <= 0.0 {
                self.bounds[self.drawable_count + group - 1] = None;
                continue;
            }
            self.bounds[self.drawable_count + group - 1] = self.groups[group]
                .iter()
                .filter_map(|&index| self.bounds[index])
                .reduce(ClippingRect::union);
        }
        for context in &mut self.contexts {
            let bounds = context
                .targets
                .iter()
                .filter_map(|&index| self.bounds[index])
                .reduce(ClippingRect::union)
                .filter(|bounds| bounds.width() > 0.0 && bounds.height() > 0.0)
                .unwrap_or(ClippingRect::new(-1.0, -1.0, 2.0, 2.0))
                .expanded(0.05);
            let (mask, clip) = clipping_matrices(bounds, context.layout.bounds())
                .ok_or(WgpuModelRenderError::InvalidScene)?;
            context.transform.update_matrix(queue, &mask);
            context
                .clip
                .update_params(queue, &clip, context.layout.channel(), context.inverted);
            context.clip_matrix = clip;
        }
        let inverse = if self.direct || self.contexts.is_empty() {
            Matrix44::identity()
        } else {
            transform
                .inverse()
                .ok_or(WgpuModelRenderError::InvalidScene)?
        };
        let mut order_changed = self.render_orders.len() != self.object_groups.len();
        self.render_orders.resize(self.object_groups.len(), 0);
        for object in 0..self.object_groups.len() {
            let (parent, order, mode, multiply, screen, opacity) = if object < self.drawable_count {
                let mesh = &runtime.meshes()[object];
                (
                    runtime.drawable_offscreen_parent(object),
                    mesh.render_order(),
                    mesh.composite_blend_mode(),
                    [1.0; 3],
                    [0.0; 3],
                    1.0,
                )
            } else {
                let node = &runtime.offscreens()[object - self.drawable_count];
                (
                    node.parent(),
                    node.render_order(),
                    node.blend_mode(),
                    node.multiply_color(),
                    node.screen_color(),
                    node.opacity(),
                )
            };
            if self.object_groups[object] != parent.map_or(0, |index| index + 1) {
                return Err(WgpuModelRenderError::InvalidScene);
            }
            order_changed |= self.render_orders[object] != order;
            self.render_orders[object] = order;
            if self.direct {
                continue;
            }
            let mut values = [0.0; 32];
            values[..16].copy_from_slice(&[
                multiply[0],
                multiply[1],
                multiply[2],
                opacity,
                screen[0],
                screen[1],
                screen[2],
                mode.color() as u8 as f32,
                0.0,
                0.0,
                1.0,
                1.0,
                0.0,
                0.0,
                0.0,
                mode.alpha() as u8 as f32,
            ]);
            if let Some(index) = self.object_masks[object] {
                let context = &self.contexts[index];
                let rect = context.layout.bounds();
                values[8..12].copy_from_slice(&[
                    rect.x(),
                    1.0 - rect.y() - rect.height(),
                    rect.width(),
                    rect.height(),
                ]);
                values[12] = context.layout.channel().index() as f32;
                values[13] = u8::from(context.inverted) as f32;
                values[14] = 1.0;
                values[16..].copy_from_slice(&Matrix44::multiply(
                    inverse.as_slice(),
                    context.clip_matrix.as_slice(),
                ));
            }
            self.materials[object].update(queue, values);
        }
        if self.groups.len() == 1 {
            self.groups[0].clear();
            self.groups[0].extend_from_slice(self.buffers.draw_order_indices());
        } else if order_changed {
            for group in &mut self.groups {
                group.sort_by_key(|&object| (self.render_orders[object], object));
            }
        }
        Ok(())
    }

    fn draw_masks(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        textures: &[WgpuTexture],
    ) -> Result<(), WgpuModelRenderError> {
        for (page, target) in self.masks.iter().enumerate() {
            let mut pass = render_pass(encoder, target.view(), Some(wgpu::Color::TRANSPARENT));
            pass.set_pipeline(self.renderer.mask_pipeline());
            for context in self
                .contexts
                .iter()
                .filter(|context| context.layout.texture_index() == page)
            {
                pass.set_bind_group(1, context.transform.bind_group(), &[]);
                pass.set_bind_group(2, context.params.bind_group(), &[]);
                for &index in &context.sources {
                    let drawable = &self.buffers.drawables()[index];
                    if drawable.is_empty() {
                        continue;
                    }
                    let texture = texture(textures, drawable.texture_index())?;
                    pass.set_bind_group(0, texture.bind_group(), &[]);
                    super::draw::draw_geometry(&mut pass, drawable);
                }
            }
        }
        Ok(())
    }

    fn draw_group(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        runtime: &ModelRuntime,
        textures: &[WgpuTexture],
        group: usize,
        depth: usize,
        clear: wgpu::Color,
    ) -> Result<usize, WgpuModelRenderError> {
        let mut current = 0;
        drop(render_pass(
            encoder,
            self.layers[depth][current].view(),
            Some(clear),
        ));
        let children = &self.groups[group];
        let mut position = 0;
        while position < children.len() {
            let object = children[position];
            if object < self.drawable_count
                && legacy_blend(runtime.meshes()[object].composite_blend_mode()).is_some()
            {
                let mut pass = render_pass(encoder, self.layers[depth][current].view(), None);
                while position < children.len() {
                    let index = children[position];
                    if index >= self.drawable_count {
                        break;
                    }
                    let Some(mode) = legacy_blend(runtime.meshes()[index].composite_blend_mode())
                    else {
                        break;
                    };
                    if self.buffers.drawables()[index].is_visible() {
                        self.draw_mesh(&mut pass, textures, index, mode, true)?;
                    }
                    position += 1;
                }
                continue;
            }
            position += 1;
            if object < self.drawable_count {
                if !self.buffers.drawables()[object].is_visible() {
                    continue;
                }
                {
                    let mut pass =
                        render_pass(encoder, self.source.view(), Some(wgpu::Color::TRANSPARENT));
                    self.draw_mesh(
                        &mut pass,
                        textures,
                        object,
                        Moc3DrawableBlendMode::Normal,
                        false,
                    )?;
                }
                self.composite(encoder, &self.source, depth, current, object);
            } else {
                let index = object - self.drawable_count;
                if runtime.offscreens()[index].opacity() <= 0.0 {
                    continue;
                }
                let source = self.draw_group(
                    encoder,
                    runtime,
                    textures,
                    index + 1,
                    depth + 1,
                    wgpu::Color::TRANSPARENT,
                )?;
                self.composite(
                    encoder,
                    &self.layers[depth + 1][source],
                    depth,
                    current,
                    object,
                );
            }
            current = 1 - current;
        }
        Ok(current)
    }

    fn draw_mesh(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        textures: &[WgpuTexture],
        index: usize,
        mode: Moc3DrawableBlendMode,
        masked: bool,
    ) -> Result<(), WgpuRenderError> {
        let drawable = &self.buffers.drawables()[index];
        let texture = texture(textures, drawable.texture_index())?;
        let clipping = if masked {
            self.object_masks[index].map(|context| {
                let context = &self.contexts[context];
                (
                    self.masks[context.layout.texture_index()].bind_group(),
                    &context.clip,
                )
            })
        } else {
            None
        };
        self.renderer.draw_drawable(
            pass,
            drawable,
            texture.bind_group(),
            &self.transform,
            clipping,
            mode,
        );
        Ok(())
    }

    fn composite(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &WgpuTexture,
        depth: usize,
        current: usize,
        object: usize,
    ) {
        let mut pass = render_pass(encoder, self.layers[depth][1 - current].view(), None);
        pass.set_pipeline(&self.compositor.blend);
        pass.set_bind_group(0, source.bind_group(), &[]);
        pass.set_bind_group(1, self.layers[depth][current].bind_group(), &[]);
        let page = self.object_masks[object]
            .map_or(0, |index| self.contexts[index].layout.texture_index());
        pass.set_bind_group(2, self.masks[page].bind_group(), &[]);
        pass.set_bind_group(3, &self.materials[object].bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn texture(textures: &[WgpuTexture], index: i32) -> Result<&WgpuTexture, WgpuRenderError> {
    let index_usize = usize::try_from(index).map_err(|_| WgpuRenderError::InvalidTextureIndex {
        texture_index: index,
    })?;
    textures
        .get(index_usize)
        .ok_or(WgpuRenderError::MissingTexture {
            texture_index: index,
        })
}

fn legacy_blend(mode: Moc3BlendMode) -> Option<Moc3DrawableBlendMode> {
    if mode.alpha() != AlphaBlendMode::Over {
        return None;
    }
    match mode.color() {
        ColorBlendMode::Normal => Some(Moc3DrawableBlendMode::Normal),
        ColorBlendMode::AddCompatible => Some(Moc3DrawableBlendMode::Additive),
        ColorBlendMode::MultiplyCompatible => Some(Moc3DrawableBlendMode::Multiplicative),
        _ => None,
    }
}

fn validate_size(device: &wgpu::Device, [width, height]: [u32; 2]) -> Result<(), WgpuTextureError> {
    let limit = device.limits().max_texture_dimension_2d;
    if width == 0 || height == 0 || width > limit || height > limit {
        return Err(WgpuTextureError::InvalidTextureSize { width, height });
    }
    Ok(())
}
