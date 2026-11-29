use std::time::Duration;

use super::*;

struct Fixture {
    _dir: tempfile::TempDir,
    comfy: PathBuf,
    models: PathBuf,
    base: PathBuf,
    map: CategoryMap,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let comfy = root.join("ComfyUI");
        let models = root.join("models");
        let base = root.join("volume");
        for path in [&comfy, &models, &base] {
            fs::create_dir(path).unwrap();
        }
        let map = CategoryMap::new(&comfy, &models);
        Self {
            _dir: dir,
            comfy,
            models,
            base,
            map,
        }
    }

    fn yaml(&self, entries: &str, age: u64) {
        let yaml = self.comfy.join("extra_model_paths.yaml");
        let base_path = self.base.to_string_lossy();
        fs::write(
            &yaml,
            format!("runpod_worker_comfy:\n  base_path: '{base_path}'\n{entries}"),
        )
        .unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(yaml)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    }

    async fn destination(&self, category: &str) -> Result<PathBuf, CategoryMapError> {
        self.map
            .destination(&Category::new(category).unwrap())
            .await
    }
}

#[tokio::test]
async fn uses_yaml_first_lines_and_lists_common_categories_then_the_union() {
    let fixture = Fixture::new();
    fixture.yaml(
        "  checkpoints: models/ckpts/\n  unet: |\n    models/unet/\n    ignored\n  Extra: nested/extra\n  is_default: true\n  clip: [ignored]\n  '../bad': models/bad\n",
        10,
    );
    fs::create_dir(fixture.models.join("found_on_disk")).unwrap();
    fs::create_dir(fixture.models.join("not a category")).unwrap();
    fs::write(fixture.models.join("ordinary_file"), b"").unwrap();
    let categories = fixture.map.list().await;
    let common: Vec<_> = categories
        .iter()
        .take_while(|category| category.common)
        .map(|category| category.name.as_str())
        .collect();
    assert_eq!(common, COMMON);
    let rest: Vec<_> = categories[COMMON.len()..]
        .iter()
        .map(|category| category.name.as_str())
        .collect();
    assert!(rest.is_sorted());
    for expected in ["Extra", "LLM", "ckpts", "grounding-dino", "found_on_disk"] {
        assert!(rest.contains(&expected), "{expected}");
    }
    for ignored in [
        "..",
        "ordinary_file",
        "not a category",
        "is_default",
        "base_path",
    ] {
        assert!(!rest.contains(&ignored), "{ignored}");
    }
    assert_eq!(categories[0].dir, fixture.base.join("models/ckpts"));
    assert!(!categories[0].dir.exists());
    assert_eq!(
        fixture.destination("checkpoints").await.unwrap(),
        categories[0].dir
    );
    assert!(categories[0].dir.is_dir());
    assert_eq!(
        fixture.destination("unet").await.unwrap(),
        fixture.base.join("models/unet")
    );
    assert_eq!(
        fixture.destination("clip").await.unwrap(),
        fixture.models.join("clip")
    );
    assert_eq!(
        fixture.destination("RMBG").await.unwrap(),
        fixture.models.join("RMBG")
    );
    assert!(fixture.models.join("RMBG").is_dir());
}

#[tokio::test]
async fn reloads_the_yaml_after_mtime_changes_or_removal() {
    let fixture = Fixture::new();
    fixture.yaml("  loras: first\n", 10);
    assert_eq!(
        fixture.destination("loras").await.unwrap(),
        fixture.base.join("first")
    );
    fixture.yaml("  loras: second\n", 4);
    assert_eq!(
        fixture.destination("loras").await.unwrap(),
        fixture.base.join("second")
    );
    fs::remove_file(fixture.comfy.join("extra_model_paths.yaml")).unwrap();
    assert_eq!(
        fixture.destination("loras").await.unwrap(),
        fixture.models.join("loras")
    );
}

#[tokio::test]
async fn rejects_invalid_yaml_paths_before_creating_a_directory() {
    let fixture = Fixture::new();
    fixture.yaml(
        "  escape: nested/../../outside\n  absolute: /outside\n  windows: 'C:\\outside'\n  backslash: 'relative\\outside'\n  file: existing_file\n",
        10,
    );
    fs::write(fixture.base.join("existing_file"), b"").unwrap();
    for name in ["escape", "absolute", "windows", "backslash"] {
        assert!(matches!(
            fixture.destination(name).await,
            Err(CategoryMapError::UnsafePath)
        ));
        let failure = fixture
            .map
            .directory(&Category::new(name).unwrap())
            .await
            .unwrap_err();
        assert_eq!(failure.failure.code, FailureCode::Forbidden);
    }
    assert!(matches!(
        fixture.destination("file").await,
        Err(CategoryMapError::NotDirectory)
    ));
    assert!(!fixture.base.join("nested").exists());
    assert!(
        !fixture
            .map
            .list()
            .await
            .iter()
            .any(|dir| dir.name == "escape")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn rechecks_symlinks_even_when_the_yaml_has_not_changed() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    fixture.yaml("  mapped: alias/new\n", 10);
    let contained = fixture.base.join("contained");
    fs::create_dir(&contained).unwrap();
    let alias = fixture.base.join("alias");
    symlink(&contained, &alias).unwrap();
    assert_eq!(
        fixture.destination("mapped").await.unwrap(),
        contained.join("new")
    );

    let outside = fixture.comfy.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::remove_file(&alias).unwrap();
    symlink(&outside, alias).unwrap();
    symlink(&outside, fixture.models.join("escape")).unwrap();
    symlink(outside.join("missing"), fixture.models.join("dangling")).unwrap();

    for name in ["mapped", "escape", "dangling"] {
        assert!(matches!(
            fixture.destination(name).await,
            Err(CategoryMapError::UnsafePath)
        ));
        assert!(!fixture.map.list().await.iter().any(|dir| dir.name == name));
    }
    assert!(!outside.join("new").exists());
    assert!(!outside.join("missing").exists());
}
