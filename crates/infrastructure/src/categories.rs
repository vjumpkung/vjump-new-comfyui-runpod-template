//! Model destinations from ComfyUI's YAML and the models directory (FR-BE-DL-9).

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use application::acquisition::{AdapterFailure, Destination, PortFuture};
use domain::{
    acquisition::{Category, FailureCode},
    shared::RelativePath,
};

const COMMON: &[&str] = &[
    "checkpoints",
    "diffusion_models",
    "unet",
    "loras",
    "vae",
    "text_encoders",
    "clip",
    "clip_vision",
    "controlnet",
    "upscale_models",
    "embeddings",
];

// The models directories made by docker/start.sh (FR-START-2).
const LEGACY: &str =
    "+    LLM RMBG animatediff_models animatediff_motion_lora audio_encoders background_removal
    blip checkpoints clip clip_vision configs controlnet detection diffusers diffusion_models
    embeddings facedetection facerestore_models facexlib frame_interpolation geometry_estimation
    gligen grounding-dino hf_cache_dir hypernetworks inpaint insightface ipadapter
    latent_upscale_models loras mmdets model_patches nsfw_detector omnivoice onnx optical_flow
    photomaker pulid reactor rembg reswapper sam2 sams style_models text_encoders ultralytics
    unet upscale_models vae vae_approx yolo ckpts";

/// A selectable category and its resolved folder.
#[derive(Debug, PartialEq, Eq)]
pub struct CategoryDirectory {
    pub name: String,
    pub dir: PathBuf,
    pub common: bool,
}

/// Why a category could not be used for a download.
#[derive(Debug, thiserror::Error)]
pub enum CategoryMapError {
    #[error("the category folder is outside its configured root or has an unsafe path")]
    UnsafePath,
    #[error("the category path is not a directory")]
    NotDirectory,
    #[error("the category directory could not be accessed")]
    Io,
}

/// The operator's model-folder configuration, reloaded after changes to the YAML file.
#[derive(Clone)]
pub struct CategoryMap {
    inner: Arc<Inner>,
}

struct Inner {
    comfy_path: PathBuf,
    resource_path: PathBuf,
    yaml: Mutex<YamlMap>,
}

#[derive(Default)]
struct YamlMap {
    modified: Option<SystemTime>,
    targets: BTreeMap<String, Target>,
}

struct Target {
    base: PathBuf,
    relative: Option<PathBuf>,
}

impl CategoryMap {
    /// Resolves the existing target configuration without making directories.
    pub async fn location(&self, category: &Category) -> Result<PathBuf, CategoryMapError> {
        let inner = Arc::clone(&self.inner);
        let name = category.as_str().to_owned();
        tokio::task::spawn_blocking(move || inner.resolve(&inner.yaml(), &name))
            .await
            .map_err(|_| CategoryMapError::Io)?
    }

    pub fn new(comfy_path: &Path, resource_path: &Path) -> Self {
        Self {
            inner: Arc::new(Inner {
                comfy_path: comfy_path.to_owned(),
                resource_path: resource_path.to_owned(),
                yaml: Mutex::default(),
            }),
        }
    }

    /// Returns the union of the YAML keys, legacy folders, and existing models folders.
    pub async fn list(&self) -> Vec<CategoryDirectory> {
        let inner = Arc::clone(&self.inner);
        tokio::task::spawn_blocking(move || inner.list())
            .await
            .unwrap_or_default()
    }

    /// Ensures that a category's directory exists and returns its resolved location.
    pub async fn destination(&self, category: &Category) -> Result<PathBuf, CategoryMapError> {
        let inner = Arc::clone(&self.inner);
        let category = category.as_str().to_owned();
        tokio::task::spawn_blocking(move || {
            let yaml = inner.yaml();
            let target = inner.resolve(&yaml, &category)?;
            fs::create_dir_all(&target).map_err(|_| CategoryMapError::Io)?;
            inner.resolve(&yaml, &category)
        })
        .await
        .map_err(|_| CategoryMapError::Io)?
    }
}

impl Destination for CategoryMap {
    fn directory<'a>(
        &'a self,
        category: &'a Category,
    ) -> PortFuture<'a, Result<PathBuf, AdapterFailure>> {
        Box::pin(async move {
            self.destination(category).await.map_err(|error| {
                AdapterFailure::permanent(match error {
                    CategoryMapError::UnsafePath => FailureCode::Forbidden,
                    CategoryMapError::NotDirectory | CategoryMapError::Io => FailureCode::Engine,
                })
            })
        })
    }
}

impl Inner {
    fn yaml(&self) -> std::sync::MutexGuard<'_, YamlMap> {
        let mut yaml = self
            .yaml
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let path = self.comfy_path.join("extra_model_paths.yaml");
        let modified = fs::metadata(&path).and_then(|meta| meta.modified()).ok();
        if yaml.modified != modified {
            yaml.modified = modified;
            yaml.targets = modified
                .and_then(|_| {
                    let root = fs::canonicalize(&self.comfy_path).ok()?;
                    let path = fs::canonicalize(path).ok()?;
                    if !path.starts_with(root) || !path.is_file() {
                        return None;
                    }
                    let input = fs::read(path).ok()?;
                    parse_yaml(&input, &self.comfy_path)
                })
                .unwrap_or_default();
        }
        yaml
    }

    fn resolve(&self, yaml: &YamlMap, name: &str) -> Result<PathBuf, CategoryMapError> {
        let (base, relative) = match yaml.targets.get(name) {
            Some(target) => (
                target.base.as_path(),
                target
                    .relative
                    .as_deref()
                    .ok_or(CategoryMapError::UnsafePath)?,
            ),
            None => (self.resource_path.as_path(), Path::new(name)),
        };
        resolve_under(base, relative)
    }

    fn list(&self) -> Vec<CategoryDirectory> {
        let yaml = self.yaml();
        let mut rest: BTreeSet<_> = LEGACY.split_whitespace().map(str::to_owned).collect();
        rest.extend(yaml.targets.keys().cloned());
        if let Ok(entries) = fs::read_dir(&self.resource_path) {
            for entry in entries.flatten() {
                if let Ok(name) = entry.file_name().into_string()
                    && Category::new(name.as_str()).is_ok()
                    && resolve_under(&self.resource_path, Path::new(&name))
                        .is_ok_and(|path| path.is_dir())
                {
                    rest.insert(name);
                }
            }
        }
        for name in COMMON {
            rest.remove(*name);
        }
        COMMON
            .iter()
            .map(|name| (*name, true))
            .chain(rest.iter().map(|name| (name.as_str(), false)))
            .filter_map(|(name, common)| {
                self.resolve(&yaml, name).ok().map(|dir| CategoryDirectory {
                    name: name.to_owned(),
                    dir,
                    common,
                })
            })
            .collect()
    }
}

fn parse_yaml(input: &[u8], comfy_path: &Path) -> Option<BTreeMap<String, Target>> {
    let yaml: serde_yaml::Value = serde_yaml::from_slice(input).ok()?;
    let section = yaml.get("runpod_worker_comfy")?.as_mapping()?;
    let base = match yaml["runpod_worker_comfy"]["base_path"].as_str() {
        Some(base) if Path::new(base).is_absolute() => PathBuf::from(base),
        Some(base) if base != "." => comfy_path.join(relative_path(base)?),
        _ => comfy_path.to_owned(),
    };
    if base.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    let mut targets = BTreeMap::new();
    for (name, folder) in section {
        if let (Some(name), Some(folder)) = (name.as_str(), folder.as_str())
            && !matches!(name, "base_path" | "is_default")
            && Category::new(name).is_ok()
        {
            let first_line = folder.lines().next().unwrap_or_default().trim();
            targets.insert(
                name.to_owned(),
                Target {
                    base: base.clone(),
                    relative: relative_path(first_line),
                },
            );
        }
    }
    Some(targets)
}

fn relative_path(text: &str) -> Option<PathBuf> {
    let text = text.trim_end_matches('/');
    if text.contains(':') {
        return None;
    }
    let relative = RelativePath::new(text).ok()?;
    let mut path = PathBuf::new();
    for part in relative.segments() {
        path.push(part.as_str());
    }
    Some(path)
}

fn resolve_under(base: &Path, relative: &Path) -> Result<PathBuf, CategoryMapError> {
    let base = absolute_directory(&std::path::absolute(base).map_err(|_| CategoryMapError::Io)?)?;
    let mut resolved = base.clone();
    for component in relative.components() {
        let Component::Normal(segment) = component else {
            return Err(CategoryMapError::UnsafePath);
        };
        let next = resolved.join(segment);
        resolved = existing_directory(&next)?.unwrap_or(next);
        if !resolved.starts_with(&base) || resolved == base {
            return Err(CategoryMapError::UnsafePath);
        }
    }
    Ok(resolved)
}

// A configured root is trusted. Resolve its existing prefix so the root can also
// be created on demand when the operator has overridden RESOURCE_PATH.
fn absolute_directory(path: &Path) -> Result<PathBuf, CategoryMapError> {
    if let Some(path) = existing_directory(path)? {
        return Ok(path);
    }
    let parent = path.parent().ok_or(CategoryMapError::Io)?;
    let name = path.file_name().ok_or(CategoryMapError::Io)?;
    Ok(absolute_directory(parent)?.join(name))
}

fn existing_directory(path: &Path) -> Result<Option<PathBuf>, CategoryMapError> {
    match fs::canonicalize(path) {
        Ok(path) if path.is_dir() => Ok(Some(path)),
        Ok(_) => Err(CategoryMapError::NotDirectory),
        Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::symlink_metadata(path) {
            Ok(_) => Err(CategoryMapError::UnsafePath),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(CategoryMapError::Io),
        },
        Err(_) => Err(CategoryMapError::Io),
    }
}

#[cfg(test)]
mod tests;
