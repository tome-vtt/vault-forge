//! Game data through the Engine's front door, downloading from a small local web server.
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use vault_forge_engine::{
    Book, Command, DataState, Engine, Event, Group, Profile, ProfileDraft, Rules,
};

/// Each path's version (its ETag) and body.
type Files = HashMap<String, (u32, Vec<u8>)>;

/// A held HEAD answers once `go` is sent, then sends on `answered`.
type Held = Arc<Mutex<Option<(Receiver<()>, Sender<()>)>>>;

/// Serves files from memory with an ETag that changes on every `put`, and counts the GETs.
/// `/endless.zip` never finishes, for Cancel; `/stalled.zip` sends headers, then nothing.
struct Server {
    url: String,
    files: Arc<Mutex<Files>>,
    gets: Arc<AtomicUsize>,
    held: Held,
}

impl Server {
    fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let files: Arc<Mutex<Files>> = Arc::default();
        let gets = Arc::new(AtomicUsize::new(0));
        let held: Held = Arc::default();
        let (f, g, h) = (files.clone(), gets.clone(), held.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (f, g, h) = (f.clone(), g.clone(), h.clone());
                std::thread::spawn(move || serve(stream, &f, &g, &h));
            }
        });
        Server {
            url,
            files,
            gets,
            held,
        }
    }

    /// Holds the next HEAD until the first sender is used; the receiver hears once it answered.
    fn hold_next_head(&self) -> (Sender<()>, Receiver<()>) {
        let (go, wait) = channel();
        let (done, answered) = channel();
        *self.held.lock().unwrap() = Some((wait, done));
        (go, answered)
    }

    fn put(&self, path: &str, body: Vec<u8>) -> String {
        let mut files = self.files.lock().unwrap();
        let version = files.get(path).map_or(1, |(v, _)| v + 1);
        files.insert(path.into(), (version, body));
        format!("{}{path}", self.url)
    }

    fn gets(&self) -> usize {
        self.gets.load(Ordering::SeqCst)
    }
}

fn serve(stream: TcpStream, files: &Mutex<Files>, gets: &AtomicUsize, held: &Held) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request = String::new();
    reader.read_line(&mut request).unwrap();
    let mut header = String::new();
    while reader.read_line(&mut header).unwrap() > 2 {
        header.clear();
    }
    let mut parts = request.split_whitespace();
    let (method, path) = (parts.next().unwrap(), parts.next().unwrap().to_owned());
    let mut out = stream;
    if method == "GET" {
        gets.fetch_add(1, Ordering::SeqCst);
    }
    let hold = match method {
        "HEAD" => held.lock().unwrap().take(),
        _ => None,
    };
    if let Some((go, _)) = &hold {
        go.recv().unwrap();
    }
    if path == "/endless.zip" {
        let _ = write!(
            out,
            "HTTP/1.1 200 OK\r\nContent-Length: 1099511627776\r\n\r\n"
        );
        // Trickles until the client hangs up.
        while out.write_all(&[0; 64 * 1024]).is_ok() {
            std::thread::sleep(Duration::from_millis(5));
        }
        return;
    }
    if path == "/stalled.zip" {
        let _ = write!(
            out,
            "HTTP/1.1 200 OK\r\nContent-Length: 1099511627776\r\n\r\n"
        );
        // Silent until the client hangs up, so its download never gets to see a cancel.
        let _ = std::io::Read::read(&mut reader, &mut [0; 1]);
        return;
    }
    let Some((version, body)) = files.lock().unwrap().get(&path).cloned() else {
        let _ = write!(out, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let _ = write!(
        out,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v{version}\"\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if method == "GET" {
        let _ = out.write_all(&body);
    }
    drop(out);
    if let Some((_, answered)) = hold {
        answered.send(()).unwrap();
    }
}

fn zip(files: &[(&str, String)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, text) in files {
        zip.start_file(*name, stored).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A books or adventures list as 5eTools and Pf2eTools write it, from `(id, name, group,
/// published)`.
fn list(key: &str, entries: &[(&str, &str, &str, &str)]) -> String {
    let entries: Vec<String> = entries
        .iter()
        .map(|(id, name, group, published)| {
            format!(
                r#"{{"name": "{name}", "id": "{id}", "source": "{id}", "group": "{group}",
                    "published": "{published}", "contents": []}}"#
            )
        })
        .collect();
    format!(r#"{{"{key}": [{}]}}"#, entries.join(","))
}

/// 5eTools-shaped game data, inside a top folder as a repository archive has it.
fn game_data(books: usize, adventures: usize) -> Vec<u8> {
    let numbered = |key: &str, prefix: &str, n: usize| {
        let ids: Vec<String> = (1..=n).map(|i| format!("{prefix}{i}")).collect();
        let entries: Vec<_> = ids
            .iter()
            .map(|id| (id.as_str(), id.as_str(), "supplement", "2020-01-01"))
            .collect();
        list(key, &entries)
    };
    zip(&[
        ("5etools-src/data/books.json", numbered("book", "B", books)),
        (
            "5etools-src/data/adventures.json",
            numbered("adventure", "A", adventures),
        ),
        ("5etools-src/data/bestiary/bestiary-mm.json", "{}".into()),
    ])
}

fn start(dir: &Path) -> (Engine, Receiver<Event>) {
    Engine::start(dir.to_path_buf(), dir.join("local")).unwrap()
}

fn create(engine: &Engine, events: &Receiver<Event>, name: &str, address: &str) -> Profile {
    engine.send(Command::CreateProfile(ProfileDraft {
        name: name.into(),
        rules: Rules::Dnd5e,
        address: address.into(),
        // A folder that is there, so Convert looks past the vault to the game data.
        vault: std::env::temp_dir().display().to_string(),
    }));
    let id = events
        .try_iter()
        .find_map(|e| match e {
            Event::ProfileCreated(id) => Some(id),
            _ => None,
        })
        .unwrap();
    engine.profiles().into_iter().find(|p| p.id == id).unwrap()
}

/// Waits for the address's game data to reach a state the test is looking for.
fn wait(events: &Receiver<Event>, address: &str, wanted: impl Fn(&DataState) -> bool) -> DataState {
    loop {
        match events.recv_timeout(Duration::from_secs(30)) {
            Ok(Event::GameData { address: a, state }) if a == address && wanted(&state) => {
                return state;
            }
            Ok(Event::Failed(message)) => panic!("{message}"),
            Ok(_) => {}
            Err(e) => panic!("no wanted state for {address}: {e}"),
        }
    }
}

fn ready(state: &DataState) -> bool {
    matches!(state, DataState::Ready { .. })
}

fn books(state: DataState) -> usize {
    book_list(state).len()
}

fn book_list(state: DataState) -> Vec<Book> {
    match state {
        DataState::Ready { books, .. } => books,
        other => panic!("not ready: {other:?}"),
    }
}

fn book(code: &str, name: &str, year: &str, group: Group) -> Book {
    Book {
        code: code.into(),
        name: name.into(),
        year: year.into(),
        group,
        homebrew: None,
    }
}

fn cache_entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("local").join("data"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_good_archive_becomes_ready_with_its_book_count() {
    let server = Server::start();
    let address = server.put("/5e/data.zip", game_data(3, 2));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);

    engine.send(Command::DownloadGameData(profile));

    let state = wait(&events, &address, ready);
    assert!(state.can_convert());
    assert_eq!(books(state), 5);
    let entries = cache_entries(dir.path());
    assert_eq!(entries.len(), 1, "{entries:?}");
    let folder = dir.path().join("local").join("data").join(&entries[0]);
    assert!(folder.join("5etools-src/data/books.json").is_file());
}

#[test]
fn downloaded_data_is_kept_in_the_local_folder_not_the_app_data_folder() {
    let server = Server::start();
    let address = server.put("/5e/data.zip", game_data(3, 2));
    let dir = tempfile::tempdir().unwrap();
    let (app_data, local) = (dir.path().join("roaming"), dir.path().join("local"));
    let (engine, events) = Engine::start(app_data.clone(), local.clone()).unwrap();
    let profile = create(&engine, &events, "Thursday", &address);

    engine.send(Command::DownloadGameData(profile));
    wait(&events, &address, ready);

    let mut kept: Vec<_> = std::fs::read_dir(&app_data)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    kept.sort();
    assert_eq!(kept, ["profiles", "templates"], "no game data roams");
    assert_eq!(std::fs::read_dir(local.join("data")).unwrap().count(), 1);
}

#[test]
fn an_archive_with_no_books_list_is_refused_and_the_previous_copy_kept() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 0));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, ready);

    server.put(
        "/data.zip",
        zip(&[("notes/session-1.md", "# Notes".into())]),
    );
    engine.send(Command::DownloadGameData(profile.clone()));

    let state = wait(&events, &address, |s| {
        !matches!(s, DataState::Downloading { .. } | DataState::Unpacking)
    });
    assert_eq!(state, DataState::NotGameData);
    assert!(!state.can_convert());
    assert_eq!(cache_entries(dir.path()).len(), 1);
    engine.send(Command::CheckGameData(profile.id));
    assert_eq!(books(wait(&events, &address, |_| true)), 3);
}

#[test]
fn a_download_that_is_not_an_archive_at_all_is_refused() {
    let server = Server::start();
    let address = server.put("/page", b"<html>Sign in</html>".to_vec());
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);

    engine.send(Command::DownloadGameData(profile));

    let state = wait(&events, &address, |s| {
        !matches!(s, DataState::Downloading { .. } | DataState::Unpacking)
    });
    assert_eq!(state, DataState::NotGameData);
    assert!(cache_entries(dir.path()).is_empty());
}

#[test]
fn cancel_leaves_no_partial_folder() {
    let server = Server::start();
    let address = format!("{}/endless.zip", server.url);
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);

    engine.send(Command::DownloadGameData(profile.clone()));
    wait(
        &events,
        &address,
        |s| matches!(s, DataState::Downloading { bytes, .. } if *bytes > 0),
    );
    assert!(
        !cache_entries(dir.path()).is_empty(),
        "the download writes as it goes"
    );
    engine.send(Command::CancelDownload(profile.id));

    let state = wait(&events, &address, |s| {
        !matches!(s, DataState::Downloading { .. })
    });
    assert_eq!(state, DataState::Missing { size: None });
    assert!(cache_entries(dir.path()).is_empty());
}

#[test]
fn switching_images_off_mid_download_stops_it_and_leaves_no_partial_folder() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let images = format!("{}/endless.zip", server.url);
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    engine.send(Command::DownloadGameData(profile.clone()));
    let mut data = HashMap::from([(address.clone(), wait(&events, &address, ready))]);
    let copies = cache_entries(dir.path());
    let profile = Profile {
        images: true,
        images_address: images.clone(),
        ..profile
    };
    engine.send(Command::DownloadImages(profile.clone()));
    wait(
        &events,
        &images,
        |s| matches!(s, DataState::Downloading { bytes, .. } if *bytes > 0),
    );

    engine.send(Command::SaveProfile(Profile {
        images: false,
        ..profile
    }));

    // Until the cancelled download has stopped, Convert stays off.
    let saved = engine.profiles().remove(0);
    let stopping = wait(&events, &images, |s| *s == DataState::Stopping);
    data.insert(images.clone(), stopping);
    assert!(saved.is_downloading(&data));
    assert_eq!(
        saved.convert_blocker(&data, true, None),
        Some("Waiting for the game data download to finish.")
    );
    // Nothing reports it running again once it is stopping.
    let stopped = wait(&events, &images, |_| true);
    assert_eq!(stopped, DataState::Missing { size: None });
    data.insert(images.clone(), stopped);
    assert_ne!(
        saved.convert_blocker(&data, true, None),
        Some("Waiting for the game data download to finish.")
    );
    // The Engine's own refusal ends too, once the download has stopped.
    engine.send(Command::Convert(saved.id.clone()));
    // Given once the vault is looked for, off the caller's thread.
    let mut answers = std::iter::from_fn(|| events.recv_timeout(Duration::from_secs(30)).ok());
    let refused = answers.find_map(|e| match e {
        Event::Failed(message) => Some(message),
        _ => None,
    });
    assert_eq!(refused.as_deref(), Some("Choose at least one book first."));
    assert_eq!(cache_entries(dir.path()), copies);
}

#[test]
fn convert_waits_for_switched_off_images_to_stop_downloading() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(1, 0));
    let images = format!("{}/stalled.zip", server.url);
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, ready);
    let profile = Profile {
        images: true,
        images_address: images.clone(),
        ..profile
    };
    engine.send(Command::DownloadImages(profile.clone()));
    wait(&events, &images, |s| {
        matches!(s, DataState::Downloading { .. })
    });

    engine.send(Command::SaveProfile(Profile {
        images: false,
        ..profile.clone()
    }));
    wait(&events, &images, |s| *s == DataState::Stopping);
    engine.send(Command::Convert(profile.id));

    let refused = events.try_iter().find_map(|e| match e {
        Event::Failed(message) => Some(message),
        _ => None,
    });
    assert_eq!(
        refused.as_deref(),
        Some("Waiting for the game data download to finish.")
    );
}

#[test]
fn convert_is_refused_while_the_profiles_game_data_is_downloading() {
    let server = Server::start();
    let address = format!("{}/stalled.zip", server.url);
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, |s| {
        matches!(s, DataState::Downloading { .. })
    });

    engine.send(Command::Convert(profile.id));

    let after: Vec<Event> = events.try_iter().collect();
    let refused = after.iter().find_map(|e| match e {
        Event::Failed(message) => Some(message.as_str()),
        _ => None,
    });
    assert_eq!(
        refused,
        Some("Waiting for the game data download to finish.")
    );
    assert!(
        !after
            .iter()
            .any(|e| matches!(e, Event::ConversionStarted(_))),
        "no conversion starts"
    );
}

#[test]
fn another_profiles_cancelled_images_download_does_not_hold_back_convert() {
    let server = Server::start();
    let images = format!("{}/stalled.zip", server.url);
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let [thursday, sunday] = [("Thursday", true), ("Sunday", false)].map(|(name, on)| {
        let address = server.put(&format!("/{name}.zip"), game_data(1, 0));
        let profile = Profile {
            images: on,
            images_address: images.clone(),
            ..create(&engine, &events, name, &address)
        };
        engine.send(Command::SaveProfile(profile.clone()));
        profile
    });
    engine.send(Command::DownloadImages(thursday.clone()));
    wait(&events, &images, |s| {
        matches!(s, DataState::Downloading { .. })
    });

    engine.send(Command::CancelDownload(thursday.id));
    engine.send(Command::Convert(sunday.id));

    // Given once the vault is looked for, off the caller's thread.
    let mut answers = std::iter::from_fn(|| events.recv_timeout(Duration::from_secs(30)).ok());
    let refused = answers.find_map(|e| match e {
        Event::Failed(message) => Some(message),
        _ => None,
    });
    assert_eq!(refused.as_deref(), Some("Fix the game data address first."));
}

#[test]
fn switching_images_off_with_nothing_downloading_reports_nothing_stopping() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(1, 0));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = Profile {
        images: true,
        images_address: format!("{}/images.zip", server.url),
        ..create(&engine, &events, "Thursday", &address)
    };
    engine.send(Command::SaveProfile(profile.clone()));

    engine.send(Command::SaveProfile(Profile {
        images: false,
        ..profile
    }));

    // A stop is reported before the save returns, so it would be waiting here already.
    let stopping = events.try_iter().any(|e| {
        matches!(
            e,
            Event::GameData {
                state: DataState::Stopping,
                ..
            }
        )
    });
    assert!(!stopping);
}

#[test]
fn switching_images_off_leaves_another_profiles_images_download_running() {
    let server = Server::start();
    let images = format!("{}/endless.zip", server.url);
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let [thursday, sunday] =
        [("Thursday", "/thursday.zip"), ("Sunday", "/sunday.zip")].map(|(name, path)| {
            let profile = Profile {
                images: true,
                images_address: images.clone(),
                ..create(&engine, &events, name, &server.put(path, game_data(1, 0)))
            };
            engine.send(Command::SaveProfile(profile.clone()));
            profile
        });
    engine.send(Command::DownloadGameData(sunday.clone()));
    let ready = wait(&events, &sunday.address, ready);
    let mut data = HashMap::from([(sunday.address.clone(), ready)]);
    engine.send(Command::DownloadImages(thursday.clone()));
    let bytes = |s: &DataState| match s {
        DataState::Downloading { bytes, .. } => *bytes,
        _ => 0,
    };
    let before = bytes(&wait(&events, &images, |s| bytes(s) > 0));

    engine.send(Command::SaveProfile(Profile {
        images: false,
        ..sunday.clone()
    }));

    // Far past the few reports already on their way when a cancel lands.
    let running = wait(&events, &images, |s| {
        assert_ne!(*s, DataState::Stopping);
        bytes(s) > before + 8 * 1024 * 1024
    });
    // Another profile's images download holds back neither Convert nor the address.
    data.insert(images.clone(), running);
    let sunday = engine
        .profiles()
        .into_iter()
        .find(|p| p.id == sunday.id)
        .unwrap();
    assert!(!sunday.is_downloading(&data));
    assert_ne!(
        sunday.convert_blocker(&data, true, None),
        Some("Waiting for the game data download to finish.")
    );
    engine.send(Command::CancelDownload(thursday.id));
    wait(&events, &images, |s| bytes(s) == 0);
}

#[test]
fn two_profiles_on_one_address_share_one_cached_folder() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let thursday = create(&engine, &events, "Thursday", &address);
    let friday = create(&engine, &events, "Friday", &address);

    engine.send(Command::DownloadGameData(thursday));
    wait(&events, &address, ready);
    engine.send(Command::CheckGameData(friday.id));

    assert_eq!(books(wait(&events, &address, |_| true)), 5);
    assert_eq!(cache_entries(dir.path()).len(), 1);
    assert_eq!(server.gets(), 1);
}

#[test]
fn deleting_the_last_profile_on_an_address_removes_its_folder() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let thursday = create(&engine, &events, "Thursday", &address);
    let friday = create(&engine, &events, "Friday", &address);
    engine.send(Command::DownloadGameData(thursday.clone()));
    wait(&events, &address, ready);

    engine.send(Command::DeleteProfile(thursday.id));
    assert_eq!(cache_entries(dir.path()).len(), 1, "Friday still uses it");
    engine.send(Command::DeleteProfile(friday.id));

    assert!(cache_entries(dir.path()).is_empty());
}

#[test]
fn changing_a_profiles_address_removes_the_copy_no_profile_uses_any_more() {
    let server = Server::start();
    let old = server.put("/old.zip", game_data(3, 2));
    let new = server.put("/new.zip", game_data(1, 0));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &old);
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &old, ready);

    engine.send(Command::SaveProfile(Profile {
        address: new.clone(),
        ..profile
    }));

    assert!(cache_entries(dir.path()).is_empty());
    assert_eq!(engine.profiles()[0].address, new);
}

#[test]
fn a_changed_archive_is_reported_as_newer_but_downloaded_only_on_update() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, ready);
    engine.send(Command::CheckGameData(profile.id.clone()));
    let unchanged = wait(&events, &address, |_| true);
    assert!(matches!(unchanged, DataState::Ready { newer: false, .. }));

    server.put("/data.zip", game_data(4, 2));
    engine.send(Command::CheckGameData(profile.id.clone()));

    let newer = wait(&events, &address, |s| {
        matches!(s, DataState::Ready { newer: true, .. })
    });
    assert_eq!(books(newer), 5, "still the old copy");
    assert_eq!(server.gets(), 1, "nothing downloaded");

    engine.send(Command::DownloadGameData(profile));
    // Earlier checks may still report the old copy, so wait for the new one.
    let updated = wait(
        &events,
        &address,
        |s| matches!(s, DataState::Ready { books, .. } if books.len() == 6),
    );
    assert!(matches!(updated, DataState::Ready { newer: false, .. }));
}

#[test]
fn a_game_data_check_that_cannot_reach_the_server_says_so_and_the_copy_still_converts() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, ready);
    // The server is gone, as with no internet connection.
    server.files.lock().unwrap().clear();

    engine.send(Command::CheckGameData(profile.id.clone()));

    let mut copy = None;
    loop {
        match events.recv_timeout(Duration::from_secs(30)).unwrap() {
            Event::GameData { address: a, state } if a == address => copy = Some(state),
            Event::GameDataCheckFailed { address: a } if a == address => break,
            Event::Failed(message) => panic!("{message}"),
            _ => {}
        }
    }
    let copy = copy.expect("the copy is reported first");
    assert!(copy.can_convert(), "{copy:?}");
    assert_eq!(books(copy), 5);
}

#[test]
fn a_game_data_check_the_server_answers_reports_no_failure() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(1, 0));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, ready);
    let (go, answered) = server.hold_next_head();

    engine.send(Command::CheckGameData(profile.id));
    go.send(()).unwrap();
    answered.recv_timeout(Duration::from_secs(30)).unwrap();
    // The check's last report follows the server's answer.
    wait(&events, &address, ready);
    wait(&events, &address, ready);

    assert!(
        !events
            .try_iter()
            .any(|e| matches!(e, Event::GameDataCheckFailed { .. }))
    );
}

#[test]
fn images_are_a_second_download_only_when_switched_on_with_their_size_shown_first() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let images_zip = zip(&[("img/covers/PHB.webp", "x".repeat(5000))]);
    let size = images_zip.len() as u64;
    let images = server.put("/img.zip", images_zip);
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    assert!(!profile.images, "off by default");

    engine.send(Command::SaveProfile(Profile {
        images_address: images.clone(),
        ..profile.clone()
    }));
    engine.send(Command::DownloadGameData(engine.profiles().remove(0)));
    wait(&events, &address, ready);
    assert_eq!(server.gets(), 1, "images switched off");

    engine.send(Command::SaveProfile(Profile {
        images: true,
        images_address: images.clone(),
        ..profile.clone()
    }));
    // Switching images on checks them, so their size shows before anything downloads.
    let before = wait(&events, &images, |s| {
        matches!(s, DataState::Missing { size: Some(_) })
    });
    assert_eq!(before, DataState::Missing { size: Some(size) });

    engine.send(Command::DownloadImages(engine.profiles().remove(0)));
    wait(&events, &images, ready);
    assert_eq!(server.gets(), 2);
    let cache = dir.path().join("local").join("data");
    let entries = cache_entries(dir.path());
    assert!(
        entries
            .iter()
            .any(|e| cache.join(e).join("img/covers/PHB.webp").is_file()),
        "{entries:?}"
    );
}

#[test]
fn update_fetches_only_the_game_data_and_leaves_ready_images_alone() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let images = server.put("/img.zip", zip(&[("img/a.webp", "x".into())]));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    let profile = Profile {
        images: true,
        images_address: images.clone(),
        ..profile
    };
    engine.send(Command::SaveProfile(profile.clone()));
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, ready);
    engine.send(Command::DownloadImages(profile.clone()));
    wait(&events, &images, ready);
    assert_eq!(server.gets(), 2);

    server.put("/data.zip", game_data(4, 2));
    engine.send(Command::DownloadGameData(profile));

    wait(
        &events,
        &address,
        |s| matches!(s, DataState::Ready { books, .. } if books.len() == 6),
    );
    assert_eq!(server.gets(), 3, "the images were not downloaded again");
}

#[test]
fn an_update_check_answered_after_a_download_does_not_overwrite_its_state() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, ready);

    server.put("/data.zip", game_data(4, 2));
    let (go, answered) = server.hold_next_head();
    engine.send(Command::CheckGameData(profile.id.clone()));
    assert_eq!(
        books(wait(&events, &address, |_| true)),
        5,
        "the copy, at once"
    );
    engine.send(Command::DownloadGameData(profile));
    wait(
        &events,
        &address,
        |s| matches!(s, DataState::Ready { books, .. } if books.len() == 6),
    );
    go.send(()).unwrap();
    answered.recv().unwrap();

    // The late answer is about the copy the download replaced, so nothing more is reported.
    // Closing the Engine ends the events only once every worker, the late check too, has ended.
    drop(engine);
    let late: Vec<Event> = events.iter().collect();
    assert!(late.is_empty(), "stale state reported: {late:?}");
}

#[test]
fn an_address_is_refused_for_book_images_when_it_is_game_data_and_the_other_way_round() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let images = server.put("/img.zip", zip(&[("img/a.webp", "x".into())]));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let thursday = create(&engine, &events, "Thursday", &address);

    engine.send(Command::SaveProfile(Profile {
        images: true,
        images_address: address.clone(),
        ..thursday.clone()
    }));
    assert!(events.try_iter().any(|e| matches!(e, Event::Failed(_))));
    assert_eq!(engine.profiles()[0].images_address, "");

    engine.send(Command::SaveProfile(Profile {
        images_address: images.clone(),
        ..thursday
    }));
    engine.send(Command::CreateProfile(ProfileDraft {
        name: "Friday".into(),
        rules: Rules::Dnd5e,
        address: images,
        vault: std::env::temp_dir().display().to_string(),
    }));
    assert!(events.try_iter().any(|e| matches!(e, Event::Failed(_))));
    assert_eq!(engine.profiles().len(), 1);
}

#[test]
fn a_download_whose_address_change_is_refused_downloads_nothing() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let images = server.put("/img.zip", zip(&[("img/a.webp", "x".into())]));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let thursday = create(&engine, &events, "Thursday", &address);
    engine.send(Command::SaveProfile(Profile {
        images: true,
        images_address: images.clone(),
        ..thursday
    }));
    let friday = create(&engine, &events, "Friday", &address);

    // Thursday's images address pasted as Friday's game data, then Download pressed.
    engine.send(Command::DownloadGameData(Profile {
        address: images.clone(),
        ..friday.clone()
    }));
    engine.send(Command::DownloadImages(Profile {
        images: true,
        images_address: address.clone(),
        ..friday
    }));

    // Closing the Engine ends the events only once every worker it started has ended.
    drop(engine);
    let mut failed = 0;
    for event in events.iter() {
        match event {
            Event::Failed(_) => failed += 1,
            Event::GameData { address: a, state }
                if !matches!(state, DataState::Missing { .. }) =>
            {
                panic!("{a} started: {state:?}")
            }
            _ => {}
        }
    }
    assert_eq!(failed, 2, "each refused save says so once");
    assert_eq!(server.gets(), 0, "nothing downloaded");
}

#[test]
fn five_e_books_are_named_and_grouped_into_core_rules_supplements_and_adventures() {
    let server = Server::start();
    let books = list(
        "book",
        &[
            ("PHB", "Player's Handbook (2014)", "core", "2014-08-19"),
            (
                "XGE",
                "Xanathar's Guide to Everything",
                "supplement",
                "2017-11-21",
            ),
            ("XPHB", "Player's Handbook (2024)", "core", "2024-09-17"),
            ("PS-Z", "Plane Shift: Zendikar", "setting-alt", "2016-04-27"),
        ],
    );
    let adventures = list(
        "adventure",
        &[("CoS", "Curse of Strahd", "supplement", "2016-03-15")],
    );
    let address = server.put(
        "/5e.zip",
        zip(&[
            ("5etools-src/data/books.json", books),
            ("5etools-src/data/adventures.json", adventures),
        ]),
    );
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);

    engine.send(Command::DownloadGameData(profile));

    assert_eq!(
        book_list(wait(&events, &address, ready)),
        [
            book("PHB", "Player's Handbook (2014)", "2014", Group::CoreRules),
            book("XPHB", "Player's Handbook (2024)", "2024", Group::CoreRules),
            book(
                "XGE",
                "Xanathar's Guide to Everything",
                "2017",
                Group::Supplements
            ),
            book("PS-Z", "Plane Shift: Zendikar", "2016", Group::Supplements),
            book("CoS", "Curse of Strahd", "2016", Group::Adventures),
        ]
    );
}

#[test]
fn pathfinder_books_are_named_and_grouped_into_core_rules_supplements_and_adventures() {
    let server = Server::start();
    let books = list(
        "book",
        &[
            ("CRB", "Core Rulebook", "core", "2019-08-01"),
            (
                "LOWG",
                "Lost Omens: World Guide",
                "lost-omens",
                "2019-09-10",
            ),
            ("GMG", "Gamemastery Guide", "core", "2020-02-26"),
        ],
    );
    let adventures = list(
        "adventure",
        &[("AV", "Abomination Vaults", "supplement", "2021-02-24")],
    );
    let address = server.put(
        "/pf2e.zip",
        zip(&[
            ("Pf2eTools-dev/data/books.json", books),
            ("Pf2eTools-dev/data/adventures.json", adventures),
        ]),
    );
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Vaults", &address);

    engine.send(Command::DownloadGameData(profile));

    assert_eq!(
        book_list(wait(&events, &address, ready)),
        [
            book("CRB", "Core Rulebook", "2019", Group::CoreRules),
            book("GMG", "Gamemastery Guide", "2020", Group::CoreRules),
            book(
                "LOWG",
                "Lost Omens: World Guide",
                "2019",
                Group::Supplements
            ),
            book("AV", "Abomination Vaults", "2021", Group::Adventures),
        ]
    );
}

#[test]
fn a_data_folder_with_no_books_list_leaves_the_books_to_be_typed() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, ready);
    let folder = dir
        .path()
        .join("local")
        .join("data")
        .join(&cache_entries(dir.path())[0]);
    std::fs::remove_file(folder.join("5etools-src/data/books.json")).unwrap();

    engine.send(Command::CheckGameData(profile.id));

    let state = wait(&events, &address, |_| true);
    assert!(state.can_convert(), "the copy is still there");
    assert_eq!(book_list(state), [], "nothing to tick, so codes are typed");
}

/// Game data that unpacks to about `gib` GiB of zeros: one 64 MiB entry, compressed once and
/// copied, so the archive itself stays about a thousandth of that.
fn bomb(gib: usize) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let books = list(
        "book",
        &[("PHB", "Player's Handbook", "core", "2014-08-19")],
    );
    zip.start_file(
        "5etools-src/data/books.json",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(books.as_bytes()).unwrap();
    zip.start_file(
        "5etools-src/zeros/0",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    let chunk = vec![0; 1024 * 1024];
    for _ in 0..64 {
        zip.write_all(&chunk).unwrap();
    }
    for i in 1..gib * 16 {
        zip.deep_copy_file("5etools-src/zeros/0", &format!("5etools-src/zeros/{i}"))
            .unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn an_archive_that_unpacks_to_more_than_64_gb_is_refused_and_the_previous_copy_kept() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 0));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, ready);
    let kept = cache_entries(dir.path());

    server.put("/data.zip", bomb(65));
    engine.send(Command::DownloadGameData(profile.clone()));

    let message = loop {
        match events.recv_timeout(Duration::from_secs(30)).unwrap() {
            Event::Failed(message) => break message,
            Event::GameData { state, .. } => assert!(!ready(&state), "unpacked: {state:?}"),
            _ => {}
        }
    };
    assert!(message.contains("64 GB"), "{message}");
    assert_eq!(
        books(wait(&events, &address, |_| true)),
        3,
        "the copy there was"
    );
    assert_eq!(cache_entries(dir.path()), kept, "no .new folder left");
}

#[test]
fn cancel_while_unpacking_stops_it_and_leaves_no_partial_folder() {
    let server = Server::start();
    let address = server.put("/data.zip", bomb(63));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);

    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, |s| matches!(s, DataState::Unpacking));
    engine.send(Command::CancelDownload(profile.id));

    // Unpacking all of it would take far longer than `wait` allows.
    let state = wait(&events, &address, |s| !matches!(s, DataState::Unpacking));
    assert_eq!(state, DataState::Missing { size: None });
    assert!(cache_entries(dir.path()).is_empty());
}

#[test]
fn an_update_check_waiting_when_the_last_profile_is_deleted_reports_no_copy_ready() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(3, 2));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);
    engine.send(Command::DownloadGameData(profile.clone()));
    wait(&events, &address, ready);

    let (go, answered) = server.hold_next_head();
    engine.send(Command::CheckGameData(profile.id.clone()));
    wait(&events, &address, ready);
    engine.send(Command::DeleteProfile(profile.id));
    go.send(()).unwrap();
    answered.recv().unwrap();

    // Closing the Engine ends the events only once every worker, the late check too, has ended.
    drop(engine);
    let late: Vec<DataState> = events
        .iter()
        .filter_map(|e| match e {
            Event::GameData { address: a, state } if a == address => Some(state),
            _ => None,
        })
        .collect();
    assert!(!late.iter().any(ready), "removed copy reported: {late:?}");
}

/// A list holding one entry 5eTools never writes, then a good one.
fn list_with_a_bad_entry(key: &str, good: (&str, &str, &str, &str)) -> String {
    let good = list(key, &[good]);
    let good = good.split_once('[').unwrap().1;
    format!(r#"{{"{key}": [{{"id": "BAD", "name": "Odd", "published": null}}, {good}"#)
}

#[test]
fn a_malformed_entry_in_the_books_list_is_skipped_and_the_rest_kept() {
    let server = Server::start();
    let books = list_with_a_bad_entry("book", ("PHB", "Player's Handbook", "core", "2014-08-19"));
    let address = server.put("/5e.zip", zip(&[("5etools-src/data/books.json", books)]));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);

    engine.send(Command::DownloadGameData(profile));

    assert_eq!(
        book_list(wait(&events, &address, ready)),
        [book("PHB", "Player's Handbook", "2014", Group::CoreRules)]
    );
}

#[test]
fn a_malformed_entry_in_the_adventures_list_is_skipped_and_the_rest_kept() {
    let server = Server::start();
    let books = list(
        "book",
        &[("PHB", "Player's Handbook", "core", "2014-08-19")],
    );
    let adventures = list_with_a_bad_entry(
        "adventure",
        ("CoS", "Curse of Strahd", "supplement", "2016-03-15"),
    );
    let address = server.put(
        "/5e.zip",
        zip(&[
            ("5etools-src/data/books.json", books),
            ("5etools-src/data/adventures.json", adventures),
        ]),
    );
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);

    engine.send(Command::DownloadGameData(profile));

    assert_eq!(
        book_list(wait(&events, &address, ready)),
        [
            book("PHB", "Player's Handbook", "2014", Group::CoreRules),
            book("CoS", "Curse of Strahd", "2016", Group::Adventures),
        ]
    );
}

#[test]
fn an_archive_entry_that_climbs_out_of_its_folder_is_refused() {
    let server = Server::start();
    let books = list(
        "book",
        &[("PHB", "Player's Handbook", "core", "2014-08-19")],
    );
    let address = server.put(
        "/data.zip",
        zip(&[
            ("5etools-src/data/books.json", books),
            ("../../escaped.txt", "out".into()),
        ]),
    );
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday", &address);

    engine.send(Command::DownloadGameData(profile));

    let state = wait(&events, &address, |s| {
        !matches!(s, DataState::Downloading { .. } | DataState::Unpacking)
    });
    assert_eq!(state, DataState::NotGameData);
    assert!(!dir.path().join("local").join("escaped.txt").exists());
    assert!(cache_entries(dir.path()).is_empty());
}

#[test]
fn switching_images_off_removes_their_copy_unless_another_profile_has_them_on() {
    let server = Server::start();
    let address = server.put("/data.zip", game_data(1, 0));
    let images = server.put("/img.zip", zip(&[("img/a.webp", "x".into())]));
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let on = |profile: Profile| Profile {
        images: true,
        images_address: images.clone(),
        ..profile
    };
    let thursday = on(create(&engine, &events, "Thursday", &address));
    let friday = on(create(&engine, &events, "Friday", &address));
    engine.send(Command::SaveProfile(friday.clone()));
    engine.send(Command::DownloadImages(thursday.clone()));
    wait(&events, &images, ready);
    let copies = cache_entries(dir.path());
    assert_eq!(copies.len(), 1, "only the images are downloaded");

    engine.send(Command::SaveProfile(Profile {
        images: false,
        ..thursday
    }));
    assert_eq!(
        cache_entries(dir.path()),
        copies,
        "Friday still has them on"
    );
    engine.send(Command::SaveProfile(Profile {
        images: false,
        ..friday
    }));

    assert!(cache_entries(dir.path()).is_empty());
}
