//! Game data: downloads, unpacks and updates the archive at an address, one shared copy per
//! address in the data cache, and holds every rule about it. Each download runs on its own worker
//! thread and reports through [`Event::GameData`].
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::data_cache::{Cached, DataCache};
use serde::Deserialize;

use crate::{Book, DataState, Event, Group, downloader};

/// What an archive is for: game data must hold a books list; images need not.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    GameData,
    Images,
}

/// The most one download may unpack (Bart, VF-S10-T1): far above any real game data or book
/// images, so only an archive built to fill the disk reaches it.
const UNPACK_CAP: u64 = 64 * 1024 * 1024 * 1024;

/// How often a running download reports its progress.
const PROGRESS_STEP: u64 = 1024 * 1024;

pub(crate) struct GameData {
    cache: Arc<DataCache>,
    events: Sender<Event>,
    running: Arc<Running>,
}

type Running = Mutex<Downloads>;

#[derive(Default)]
struct Downloads {
    /// Each running download's cancel switch.
    cancels: HashMap<String, Arc<AtomicBool>>,
    /// How many downloads of each address have ended, so an update check can tell its answer
    /// is older than the state a download reported.
    ended: HashMap<String, u64>,
    /// Downloads `stop` reported stopping, until they end.
    stopping: HashSet<String>,
}

impl GameData {
    pub(crate) fn open(local_data: &Path, events: Sender<Event>) -> std::io::Result<Self> {
        Ok(Self {
            cache: Arc::new(DataCache::open(local_data)?),
            events,
            running: Arc::default(),
        })
    }

    /// Reports the address's copy, then asks the server, without downloading, whether there is
    /// newer data (or, with no copy yet, how big the download is). Both run on a worker thread,
    /// since reading the copy parses its books lists.
    pub(crate) fn check(&self, address: &str) {
        let ended = {
            let running = self.running.lock().unwrap();
            if running.cancels.contains_key(address) {
                return;
            }
            running.ended.get(address).copied()
        };
        let (cache, events, running, address) = (
            self.cache.clone(),
            self.events.clone(),
            self.running.clone(),
            address.to_owned(),
        );
        std::thread::spawn(move || {
            // Sends unless a download (or a release) ran meanwhile, which reports its own state.
            let report = |event| {
                // Held while sending, so a download starting now reports after this.
                let running = running.lock().unwrap();
                let current = !running.cancels.contains_key(&address)
                    && running.ended.get(&address) == ended.as_ref();
                if current {
                    let _ = events.send(event);
                }
                current
            };
            let state = |state| Event::GameData {
                address: address.clone(),
                state,
            };
            let cached = read(&cache, &address);
            if !report(state(state_of(cached.as_ref(), false))) {
                return;
            }
            let Ok(head) = downloader::head(&address) else {
                // Offline: the copy already reported stands, and the screens say so.
                let address = address.clone();
                report(Event::GameDataCheckFailed { address });
                return;
            };
            report(state(match &cached {
                Some(c) => state_of(Some(c), is_newer(c, &head)),
                None => DataState::Missing { size: head.size },
            }));
        });
    }

    /// Downloads and unpacks the archive at the address, unless it is already downloading.
    pub(crate) fn download(&self, address: &str, kind: Kind) {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut running = self.running.lock().unwrap();
            if running.cancels.contains_key(address) {
                return;
            }
            running.cancels.insert(address.to_owned(), cancel.clone());
        }
        let (cache, events, running) = (
            self.cache.clone(),
            self.events.clone(),
            self.running.clone(),
        );
        let address = address.to_owned();
        std::thread::spawn(move || {
            let outcome = fetch(&cache, &events, &running, &address, kind, &cancel);
            // What a download leaves behind goes whatever happened, so no partial folder stays.
            let _ = cache.discard(&address);
            let mut running = running.lock().unwrap();
            running.cancels.remove(&address);
            running.stopping.remove(&address);
            *running.ended.entry(address.clone()).or_default() += 1;
            if let Err(Stop::Failed(message)) = &outcome {
                let what = match kind {
                    Kind::GameData => "game data",
                    Kind::Images => "book images",
                };
                let _ = events.send(Event::Failed(format!(
                    "Could not download the {what}: {message}"
                )));
            }
            let state = match outcome {
                Err(Stop::NotGameData) => DataState::NotGameData,
                _ => state_of(read(&cache, &address).as_ref(), false),
            };
            send(&events, &address, state);
        });
    }

    /// Stops the address's download; the copy it would have replaced stays.
    pub(crate) fn cancel(&self, address: &str) {
        if let Some(cancel) = self.running.lock().unwrap().cancels.get(address) {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Stops the address's download and reports it stopping until it has, so a profile that
    /// switched it off still waits for it.
    pub(crate) fn stop(&self, address: &str) {
        // Held while reporting, so the download cannot report itself running after this.
        let mut running = self.running.lock().unwrap();
        if let Some(cancel) = running.cancels.get(address) {
            cancel.store(true, Ordering::Relaxed);
            send(&self.events, address, DataState::Stopping);
            running.stopping.insert(address.to_owned());
        }
    }

    /// Whether the address is downloading.
    pub(crate) fn is_running(&self, address: &str) -> bool {
        self.running.lock().unwrap().cancels.contains_key(address)
    }

    /// Whether the address's download is reported stopping and has not stopped yet.
    pub(crate) fn is_stopping(&self, address: &str) -> bool {
        self.running.lock().unwrap().stopping.contains(address)
    }

    /// The `data` folder of the address's copy, the one the converter reads; `None` until one is
    /// downloaded.
    pub(crate) fn data_folder(&self, address: &str) -> Option<PathBuf> {
        self.cache.read(address)?;
        find_data(&self.cache.folder(address), 2)
    }

    /// The top of the address's book images copy, the folder the converter copies pictures from:
    /// inside the archive's one top folder, when it has one as a repository's archive does. `None`
    /// until one is downloaded.
    pub(crate) fn images_folder(&self, address: &str) -> Option<PathBuf> {
        self.cache.read(address)?;
        let folder = self.cache.folder(address);
        // Files are left out: the cache keeps its own record of the download beside the entries.
        // ponytail: an archive whose only entry is one picture folder, with no top folder, is read
        // as having a top folder; look for the pictures' own folders if such archives turn up.
        let entries = fs::read_dir(&folder).ok()?.flatten().map(|e| e.path());
        let mut folders = entries.filter(|p| p.is_dir());
        match (folders.next(), folders.next()) {
            (Some(top), None) => Some(top),
            _ => Some(folder),
        }
    }

    /// Removes the address's copy, once no profile uses the address any more.
    pub(crate) fn release(&self, address: &str) -> Result<(), String> {
        // Held while removing, so a running download cannot put its copy back afterwards.
        let mut running = self.running.lock().unwrap();
        if let Some(cancel) = running.cancels.get(address) {
            cancel.store(true, Ordering::Relaxed);
        }
        // Counted as an ended download, so a check reading the copy now drops its answer.
        *running.ended.entry(address.to_owned()).or_default() += 1;
        self.cache
            .remove(address)
            .map_err(|e| format!("Could not remove the unused game data: {e}"))
    }
}

enum Stop {
    Cancelled,
    NotGameData,
    Failed(String),
}

fn fetch(
    cache: &DataCache,
    events: &Sender<Event>,
    running: &Running,
    address: &str,
    kind: Kind,
    cancel: &AtomicBool,
) -> Result<(), Stop> {
    let failed = |e: std::io::Error| Stop::Failed(e.to_string());
    let started = Instant::now();
    // Under the lock `stop` holds, so a stopped download never reports itself running again.
    let report = |state| {
        let _running = running.lock().unwrap();
        if !cancel.load(Ordering::Relaxed) {
            send(events, address, state);
        }
    };
    report(DataState::Downloading {
        bytes: 0,
        elapsed: Duration::ZERO,
    });
    let mut archive = BufWriter::new(cache.archive(address).map_err(failed)?);
    let mut next_report = PROGRESS_STEP;
    let head = downloader::get(address, &mut archive, |bytes| {
        if bytes >= next_report {
            next_report = bytes + PROGRESS_STEP;
            let elapsed = started.elapsed();
            report(DataState::Downloading { bytes, elapsed });
        }
        !cancel.load(Ordering::Relaxed)
    })
    .map_err(|e| match e {
        downloader::Error::Cancelled => Stop::Cancelled,
        downloader::Error::Failed(message) => Stop::Failed(message),
    })?;
    let file = archive.into_inner().map_err(|e| failed(e.into_error()))?;
    let bytes = file.metadata().map_err(failed)?.len();
    drop(file);
    report(DataState::Unpacking);
    let unpacked = cache
        .unpack(address, UNPACK_CAP, || cancel.load(Ordering::Relaxed))
        .map_err(|e| match e.kind() {
            _ if cancel.load(Ordering::Relaxed) => Stop::Cancelled,
            std::io::ErrorKind::InvalidData => Stop::NotGameData,
            _ => failed(e),
        })?;
    if kind == Kind::GameData && read_books(&unpacked).is_none() {
        return Err(Stop::NotGameData);
    }
    let downloaded = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    // Checked under the lock `release` holds, so a copy no profile uses is never put back, and
    // a Cancel pressed while unpacking still keeps the copy there was.
    let _running = running.lock().unwrap();
    if cancel.load(Ordering::Relaxed) {
        return Err(Stop::Cancelled);
    }
    cache
        .replace(&Cached {
            address: address.to_owned(),
            etag: head.etag,
            last_modified: head.last_modified,
            bytes,
            downloaded,
            books: Vec::new(),
        })
        .map_err(failed)
}

fn send(events: &Sender<Event>, address: &str, state: DataState) {
    let _ = events.send(Event::GameData {
        address: address.to_owned(),
        state,
    });
}

/// The address's copy, with the books its lists hold.
fn read(cache: &DataCache, address: &str) -> Option<Cached> {
    let cached = cache.read(address)?;
    // ponytail: the lists are read again on every check, a few MB at most; keep them in
    // `forge.yaml` if opening a profile ever feels slow.
    let books = read_books(&cache.folder(address)).unwrap_or_default();
    Some(Cached { books, ..cached })
}

fn state_of(cached: Option<&Cached>, newer: bool) -> DataState {
    match cached {
        Some(c) => DataState::Ready {
            books: c.books.clone(),
            bytes: c.bytes,
            downloaded: UNIX_EPOCH + Duration::from_secs(c.downloaded),
            newer,
        },
        None => DataState::Missing { size: None },
    }
}

/// Whether the server's validators say the file changed since the copy was downloaded.
fn is_newer(cached: &Cached, head: &downloader::Head) -> bool {
    match (&cached.etag, &head.etag) {
        (Some(old), Some(new)) => old != new,
        _ => match (&cached.last_modified, &head.last_modified) {
            (Some(old), Some(new)) => old != new,
            _ => false,
        },
    }
}

/// One entry of a books or adventures list: the fields 5eTools and Pf2eTools lists share.
#[derive(Deserialize)]
struct Entry {
    id: String,
    name: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    published: String,
}

/// Entries are parsed one by one, so an odd one is skipped rather than losing the whole list.
#[derive(Deserialize)]
struct BooksList {
    book: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct AdventuresList {
    adventure: Vec<serde_json::Value>,
}

fn entries(list: Vec<serde_json::Value>) -> impl Iterator<Item = Entry> {
    list.into_iter()
        .filter_map(|e| serde_json::from_value(e).ok())
}

/// The books and adventures, core rules first, then supplements, then adventures, each in the
/// lists' own order; or None when the archive has no readable books list (`data/books.json`).
fn read_books(unpacked: &Path) -> Option<Vec<Book>> {
    let data = find_data(unpacked, 2)?;
    let text = fs::read_to_string(data.join("books.json")).ok()?;
    let books: BooksList = serde_json::from_str(&text).ok()?;
    let adventures = fs::read_to_string(data.join("adventures.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<AdventuresList>(&text).ok())
        .map_or_else(Vec::new, |list| list.adventure);
    Some(to_books(books.book, adventures, None))
}

/// The books and adventures a homebrew file holds, in its `book` and `adventure` lists, by group
/// as [`read_books`] gives them; none when it has neither, or cannot be read.
pub(crate) fn homebrew_books(file: &Path) -> Vec<Book> {
    #[derive(Deserialize)]
    struct Brew {
        #[serde(default)]
        book: Vec<serde_json::Value>,
        #[serde(default)]
        adventure: Vec<serde_json::Value>,
    }
    let brew = fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str::<Brew>(&text).ok());
    brew.map_or_else(Vec::new, |b| to_books(b.book, b.adventure, Some(file)))
}

/// The converter's picture fallbacks for the homebrew files: each internal picture a file links
/// (`wowaz/wowaz-dracthyr.webp`), mapped to the one file of that name in the homebrew file's
/// folder or below, as a `file:` URL. A picture two or more files there share gets a warning line
/// naming it instead, and one no file there shares is left out. The `vault` below the homebrew
/// folder, and the `replaced` folders and holding folder in it even when the vault is the homebrew
/// folder, are never looked in: a picture an earlier run copied there would count as a second file.
pub(crate) fn homebrew_pictures(
    files: &[PathBuf],
    vault: &Path,
    replaced: [&str; 2],
) -> (BTreeMap<String, String>, Vec<String>) {
    let vault = std::path::absolute(vault).unwrap_or_else(|_| vault.to_path_buf());
    // ponytail: compared as written, so a replaced folder named in other letter case on a disk
    // that ignores case is still looked in; compare as `conversion::replaced` does if that turns up.
    let in_vault = [replaced[0], replaced[1], crate::holding_folder::NAME].map(|f| vault.join(f));
    let skip = [&in_vault[..], &[vault]].concat();
    let mut found: BTreeMap<String, BTreeSet<PathBuf>> = BTreeMap::new();
    for file in files {
        let json = fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok());
        let mut links = BTreeSet::new();
        internal_pictures(&json.unwrap_or_default(), &mut links);
        let folder = std::path::absolute(file).ok();
        let Some(folder) = folder.as_deref().and_then(Path::parent) else {
            continue;
        };
        if links.is_empty() {
            continue;
        }
        let mut by_name = HashMap::new();
        // ponytail: walks the whole folder per conversion; a homebrew file kept at a drive's top
        // would walk the drive, so bound the depth if such setups turn up.
        files_below(folder, &skip, &mut by_name);
        for link in links {
            let name = link.rsplit('/').next().unwrap_or(&link);
            if let Some(paths) = by_name.get(std::ffi::OsStr::new(name)) {
                found.entry(link).or_default().extend(paths.iter().cloned());
            }
        }
    }
    let mut fallbacks = BTreeMap::new();
    let mut warnings = Vec::new();
    for (link, paths) in found {
        match paths.first().filter(|_| paths.len() == 1) {
            Some(path) => {
                fallbacks.insert(link, file_url(path));
            }
            None => warnings.push(format!(
                "Warning: {} files beside the homebrew are named like its picture {link}, so none \
                 of them is used",
                paths.len()
            )),
        }
    }
    (fallbacks, warnings)
}

/// Every internal picture path in the JSON: the `path` of each `{"type": "internal"}` link.
fn internal_pictures(json: &serde_json::Value, into: &mut BTreeSet<String>) {
    match json {
        serde_json::Value::Object(map) => {
            if map.get("type").and_then(|t| t.as_str()) == Some("internal")
                && let Some(path) = map.get("path").and_then(|p| p.as_str())
            {
                into.insert(path.to_owned());
            }
            map.values().for_each(|v| internal_pictures(v, into));
        }
        serde_json::Value::Array(list) => list.iter().for_each(|v| internal_pictures(v, into)),
        _ => {}
    }
}

/// Every file in the folder and its subfolders but those in `skip`, by file name; links to folders
/// are not followed.
fn files_below(
    folder: &Path,
    skip: &[PathBuf],
    into: &mut HashMap<std::ffi::OsString, Vec<PathBuf>>,
) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(t) if t.is_dir() && !skip.contains(&entry.path()) => {
                files_below(&entry.path(), skip, into)
            }
            Ok(t) if t.is_file() => into
                .entry(entry.file_name())
                .or_default()
                .push(entry.path()),
            _ => {}
        }
    }
}

/// The `file:` URL of an absolute path, as the converter reads one: it decodes `%XX` escapes and
/// would read a bare `+` as a space, so every byte outside letters, digits and `-._~/:` is escaped.
fn file_url(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    // `/home/a` becomes `file:///home/a`, `C:/a` becomes `file:///C:/a`.
    let mut url = String::from("file:///");
    for b in path.strip_prefix('/').unwrap_or(&path).bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                url.push(b as char)
            }
            _ => url.push_str(&format!("%{b:02X}")),
        }
    }
    url
}

/// A books list and an adventures list as books, core rules first, then supplements, then
/// adventures, each in the lists' own order; `homebrew` is the file they come from, if one.
fn to_books(
    books: Vec<serde_json::Value>,
    adventures: Vec<serde_json::Value>,
    homebrew: Option<&Path>,
) -> Vec<Book> {
    let group = |e: &Entry| match e.group.as_str() {
        "core" => Group::CoreRules,
        _ => Group::Supplements,
    };
    let books = entries(books).map(|e| (group(&e), e));
    let adventures = entries(adventures).map(|e| (Group::Adventures, e));
    let mut all: Vec<Book> = books
        .chain(adventures)
        .map(|(group, e)| Book {
            code: e.id,
            name: e.name,
            year: e.published.chars().take(4).collect(),
            group,
            homebrew: homebrew.map(Path::to_path_buf),
        })
        .collect();
    all.sort_by_key(|b| b.group);
    all
}

/// The `data` folder holding `books.json`, at the top or inside a folder or two (an archive of a
/// repository has its name as the top folder).
fn find_data(dir: &Path, depth: usize) -> Option<PathBuf> {
    let data = dir.join("data");
    if data.join("books.json").is_file() {
        return Some(data);
    }
    if depth == 0 {
        return None;
    }
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .find_map(|p| find_data(&p, depth - 1))
}
