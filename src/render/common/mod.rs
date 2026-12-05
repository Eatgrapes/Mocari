//! Backend-neutral rendering helpers.
//!
//! This module converts runtime drawable meshes into renderer-friendly data:
//! sorted draw indices, packed vertices, packed indices, and clipping-mask plans.
//! Use it when writing your own renderer instead of the built-in `wgpu` backend.

mod clipping;
mod vertex;

pub use clipping::{
    ClippingContext, ClippingLayout, ClippingLayoutError, ClippingPlan, ClippingRect, DrawableInfo,
    MaskChannel, MaskLayoutMode, draw_order_indices, pack_clipping_layouts,
};
#[cfg(feature = "wgpu")]
pub(crate) use clipping::{clipping_matrices, draw_order_indices_from};
pub use vertex::{
    DrawableVertex, encode_indices, encode_vertices, encode_vertices_from_drawable,
    vertex_from_drawable_vertex, vertices_from_drawable,
};
