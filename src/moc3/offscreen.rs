use super::{
    Moc3BlendMode, Moc3CountInfo, Moc3Header, Moc3KeyformBindings, Moc3Parts, Moc3SectionOffsets,
    Moc3Version,
    blend_shapes::{BlendShapeScratch, EvaluatedBlendShapes},
    parse::{
        hierarchy_order, invalid_moc3, read_color_channels, read_f32_section, read_i32_section,
        read_u8_section, to_usize,
    },
};
use crate::Result;

const PART_PARENT_INDICES: usize = 9;
const DRAWABLE_PARENT_PART_INDICES: usize = 39;
const MASK_INDICES: usize = 80;
const PART_OFFSCREEN_INDICES: usize = 149;
const DRAWABLE_BLEND_MODES: usize = 153;
const OFFSCREEN_OWNER_INDICES: usize = 155;
const OFFSCREEN_FLAGS: usize = 156;
const OFFSCREEN_BLEND_MODES: usize = 157;
const OFFSCREEN_MASK_BEGINS: usize = 158;
const OFFSCREEN_MASK_COUNTS: usize = 159;
const PART_KEYFORM_OFFSCREEN_INDICES: usize = 160;
const KEYFORM_OPACITIES: usize = 161;
const KEYFORM_MULTIPLY_INDICES: usize = 162;
const KEYFORM_SCREEN_INDICES: usize = 163;

#[derive(Debug, Clone, PartialEq)]
struct OffscreenKeyform {
    opacity: f32,
    multiply: [f32; 3],
    screen: [f32; 3],
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Moc3OffscreenScratch {
    blend_shapes: BlendShapeScratch,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Moc3Offscreen {
    owner_part: usize,
    parent: Option<usize>,
    blend_mode: Moc3BlendMode,
    masks: Vec<i32>,
    inverted_mask: bool,
    pub(crate) opacity: f32,
    pub(crate) render_order: i32,
    multiply: [f32; 3],
    screen: [f32; 3],
}

impl Moc3Offscreen {
    pub fn owner_part(&self) -> usize {
        self.owner_part
    }
    pub fn parent(&self) -> Option<usize> {
        self.parent
    }
    pub fn blend_mode(&self) -> Moc3BlendMode {
        self.blend_mode
    }
    pub fn masks(&self) -> &[i32] {
        &self.masks
    }
    pub fn is_inverted_mask(&self) -> bool {
        self.inverted_mask
    }
    pub fn opacity(&self) -> f32 {
        self.opacity
    }
    pub fn render_order(&self) -> i32 {
        self.render_order
    }
    pub fn multiply_color(&self) -> [f32; 3] {
        self.multiply
    }
    pub fn screen_color(&self) -> [f32; 3] {
        self.screen
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Moc3OffscreenInfo {
    part_parent_indices: Vec<i32>,
    drawable_parent_part_indices: Vec<i32>,
    part_offscreen_indices: Vec<i32>,
    offscreen_owner_part_indices: Vec<i32>,
    drawable_blend_modes: Vec<Moc3BlendMode>,
    drawable_parents: Vec<Option<usize>>,
    nodes: Vec<Moc3Offscreen>,
    part_keyforms: Vec<i32>,
    keyforms: Vec<OffscreenKeyform>,
}

// Parsed keyforms reject non-finite values, preserving reflexive equality.
impl Eq for Moc3OffscreenInfo {}

impl Moc3OffscreenInfo {
    #[cfg(test)]
    pub(crate) fn from_parts(
        part_parent_indices: Vec<i32>,
        drawable_parent_part_indices: Vec<i32>,
        part_offscreen_indices: Vec<i32>,
        offscreen_owner_part_indices: Vec<i32>,
    ) -> Self {
        Self {
            drawable_parents: vec![None; drawable_parent_part_indices.len()],
            part_parent_indices,
            drawable_parent_part_indices,
            part_offscreen_indices,
            offscreen_owner_part_indices,
            ..Self::default()
        }
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let header = Moc3Header::parse(bytes)?;
        let offsets = Moc3SectionOffsets::parse(bytes)?;
        let counts = Moc3CountInfo::parse(bytes)?;
        let read =
            |slot, count| read_i32_section(bytes, &offsets, slot, count, header.endianness());
        let part_count = to_usize(counts.parts(), "part count")?;
        let drawable_count = to_usize(counts.art_meshes(), "art mesh count")?;
        let part_parent_indices = read(PART_PARENT_INDICES, part_count)?;
        let order = hierarchy_order(&part_parent_indices)
            .ok_or_else(|| invalid_moc3("invalid part hierarchy"))?;
        let drawable_parent_part_indices = read(DRAWABLE_PARENT_PART_INDICES, drawable_count)?;
        let modern = header.version() == Moc3Version::V5_3_0;
        let part_offscreen_indices = if modern {
            read(PART_OFFSCREEN_INDICES, part_count)?
        } else {
            vec![-1; part_count]
        };
        let offscreen_count = to_usize(counts.offscreens(), "offscreen count")?;
        let owners = if modern {
            read(OFFSCREEN_OWNER_INDICES, offscreen_count)?
        } else {
            Vec::new()
        };
        let mut part_context = vec![None; part_count];
        let mut parents = vec![None; offscreen_count];
        for part in order {
            let parent = usize::try_from(part_parent_indices[part])
                .ok()
                .and_then(|parent| part_context[parent]);
            if let Ok(offscreen) = usize::try_from(part_offscreen_indices[part]) {
                if owners.get(offscreen).copied() != Some(part as i32) {
                    return Err(invalid_moc3("offscreen owner mismatch"));
                }
                parents[offscreen] = parent;
                part_context[part] = Some(offscreen);
            } else {
                part_context[part] = parent;
            }
        }
        let drawable_parents = drawable_parent_part_indices
            .iter()
            .map(|&part| {
                if part < 0 {
                    Ok(None)
                } else {
                    part_context
                        .get(part as usize)
                        .copied()
                        .ok_or_else(|| invalid_moc3("invalid drawable parent"))
                }
            })
            .collect::<Result<Vec<_>>>()?;
        let mut result = Self {
            part_parent_indices,
            drawable_parent_part_indices,
            part_offscreen_indices,
            offscreen_owner_part_indices: owners,
            drawable_parents,
            ..Self::default()
        };
        if !modern {
            return Ok(result);
        }
        let decode_blend = |raw| {
            Moc3BlendMode::from_raw(raw)
                .ok_or_else(|| invalid_moc3("unsupported composite blend mode"))
        };
        result.drawable_blend_modes = read(DRAWABLE_BLEND_MODES, drawable_count)?
            .into_iter()
            .map(decode_blend)
            .collect::<Result<_>>()?;
        let modes = read(OFFSCREEN_BLEND_MODES, offscreen_count)?;
        let flags = read_u8_section(bytes, &offsets, OFFSCREEN_FLAGS, offscreen_count)?;
        let mask_begins = read(OFFSCREEN_MASK_BEGINS, offscreen_count)?;
        let mask_counts = read(OFFSCREEN_MASK_COUNTS, offscreen_count)?;
        let masks = read(MASK_INDICES, counts.drawable_masks() as usize)?;
        for (index, parent) in parents.into_iter().enumerate() {
            let owner = usize::try_from(result.offscreen_owner_part_indices[index])
                .ok()
                .filter(|&owner| owner < part_count)
                .ok_or_else(|| invalid_moc3("invalid offscreen owner"))?;
            if result.part_offscreen_indices[owner] != index as i32 {
                return Err(invalid_moc3("unreferenced offscreen owner"));
            }
            let begin = usize::try_from(mask_begins[index])
                .map_err(|_| invalid_moc3("invalid offscreen mask begin"))?;
            let count = usize::try_from(mask_counts[index])
                .map_err(|_| invalid_moc3("invalid offscreen mask count"))?;
            let end = begin
                .checked_add(count)
                .ok_or_else(|| invalid_moc3("offscreen mask range overflow"))?;
            let masks = masks
                .get(begin..end)
                .ok_or_else(|| invalid_moc3("offscreen masks outside table"))?
                .to_vec();
            if masks
                .iter()
                .any(|&index| index < 0 || index as usize >= drawable_count)
            {
                return Err(invalid_moc3("invalid offscreen mask drawable"));
            }
            result.nodes.push(Moc3Offscreen {
                owner_part: owner,
                parent,
                blend_mode: decode_blend(modes[index])?,
                masks,
                inverted_mask: flags[index] & 8 != 0,
                opacity: 1.0,
                render_order: index as i32,
                multiply: [1.0; 3],
                screen: [0.0; 3],
            });
        }
        result.part_keyforms = read(
            PART_KEYFORM_OFFSCREEN_INDICES,
            counts.part_keyforms() as usize,
        )?;
        let keyform_count = counts.offscreen_keyforms() as usize;
        let opacity = read_f32_section(
            bytes,
            &offsets,
            KEYFORM_OPACITIES,
            keyform_count,
            header.endianness(),
        )?;
        let multiply_indices = read(KEYFORM_MULTIPLY_INDICES, keyform_count)?;
        let screen_indices = read(KEYFORM_SCREEN_INDICES, keyform_count)?;
        let multiply = read_color_channels(
            bytes,
            &offsets,
            [108, 109, 110],
            counts.keyform_multiply_colors() as usize,
            header.endianness(),
            1.0,
        )?;
        let screen = read_color_channels(
            bytes,
            &offsets,
            [111, 112, 113],
            counts.keyform_screen_colors() as usize,
            header.endianness(),
            0.0,
        )?;
        for index in 0..keyform_count {
            let color = |channels: &[Vec<f32>; 3], raw: i32, default| -> Result<[f32; 3]> {
                if raw < 0 {
                    return Ok([default; 3]);
                }
                let read = |channel: usize| {
                    channels[channel]
                        .get(raw as usize)
                        .copied()
                        .ok_or_else(|| invalid_moc3("offscreen color outside table"))
                };
                Ok([read(0)?, read(1)?, read(2)?])
            };
            let keyform = OffscreenKeyform {
                opacity: opacity[index],
                multiply: color(&multiply, multiply_indices[index], 1.0)?,
                screen: color(&screen, screen_indices[index], 0.0)?,
            };
            if !keyform.opacity.is_finite()
                || keyform
                    .multiply
                    .iter()
                    .chain(&keyform.screen)
                    .any(|v| !v.is_finite())
            {
                return Err(invalid_moc3("non-finite offscreen keyform"));
            }
            result.keyforms.push(keyform);
        }
        Ok(result)
    }

    pub fn offscreen_count(&self) -> usize {
        self.offscreen_owner_part_indices.len()
    }
    pub fn part_offscreen_index(&self, index: usize) -> Option<i32> {
        self.part_offscreen_indices.get(index).copied()
    }
    pub fn part_offscreen_indices(&self) -> &[i32] {
        &self.part_offscreen_indices
    }
    pub fn offscreen_owner_part_index(&self, index: usize) -> Option<i32> {
        self.offscreen_owner_part_indices.get(index).copied()
    }
    pub fn drawable_parent_part_index(&self, index: usize) -> Option<i32> {
        self.drawable_parent_part_indices.get(index).copied()
    }
    pub fn drawable_offscreen_parent(&self, index: usize) -> Option<usize> {
        self.drawable_parents.get(index).copied().flatten()
    }
    pub fn drawable_blend_mode(&self, index: usize) -> Option<Moc3BlendMode> {
        self.drawable_blend_modes.get(index).copied()
    }
    pub(crate) fn initial_nodes(&self) -> Vec<Moc3Offscreen> {
        self.nodes.clone()
    }

    pub(crate) fn update(
        &self,
        nodes: &mut [Moc3Offscreen],
        scratch: &mut Moc3OffscreenScratch,
        parts: &Moc3Parts,
        bindings: &Moc3KeyformBindings,
        values: &[f32],
    ) -> Option<()> {
        if nodes.is_empty() {
            return Some(());
        }
        let shapes = bindings.evaluate_blend_shapes(values, &mut scratch.blend_shapes)?;
        for (index, node) in nodes.iter_mut().enumerate() {
            let weights = parts.keyform_weights(node.owner_part, bindings, values)?;
            node.opacity = 0.0;
            node.multiply = [0.0; 3];
            node.screen = [0.0; 3];
            for (part_keyform, weight) in weights {
                let keyform = usize::try_from(*self.part_keyforms.get(part_keyform)?).ok()?;
                self.add_keyform(node, keyform, weight)?;
            }
            self.apply_blend_shapes(node, index, &shapes)?;
            node.opacity = node.opacity.clamp(0.0, 1.0);
            for color in node.multiply.iter_mut().chain(&mut node.screen) {
                *color = color.clamp(0.0, 1.0);
            }
        }
        Some(())
    }

    fn add_keyform(&self, node: &mut Moc3Offscreen, index: usize, weight: f32) -> Option<()> {
        let keyform = self.keyforms.get(index)?;
        node.opacity += keyform.opacity * weight;
        for channel in 0..3 {
            node.multiply[channel] += keyform.multiply[channel] * weight;
            node.screen[channel] += keyform.screen[channel] * weight;
        }
        Some(())
    }

    fn apply_blend_shapes(
        &self,
        node: &mut Moc3Offscreen,
        index: usize,
        shapes: &EvaluatedBlendShapes<'_>,
    ) -> Option<()> {
        shapes.for_each_offscreen_keyform(index, |keyform, weight| {
            self.add_keyform(node, keyform, weight)
        })
    }
}
