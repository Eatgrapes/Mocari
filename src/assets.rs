//! Convenience loaders for complete Cubism model folders.
//!
//! These helpers start from a `.model3.json` path and resolve the files it
//! references relative to that model file. Use [`crate::assets::load_model_runtime`]
//! when the application needs per-frame parameter, motion, or expression updates.
//! Use [`crate::assets::load_model`] for a static default-pose snapshot.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{
    json::{Model3, Physics3, Pose3},
    moc3::{
        Moc3ArtMeshKeyforms, Moc3ArtMeshes, Moc3CanvasInfo, Moc3Deformers, Moc3DrawOrderGroups,
        Moc3DrawableMesh, Moc3Glues, Moc3Ids, Moc3KeyformBindings, Moc3Offscreen,
        Moc3OffscreenInfo, Moc3Parts,
    },
    runtime::ModelRuntime,
};

/// Supplies model-relative assets from a filesystem, resource pack, or memory.
pub trait AssetSource: Sync {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>>;
}

impl<F> AssetSource for F
where
    F: Fn(&Path) -> std::io::Result<Vec<u8>> + Sync,
{
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        self(path)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FileSystemAssets;

impl AssetSource for FileSystemAssets {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        fs::read(path)
    }
}

pub fn load_model_from_source(
    path: impl AsRef<Path>,
    source: &(impl AssetSource + ?Sized),
) -> Result<DefaultModel, AssetLoadError> {
    parse_model(path, source)?.into_default_model()
}

/// Loads a runtime using caller-provided bytes, resolving references relative to `path`.
pub fn load_model_runtime_from_source(
    path: impl AsRef<Path>,
    source: &(impl AssetSource + ?Sized),
) -> Result<RuntimeModel, AssetLoadError> {
    let path = path.as_ref();
    parse_model(path, source)?.into_runtime_model(path.parent().map(Path::to_path_buf))
}

#[derive(Debug, Clone)]
/// A model loaded in its default pose.
///
/// This type is useful for import tools, previews, tests, or renderers that only
/// need the initial mesh data. For animation and interactive parameter changes,
/// use [`RuntimeModel`] instead.
pub struct DefaultModel {
    model: Model3,
    canvas: Moc3CanvasInfo,
    meshes: Vec<Moc3DrawableMesh>,
    offscreens: Vec<Moc3Offscreen>,
    drawable_parents: Vec<Option<usize>>,
    textures: Arc<[DecodedTexture]>,
}

impl DefaultModel {
    pub fn offscreens(&self) -> &[Moc3Offscreen] {
        &self.offscreens
    }
    pub fn drawable_offscreen_parent(&self, index: usize) -> Option<usize> {
        self.drawable_parents.get(index).copied().flatten()
    }

    /// Returns the parsed `.model3.json` data.
    pub fn model(&self) -> &Model3 {
        &self.model
    }

    /// Returns the model canvas information parsed from the `.moc3` file.
    pub fn canvas(&self) -> Moc3CanvasInfo {
        self.canvas
    }

    /// Returns drawable meshes built from the model's default parameter values.
    pub fn meshes(&self) -> &[Moc3DrawableMesh] {
        &self.meshes
    }

    /// Returns decoded RGBA textures in the order referenced by the model file.
    pub fn textures(&self) -> &[DecodedTexture] {
        &self.textures
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// A PNG texture decoded into tightly packed RGBA8 pixels.
///
/// The pixel buffer is arranged row-major with four bytes per pixel:
/// red, green, blue, alpha.
pub struct DecodedTexture {
    width: u32,
    height: u32,
    rgba: Arc<[u8]>,
}

impl DecodedTexture {
    /// Creates a decoded texture from raw RGBA8 data.
    ///
    /// The constructor does not validate that `rgba.len() == width * height * 4`;
    /// callers that build textures manually should keep those values consistent.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        Self {
            width,
            height,
            rgba: rgba.into(),
        }
    }

    /// Returns the texture width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Returns the texture height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Returns the raw RGBA8 pixel data.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

#[derive(Debug, thiserror::Error)]
/// Errors that can occur while loading a complete model from disk.
pub enum AssetLoadError {
    /// A referenced file could not be read.
    #[error("failed to read {path}: {source}")]
    Io {
        /// Path of the file that failed to load.
        path: String,
        /// Original I/O error.
        #[source]
        source: std::io::Error,
    },
    /// A Cubism JSON file was invalid or unsupported.
    #[error("failed to parse model json: {0}")]
    Json(#[source] crate::Error),
    /// The referenced `.moc3` file was invalid or unsupported.
    #[error("failed to parse moc3: {0}")]
    Moc3(#[source] crate::Error),
    /// A referenced texture could not be decoded.
    #[error("failed to decode {path}: {source}")]
    Image {
        /// Path of the image that failed to decode.
        path: String,
        /// Original image decoding error.
        #[source]
        source: image::ImageError,
    },
    /// The supplied model path has no parent directory for resolving assets.
    #[error("path has no parent: {path}")]
    MissingParent {
        /// Path that did not have a parent directory.
        path: String,
    },
    /// Drawable meshes could not be built from the parsed model data.
    #[error("failed to build drawable meshes")]
    DrawableMeshes,
}

/// Loads a model as a static default-pose snapshot.
///
/// The `path` should point to a `.model3.json` file. Mocari reads the referenced
/// `.moc3` file and textures from the same model directory, then builds drawable
/// meshes using the model's default parameter values.
pub fn load_model(path: impl AsRef<Path>) -> Result<DefaultModel, AssetLoadError> {
    load_model_from_source(path, &FileSystemAssets)
}

/// Loads a model into a mutable runtime.
///
/// This is the main entry point for interactive applications. The returned
/// [`RuntimeModel`] keeps decoded textures next to a [`ModelRuntime`], so a render
/// loop can update parameters, apply motions and expressions, call
/// [`ModelRuntime::update_meshes`], and draw the resulting meshes.
pub fn load_model_runtime(path: impl AsRef<Path>) -> Result<RuntimeModel, AssetLoadError> {
    let path = path.as_ref();
    let model_dir = path.parent().map(Path::to_path_buf);
    parse_model(path, &FileSystemAssets)?.into_runtime_model(model_dir)
}

#[derive(Debug, Clone)]
/// A loaded model with mutable runtime state and decoded textures.
pub struct RuntimeModel {
    runtime: ModelRuntime,
    textures: Arc<[DecodedTexture]>,
    model_dir: Option<PathBuf>,
}

impl RuntimeModel {
    /// Returns the immutable runtime state.
    pub fn runtime(&self) -> &ModelRuntime {
        &self.runtime
    }

    /// Returns the mutable runtime state.
    ///
    /// Use this in a frame loop to edit parameters, apply motions or expressions,
    /// and rebuild drawable meshes.
    pub fn runtime_mut(&mut self) -> &mut ModelRuntime {
        &mut self.runtime
    }

    /// Returns decoded textures in the order used by drawable texture indices.
    pub fn textures(&self) -> &[DecodedTexture] {
        &self.textures
    }

    /// Returns the directory that contained the loaded `.model3.json` file.
    pub fn model_dir(&self) -> Option<&Path> {
        self.model_dir.as_deref()
    }
}

struct ParsedModel {
    model: Model3,
    canvas: Moc3CanvasInfo,
    art_meshes: Moc3ArtMeshes,
    art_mesh_keyforms: Moc3ArtMeshKeyforms,
    deformers: Moc3Deformers,
    bindings: Moc3KeyformBindings,
    ids: Moc3Ids,
    offscreen: Moc3OffscreenInfo,
    glues: Moc3Glues,
    parts: Moc3Parts,
    draw_order_groups: Option<Moc3DrawOrderGroups>,
    physics: Option<Physics3>,
    pose: Option<Pose3>,
    textures: Arc<[DecodedTexture]>,
}

impl ParsedModel {
    fn into_default_model(mut self) -> Result<DefaultModel, AssetLoadError> {
        self.pose = None;
        self.physics = None;
        let loaded = self.into_runtime_model(None)?;
        let runtime = loaded.runtime;
        Ok(DefaultModel {
            model: runtime.model().clone(),
            canvas: runtime.canvas(),
            drawable_parents: (0..runtime.meshes().len())
                .map(|index| runtime.drawable_offscreen_parent(index))
                .collect(),
            meshes: runtime.meshes().to_vec(),
            offscreens: runtime.offscreens().to_vec(),
            textures: loaded.textures,
        })
    }

    fn into_runtime_model(
        self,
        model_dir: Option<PathBuf>,
    ) -> Result<RuntimeModel, AssetLoadError> {
        let mut runtime = ModelRuntime::new(
            self.model,
            self.canvas,
            self.art_meshes,
            self.art_mesh_keyforms,
            self.deformers,
            self.bindings,
            self.ids,
            self.offscreen,
            self.glues,
            self.parts,
            self.draw_order_groups,
            self.pose,
        )
        .ok_or(AssetLoadError::DrawableMeshes)?;
        if let Some(physics) = self.physics {
            runtime.set_physics(physics);
        }

        Ok(RuntimeModel {
            runtime,
            textures: self.textures,
            model_dir,
        })
    }
}

fn parse_model(
    path: impl AsRef<Path>,
    source: &(impl AssetSource + ?Sized),
) -> Result<ParsedModel, AssetLoadError> {
    let path = path.as_ref();
    let model_source = read_text(source, path)?;
    let model = Model3::from_json_str(&model_source).map_err(AssetLoadError::Json)?;
    let model_dir = path.parent().ok_or_else(|| AssetLoadError::MissingParent {
        path: path.display().to_string(),
    })?;
    let moc_path = model_dir.join(model.moc());
    let moc = read_bytes(source, &moc_path)?;

    let art_meshes = Moc3ArtMeshes::parse(&moc).map_err(AssetLoadError::Moc3)?;
    let art_mesh_keyforms = Moc3ArtMeshKeyforms::parse(&moc).map_err(AssetLoadError::Moc3)?;
    let deformers = Moc3Deformers::parse(&moc).map_err(AssetLoadError::Moc3)?;
    let bindings = Moc3KeyformBindings::parse(&moc).map_err(AssetLoadError::Moc3)?;
    let ids = Moc3Ids::parse(&moc).map_err(AssetLoadError::Moc3)?;
    let offscreen = Moc3OffscreenInfo::parse(&moc).map_err(AssetLoadError::Moc3)?;
    let glues = Moc3Glues::parse(&moc).map_err(AssetLoadError::Moc3)?;
    let parts = Moc3Parts::parse(&moc).map_err(AssetLoadError::Moc3)?;
    let canvas = Moc3CanvasInfo::parse(&moc).map_err(AssetLoadError::Moc3)?;
    let draw_order_groups = Moc3DrawOrderGroups::parse(&moc).map_err(AssetLoadError::Moc3)?;
    let physics = match model.physics() {
        Some(physics_file) => {
            let physics_source = read_text(source, &model_dir.join(physics_file))?;
            Some(Physics3::from_json_str(&physics_source).map_err(AssetLoadError::Json)?)
        }
        None => None,
    };
    let pose = match model.pose() {
        Some(pose_file) => {
            let pose_source = read_text(source, &model_dir.join(pose_file))?;
            Some(Pose3::from_json_str(&pose_source).map_err(AssetLoadError::Json)?)
        }
        None => None,
    };
    let textures = decode_textures(source, model_dir, model.textures())?.into();

    Ok(ParsedModel {
        model,
        canvas,
        art_meshes,
        art_mesh_keyforms,
        deformers,
        bindings,
        ids,
        offscreen,
        glues,
        parts,
        draw_order_groups,
        physics,
        pose,
        textures,
    })
}

fn read_bytes(
    source: &(impl AssetSource + ?Sized),
    path: &Path,
) -> Result<Vec<u8>, AssetLoadError> {
    source.read(path).map_err(|source| AssetLoadError::Io {
        path: path.display().to_string(),
        source,
    })
}

fn read_text(source: &(impl AssetSource + ?Sized), path: &Path) -> Result<String, AssetLoadError> {
    String::from_utf8(read_bytes(source, path)?).map_err(|error| AssetLoadError::Io {
        path: path.display().to_string(),
        source: std::io::Error::new(std::io::ErrorKind::InvalidData, error),
    })
}

fn decode_textures(
    source: &(impl AssetSource + ?Sized),
    model_dir: &Path,
    textures: &[String],
) -> Result<Vec<DecodedTexture>, AssetLoadError> {
    let decode = |texture: &String| {
        let path = model_dir.join(texture);
        let bytes = read_bytes(source, &path)?;
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).map_err(
            |source| AssetLoadError::Image {
                path: path.display().to_string(),
                source,
            },
        )?;
        let rgba = image.to_rgba8();
        Ok(DecodedTexture::new(
            rgba.width(),
            rgba.height(),
            rgba.into_raw(),
        ))
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(textures.len());
        if workers > 1 {
            return std::thread::scope(|scope| {
                let handles: Vec<_> = textures
                    .chunks(textures.len().div_ceil(workers))
                    .map(|chunk| {
                        scope.spawn(|| chunk.iter().map(&decode).collect::<Result<Vec<_>, _>>())
                    })
                    .collect();
                let mut decoded = Vec::with_capacity(textures.len());
                for handle in handles {
                    decoded.extend(handle.join().map_err(|_| AssetLoadError::Io {
                        path: model_dir.display().to_string(),
                        source: std::io::Error::other("texture decode worker panicked"),
                    })??);
                }
                Ok(decoded)
            });
        }
    }
    textures.iter().map(decode).collect()
}
