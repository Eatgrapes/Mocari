use crate::core::Vector2;

use super::{
    Moc3ArtMeshKeyformInfo, Moc3ArtMeshKeyforms, Moc3ArtMeshes, Moc3Deformers, Moc3DrawableMesh,
    Moc3DrawableVertex, Moc3Glues, Moc3Ids, Moc3KeyformBindings, Moc3OffscreenInfo,
    blend_shapes::{BlendShapeScratch, EvaluatedBlendShapes, add_weighted_positions},
    build_moc3_drawable_mesh,
    compose::ComposedDeformers,
    keyform_bindings::Moc3KeyformSlot,
};

#[derive(Debug, Default, Clone)]
pub(crate) struct Moc3MeshUpdateScratch {
    positions: Vec<Vector2>,
    blend_shapes: BlendShapeScratch,
    parameters: Vec<f32>,
    part_opacities: Vec<f32>,
    dependencies: Vec<Vec<usize>>,
    dirty: Vec<bool>,
    glue_components: Vec<Vec<usize>>,
}

impl Moc3MeshUpdateScratch {
    pub(crate) fn remember_parameters(&mut self, parameters: &[f32], part_opacities: &[f32]) {
        self.parameters.clear();
        self.parameters.extend_from_slice(parameters);
        self.part_opacities.clear();
        self.part_opacities.extend_from_slice(part_opacities);
    }

    pub(crate) fn changed_drawables(&self, count: usize) -> Option<&[bool]> {
        (self.dirty.len() == count).then_some(&self.dirty)
    }
}

pub fn build_moc3_drawable_meshes_for_default_pose(
    art_meshes: &Moc3ArtMeshes,
    art_mesh_keyforms: &Moc3ArtMeshKeyforms,
    deformers: &Moc3Deformers,
    bindings: &Moc3KeyformBindings,
) -> Option<Vec<Moc3DrawableMesh>> {
    build_moc3_drawable_meshes_with_parameters(
        art_meshes,
        art_mesh_keyforms,
        deformers,
        bindings,
        bindings.parameter_default_values(),
    )
}

pub fn build_moc3_drawable_meshes_with_parameters(
    art_meshes: &Moc3ArtMeshes,
    art_mesh_keyforms: &Moc3ArtMeshKeyforms,
    deformers: &Moc3Deformers,
    bindings: &Moc3KeyformBindings,
    parameter_values: &[f32],
) -> Option<Vec<Moc3DrawableMesh>> {
    let mut scratch = BlendShapeScratch::default();
    let blend_shapes = bindings.evaluate_blend_shapes(parameter_values, &mut scratch)?;
    let composed = deformers.compose(bindings, parameter_values, &blend_shapes)?;
    let mut meshes = Vec::with_capacity(art_meshes.meshes().len());
    for art_mesh_index in 0..art_meshes.meshes().len() {
        meshes.push(build_moc3_drawable_mesh_for_pose(
            art_meshes,
            art_mesh_keyforms,
            &composed,
            &blend_shapes,
            bindings,
            parameter_values,
            art_mesh_index,
        )?);
    }

    Some(meshes)
}

pub fn build_moc3_drawable_meshes_for_default_pose_with_offscreen_state(
    art_meshes: &Moc3ArtMeshes,
    art_mesh_keyforms: &Moc3ArtMeshKeyforms,
    deformers: &Moc3Deformers,
    bindings: &Moc3KeyformBindings,
    ids: &Moc3Ids,
    offscreen: &Moc3OffscreenInfo,
) -> Option<Vec<Moc3DrawableMesh>> {
    build_moc3_drawable_meshes_with_parameters_and_offscreen_state(
        art_meshes,
        art_mesh_keyforms,
        deformers,
        bindings,
        ids,
        offscreen,
        bindings.parameter_default_values(),
    )
}

pub fn build_moc3_drawable_meshes_with_parameters_and_offscreen_state(
    art_meshes: &Moc3ArtMeshes,
    art_mesh_keyforms: &Moc3ArtMeshKeyforms,
    deformers: &Moc3Deformers,
    bindings: &Moc3KeyformBindings,
    ids: &Moc3Ids,
    offscreen: &Moc3OffscreenInfo,
    parameter_values: &[f32],
) -> Option<Vec<Moc3DrawableMesh>> {
    build_moc3_drawable_meshes_with_parameters_offscreen_and_part_opacities(
        art_meshes,
        art_mesh_keyforms,
        deformers,
        bindings,
        ids,
        offscreen,
        parameter_values,
        &[],
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_moc3_drawable_meshes_with_parameters_offscreen_and_part_opacities(
    art_meshes: &Moc3ArtMeshes,
    art_mesh_keyforms: &Moc3ArtMeshKeyforms,
    deformers: &Moc3Deformers,
    bindings: &Moc3KeyformBindings,
    _ids: &Moc3Ids,
    offscreen: &Moc3OffscreenInfo,
    parameter_values: &[f32],
    drawable_part_opacities: &[f32],
) -> Option<Vec<Moc3DrawableMesh>> {
    let mut meshes = build_moc3_drawable_meshes_with_parameters(
        art_meshes,
        art_mesh_keyforms,
        deformers,
        bindings,
        parameter_values,
    )?;

    for (drawable_index, part_opacity) in drawable_part_opacities.iter().copied().enumerate() {
        let mesh = meshes.get_mut(drawable_index)?;
        mesh.set_opacity(mesh.opacity() * part_opacity);
    }

    for (index, mesh) in meshes.iter_mut().enumerate() {
        if let Some(mode) = offscreen.drawable_blend_mode(index) {
            mesh.set_composite_blend_mode(mode);
        }
    }

    Some(meshes)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn update_moc3_drawable_meshes_with_parameters_offscreen_and_part_opacities(
    meshes: &mut [Moc3DrawableMesh],
    scratch: &mut Moc3MeshUpdateScratch,
    art_meshes: &Moc3ArtMeshes,
    art_mesh_keyforms: &Moc3ArtMeshKeyforms,
    deformers: &Moc3Deformers,
    bindings: &Moc3KeyformBindings,
    _ids: &Moc3Ids,
    offscreen: &Moc3OffscreenInfo,
    glues: &Moc3Glues,
    parameter_values: &[f32],
    drawable_part_opacities: &[f32],
) -> Option<()> {
    if meshes.len() != art_meshes.meshes().len() {
        return None;
    }

    if scratch.dependencies.len() != meshes.len() {
        scratch.dependencies.clear();
        for index in 0..meshes.len() {
            let mut dependencies = Vec::new();
            bindings.add_band_parameters(
                art_meshes.art_mesh_keyform_binding_band_index(index)?,
                &mut dependencies,
            );
            deformers.add_parameter_dependencies(
                art_meshes.art_mesh_parent_deformer_index(index)?,
                bindings,
                &mut dependencies,
            )?;
            dependencies.extend(bindings.blend_shape_parameters());
            dependencies.sort_unstable();
            dependencies.dedup();
            scratch.dependencies.push(dependencies);
        }
        scratch.glue_components =
            glues.connect_dependencies(bindings, &mut scratch.dependencies)?;
    }
    scratch.dirty.resize(meshes.len(), true);
    for (index, dirty) in scratch.dirty.iter_mut().enumerate() {
        *dirty = scratch.parameters.len() != parameter_values.len()
            || scratch.part_opacities.get(index) != drawable_part_opacities.get(index)
            || scratch.dependencies[index].iter().any(|&parameter| {
                scratch.parameters.get(parameter) != parameter_values.get(parameter)
            });
    }
    for component in &scratch.glue_components {
        if component.iter().any(|&index| scratch.dirty[index]) {
            for &index in component {
                scratch.dirty[index] = true;
            }
        }
    }
    if scratch.dirty.iter().any(|&dirty| dirty) {
        let blend_shapes =
            bindings.evaluate_blend_shapes(parameter_values, &mut scratch.blend_shapes)?;
        let composed = deformers.compose(bindings, parameter_values, &blend_shapes)?;
        for (index, mesh) in meshes.iter_mut().enumerate() {
            if !scratch.dirty[index] {
                continue;
            }
            update_moc3_drawable_mesh_for_pose(
                mesh,
                &mut scratch.positions,
                art_meshes,
                art_mesh_keyforms,
                &composed,
                &blend_shapes,
                bindings,
                parameter_values,
                index,
            )?;
            mesh.set_opacity(
                mesh.opacity() * drawable_part_opacities.get(index).copied().unwrap_or(1.0),
            );
            if let Some(mode) = offscreen.drawable_blend_mode(index) {
                mesh.set_composite_blend_mode(mode);
            }
        }
    }
    scratch.remember_parameters(parameter_values, drawable_part_opacities);

    Some(())
}

#[allow(clippy::too_many_arguments)]
fn build_moc3_drawable_mesh_for_pose(
    art_meshes: &Moc3ArtMeshes,
    art_mesh_keyforms: &Moc3ArtMeshKeyforms,
    composed: &ComposedDeformers,
    blend_shapes: &EvaluatedBlendShapes<'_>,
    bindings: &Moc3KeyformBindings,
    parameter_values: &[f32],
    art_mesh_index: usize,
) -> Option<Moc3DrawableMesh> {
    let keyform_count = art_mesh_keyforms.art_mesh_keyforms(art_mesh_index)?.len();
    let slots = bindings.keyform_slots(
        art_meshes.art_mesh_keyform_binding_band_index(art_mesh_index)?,
        keyform_count,
        parameter_values,
    )?;
    let base_local_keyform_index = slots.first().map_or(0, |slot| slot.local_index);
    let mut mesh = build_moc3_drawable_mesh(
        art_meshes,
        art_mesh_keyforms,
        art_mesh_index,
        base_local_keyform_index,
    )?;
    let parent_deformer_index = art_meshes.art_mesh_parent_deformer_index(art_mesh_index)?;
    if slots.is_empty() || !composed.is_active(parent_deformer_index) {
        mesh.set_opacity(0.0);
        mesh.set_draw_order(0.0);
        for vertex in mesh.vertices_mut() {
            *vertex = Moc3DrawableVertex::new([0.0, 0.0], vertex.uv());
        }
        return Some(mesh);
    }
    let opacity = interpolate_art_mesh_opacity(art_mesh_keyforms, art_mesh_index, &slots)?
        * composed.deformer_opacity(parent_deformer_index);
    let draw_order = interpolate_art_mesh_draw_order(art_mesh_keyforms, art_mesh_index, &slots)?;
    let multiply_color =
        interpolate_art_mesh_color(art_mesh_keyforms, art_mesh_index, &slots, |k| {
            k.multiply_color()
        })?;
    let screen_color =
        interpolate_art_mesh_color(art_mesh_keyforms, art_mesh_index, &slots, |k| {
            k.screen_color()
        })?;
    let (parent_multiply_color, parent_screen_color) =
        composed.deformer_colors(parent_deformer_index);
    let multiply_color = combine_multiply_color(multiply_color, parent_multiply_color);
    let screen_color = combine_screen_color(screen_color, parent_screen_color);
    let mut positions = interpolate_art_mesh_positions(art_mesh_keyforms, art_mesh_index, &slots)?;
    apply_art_mesh_blend_shapes(
        art_mesh_keyforms,
        blend_shapes,
        art_mesh_index,
        &mut positions,
    )?;

    composed.transform_vertices(parent_deformer_index, &mut positions)?;

    let vertices = mesh
        .vertices()
        .iter()
        .zip(positions)
        .map(|(vertex, position)| {
            Moc3DrawableVertex::new([position.x(), -position.y()], vertex.uv())
        })
        .collect();

    let mut mesh = Moc3DrawableMesh::from_parts_with_render_order(
        mesh.texture_index(),
        mesh.drawable_flags(),
        opacity,
        draw_order,
        mesh.render_order(),
        vertices,
        mesh.indices().to_vec(),
        mesh.masks().to_vec(),
    );
    mesh.set_multiply_color(multiply_color);
    mesh.set_screen_color(screen_color);
    Some(mesh)
}

#[allow(clippy::too_many_arguments)]
fn update_moc3_drawable_mesh_for_pose(
    mesh: &mut Moc3DrawableMesh,
    positions: &mut Vec<Vector2>,
    art_meshes: &Moc3ArtMeshes,
    art_mesh_keyforms: &Moc3ArtMeshKeyforms,
    composed: &ComposedDeformers,
    blend_shapes: &EvaluatedBlendShapes<'_>,
    bindings: &Moc3KeyformBindings,
    parameter_values: &[f32],
    art_mesh_index: usize,
) -> Option<()> {
    let keyform_count = art_mesh_keyforms.art_mesh_keyforms(art_mesh_index)?.len();
    let slots = bindings.keyform_slots(
        art_meshes.art_mesh_keyform_binding_band_index(art_mesh_index)?,
        keyform_count,
        parameter_values,
    )?;
    let parent_deformer_index = art_meshes.art_mesh_parent_deformer_index(art_mesh_index)?;
    if slots.is_empty() || !composed.is_active(parent_deformer_index) {
        mesh.set_opacity(0.0);
        return Some(());
    }
    let opacity = interpolate_art_mesh_opacity(art_mesh_keyforms, art_mesh_index, &slots)?
        * composed.deformer_opacity(parent_deformer_index);
    let draw_order = interpolate_art_mesh_draw_order(art_mesh_keyforms, art_mesh_index, &slots)?;
    let multiply_color =
        interpolate_art_mesh_color(art_mesh_keyforms, art_mesh_index, &slots, |k| {
            k.multiply_color()
        })?;
    let screen_color =
        interpolate_art_mesh_color(art_mesh_keyforms, art_mesh_index, &slots, |k| {
            k.screen_color()
        })?;
    let (parent_multiply_color, parent_screen_color) =
        composed.deformer_colors(parent_deformer_index);
    let multiply_color = combine_multiply_color(multiply_color, parent_multiply_color);
    let screen_color = combine_screen_color(screen_color, parent_screen_color);
    interpolate_art_mesh_positions_into(art_mesh_keyforms, art_mesh_index, &slots, positions)?;
    apply_art_mesh_blend_shapes(art_mesh_keyforms, blend_shapes, art_mesh_index, positions)?;
    composed.transform_vertices(parent_deformer_index, positions)?;

    if mesh.vertices().len() != positions.len() {
        return None;
    }
    for (vertex, position) in mesh.vertices_mut().iter_mut().zip(positions.iter()) {
        let uv = vertex.uv();
        *vertex = Moc3DrawableVertex::new([position.x(), -position.y()], uv);
    }

    mesh.set_opacity(opacity);
    mesh.set_draw_order(draw_order);
    mesh.set_render_order(art_meshes.art_mesh_render_order(art_mesh_index)?);
    mesh.set_multiply_color(multiply_color);
    mesh.set_screen_color(screen_color);
    Some(())
}

fn apply_art_mesh_blend_shapes(
    keyforms: &Moc3ArtMeshKeyforms,
    blend_shapes: &EvaluatedBlendShapes<'_>,
    mesh_index: usize,
    positions: &mut [Vector2],
) -> Option<()> {
    blend_shapes.for_each_art_mesh_keyform(mesh_index, |keyform, weight| {
        let deltas = keyforms.blend_shape_positions(mesh_index, keyform)?;
        add_weighted_positions(positions, deltas, weight)
    })
}

fn combine_multiply_color(local: [f32; 3], parent: [f32; 3]) -> [f32; 3] {
    [
        clamp01(local[0] * parent[0]),
        clamp01(local[1] * parent[1]),
        clamp01(local[2] * parent[2]),
    ]
}

fn combine_screen_color(local: [f32; 3], parent: [f32; 3]) -> [f32; 3] {
    [
        clamp01(local[0] + parent[0] - local[0] * parent[0]),
        clamp01(local[1] + parent[1] - local[1] * parent[1]),
        clamp01(local[2] + parent[2] - local[2] * parent[2]),
    ]
}

fn clamp01(value: f32) -> f32 {
    value.clamp(0.0, 1.0)
}

fn interpolate_art_mesh_color(
    keyforms: &Moc3ArtMeshKeyforms,
    art_mesh_index: usize,
    slots: &[Moc3KeyformSlot],
    channels: impl Fn(Moc3ArtMeshKeyformInfo) -> [f32; 3],
) -> Option<[f32; 3]> {
    let keyforms = keyforms.art_mesh_keyforms(art_mesh_index)?;
    let mut color = [0.0f32; 3];
    for slot in slots {
        let value = channels(*keyforms.get(slot.local_index)?);
        for (acc, channel) in color.iter_mut().zip(value) {
            *acc += channel * slot.weight;
        }
    }
    Some(color)
}

fn interpolate_art_mesh_positions(
    keyforms: &Moc3ArtMeshKeyforms,
    art_mesh_index: usize,
    slots: &[Moc3KeyformSlot],
) -> Option<Vec<Vector2>> {
    let mut out = Vec::new();
    interpolate_art_mesh_positions_into(keyforms, art_mesh_index, slots, &mut out)?;
    Some(out)
}

fn interpolate_art_mesh_positions_into(
    keyforms: &Moc3ArtMeshKeyforms,
    art_mesh_index: usize,
    slots: &[Moc3KeyformSlot],
    out: &mut Vec<Vector2>,
) -> Option<()> {
    let first = keyforms.art_mesh_keyform_positions(art_mesh_index, slots.first()?.local_index)?;
    out.clear();
    out.resize(first.len().checked_div(2)?, Vector2::default());

    for slot in slots {
        let positions = keyforms.art_mesh_keyform_positions(art_mesh_index, slot.local_index)?;
        if positions.len() != first.len() || positions.len() % 2 != 0 {
            return None;
        }
        add_weighted_positions(out, positions, slot.weight)?;
    }

    Some(())
}

fn interpolate_art_mesh_opacity(
    keyforms: &Moc3ArtMeshKeyforms,
    art_mesh_index: usize,
    slots: &[Moc3KeyformSlot],
) -> Option<f32> {
    interpolate_art_mesh_scalar(keyforms, art_mesh_index, slots, |keyform| keyform.opacity())
}

fn interpolate_art_mesh_draw_order(
    keyforms: &Moc3ArtMeshKeyforms,
    art_mesh_index: usize,
    slots: &[Moc3KeyformSlot],
) -> Option<f32> {
    interpolate_art_mesh_scalar(keyforms, art_mesh_index, slots, |keyform| {
        keyform.draw_order()
    })
}

fn interpolate_art_mesh_scalar(
    keyforms: &Moc3ArtMeshKeyforms,
    art_mesh_index: usize,
    slots: &[Moc3KeyformSlot],
    value: impl Fn(Moc3ArtMeshKeyformInfo) -> f32,
) -> Option<f32> {
    let keyforms = keyforms.art_mesh_keyforms(art_mesh_index)?;
    let mut out = 0.0f32;
    for slot in slots {
        out += value(*keyforms.get(slot.local_index)?) * slot.weight;
    }
    Some(out)
}
