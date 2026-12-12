//! Profile files adapter: reads and writes the files on disk and holds no rules.
//! A profile is `<id>.yaml` (a converter config) beside `<id>.forge.yaml` (what the converter
//! does not read), and its last run beside them in `<id>.last-run.json`.
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde_yaml_ng::Value;

use crate::{ConverterConfig, Images, LastRun, Profile};

pub(crate) struct ProfileFiles {
    dir: PathBuf,
    templates: PathBuf,
}

impl ProfileFiles {
    pub(crate) fn open(app_data: &Path) -> io::Result<Self> {
        let dir = app_data.join("profiles");
        let templates = app_data.join("templates");
        std::fs::create_dir_all(&dir)?;
        std::fs::create_dir_all(&templates)?;
        Ok(Self { dir, templates })
    }

    /// Writes a template the app ships, for the converter to read, and returns its full path.
    pub(crate) fn write_template(&self, name: &str, text: &str) -> io::Result<PathBuf> {
        let path = std::path::absolute(self.templates.join(name))?;
        write_atomic(&path, text)?;
        Ok(path)
    }

    pub(crate) fn config_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.yaml"))
    }

    fn beside_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.forge.yaml"))
    }

    fn last_run_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.last-run.json"))
    }

    /// The profile's last run; `None` when it has none, or its file cannot be read.
    pub(crate) fn last_run(&self, id: &str) -> Option<LastRun> {
        let text = std::fs::read_to_string(self.last_run_path(id)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Replaces the profile's last run.
    pub(crate) fn save_last_run(&self, id: &str, run: &LastRun) -> io::Result<()> {
        let text = serde_json::to_string(run).map_err(io::Error::other)?;
        write_atomic(&self.last_run_path(id), &text)
    }

    pub(crate) fn exists(&self, id: &str) -> bool {
        self.config_path(id).exists() || self.beside_path(id).exists()
    }

    /// Every readable profile, and the path of each profile file that cannot be read or parsed.
    /// Such a profile is skipped (and its files left on disk) so one bad file does not lock the
    /// user out of the rest, and no save writes over the file the user may fix by hand.
    pub(crate) fn load_all(&self) -> io::Result<(Vec<Profile>, Vec<PathBuf>)> {
        let mut profiles = Vec::new();
        let mut unreadable = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let path = entry?.path();
            let name = path.file_name().and_then(|n| n.to_str());
            let Some(id) = name.and_then(|n| n.strip_suffix(".forge.yaml")) else {
                continue;
            };
            let parsed = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| serde_yaml_ng::from_str::<Profile>(&text).ok());
            let Some(profile) = parsed else {
                unreadable.push(path);
                continue;
            };
            let config_path = self.config_path(id);
            // A missing config reads as the defaults, as a new profile has.
            let config = match std::fs::read_to_string(&config_path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Some(ConverterConfig::default()),
                text => text
                    .ok()
                    .and_then(|text| serde_yaml_ng::from_str(&text).ok()),
            };
            let Some(config) = config else {
                unreadable.push(config_path);
                continue;
            };
            profiles.push(Profile {
                id: id.to_owned(),
                config,
                ..profile
            });
        }
        Ok((profiles, unreadable))
    }

    /// Writes the profile's converter config, and its own fields beside it. The app's copy wins
    /// for every key it knows; a key in the file on disk that the app does not know, perhaps added
    /// by hand, is kept. `template` is always replaced whole. A file on disk that is no longer a
    /// converter config is refused and left as it is, for the user to fix by hand.
    pub(crate) fn save(&self, p: &Profile) -> io::Result<()> {
        let (mut file, _) = self.read_config(&p.id, &p.config)?;
        file.as_mapping_mut()
            .ok_or_else(|| io::Error::other("the file is not a converter config"))?
            .remove("template");
        merge(
            &mut file,
            serde_yaml_ng::to_value(&p.config).map_err(io::Error::other)?,
        );
        let config = serde_yaml_ng::to_string(&file).map_err(io::Error::other)?;
        let beside = serde_yaml_ng::to_string(p).map_err(io::Error::other)?;
        write_atomic(&self.config_path(&p.id), &config)?;
        write_atomic(&self.beside_path(&p.id), &beside)
    }

    /// The profile's converter config as it is on disk; a missing file reads as `fallback`.
    pub(crate) fn config(
        &self,
        id: &str,
        fallback: &ConverterConfig,
    ) -> io::Result<ConverterConfig> {
        let (file, _) = self.read_config(id, fallback)?;
        serde_yaml_ng::from_value(file).map_err(io::Error::other)
    }

    /// The config file on disk, or `fallback` and `true` when it is missing.
    fn read_config(&self, id: &str, fallback: &ConverterConfig) -> io::Result<(Value, bool)> {
        match std::fs::read_to_string(self.config_path(id)) {
            Ok(text) => Ok((
                serde_yaml_ng::from_str(&text).map_err(io::Error::other)?,
                false,
            )),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((
                serde_yaml_ng::to_value(fallback).map_err(io::Error::other)?,
                true,
            )),
            Err(e) => Err(e),
        }
    }

    /// Sets only the `template` key and `images.internalRoot` of the profile's config file as it is
    /// on disk, so hand edits to the rest are kept, turning `images.copyInternal` on with a picture
    /// folder, since the converter copies from it only then. Adds a missing `tagPrefix`; returns
    /// the config it now holds. The file is rewritten only when one of those changes; a missing one
    /// is written from `fallback`.
    pub(crate) fn save_refreshed(
        &self,
        id: &str,
        fallback: &ConverterConfig,
        templates: &BTreeMap<String, PathBuf>,
        internal_root: Option<PathBuf>,
    ) -> io::Result<ConverterConfig> {
        let path = self.config_path(id);
        let (mut file, missing) = self.read_config(id, fallback)?;
        let config: ConverterConfig =
            serde_yaml_ng::from_value(file.clone()).map_err(io::Error::other)?;
        let map = file
            .as_mapping_mut()
            .ok_or_else(|| io::Error::other("the file is not a converter config"))?;
        // A file saved before the app wrote `tagPrefix` gains it, as its parsed config already has.
        let no_prefix = !map.contains_key("tagPrefix");
        let images = Images {
            copy_internal: config.images.copy_internal || internal_root.is_some(),
            internal_root,
            ..config.images.clone()
        };
        if !missing && !no_prefix && config.template == *templates && config.images == images {
            return Ok(config);
        }
        if config.images != images {
            // A converter config whose `images` is not a mapping is refused, as `save` refuses one.
            let file_images = map
                .entry("images".into())
                .or_insert_with(|| Value::Mapping(Default::default()))
                .as_mapping_mut()
                .ok_or_else(|| io::Error::other("the file's images setting is not a mapping"))?;
            file_images.insert("copyInternal".into(), images.copy_internal.into());
            match &images.internal_root {
                Some(root) => {
                    let root = serde_yaml_ng::to_value(root).map_err(io::Error::other)?;
                    file_images.insert("internalRoot".into(), root)
                }
                None => file_images.remove("internalRoot"),
            };
        }
        if no_prefix {
            map.insert("tagPrefix".into(), config.tag_prefix.clone().into());
        }
        match templates.is_empty() {
            true => map.remove("template"),
            false => map.insert(
                "template".into(),
                serde_yaml_ng::to_value(templates).map_err(io::Error::other)?,
            ),
        };
        // ponytail: a rewrite keeps keys and values but not YAML comments; edit the text in place
        // if users keep comments in their profile files.
        let text = serde_yaml_ng::to_string(&file).map_err(io::Error::other)?;
        write_atomic(&path, &text)?;
        Ok(ConverterConfig {
            template: templates.clone(),
            images,
            ..config
        })
    }

    /// The profile's converter config file as it is on disk, for [`write_with_homebrew`]; a missing
    /// file reads as `fallback`.
    pub(crate) fn config_file(&self, id: &str, fallback: &ConverterConfig) -> io::Result<Value> {
        self.read_config(id, fallback).map(|(file, _)| file)
    }

    /// Removes its files; one already missing is fine.
    pub(crate) fn delete(&self, id: &str) -> io::Result<()> {
        // The record first, so one left behind never attaches to a new profile taking the id.
        // Then the sidecar: without it the profile no longer loads, so a half delete never shows.
        let paths = [
            self.last_run_path(id),
            self.beside_path(id),
            self.config_path(id),
        ];
        for path in paths {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Writes a profile's config `file` (see [`ProfileFiles::config_file`]) to `to`, with `homebrew` as
/// its homebrew files and `pictures` added to its `images.fallbackPaths`; the profile's own file is
/// left as it is.
pub(crate) fn write_with_homebrew(
    mut file: Value,
    homebrew: &[PathBuf],
    pictures: &BTreeMap<String, String>,
    to: &Path,
) -> io::Result<()> {
    let sources = BTreeMap::from([("sources", BTreeMap::from([("homebrew", homebrew)]))]);
    merge(
        &mut file,
        serde_yaml_ng::to_value(sources).map_err(io::Error::other)?,
    );
    if !pictures.is_empty() {
        // Checked with the pinned converter 3.3.7: the key is the picture's path exactly as the
        // homebrew JSON writes it (`wowaz/a.webp`, no `img/`), and the value must be a `file:`
        // URL, since a plain path is read inside `internalRoot`. It copies a `file:` picture
        // into the vault only with `copyExternal` on, which stays the user's switch.
        let images = BTreeMap::from([("images", BTreeMap::from([("fallbackPaths", pictures)]))]);
        merge(
            &mut file,
            serde_yaml_ng::to_value(images).map_err(io::Error::other)?,
        );
    }
    let text = serde_yaml_ng::to_string(&file).map_err(io::Error::other)?;
    std::fs::write(to, text)
}

/// Writes `app` over `file`, key by key inside mappings, so keys only `file` has are kept.
fn merge(file: &mut Value, app: Value) {
    match (file, app) {
        (Value::Mapping(file), Value::Mapping(app)) => {
            for (key, value) in app {
                match file.get_mut(&key) {
                    Some(old) => merge(old, value),
                    None => {
                        file.insert(key, value);
                    }
                }
            }
        }
        (file, app) => *file = app,
    }
}

/// The name and path of each file in a folder.
pub(crate) fn files_in(folder: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        files.push((
            entry.file_name().to_string_lossy().into_owned(),
            entry.path(),
        ));
    }
    Ok(files)
}

// Write beside, then rename, so a crash never leaves a half-written file.
pub(crate) fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)
}
