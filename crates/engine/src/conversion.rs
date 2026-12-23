//! Conversion: runs one conversion at a time across the app. The converter writes into a holding
//! folder, and only on exit code 0 are the profile's compendium and rules folders swapped into the
//! vault; a failure or a cancel discards the holding folder, so the vault is never half updated.
//! Each conversion that runs to its end is saved as the profile's last run.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::game_data::{self, GameData, Kind};
use crate::last_run::{self, LastRuns};
use crate::profile_files;
use crate::profiles::{Profiles, homebrew_books, vault_folder};
use crate::{ConvertedNotes, Event, Fix, LastRun, Profile, converter, holding_folder};

pub(crate) struct Conversion {
    converter: PathBuf,
    last_runs: Arc<LastRuns>,
    events: Sender<Event>,
    running: Arc<Mutex<Option<Running>>>,
}

struct Running {
    id: String,
    cancelled: bool,
    /// Set by the worker once the homebrew pictures are found and the converter starts, and taken
    /// by it once the converter's output ends.
    child: Option<Child>,
}

impl Conversion {
    pub(crate) fn new(converter: PathBuf, last_runs: Arc<LastRuns>, events: Sender<Event>) -> Self {
        Self {
            converter,
            last_runs,
            events,
            running: Arc::default(),
        }
    }

    pub(crate) fn converter(&self) -> &Path {
        &self.converter
    }

    /// The profile whose conversion is running, if one is.
    pub(crate) fn converting(&self) -> Option<String> {
        self.running.lock().unwrap().as_ref().map(|r| r.id.clone())
    }

    /// Starts converting the profile from its config file, less any homebrew file with every
    /// title unticked, and its game data's `data` folder,
    /// unless [`Profile::blocker`] refuses it: one conversion at a time across the app, no
    /// download running, the vault folder there, game data downloaded and a book chosen.
    /// The vault folder is looked for first on the conversion's worker thread; only once it is
    /// there does the worker refresh and check the profile's file (`shared`: `profiles`, as the
    /// worker locks it) and make the holding folder, then send [`Event::ConversionStarted`], or a
    /// refusal (see [`refuse`]); the homebrew pictures are searched for there too, before the
    /// converter starts. A converter that cannot start ends the conversion with no last run.
    pub(crate) fn start(
        &self,
        profiles: &Profiles,
        shared: Arc<Mutex<Profiles>>,
        game_data: &GameData,
        id: &str,
    ) -> Result<(), String> {
        let mut running = self.running.lock().unwrap();
        let p = profiles.get(id)?;
        let data = game_data.data_folder(&p.address);
        // As `is_downloading`: switched-off images count until they have stopped.
        let downloading = p.downloads().iter().any(|(a, _)| game_data.is_running(a))
            || game_data.is_stopping(&p.images_address);
        let converting = running.as_ref().map(|r| r.id.as_str());
        // The vault is only looked for off this thread: an unplugged network drive can hold a look
        // until the system gives up on it.
        let reason = |vault_found| p.blocker(data.is_some(), downloading, vault_found, converting);
        match (reason(false), reason(true)) {
            // A reason that comes before the vault's is given at once.
            (Some(first), _) if first != crate::FIND_THE_VAULT => return Err(first.into()),
            // One that comes after it waits for the vault's own answer.
            (_, Some(later)) => {
                let (profile, events) = (p.clone(), self.events.clone());
                std::thread::spawn(move || {
                    let gone = vault_gone(&profile, &events);
                    let message = if gone { crate::FIND_THE_VAULT } else { later };
                    refuse(&events, profile.id, message.into());
                });
                return Ok(());
            }
            (_, None) => {}
        }
        let data = data.unwrap_or_default();
        let images = p
            .downloads()
            .iter()
            .find(|(_, kind)| *kind == Kind::Images)
            .and_then(|(address, _)| game_data.images_folder(address));
        let profile = p.clone();
        let id = profile.id.clone();
        let (started, clock) = (SystemTime::now(), Instant::now());
        // Held from now, so a second Convert is refused while the worker looks at the vault and
        // readies the profile's file.
        *running = Some(Running {
            id: id.clone(),
            cancelled: false,
            child: None,
        });
        let (events, running) = (self.events.clone(), self.running.clone());
        let (program, last_runs) = (self.converter.clone(), self.last_runs.clone());
        // The vault's disk, the template folder and the picture search, which walks every folder
        // below each homebrew file, are only touched here, off the caller's thread; the converter
        // starts once they end.
        std::thread::spawn(move || {
            // The vault first: a refusal for a gone vault leaves the profile file untouched.
            let prepared = if vault_gone(&profile, &events) {
                Err(crate::FIND_THE_VAULT.to_owned())
            } else {
                prepare(&shared, &id, images.as_deref()).and_then(|prepared| {
                    make_holding_folder(&profile.vault).map(|holding| (prepared, holding))
                })
            };
            let ((fresh, checked, file), holding) = match prepared {
                Ok(prepared) => prepared,
                Err(message) => {
                    // Cleared before the refusal is reported, so a Convert straight after it runs.
                    *running.lock().unwrap() = None;
                    refuse(&events, id, message);
                    return;
                }
            };
            // Only the file's settings and the homebrew ticks are taken anew: the vault stays the
            // one looked for, even if a save changed it meanwhile.
            let mut profile = Profile {
                config: fresh.config,
                homebrew_chosen: fresh.homebrew_chosen,
                ..profile
            };
            // Probed only now: the holding folder is the one entry sure to be on the vault's own
            // disk. With nothing to tell, it goes by the platform.
            let case_blind = case_blind([holding.clone()]).unwrap_or(cfg!(windows));
            let folders = replaced(checked, case_blind);
            let _ = events.send(Event::ConversionStarted(id.clone()));
            // Read afresh, as the files may have changed since the profile was saved.
            profile.homebrew_books = homebrew_books(&profile.config.sources.homebrew);
            let books = profile.book_count();
            let homebrew = profile.homebrew_to_convert();
            let (pictures, picture_warnings) =
                game_data::homebrew_pictures(&homebrew, &profile.vault, &folders);
            // Beside the notes, so it goes with the holding folder; the converter reads a relative
            // homebrew path from its working folder, not the config's.
            let config = holding.join(CONVERSION_CONFIG);
            // Under the lock, so a cancel during the search stops the converter before it starts.
            let lines = match running.lock().unwrap().as_mut().filter(|r| !r.cancelled) {
                None => Err(CANCELLED.to_owned()),
                Some(run) => {
                    profile_files::write_with_homebrew(file, &homebrew, &pictures, &config)
                        .map_err(|e| format!("Could not write the converter's settings: {e}"))
                        .and_then(|()| {
                            converter::start(&program, &config, profile.rules, &data, &holding)
                                .map_err(|e| format!("Could not start the converter: {e}"))
                        })
                        .map(|(child, lines)| {
                            run.child = Some(child);
                            lines
                        })
                }
            };
            // A converter that never started leaves no last run, as a cancel does.
            let lines = match lines {
                Ok(lines) => lines,
                Err(message) => {
                    let _ = holding_folder::discard(&holding);
                    *running.lock().unwrap() = None;
                    let _ = events.send(Event::ConversionEnded {
                        id,
                        converted: false,
                        message,
                    });
                    return;
                }
            };
            let (stop, stopped) = channel::<()>();
            let (poll_events, poll_id) = (events.clone(), id.clone());
            let (poll_holding, poll_folders) = (holding.clone(), folders.clone());
            // ponytail: counts every note once a second; count from the log if large conversions lag.
            let poller = std::thread::spawn(move || {
                let mut last = Vec::new();
                while let Err(RecvTimeoutError::Timeout) =
                    stopped.recv_timeout(Duration::from_secs(1))
                {
                    let written = by_name(&written(&poll_holding, &poll_folders));
                    if written != last {
                        let id = poll_id.clone();
                        let _ = poll_events.send(Event::ConversionProgress {
                            id,
                            written: written.clone(),
                        });
                        last = written;
                    }
                }
            });
            let mut log = Vec::new();
            // The Engine's own warnings lead the log, so the run lists them with the converter's.
            for line in picture_warnings.into_iter().chain(lines) {
                log.push(line.clone());
                let id = id.clone();
                let _ = events.send(Event::ConversionLog { id, line });
            }
            let child = running
                .lock()
                .unwrap()
                .as_mut()
                .and_then(|r| r.child.take());
            let code = child.and_then(|mut c| c.wait().ok()).and_then(|s| s.code());
            drop(stop);
            // Windows refuses to move a folder the poller is still reading.
            let _ = poller.join();
            let mut notes = written(&holding, &folders);
            let cancelled = running
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|r| r.cancelled);
            let swap = || holding_folder::swap(&holding, &profile.vault, &folders);
            let (converted, mut message, fix, keep) = ended(code, cancelled, &holding, swap);
            if !keep {
                let _ = holding_folder::discard(&holding);
            }
            if !cancelled {
                notes.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                let run = LastRun {
                    started,
                    seconds: clock.elapsed().as_secs(),
                    converted,
                    exit_code: code,
                    message: message.clone(),
                    fix,
                    books,
                    homebrew: homebrew.len(),
                    folders: notes,
                    warnings: last_run::warnings(&log),
                    log,
                };
                if let Err(e) = last_runs.save(&id, &run) {
                    message = format!("{message} The last run could not be saved: {e}.");
                }
            }
            // Cleared before the end is reported, so a Convert straight after it is not refused.
            *running.lock().unwrap() = None;
            let _ = events.send(Event::ConversionEnded {
                id,
                converted,
                message,
            });
        });
        Ok(())
    }

    /// Stops the profile's conversion, if it is the one running; the holding folder is discarded.
    pub(crate) fn cancel(&self, id: &str) {
        let mut running = self.running.lock().unwrap();
        if let Some(run) = running.as_mut().filter(|r| r.id == id) {
            run.cancelled = true;
            if let Some(child) = &mut run.child {
                let _ = child.kill();
            }
        }
    }
}

/// Closing the app stops its conversion, rather than leave the converter running unseen.
impl Drop for Conversion {
    fn drop(&mut self) {
        let id = self.converting();
        if let Some(id) = id {
            self.cancel(&id);
        }
    }
}

/// Reports a refused Convert: the reason, then whose Convert it ends.
pub(crate) fn refuse(events: &Sender<Event>, id: String, message: String) {
    let _ = events.send(Event::Failed(message));
    let _ = events.send(Event::ConvertRefused(id));
}

/// Whether the profile's vault folder is gone, as on a drive unplugged after the profile opened;
/// a gone one is reported with [`Event::VaultChecked`].
fn vault_gone(profile: &Profile, events: &Sender<Event>) -> bool {
    let gone = !profile.vault.is_dir();
    if gone {
        let _ = events.send(Event::VaultChecked {
            id: profile.id.clone(),
            vault: profile.vault.clone(),
            found: false,
        });
    }
    gone
}

/// Refreshes the profile's file and reads back what its conversion runs from: the profile with the
/// file's settings, its checked compendium and rules folders, and the file. All come from one
/// locked read, since a save or a hand edit can change them while the homebrew files are read.
/// Refused when no book is chosen any more, as when the only ticked title is gone from its
/// homebrew file.
fn prepare(
    profiles: &Mutex<Profiles>,
    id: &str,
    images: Option<&Path>,
) -> Result<(Profile, [String; 2], serde_yaml_ng::Value), String> {
    Profiles::refresh_config(profiles, id, images)?;
    // The homebrew files read so far, and their titles.
    let (mut files, mut titles) = (Vec::new(), Vec::new());
    loop {
        let (mut profile, file) = profiles.lock().unwrap().conversion_config(id)?;
        // With a book of the game data chosen, the conversion runs whatever the homebrew files
        // hold, so it shows as started before they are read.
        let sources = &profile.config.sources;
        let homebrew_only = sources.book.is_empty() && sources.adventure.is_empty();
        if homebrew_only && sources.homebrew != files {
            files = profile.config.sources.homebrew;
            titles = Profiles::refresh_homebrew(profiles, id, &files);
            continue;
        }
        profile.homebrew_books = titles;
        if profile.book_count() == 0 {
            return Err(crate::CHOOSE_A_BOOK.into());
        }
        let checked = checked_folders(&profile)?;
        return Ok((profile, checked, file));
    }
}

/// Makes the conversion's holding folder in the vault, which is there, or says why not.
fn make_holding_folder(vault: &Path) -> Result<PathBuf, String> {
    if holding_folder::holds_old_folders(vault) {
        return Err(format!(
            "Could not make the holding folder in the vault: {} still holds old notes that \
             could not be put back; move them back into the vault first",
            vault.join(holding_folder::NAME).display()
        ));
    }
    holding_folder::create(vault)
        .map_err(|e| format!("Could not make the holding folder in the vault: {e}"))
}

/// The converter config a conversion runs from, in the holding folder.
const CONVERSION_CONFIG: &str = "converter-config.yaml";

const CANCELLED: &str = "Conversion cancelled, so your vault was not changed.";

/// How a conversion that ran to its end turned out: whether it converted, its sentence, the fix it
/// points to, and whether the holding folder stays. It stays only when a swap that failed could
/// not put every old folder back, since it then holds the old notes; the sentence names it.
fn ended(
    code: Option<i32>,
    cancelled: bool,
    holding: &Path,
    swap: impl FnOnce() -> Result<(), holding_folder::SwapFailed>,
) -> (bool, String, Option<Fix>, bool) {
    match code {
        _ if cancelled => (false, CANCELLED.to_owned(), None, false),
        Some(0) => match swap() {
            Ok(()) => (true, explain(Some(0)), None, false),
            Err(failed) => {
                let keep = !failed.put_back;
                let tail = match keep {
                    true => format!(
                        "and some of your old notes could not be put back: they are in {}",
                        holding.display()
                    ),
                    false => "so it was not changed".into(),
                };
                let message = format!(
                    "Could not put the notes into the vault ({}), {tail}.",
                    failed.error
                );
                (false, message, Some(Fix::Vault), keep)
            }
        },
        Some(2) => (false, explain(code), Some(Fix::DownloadAddress), false),
        code => (false, explain(code), None, false),
    }
}

/// The converter's exit code as one plain sentence; `None` when it was stopped from outside.
fn explain(code: Option<i32>) -> String {
    match code {
        Some(0) => "The books were converted into your vault.".into(),
        Some(1) => {
            "The converter stopped partway (exit code 1), so your vault was not changed.".into()
        }
        Some(2) => "The converter could not read the game data or the profile's settings \
                    (exit code 2), so your vault was not changed."
            .into(),
        Some(n) => {
            format!("The converter stopped with exit code {n}, so your vault was not changed.")
        }
        None => "The converter was stopped, so your vault was not changed.".into(),
    }
}

/// The profile's compendium and rules folders. Refused when one is not a folder inside the
/// vault, as a config edited by hand can say, or is the holding folder.
fn checked_folders(profile: &Profile) -> Result<[String; 2], String> {
    let inside = |folder: &str, what: &str| {
        let checked = vault_folder(folder, what)?;
        let rooted = folder.trim_start().starts_with(['/', '\\']);
        let holding = Path::new(&checked.to_lowercase()).starts_with(holding_folder::NAME);
        match rooted || holding {
            true => Err(format!(
                "The {what} folder must be a folder inside the vault."
            )),
            false => Ok(checked),
        }
    };
    let compendium = inside(&profile.config.paths.compendium, "compendium")?;
    let rules = inside(&profile.config.paths.rules, "rules")?;
    Ok([compendium, rules])
}

/// The vault folders a conversion replaces: the compendium and rules folders, leaving out one
/// inside the other, since replacing the outer one replaces it too. Compared the way the vault's
/// disk names folders: `Compendium/` and `compendium/rules/` are one folder on a `case_blind` one.
fn replaced([compendium, rules]: [String; 2], case_blind: bool) -> Vec<String> {
    let key = |folder: &str| match case_blind {
        true => folder.to_lowercase(),
        false => folder.to_owned(),
    };
    let (outer, inner) = (key(&compendium), key(&rules));
    if Path::new(&inner).starts_with(&outer) {
        vec![compendium]
    } else if Path::new(&outer).starts_with(&inner) {
        vec![rules]
    } else {
        vec![compendium, rules]
    }
}

/// Whether the disk holding `entries`, existing entries listed by their own names, ignores letter
/// case in names, as most Windows disks do and a FAT, exFAT or NTFS disk does under
/// Linux: the first entry whose name has letters is found under its name in other letter case,
/// which is not listed as an entry of its own. `None` when no entry tells.
fn case_blind(entries: impl IntoIterator<Item = PathBuf>) -> Option<bool> {
    let probe = |path: PathBuf| {
        let name = path.file_name()?.to_str()?;
        let other = match name.to_ascii_lowercase() {
            lower if lower != name => lower,
            _ => name.to_ascii_uppercase(),
        };
        if other == name {
            return None;
        }
        fs::symlink_metadata(&path).ok()?;
        let parent = path.parent()?;
        let listed = fs::read_dir(parent)
            .ok()?
            .flatten()
            .any(|e| e.file_name() == other.as_str());
        Some(!listed && fs::symlink_metadata(parent.join(other)).is_ok())
    };
    entries.into_iter().find_map(probe)
}

/// The notes in the holding folder's `folders` so far, by vault folder (`compendium/bestiary`);
/// notes directly in one of `folders` count under its own path.
fn written(holding: &Path, folders: &[String]) -> Vec<(String, usize)> {
    let mut by_folder = BTreeMap::new();
    for folder in folders {
        let own = folder.trim_end_matches(['/', '\\']);
        for entry in fs::read_dir(holding.join(folder))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            let (mut notes, mut newest) = (0, SystemTime::UNIX_EPOCH);
            let name = if entry.file_type().is_ok_and(|k| k.is_dir()) {
                walk(&path, &mut notes, &mut newest);
                format!("{own}/{}", entry.file_name().to_string_lossy())
            } else {
                notes = 1;
                own.to_owned()
            };
            *by_folder.entry(name).or_insert(0) += notes;
        }
    }
    by_folder.into_iter().filter(|(_, n)| *n > 0).collect()
}

/// The counts by each folder's own name, as progress shows them.
fn by_name(written: &[(String, usize)]) -> Vec<(String, usize)> {
    let mut by_name = BTreeMap::new();
    for (path, notes) in written {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        *by_name.entry(name.to_owned()).or_insert(0) += notes;
    }
    by_name.into_iter().collect()
}

/// Counts the notes in `dir` and its folders, and finds when the newest was written.
fn walk(dir: &Path, notes: &mut usize, newest: &mut SystemTime) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        // The entry's own type, so a link counts as a note and is never followed.
        if entry.file_type().is_ok_and(|k| k.is_dir()) {
            walk(&path, notes, newest);
        } else {
            *notes += 1;
            let written = entry.metadata().and_then(|m| m.modified());
            *newest = (*newest).max(written.unwrap_or(SystemTime::UNIX_EPOCH));
        }
    }
}

/// The notes the profile's compendium and rules folders hold in the vault; `None` when they hold
/// none. It walks the folders, so the Engine runs it on a worker thread.
pub(crate) fn converted_notes(profile: &Profile) -> Option<ConvertedNotes> {
    let checked = checked_folders(profile).ok()?;
    // With no holding folder between conversions, the vault's own entries are probed.
    // ponytail: a disk mounted inside the vault is not probed; only the note count is at stake.
    let entries = fs::read_dir(&profile.vault).into_iter().flatten().flatten();
    // With nothing to tell, it goes by the platform.
    let case_blind = case_blind(entries.map(|e| e.path())).unwrap_or(cfg!(windows));
    let folders = replaced(checked, case_blind);
    let (mut notes, mut written) = (0, SystemTime::UNIX_EPOCH);
    for folder in &folders {
        walk(&profile.vault.join(folder), &mut notes, &mut written);
    }
    (notes > 0).then_some(ConvertedNotes {
        notes,
        written,
        folders,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use holding_folder::SwapFailed;

    // No real swap fails to put a folder back on demand, so the failure is made here.
    fn swap_failing(put_back: bool) -> impl FnOnce() -> Result<(), SwapFailed> {
        move || {
            Err(SwapFailed {
                error: std::io::Error::other("denied"),
                put_back,
            })
        }
    }

    #[test]
    fn the_holding_folder_tells_whether_the_vault_disk_ignores_letter_case() {
        let dir = tempfile::tempdir().unwrap();
        // A vault not made yet: its holding folder is made, then probed.
        let holding = holding_folder::create(&dir.path().join("New vault")).unwrap();

        // Learnt from the disk itself, whichever way it names folders, not guessed.
        assert!(case_blind([holding]).is_some());
    }

    #[test]
    fn a_swap_that_cannot_put_old_notes_back_keeps_them_and_says_where() {
        let holding = Path::new("vault").join(holding_folder::NAME);

        let ended = ended(Some(0), false, &holding, swap_failing(false));

        assert_eq!(
            ended,
            (
                false,
                format!(
                    "Could not put the notes into the vault (denied), and some of your old notes \
                     could not be put back: they are in {}.",
                    holding.display()
                ),
                Some(Fix::Vault),
                true
            )
        );
    }

    #[test]
    fn a_swap_that_put_everything_back_discards_the_holding_folder() {
        let holding = Path::new("vault").join(holding_folder::NAME);

        let ended = ended(Some(0), false, &holding, swap_failing(true));

        assert_eq!(
            ended,
            (
                false,
                "Could not put the notes into the vault (denied), so it was not changed.".into(),
                Some(Fix::Vault),
                false
            )
        );
    }
}
