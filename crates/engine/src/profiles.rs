//! Profiles: creates, saves, renames and deletes profiles, and holds every rule about them.
use std::collections::{BTreeMap, HashSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use crate::game_data;
use crate::profile_files::{ProfileFiles, files_in};
use crate::{Book, Profile, Rules};

/// ttrpg-convert-cli's YAML statblock monster template (Apache-2.0, from its
/// `examples/templates/tools5e`). The converter's release has no copy of it, so the app ships one.
const STATBLOCK_TEMPLATE: &str = include_str!("../templates/monster2md-yamlStatblock-body.txt");

/// The note types the converter takes a template for (`templateKeys` in its convertData.json).
const TEMPLATE_TYPES_5E: [&str; 19] = [
    "background",
    "bastion",
    "class",
    "deck",
    "deity",
    "feat",
    "hazard",
    "index",
    "item",
    "monster",
    "note",
    "object",
    "psionic",
    "race",
    "recipe",
    "reward",
    "spell",
    "subclass",
    "vehicle",
];
const TEMPLATE_TYPES_PF2E: [&str; 19] = [
    "ability",
    "action",
    "affliction",
    "archetype",
    "background",
    "book",
    "creature",
    "deity",
    "feat",
    "hazard",
    "index",
    "inline-ability",
    "inline-affliction",
    "inline-attack",
    "item",
    "note",
    "ritual",
    "spell",
    "trait",
];

/// File names Windows treats as devices, whatever the extension.
const WINDOWS_DEVICES: [&str; 30] = [
    "con", "prn", "aux", "nul", "com0", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
    "com8", "com9", "com¹", "com²", "com³", "lpt0", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6",
    "lpt7", "lpt8", "lpt9", "lpt¹", "lpt²", "lpt³",
];

/// What the user fills in to create a profile.
#[derive(Clone, Debug, Default)]
pub struct ProfileDraft {
    pub name: String,
    pub rules: Rules,
    pub address: String,
    pub vault: String,
}

impl ProfileDraft {
    /// The rule behind the New profile screen's Create button.
    pub fn is_complete(&self) -> bool {
        is_valid_name(&self.name)
            && !self.address.trim().is_empty()
            && !self.vault.trim().is_empty()
    }
}

/// A profile's name must have something in it.
pub fn is_valid_name(name: &str) -> bool {
    !name.trim().is_empty()
}

pub(crate) struct Profiles {
    files: ProfileFiles,
    /// Always sorted by name, for the sidebar.
    list: Vec<Profile>,
    /// Where the shipped statblock template is written for the converter to read.
    statblock_template: PathBuf,
}

impl Profiles {
    /// Also returns a warning for the user naming each profile file that could not be read.
    pub(crate) fn open(app_data: &Path) -> io::Result<(Self, Option<String>)> {
        let files = ProfileFiles::open(app_data)?;
        let (mut list, unreadable) = files.load_all()?;
        for profile in &mut list {
            profile.homebrew_books = homebrew_books(&profile.config.sources.homebrew);
        }
        // Written on every start, so an app update brings its newer copy.
        let statblock_template =
            files.write_template("monster2md-yamlStatblock-body.txt", STATBLOCK_TEMPLATE)?;
        let mut profiles = Self {
            files,
            list,
            statblock_template,
        };
        profiles.sort();
        let warning = (!unreadable.is_empty()).then(|| {
            let names: Vec<_> = unreadable.iter().map(|p| p.display().to_string()).collect();
            format!(
                "Vault Forge could not read these profile files, so their profiles are hidden and the files are left as they are: {}. Fix or remove each one, then restart Vault Forge.",
                names.join(", ")
            )
        });
        Ok((profiles, warning))
    }

    pub(crate) fn list(&self) -> &[Profile] {
        &self.list
    }

    pub(crate) fn file(&self, id: &str) -> PathBuf {
        self.files.config_path(id)
    }

    pub(crate) fn get(&self, id: &str) -> Result<&Profile, String> {
        let found = self.list.iter().find(|p| p.id == id);
        found.ok_or_else(|| "That profile no longer exists.".into())
    }

    /// Saves a new profile and returns its id.
    pub(crate) fn create(&mut self, draft: ProfileDraft) -> Result<String, String> {
        if !draft.is_complete() {
            return Err("A profile needs a name, a game data address and a vault folder.".into());
        }
        let profile = Profile {
            id: self.free_id(&draft.name),
            name: draft.name.trim().into(),
            rules: draft.rules,
            address: draft.address.trim().into(),
            vault: PathBuf::from(draft.vault.trim()),
            images: false,
            images_address: String::new(),
            config: Default::default(),
            templates: None,
            homebrew_chosen: Vec::new(),
            homebrew_books: Vec::new(),
        };
        let id = profile.id.clone();
        // A new profile has no template folder, so its save never warns.
        self.save(profile).inspect_err(|_| {
            // A config without its fields file never loads, yet would keep the id taken.
            let _ = self.files.delete(&id);
        })?;
        Ok(id)
    }

    /// As `save`: `Some` is a warning about a save that went ahead.
    pub(crate) fn rename(&mut self, id: &str, name: &str) -> Result<Option<String>, String> {
        let profile = self
            .list
            .iter()
            .find(|p| p.id == id)
            .ok_or("That profile no longer exists.")?;
        let renamed = Profile {
            name: name.trim().into(),
            ..profile.clone()
        };
        self.save(renamed)
    }

    /// Writes a new or changed profile at once. `Some` is a warning for the user about a save that
    /// went ahead: its template folder could not be read, so its templates were left out.
    pub(crate) fn save(&mut self, profile: Profile) -> Result<Option<String>, String> {
        if !is_valid_name(&profile.name) {
            return Err("A profile needs a name.".into());
        }
        let mut profile = Profile {
            address: download_address(&profile.address),
            images_address: download_address(&profile.images_address),
            vault: profile
                .vault
                .to_str()
                .map_or(profile.vault.clone(), |v| v.trim().into()),
            ..profile
        };
        let old = self.get(&profile.id).ok();
        // Each game's books have their own codes, so a switch of game rules starts over.
        if old.is_some_and(|old| old.rules != profile.rules) {
            profile.config.sources.book.clear();
            profile.config.sources.adventure.clear();
            profile.homebrew_chosen.clear();
        }
        if profile.address.is_empty() {
            return Err("A profile needs a game data address.".into());
        }
        // The cache keeps one copy per address, checked as game data or not at all. Only an
        // address this save changes is checked, so profiles that clashed before the rule still save.
        let mut others = self.list.iter().filter(|p| p.id != profile.id);
        let address_changed = old.is_none_or(|old| old.address != profile.address);
        let images_changed = old.is_none_or(|old| images(old) != images(&profile));
        if address_changed && others.clone().any(|p| images(p) == Some(&profile.address)) {
            return Err("That address is used for book images, so it can't be game data.".into());
        }
        if let Some(images) = images(&profile)
            && ((address_changed || images_changed) && images == profile.address
                || images_changed && others.any(|p| p.address == images))
        {
            return Err("That address is used for game data, so it can't be book images.".into());
        }
        if profile.vault.as_os_str().is_empty() {
            return Err("A profile needs a vault folder.".into());
        }
        let paths = &mut profile.config.paths;
        paths.compendium = vault_folder(&paths.compendium, "compendium")?;
        paths.rules = vault_folder(&paths.rules, "rules")?;
        let mut listed = HashSet::new();
        let homebrew = &mut profile.config.sources.homebrew;
        *homebrew = homebrew.iter().map(|f| converter_path(f)).collect();
        homebrew.retain(|f| listed.insert(f.clone()));
        // ponytail: every save reads each homebrew file again, a tick included; keep the titles
        // by file and modified time if large homebrew files make ticking slow.
        profile.homebrew_books = homebrew_books(homebrew);
        // A removed file's ticks go with it. A file still listed keeps its ticks while it cannot
        // be read, as on an unplugged drive.
        let removed: Vec<&String> = old
            .into_iter()
            .flat_map(|old| &old.homebrew_books)
            .filter(|b| b.homebrew.as_ref().is_some_and(|f| !listed.contains(f)))
            .map(|b| &b.code)
            .collect();
        let titles = &profile.homebrew_books;
        profile
            .homebrew_chosen
            .retain(|code| !removed.contains(&code) || titles.iter().any(|b| b.code == *code));
        let (template, unread) = Self::templates(&self.statblock_template, &profile);
        profile.config.template = template;
        // Only a vault this save sets is made, so a profile on an unplugged drive still saves.
        if old.is_none_or(|old| old.vault != profile.vault) {
            make_vault(&profile.vault)?;
        }
        self.files
            .save(&profile)
            .map_err(|e| format!("Could not save the profile: {e}"))?;
        match self.list.iter_mut().find(|p| p.id == profile.id) {
            Some(old) => *old = profile,
            None => self.list.push(profile),
        }
        self.sort();
        Ok(unread.map(|e| {
            format!("{e}. The profile is saved without its templates; Convert waits until the folder is back.")
        }))
    }

    /// Rewrites the profile's `template` keys from its template folder as it is now, since the
    /// user may add or remove templates after saving, and names `images`, the downloaded book
    /// images, as the converter's picture folder, or none. Run before each conversion. Only those
    /// keys of the file on disk change: the user may have edited the rest by hand since it was
    /// saved, and the app's copy takes those edits. Not `save`: that would quietly fix hand-edited
    /// folders the conversion must refuse. Locks `profiles` itself, letting go while the template
    /// folder is read, so it runs off the screens' thread.
    pub(crate) fn refresh_config(
        profiles: &Mutex<Self>,
        id: &str,
        images: Option<&Path>,
    ) -> Result<(), String> {
        let refresh = |e| format!("Could not update the profile file before converting: {e}");
        let (on_disk, statblock) = {
            let profiles = profiles.lock().unwrap();
            let profile = profiles.get(id)?;
            // The statblock switch may have been edited by hand too, so the templates follow the file.
            let config = profiles
                .files
                .config(id, &profile.config)
                .map_err(refresh)?;
            let on_disk = Profile {
                config,
                ..profile.clone()
            };
            (on_disk, profiles.statblock_template.clone())
        };
        // Read with the profiles let go: the folder's drive can be slow to answer, and the screens
        // read the profiles every frame.
        let (templates, unread) = Self::templates(&statblock, &on_disk);
        if let Some(e) = unread {
            return Err(e);
        }
        let mut profiles = profiles.lock().unwrap();
        let i = profiles.list.iter().position(|p| p.id == id);
        let i = i.ok_or("That profile no longer exists.")?;
        let config = profiles
            .files
            .save_refreshed(
                id,
                &profiles.list[i].config,
                &templates,
                images.map(converter_path),
            )
            .map_err(refresh)?;
        profiles.list[i].config = config;
        Ok(())
    }

    /// Reads the titles in the profile's homebrew `files` again, since they may have changed since
    /// it was saved, and lists them in `profiles` too. While a file is gone, as on an unplugged
    /// drive, the listed titles stay, so Convert is on once it is back. Locks `profiles` itself,
    /// only once the files are read, as [`Self::refresh_config`] does.
    pub(crate) fn refresh_homebrew(
        profiles: &Mutex<Self>,
        id: &str,
        files: &[PathBuf],
    ) -> Vec<Book> {
        let books = homebrew_books(files);
        if files.iter().all(|f| f.is_file()) {
            let mut profiles = profiles.lock().unwrap();
            // A save meanwhile that changed the files has read the new ones itself.
            let same = |p: &&mut Profile| p.id == id && p.config.sources.homebrew == files;
            if let Some(listed) = profiles.list.iter_mut().find(same) {
                listed.homebrew_books = books.clone();
            }
        }
        books
    }

    /// The profile with the settings its file has on disk, and that file, which a conversion hands
    /// the converter once it adds the homebrew files and their pictures (see
    /// [`crate::profile_files::write_with_homebrew`]).
    pub(crate) fn conversion_config(
        &self,
        id: &str,
    ) -> Result<(Profile, serde_yaml_ng::Value), String> {
        let mut profile = self.get(id)?.clone();
        let read = self.files.read_config(id, &profile.config);
        let (file, config) = read
            .and_then(|(file, _)| {
                let config = serde_yaml_ng::from_value(file.clone());
                Ok((file, config.map_err(std::io::Error::other)?))
            })
            .map_err(|e| format!("Could not write the converter's settings: {e}"))?;
        profile.config = config;
        Ok((profile, file))
    }

    pub(crate) fn delete(&mut self, id: &str) -> Result<(), String> {
        // Never trust the caller with a path: only a listed profile's own files go.
        self.get(id)?;
        self.files
            .delete(id)
            .map_err(|e| format!("Could not delete the profile: {e}"))?;
        self.list.retain(|p| p.id != id);
        Ok(())
    }

    /// The converter's `template` keys: the statblock template when switched on (it is 5e only),
    /// then each template in the profile's own folder, replacing the built-in one of its type.
    /// A file for a type the profile's rules lack is left out: the converter refuses unknown keys.
    /// A folder that cannot be read is left out too, and the second value says why.
    fn templates(
        statblock: &Path,
        profile: &Profile,
    ) -> (BTreeMap<String, PathBuf>, Option<String>) {
        let mut templates = BTreeMap::new();
        if profile.config.yaml_statblocks && profile.rules == Rules::Dnd5e {
            templates.insert("monster".into(), converter_path(statblock));
        }
        let Some(folder) = &profile.templates else {
            return (templates, None);
        };
        let types = match profile.rules {
            Rules::Dnd5e => TEMPLATE_TYPES_5E,
            Rules::Pf2e => TEMPLATE_TYPES_PF2E,
        };
        let files = match files_in(folder) {
            Ok(files) => files,
            Err(e) => {
                let e = format!(
                    "Could not read the template folder {}: {e}",
                    folder.display()
                );
                return (templates, Some(e));
            }
        };
        for (name, path) in files {
            // The converter's own naming: `monster2md.txt` is the monster template, plus `index.txt`.
            let key = match name.strip_suffix("2md.txt") {
                Some(key) => key,
                None if name == "index.txt" => "index",
                None => continue,
            };
            if types.contains(&key) {
                templates.insert(key.into(), converter_path(&path));
            }
        }
        (templates, None)
    }

    fn sort(&mut self) {
        self.list.sort_by_key(|p| p.name.to_lowercase());
    }

    /// A file-name stem from the name that no existing profile uses and Windows can open.
    fn free_id(&self, name: &str) -> String {
        let slug = name
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        // Keeps `<id>-<n>.forge.yaml` under the 255-byte file-name limit and well under MAX_PATH.
        let slug = slug[..slug.floor_char_boundary(64)].trim_end_matches('-');
        let base = match slug {
            "" => "profile".to_owned(),
            s if WINDOWS_DEVICES.contains(&s) => format!("{s}-profile"),
            _ => slug.to_owned(),
        };
        let mut id = base.clone();
        let mut n = 2;
        while self.files.exists(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    }
}

/// The books and adventures in each homebrew file, file by file.
pub(crate) fn homebrew_books(files: &[PathBuf]) -> Vec<Book> {
    files
        .iter()
        .flat_map(|f| game_data::homebrew_books(f))
        .collect()
}

/// The profile's book images address, if it has one. Switched off, it still counts: switching
/// them back on downloads that address as book images, never as game data.
fn images(profile: &Profile) -> Option<&str> {
    let address = profile.images_address.as_str();
    (!address.is_empty()).then_some(address)
}

/// An address as the profile saves it: trimmed, with a GitHub repository page turned into its zip
/// download, so the download and the one-copy-per-address rule see one form. Others stay as typed.
pub fn download_address(address: &str) -> String {
    let address = address.trim();
    let scheme = if address.starts_with("http://") {
        "http://"
    } else {
        "https://"
    };
    let Some(path) = address
        .strip_prefix(scheme)
        .and_then(|a| a.strip_prefix("github.com/"))
    else {
        return address.into();
    };
    if path.contains(['?', '#']) {
        return address.into();
    }
    let path = path.trim_end_matches('/');
    let mut parts = path.splitn(4, '/');
    let (owner, repo) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let archive = match (parts.next(), parts.next()) {
        (None, _) => "HEAD".to_string(),
        (Some("tree"), Some(branch)) if !branch.is_empty() => format!("refs/heads/{branch}"),
        _ => return address.into(),
    };
    if owner.is_empty() || repo.is_empty() {
        return address.into();
    }
    format!("{scheme}github.com/{owner}/{repo}/archive/{archive}.zip")
}

/// A file path as the converter config wants it: Windows paths written with `/`, as its docs ask.
fn converter_path(path: &Path) -> PathBuf {
    match cfg!(windows) {
        true => PathBuf::from(path.to_string_lossy().replace('\\', "/")),
        false => path.to_path_buf(),
    }
}

/// Makes a vault folder that is not there yet, but only inside a folder that is: a missing parent
/// is more likely a typo or an unplugged drive than a new vault.
fn make_vault(vault: &Path) -> Result<(), String> {
    if vault.exists() {
        return Ok(());
    }
    // A path that is not whole would land beside the app, and a drive root has no parent to name.
    let Some(parent) = vault.parent().filter(|_| vault.is_absolute()) else {
        return Err(format!(
            "Vault Forge can't find the folder {}. Give the vault folder's whole path.",
            vault.display()
        ));
    };
    if !parent.is_dir() {
        return Err(format!(
            "Vault Forge can't find the folder {}, so it did not make the vault folder inside it. Check the vault folder's path.",
            parent.display()
        ));
    }
    std::fs::create_dir(vault).map_err(|e| format!("Could not make the vault folder: {e}"))
}

/// A compendium or rules folder as the converter config writes it, `name/`, refused when it is
/// empty or leaves the vault: a conversion replaces this folder, so it must be inside the vault.
pub(crate) fn vault_folder(folder: &str, what: &str) -> Result<String, String> {
    let folder = folder.trim().trim_matches(['/', '\\']);
    let inside = Path::new(folder)
        .components()
        .all(|c| matches!(c, Component::Normal(_)));
    if folder.is_empty() || !inside {
        return Err(format!(
            "The {what} folder must be a folder inside the vault."
        ));
    }
    Ok(format!("{folder}/"))
}
