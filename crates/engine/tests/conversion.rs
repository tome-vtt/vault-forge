//! Conversion through the Engine's front door, running a stand-in converter (tests/stand_in) on
//! game data downloaded from a small local web server.
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use vault_forge_engine::{Command, DataState, Engine, Event, Fix, Profile, ProfileDraft, Rules};

/// Serves one game data archive at every path.
fn serve_game_data() -> String {
    serve_zip("5etools-src/data/books.json", br#"{"book": []}"#)
}

/// Serves an archive holding one file at every path.
fn serve_zip(name: &str, text: &[u8]) -> String {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file(name, stored).unwrap();
    zip.write_all(text).unwrap();
    let body = zip.finish().unwrap().into_inner();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/data.zip", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let get = line.starts_with("GET");
            while reader.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            let mut out = stream;
            let _ = write!(
                out,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
                body.len()
            );
            if get {
                let _ = out.write_all(&body);
            }
        }
    });
    url
}

struct Setup {
    _dir: tempfile::TempDir,
    engine: Engine,
    events: Receiver<Event>,
    vault: PathBuf,
}

/// An Engine running the stand-in converter, with game data downloaded for the address.
fn setup(address: &str) -> Setup {
    setup_with(
        address,
        PathBuf::from(env!("CARGO_BIN_EXE_stand-in-converter")),
    )
}

/// [`setup`] running the converter program given.
fn setup_with(address: &str, converter: PathBuf) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path().join("vault");
    std::fs::create_dir(&vault).unwrap();
    let (engine, events) =
        Engine::start_with_converter(dir.path().join("app"), dir.path().join("local"), converter)
            .unwrap();
    let setup = Setup {
        _dir: dir,
        engine,
        events,
        vault,
    };
    let profile = profile(&setup, "Thursday", address, &["XPHB"]);
    setup.engine.send(Command::DownloadGameData(profile));
    wait(&setup.events, |e| {
        matches!(
            e,
            Event::GameData {
                state: DataState::Ready { .. },
                ..
            }
        )
    });
    setup
}

/// Creates a profile on the setup's vault with the books chosen, and returns its id.
fn profile(
    setup: &Setup,
    name: &str,
    address: &str,
    books: &[&str],
) -> vault_forge_engine::Profile {
    setup.engine.send(Command::CreateProfile(ProfileDraft {
        name: name.into(),
        rules: Rules::Dnd5e,
        address: address.into(),
        vault: setup.vault.display().to_string(),
    }));
    let id = wait(&setup.events, |e| matches!(e, Event::ProfileCreated(_)));
    let Event::ProfileCreated(id) = id else {
        unreachable!()
    };
    choose(setup, &id, books)
}

fn choose(setup: &Setup, id: &str, books: &[&str]) -> vault_forge_engine::Profile {
    let mut profile = setup
        .engine
        .profiles()
        .into_iter()
        .find(|p| p.id == id)
        .unwrap();
    profile.config.sources.book = books.iter().map(|b| b.to_string()).collect();
    setup.engine.send(Command::SaveProfile(profile.clone()));
    profile
}

/// The next event the test is looking for, failing on a `Failed` event.
fn wait(events: &Receiver<Event>, wanted: impl Fn(&Event) -> bool) -> Event {
    loop {
        match events.recv_timeout(Duration::from_secs(30)) {
            Ok(e) if wanted(&e) => return e,
            Ok(Event::Failed(message)) => panic!("{message}"),
            Ok(_) => {}
            Err(e) => panic!("no wanted event: {e}"),
        }
    }
}

/// The Engine's answer to a command sent while a conversion runs: the next event that is not the
/// conversion's own progress or log, which may arrive at any time.
fn reply(events: &Receiver<Event>) -> Event {
    loop {
        let event = events.recv_timeout(Duration::from_secs(30)).unwrap();
        if !matches!(
            event,
            Event::ConversionProgress { .. } | Event::ConversionLog { .. }
        ) {
            return event;
        }
    }
}

/// The notes an earlier conversion left in the profile's vault, as the Engine answers them.
fn converted_notes(setup: &Setup, id: &str) -> Option<vault_forge_engine::ConvertedNotes> {
    setup.engine.send(Command::FindConvertedNotes(id.into()));
    let found = wait(&setup.events, |e| {
        matches!(e, Event::ConvertedNotesFound { .. })
    });
    let Event::ConvertedNotesFound {
        id: of,
        vault,
        paths,
        notes,
    } = found
    else {
        unreachable!()
    };
    let profile = setup.engine.profiles().into_iter().find(|p| p.id == id);
    let profile = profile.unwrap();
    // Named for the vault and folders it was read for, so the screens can tell a stale answer.
    assert_eq!(
        (of.as_str(), vault, paths),
        (id, profile.vault, profile.config.paths)
    );
    notes
}

/// Converts the profile and returns its log lines and how it ended.
fn convert(setup: &Setup, id: &str) -> (Vec<String>, bool, String) {
    setup.engine.send(Command::Convert(id.into()));
    let mut lines = Vec::new();
    loop {
        match wait(&setup.events, |e| {
            matches!(
                e,
                Event::ConversionLog { .. } | Event::ConversionEnded { .. }
            )
        }) {
            Event::ConversionLog { id: of, line } if of == id => lines.push(line),
            Event::ConversionEnded {
                id: of,
                converted,
                message,
            } if of == id => return (lines, converted, message),
            _ => {}
        }
    }
}

/// Every file in the folder, by its path inside it, with its bytes.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, into: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let name = path.strip_prefix(root).unwrap();
            let name = name.to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                into.insert(format!("{name}/"), Vec::new());
                walk(root, &path, into);
            } else {
                into.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut all = BTreeMap::new();
    walk(dir, dir, &mut all);
    all
}

/// A vault with earlier converted notes and some of the user's own.
fn fill(vault: &Path) {
    for (file, text) in [
        ("compendium/old.md", "old compendium note"),
        ("rules/old.md", "old rules note"),
        ("Sessions/one.md", "my own note"),
        (".obsidian/app.json", "{}"),
        ("Welcome.md", "welcome"),
    ] {
        let path = vault.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

#[test]
fn a_finished_conversion_replaces_both_folders_and_nothing_else() {
    let address = serve_game_data();
    let setup = setup(&address);
    fill(&setup.vault);
    let before = files(&setup.vault);
    let id = setup.engine.profiles()[0].id.clone();

    let (_, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    assert_eq!(message, "The books were converted into your vault.");
    let after = files(&setup.vault);
    let others = |all: &BTreeMap<String, Vec<u8>>| {
        all.iter()
            .filter(|(f, _)| !f.starts_with("compendium/") && !f.starts_with("rules/"))
            .map(|(f, b)| (f.clone(), b.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(others(&after), others(&before));
    let converted: Vec<&String> = after
        .keys()
        .filter(|f| f.starts_with("compendium/") || f.starts_with("rules/"))
        .collect();
    assert_eq!(
        converted,
        [
            "compendium/",
            "compendium/XPHB.md",
            "rules/",
            "rules/conditions.md"
        ]
    );
}

#[test]
fn log_lines_arrive_in_the_order_the_converter_prints_them() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();

    let (lines, _, _) = convert(&setup, &id);

    assert!(lines[0].starts_with("Reading "), "{lines:?}");
    assert!(lines[0].ends_with("data"), "the data folder: {lines:?}");
    assert_eq!(
        lines[1..],
        [
            "Writing compendium/XPHB.md",
            "Warning: no image file for img/bestiary/Vrock.webp",
            "Writing rules/conditions.md",
            "🔸 WARN| Unresolved link to Strahd zombie",
            "Read caf\u{FFFD}.json",
            "Done",
        ]
    );
}

#[test]
fn a_failed_conversion_leaves_the_vault_as_it_was() {
    let address = serve_game_data();
    let setup = setup(&address);
    fill(&setup.vault);
    let before = files(&setup.vault);
    let id = setup.engine.profiles()[0].id.clone();

    for (book, sentence) in [
        (
            "EXIT1",
            "The converter stopped partway (exit code 1), so your vault was not changed.",
        ),
        (
            "EXIT2",
            "The converter could not read the game data or the profile's settings (exit code 2), \
             so your vault was not changed.",
        ),
    ] {
        choose(&setup, &id, &["XPHB", book]);
        let (_, converted, message) = convert(&setup, &id);
        assert!(!converted);
        assert_eq!(message, sentence);
        assert_eq!(files(&setup.vault), before, "after {book}");
    }
}

#[test]
fn a_cancelled_conversion_leaves_the_vault_as_it_was() {
    let address = serve_game_data();
    let setup = setup(&address);
    fill(&setup.vault);
    let before = files(&setup.vault);
    let id = setup.engine.profiles()[0].id.clone();
    choose(&setup, &id, &["XPHB", "HANG"]);

    setup.engine.send(Command::Convert(id.clone()));
    wait(
        &setup.events,
        |e| matches!(e, Event::ConversionLog { line, .. } if line == "Waiting"),
    );
    setup.engine.send(Command::CancelConversion(id.clone()));
    let ended = wait(&setup.events, |e| {
        matches!(e, Event::ConversionEnded { .. })
    });

    let Event::ConversionEnded {
        converted, message, ..
    } = ended
    else {
        unreachable!()
    };
    assert!(!converted);
    assert_eq!(
        message,
        "Conversion cancelled, so your vault was not changed."
    );
    assert_eq!(files(&setup.vault), before);
}

#[test]
fn closing_the_engine_stops_its_conversion_and_leaves_the_vault_as_it_was() {
    let address = serve_game_data();
    let setup = setup(&address);
    fill(&setup.vault);
    let before = files(&setup.vault);
    let id = setup.engine.profiles()[0].id.clone();
    choose(&setup, &id, &["XPHB", "HANG"]);
    let Setup {
        _dir,
        engine,
        events,
        vault,
    } = setup;
    engine.send(Command::Convert(id));
    wait(
        &events,
        |e| matches!(e, Event::ConversionLog { line, .. } if line == "Waiting"),
    );

    drop(engine);

    // The stand-in waits until it is killed, so the conversion ends only once it is.
    let ended = wait(&events, |e| matches!(e, Event::ConversionEnded { .. }));
    assert!(
        matches!(&ended, Event::ConversionEnded { converted: false, message, .. }
            if message == "Conversion cancelled, so your vault was not changed."),
        "{ended:?}"
    );
    assert_eq!(files(&vault), before);
}

#[test]
fn a_second_conversion_is_refused_while_one_runs() {
    let address = serve_game_data();
    let setup = setup(&address);
    let first = setup.engine.profiles()[0].id.clone();
    choose(&setup, &first, &["HANG"]);
    let second = profile(&setup, "Friday", &address, &["XPHB"]).id;

    setup.engine.send(Command::Convert(first.clone()));
    wait(
        &setup.events,
        |e| matches!(e, Event::ConversionLog { line, .. } if line == "Waiting"),
    );
    setup.engine.send(Command::Convert(second));
    let refused = reply(&setup.events);

    assert!(
        matches!(&refused, Event::Failed(m) if m == "Another profile is converting."),
        "{refused:?}"
    );
    setup.engine.send(Command::CancelConversion(first));
    wait(&setup.events, |e| {
        matches!(e, Event::ConversionEnded { .. })
    });
}

#[test]
fn converting_the_same_profile_again_is_refused_while_it_runs() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    choose(&setup, &id, &["HANG"]);

    setup.engine.send(Command::Convert(id.clone()));
    wait(
        &setup.events,
        |e| matches!(e, Event::ConversionLog { line, .. } if line == "Waiting"),
    );
    setup.engine.send(Command::Convert(id.clone()));
    // Progress may still arrive, so the refusal is looked for rather than taken as the next event.
    let refused = std::iter::from_fn(|| setup.events.recv_timeout(Duration::from_secs(30)).ok())
        .find_map(|e| match e {
            Event::Failed(m) => Some(m),
            Event::ConversionEnded { .. } => panic!("the conversion ended before the refusal"),
            _ => None,
        })
        .unwrap();

    assert_eq!(refused, "Converting now.");
    refusal_of(&setup.events, &id);
    setup.engine.send(Command::CancelConversion(id));
    wait(&setup.events, |e| {
        matches!(e, Event::ConversionEnded { .. })
    });
}

#[test]
fn the_game_data_a_conversion_reads_stays_until_it_ends() {
    let address = serve_game_data();
    let setup = setup(&address);
    let first = setup.engine.profiles()[0].id.clone();
    choose(&setup, &first, &["HANG"]);
    let second = profile(&setup, "Friday", &address, &["XPHB"]);
    setup.engine.send(Command::Convert(first.clone()));
    wait(
        &setup.events,
        |e| matches!(e, Event::ConversionLog { line, .. } if line == "Waiting"),
    );
    let refused = |command| {
        setup.engine.send(command);
        let reply = reply(&setup.events);
        assert!(
            matches!(&reply, Event::Failed(m) if m == "Wait for the conversion to finish."),
            "{reply:?}"
        );
    };

    // The address is matched as it would be saved, not as typed.
    refused(Command::DownloadGameData(Profile {
        address: format!(" {address} "),
        ..second.clone()
    }));
    refused(Command::DownloadGameData(second));
    refused(Command::DeleteProfile(first.clone()));
    let profiles = setup.engine.profiles().into_iter();
    let mut moved = profiles.into_iter().find(|p| p.id == first).unwrap();
    let same = Profile {
        address: format!(" {address} "),
        ..moved.clone()
    };
    moved.address = "http://127.0.0.1:1/other.zip".into();
    refused(Command::SaveProfile(moved));
    setup.engine.send(Command::SaveProfile(same));
    let reply = reply(&setup.events);
    assert!(matches!(reply, Event::ProfileSaved(_)), "{reply:?}");

    setup.engine.send(Command::CancelConversion(first));
    wait(&setup.events, |e| {
        matches!(e, Event::ConversionEnded { .. })
    });
}

#[test]
fn the_engine_says_whether_the_vault_has_converted_notes() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    assert_eq!(converted_notes(&setup, &id), None);

    convert(&setup, &id);

    let notes = converted_notes(&setup, &id).unwrap();
    assert_eq!(notes.notes, 2);
    assert_eq!(notes.folders, ["compendium/", "rules/"]);
    assert!(notes.written > std::time::SystemTime::UNIX_EPOCH);
}

#[test]
fn convert_is_refused_until_the_game_data_is_downloaded() {
    let dir = tempfile::tempdir().unwrap();
    let converter = PathBuf::from(env!("CARGO_BIN_EXE_stand-in-converter"));
    let (engine, events) = Engine::start_with_converter(
        dir.path().to_path_buf(),
        dir.path().join("local"),
        converter,
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("vault")).unwrap();
    engine.send(Command::CreateProfile(ProfileDraft {
        name: "Thursday".into(),
        rules: Rules::Dnd5e,
        address: "http://127.0.0.1:1/data.zip".into(),
        vault: dir.path().join("vault").display().to_string(),
    }));
    let id = engine.profiles()[0].id.clone();
    let mut profile = engine.profiles().remove(0);
    profile.config.sources.book = vec!["XPHB".into()];
    engine.send(Command::SaveProfile(profile));

    engine.send(Command::Convert(id.clone()));

    let refused = until_refused(&events).pop();
    assert!(
        matches!(&refused, Some(Event::Failed(m)) if m == "Fix the game data address first."),
        "{refused:?}"
    );
    refusal_of(&events, &id);
}

#[test]
fn a_folder_outside_the_vault_is_refused_and_left_alone() {
    let address = serve_game_data();
    let Setup {
        _dir: dir,
        engine,
        vault,
        ..
    } = setup(&address);
    let id = engine.profiles()[0].id.clone();
    let config = engine.profile_file(&id);
    drop(engine);
    let outside = dir.path().join("Documents");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("mine.md"), "my own note").unwrap();
    let before = (files(&outside), files(&vault));
    let saved = std::fs::read_to_string(&config).unwrap();
    let converter = PathBuf::from(env!("CARGO_BIN_EXE_stand-in-converter"));

    // A config edited by hand, which saving the profile would have refused.
    for folder in [
        format!("{}/", outside.display()),
        "../Documents/".into(),
        ".vault-forge-holding/".into(),
        ".Vault-Forge-Holding/notes/".into(),
    ] {
        let edited = saved.replace(
            "compendium: compendium/",
            &format!("compendium: '{folder}'"),
        );
        assert_ne!(edited, saved);
        std::fs::write(&config, edited).unwrap();
        let (engine, events) = Engine::start_with_converter(
            dir.path().join("app"),
            dir.path().join("local"),
            converter.clone(),
        )
        .unwrap();

        engine.send(Command::Convert(id.clone()));

        let refused = until_refused(&events).pop().and_then(|e| match e {
            Event::Failed(m) => Some(m),
            _ => None,
        });
        assert_eq!(
            refused.as_deref(),
            Some("The compendium folder must be a folder inside the vault."),
            "{folder}"
        );
        assert!(!vault.join(".vault-forge-holding").exists());
        drop(engine);
        std::fs::write(&config, &saved).unwrap();
        assert_eq!((files(&outside), files(&vault)), before, "{folder}");
    }
}

#[cfg(unix)]
#[test]
fn a_swap_that_fails_partway_puts_every_folder_back() {
    use std::os::unix::fs::PermissionsExt;
    let address = serve_game_data();
    let setup = setup(&address);
    fill(&setup.vault);
    let before = files(&setup.vault);
    let id = setup.engine.profiles()[0].id.clone();
    // A folder that cannot be moved, as one open in another program on Windows: a folder
    // without write permission cannot move to another parent. The compendium is swapped in
    // first, so the rules folder fails after it.
    let read_only = |folder: &Path| {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    };
    let probe = setup._dir.path().join("probe");
    std::fs::create_dir(&probe).unwrap();
    read_only(&probe);
    if std::fs::rename(&probe, setup.vault.join("probe")).is_ok() {
        return; // Running as root, or on a system that allows it.
    }
    let rules = setup.vault.join("rules");
    read_only(&rules);

    let (_, converted, message) = convert(&setup, &id);

    std::fs::set_permissions(&rules, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!converted);
    assert!(
        message.starts_with("Could not put the notes into the vault (")
            && message.ends_with("), so it was not changed."),
        "{message}"
    );
    assert_eq!(files(&setup.vault), before);
}

#[test]
fn old_notes_a_swap_could_not_put_back_are_kept() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    let kept = setup
        .vault
        .join(".vault-forge-holding/.replaced-compendium/old.md");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&kept, "old compendium note").unwrap();

    setup.engine.send(Command::Convert(id));

    let Some(Event::Failed(refused)) = until_refused(&setup.events).pop() else {
        unreachable!()
    };
    assert!(refused.contains("could not be put back"), "{refused}");
    assert_eq!(
        std::fs::read_to_string(&kept).unwrap(),
        "old compendium note"
    );
}

#[test]
fn old_notes_left_by_a_crash_mid_swap_are_not_deleted() {
    let address = serve_game_data();
    let setup = setup(&address);
    fill(&setup.vault);
    let id = setup.engine.profiles()[0].id.clone();
    // The app died after moving the old compendium into the holding folder, before the new one
    // went in.
    let holding = setup.vault.join(".vault-forge-holding");
    std::fs::create_dir(&holding).unwrap();
    std::fs::rename(
        setup.vault.join("compendium"),
        holding.join(".replaced-0-compendium"),
    )
    .unwrap();
    let before = files(&setup.vault);

    setup.engine.send(Command::Convert(id));

    let Some(Event::Failed(refused)) = until_refused(&setup.events).pop() else {
        unreachable!()
    };
    assert!(refused.contains("could not be put back"), "{refused}");
    assert!(
        refused.contains(&holding.display().to_string()),
        "{refused}"
    );
    assert_eq!(files(&setup.vault), before);
}

#[test]
fn a_swap_that_fails_partway_puts_every_folder_back_on_every_system() {
    let address = serve_game_data();
    let setup = setup(&address);
    fill(&setup.vault);
    let id = setup.engine.profiles()[0].id.clone();
    // A file where the rules folder's parent should be, so the swap fails after the compendium
    // is swapped in, on every system.
    std::fs::write(setup.vault.join("x"), "a file").unwrap();
    let mut profile = choose(&setup, &id, &["XPHB"]);
    profile.config.paths.rules = "x/rules/".into();
    setup.engine.send(Command::SaveProfile(profile));
    let before = files(&setup.vault);

    let (_, converted, message) = convert(&setup, &id);

    assert!(!converted);
    assert!(
        message.starts_with("Could not put the notes into the vault (")
            && message.ends_with("), so it was not changed."),
        "{message}"
    );
    assert_eq!(files(&setup.vault), before);
}

#[test]
fn the_notes_written_so_far_are_reported_by_folder() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    choose(&setup, &id, &["XPHB", "HANG"]);

    setup.engine.send(Command::Convert(id.clone()));

    wait(&setup.events, |e| {
        matches!(e, Event::ConversionProgress { written, .. }
            if *written == [("compendium".to_owned(), 2), ("rules".to_owned(), 1)])
    });
    setup.engine.send(Command::CancelConversion(id));
    wait(&setup.events, |e| {
        matches!(e, Event::ConversionEnded { .. })
    });
}

#[test]
fn nested_folders_are_converted_again_over_their_own_notes() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    // Folders whose old notes could share one name while they are replaced; a backslash is a
    // separator on Windows.
    for (compendium, rules) in [
        ("a/b/", "a_b/"),
        ("Notes\\Compendium/", "Notes_Compendium/"),
    ] {
        let mut profile = choose(&setup, &id, &["XPHB"]);
        profile.config.paths.compendium = compendium.into();
        profile.config.paths.rules = rules.into();
        setup.engine.send(Command::SaveProfile(profile));

        for run in ["first", "second"] {
            let (_, converted, message) = convert(&setup, &id);
            assert!(converted, "{compendium} {run}: {message}");
        }
        assert!(setup.vault.join(compendium).join("XPHB.md").is_file());
        assert!(setup.vault.join(rules).join("conditions.md").is_file());
    }
}

#[test]
fn a_folder_inside_the_other_is_replaced_with_it_and_keeps_every_new_note() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    for (compendium, rules) in [("Notes/", "Notes/Rules/"), ("Book/Compendium/", "Book/")] {
        let mut profile = choose(&setup, &id, &["XPHB"]);
        profile.config.paths.compendium = compendium.into();
        profile.config.paths.rules = rules.into();
        setup.engine.send(Command::SaveProfile(profile));
        let (compendium, rules) = (setup.vault.join(compendium), setup.vault.join(rules));
        for folder in [&compendium, &rules] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("old.md"), "old note").unwrap();
        }

        let (_, converted, message) = convert(&setup, &id);

        assert!(converted, "{message}");
        assert!(compendium.join("XPHB.md").is_file(), "{compendium:?}");
        assert!(rules.join("conditions.md").is_file(), "{rules:?}");
        for folder in [&compendium, &rules] {
            assert!(!folder.join("old.md").exists(), "{folder:?}");
        }
    }
}

#[test]
fn folders_differing_only_in_letter_case_keep_every_new_note() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    // One folder on a disk that ignores letter case, two on one that does not; the notes stay
    // either way.
    for (compendium, rules) in [("Compendium/", "compendium/"), ("Notes/", "notes/Rules/")] {
        let mut profile = choose(&setup, &id, &["XPHB"]);
        profile.config.paths.compendium = compendium.into();
        profile.config.paths.rules = rules.into();
        setup.engine.send(Command::SaveProfile(profile));

        for run in ["first", "second"] {
            let (_, converted, message) = convert(&setup, &id);
            assert!(converted, "{compendium} {run}: {message}");
            assert!(
                setup.vault.join(compendium).join("XPHB.md").is_file(),
                "{compendium} {run}"
            );
            assert!(
                setup.vault.join(rules).join("conditions.md").is_file(),
                "{rules} {run}"
            );
        }
    }
}

#[test]
fn folders_differing_only_in_letter_case_keep_every_new_note_in_a_vault_not_made_yet() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    let vault = setup.vault.join("New vault");
    let mut profile = choose(&setup, &id, &["XPHB"]);
    profile.vault = vault.clone();
    profile.config.paths.compendium = "Compendium/".into();
    profile.config.paths.rules = "compendium/".into();
    setup.engine.send(Command::SaveProfile(profile));

    let (_, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    assert!(vault.join("Compendium/XPHB.md").is_file());
    assert!(vault.join("compendium/conditions.md").is_file());
}

#[test]
fn creating_a_profile_makes_its_vault_folder_not_made_yet() {
    let address = serve_game_data();
    let setup = setup(&address);
    let vault = setup.vault.join("New vault");

    setup.engine.send(Command::CreateProfile(ProfileDraft {
        name: "Friday".into(),
        rules: Rules::Dnd5e,
        address: address.clone(),
        vault: vault.display().to_string(),
    }));

    wait(&setup.events, |e| matches!(e, Event::ProfileCreated(_)));
    assert!(vault.is_dir());
}

#[test]
fn a_vault_folder_whose_parent_is_missing_is_refused_and_nothing_is_made() {
    let address = serve_game_data();
    let setup = setup(&address);
    let profile = setup.engine.profiles().remove(0);
    let parent = setup.vault.join("Typo");
    let vault = parent.join("New vault");
    let _ = setup.events.try_iter().count();

    setup
        .engine
        .send(Command::SaveProfile(vault_forge_engine::Profile {
            vault: vault.clone(),
            ..profile.clone()
        }));

    let refused = setup.events.try_iter().find_map(|e| match e {
        Event::Failed(message) => Some(message),
        _ => None,
    });
    let refused = refused.expect("the save is refused");
    assert!(refused.contains(&parent.display().to_string()), "{refused}");
    // The vault's own path holds its parent's, so naming the vault would pass the check above.
    assert!(!refused.contains("New vault"), "{refused}");
    assert!(!parent.exists(), "no folder is made");
    assert_eq!(setup.engine.profiles()[0].vault, profile.vault);
}

#[test]
fn a_vault_typed_without_its_whole_folder_path_is_refused_by_its_name_and_nothing_is_made() {
    let address = serve_game_data();
    let setup = setup(&address);
    let profile = setup.engine.profiles().remove(0);
    // A bare name has no parent to name; `src` exists in the test's working folder.
    for typed in [
        "Thursday vault not made by a test",
        "src/Thursday vault not made by a test",
    ] {
        let vault = std::path::PathBuf::from(typed);
        let _ = setup.events.try_iter().count();

        setup
            .engine
            .send(Command::SaveProfile(vault_forge_engine::Profile {
                vault: vault.clone(),
                ..profile.clone()
            }));

        let refused = setup.events.try_iter().find_map(|e| match e {
            Event::Failed(message) => Some(message),
            _ => None,
        });
        let refused = refused.expect("the save is refused");
        assert!(refused.contains(&vault.display().to_string()), "{refused}");
        assert!(!vault.exists(), "no folder is made for {typed}");
        assert_eq!(setup.engine.profiles()[0].vault, profile.vault);
    }
}

#[cfg(unix)]
#[test]
fn counting_converted_notes_does_not_follow_a_symlink_loop() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    convert(&setup, &id);
    let compendium = setup.vault.join("compendium");
    std::os::unix::fs::symlink(&compendium, compendium.join("loop")).unwrap();

    let notes = converted_notes(&setup, &id).unwrap();

    assert_eq!(notes.notes, 3, "two notes and the link, not followed");
}

#[cfg(unix)]
#[test]
fn the_progress_count_does_not_follow_a_symlink_loop_in_the_holding_folder() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    choose(&setup, &id, &["XPHB", "HANG"]);
    setup.engine.send(Command::Convert(id.clone()));
    let counted = |compendium: usize| {
        move |e: &Event| {
            matches!(e, Event::ConversionProgress { written, .. }
                if *written == [("compendium".to_owned(), compendium), ("rules".to_owned(), 1)])
        }
    };
    wait(&setup.events, counted(2));

    let compendium = setup.vault.join(".vault-forge-holding/compendium");
    std::os::unix::fs::symlink(&compendium, compendium.join("loop")).unwrap();

    // Two notes and the link, which is not followed into a folder of its own.
    wait(&setup.events, counted(3));
    setup.engine.send(Command::CancelConversion(id));
    wait(&setup.events, |e| {
        matches!(e, Event::ConversionEnded { .. })
    });
}

/// The notes in the vault's compendium and rules folders.
fn notes_in_vault(vault: &Path) -> usize {
    let all = files(vault);
    all.keys()
        .filter(|f| f.starts_with("compendium/") || f.starts_with("rules/"))
        .filter(|f| !f.ends_with('/'))
        .count()
}

#[test]
fn a_conversion_counts_the_books_of_a_profile_file_edited_by_hand() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    let file = setup.engine.profile_file(&id);
    let saved = std::fs::read_to_string(&file).unwrap();
    let edited = saved.replace("  - XPHB\n", "  - XPHB\n  - bestiary/MM\n");
    assert_ne!(edited, saved);
    std::fs::write(&file, edited).unwrap();

    let (_, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    assert_eq!(setup.engine.last_run(&id).unwrap().books, 2);
}

#[test]
fn a_conversion_keeps_its_last_run_with_notes_counted_by_vault_folder() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    // The stand-in writes a book named with a slash into a folder of the compendium.
    choose(&setup, &id, &["XPHB", "bestiary/MM", "bestiary/VGM"]);

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    let run = setup.engine.last_run(&id).expect("a last run");
    assert!(run.converted);
    assert_eq!(run.exit_code, Some(0));
    assert_eq!(run.message, message);
    assert_eq!(run.books, 3);
    assert_eq!(
        run.folders,
        [
            ("compendium/bestiary".to_owned(), 2),
            ("compendium".to_owned(), 1),
            ("rules".to_owned(), 1),
        ],
        "largest first"
    );
    assert_eq!(run.notes(), notes_in_vault(&setup.vault));
    assert_eq!(run.log, lines);
    // Each without its level mark, beside the step the converter was on.
    let warnings: Vec<_> = run
        .warnings
        .iter()
        .map(|w| (w.text.as_str(), w.step.as_str()))
        .collect();
    assert_eq!(
        warnings,
        [
            (
                "no image file for img/bestiary/Vrock.webp",
                "Writing compendium/bestiary/VGM.md"
            ),
            (
                "Unresolved link to Strahd zombie",
                "Writing rules/conditions.md"
            ),
        ]
    );
}

#[test]
fn a_failed_conversion_replaces_the_last_run_and_keeps_its_exit_code_and_log() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    convert(&setup, &id);
    choose(&setup, &id, &["XPHB", "EXIT2"]);

    let (lines, converted, message) = convert(&setup, &id);

    assert!(!converted);
    let run = setup.engine.last_run(&id).expect("a last run");
    assert!(!run.converted);
    assert_eq!(run.exit_code, Some(2));
    assert_eq!(run.message, message);
    assert_eq!(run.fix, Some(Fix::DownloadAddress));
    assert_eq!(run.log, lines);
    assert_eq!(run.log.last().unwrap(), "Error: stopping with exit code 2");
}

#[test]
fn the_last_run_is_kept_across_a_restart_and_removed_with_its_profile() {
    let address = serve_game_data();
    let mut setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    let (_, converted, message) = convert(&setup, &id);
    assert!(converted, "{message}");
    let run = setup.engine.last_run(&id);
    assert!(run.is_some());

    let converter = PathBuf::from(env!("CARGO_BIN_EXE_stand-in-converter"));
    let app = setup._dir.path().join("app");
    (setup.engine, setup.events) =
        Engine::start_with_converter(app, setup._dir.path().join("local"), converter).unwrap();
    assert_eq!(setup.engine.last_run(&id), run);

    setup.engine.send(Command::DeleteProfile(id.clone()));
    wait(&setup.events, |e| matches!(e, Event::ProfileDeleted(_)));
    let again = profile(&setup, "Thursday", &address, &["XPHB"]);
    assert_eq!(again.id, id, "the same file name");
    assert_eq!(setup.engine.last_run(&id), None);
}

#[test]
fn a_profile_whose_last_run_cannot_be_removed_is_not_deleted() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    // A folder in the record's place, which removing a file refuses.
    let profiles = setup._dir.path().join("app").join("profiles");
    let record = profiles.join(format!("{id}.last-run.json"));
    std::fs::create_dir_all(record.join("stuck")).unwrap();

    setup.engine.send(Command::DeleteProfile(id.clone()));
    wait(&setup.events, |e| matches!(e, Event::Failed(_)));

    // Still whole, so a new profile of the same name never takes its id and record.
    assert!(setup.engine.profiles().iter().any(|p| p.id == id));
    let again = profile(&setup, "Thursday", &address, &["XPHB"]);
    assert_ne!(again.id, id);
}

#[test]
fn a_cancelled_conversion_keeps_the_earlier_last_run() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    convert(&setup, &id);
    let earlier = setup.engine.last_run(&id);
    choose(&setup, &id, &["XPHB", "HANG"]);

    setup.engine.send(Command::Convert(id.clone()));
    wait(
        &setup.events,
        |e| matches!(e, Event::ConversionLog { line, .. } if line == "Waiting"),
    );
    setup.engine.send(Command::CancelConversion(id.clone()));
    wait(&setup.events, |e| {
        matches!(e, Event::ConversionEnded { .. })
    });

    assert_eq!(setup.engine.last_run(&id), earlier);
}

#[test]
fn the_log_is_saved_to_the_file_the_user_picks() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    let (lines, _, _) = convert(&setup, &id);
    let to = setup._dir.path().join("thursday.log");

    setup.engine.send(Command::SaveLog {
        id: id.clone(),
        to: to.clone(),
    });

    let saved = std::fs::read_to_string(&to).unwrap();
    assert_eq!(saved.lines().collect::<Vec<_>>(), lines);
}

#[test]
fn a_conversion_uses_the_templates_in_the_folder_now_not_at_save() {
    let address = serve_game_data();
    let setup = setup(&address);
    let templates = tempfile::tempdir().unwrap();
    std::fs::write(templates.path().join("monster2md.txt"), "{name}").unwrap();
    let mut profile = setup.engine.profiles()[0].clone();
    profile.templates = Some(templates.path().to_path_buf());
    setup.engine.send(Command::SaveProfile(profile.clone()));
    std::fs::write(templates.path().join("spell2md.txt"), "{name}").unwrap();
    std::fs::remove_file(templates.path().join("monster2md.txt")).unwrap();

    let (lines, converted, message) = convert(&setup, &profile.id);

    assert!(converted, "{message}");
    let used: Vec<&String> = lines
        .iter()
        .filter(|l| l.starts_with("Template "))
        .collect();
    // The config writes Windows paths with `/`.
    let spell = templates.path().join("spell2md.txt").display().to_string();
    let spell = spell.replace('\\', "/");
    assert_eq!(used, [&format!("Template spell: {spell}")]);
}

#[test]
fn a_refused_conversion_leaves_the_profile_file_as_it_was() {
    let address = serve_game_data();
    let setup = setup(&address);
    let templates = tempfile::tempdir().unwrap();
    std::fs::write(templates.path().join("monster2md.txt"), "{name}").unwrap();
    let mut profile = setup.engine.profiles()[0].clone();
    profile.templates = Some(templates.path().to_path_buf());
    profile.config.sources.book.clear();
    setup.engine.send(Command::SaveProfile(profile.clone()));
    wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
    std::fs::write(templates.path().join("spell2md.txt"), "{name}").unwrap();
    let file = setup.engine.profile_file(&profile.id);
    let before = std::fs::read(&file).unwrap();

    setup.engine.send(Command::Convert(profile.id.clone()));

    let refused = until_refused(&setup.events).pop();
    assert!(
        matches!(&refused, Some(Event::Failed(m)) if m == "Choose at least one book first."),
        "{refused:?}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn a_conversion_is_refused_while_the_template_folder_is_missing() {
    let address = serve_game_data();
    let setup = setup(&address);
    let templates = tempfile::tempdir().unwrap();
    let mut profile = setup.engine.profiles()[0].clone();
    profile.templates = Some(templates.path().to_path_buf());
    setup.engine.send(Command::SaveProfile(profile.clone()));
    wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
    templates.close().unwrap();
    fill(&setup.vault);
    let before = files(&setup.vault);

    setup.engine.send(Command::Convert(profile.id.clone()));

    let sent = until_refused(&setup.events);
    assert!(
        sent.iter().any(
            |e| matches!(e, Event::Failed(m) if m.starts_with("Could not read the template folder"))
        ),
        "{sent:?}"
    );
    assert!(
        !sent
            .iter()
            .any(|e| matches!(e, Event::ConversionStarted(_))),
        "{sent:?}"
    );
    assert_eq!(files(&setup.vault), before);
}

#[test]
fn a_template_refresh_keeps_hand_edits_to_the_profile_file() {
    let address = serve_game_data();
    let setup = setup(&address);
    let templates = tempfile::tempdir().unwrap();
    let mut profile = setup.engine.profiles()[0].clone();
    profile.templates = Some(templates.path().to_path_buf());
    setup.engine.send(Command::SaveProfile(profile.clone()));
    wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
    // While the app runs, the user adds a book, and sets their own tag prefix, by hand.
    let file = setup.engine.profile_file(&profile.id);
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replace("- XPHB", "- XPHB\n  - MM");
    let text = text.replace("tagPrefix: ttrpg-cli", "tagPrefix: mine");
    assert!(
        text.contains("- MM") && text.contains("tagPrefix: mine"),
        "{text}"
    );
    std::fs::write(&file, text).unwrap();
    std::fs::write(templates.path().join("spell2md.txt"), "{name}").unwrap();

    let (lines, converted, message) = convert(&setup, &profile.id);

    assert!(converted, "{message}");
    let spell = templates.path().join("spell2md.txt").display().to_string();
    let spell = spell.replace('\\', "/");
    assert!(
        lines.contains(&format!("Template spell: {spell}")),
        "{lines:?}"
    );
    assert!(setup.vault.join("compendium/MM.md").is_file(), "{lines:?}");
    let config: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(config["tagPrefix"].as_str(), Some("mine"));
    assert_eq!(config["sources"]["book"][1].as_str(), Some("MM"));
    assert_eq!(config["template"]["spell"].as_str(), Some(spell.as_str()));
}

#[test]
fn downloaded_book_images_are_the_converters_picture_folder_until_switched_off() {
    let address = serve_game_data();
    // As a GitHub archive of the images repository: its name is the top folder.
    let images = serve_zip("5etools-img-main/bestiary/MM/Goblin.webp", b"webp");
    let setup = setup(&address);
    let mut profile = setup.engine.profiles()[0].clone();
    profile.images = true;
    profile.images_address = images.clone();
    setup.engine.send(Command::DownloadImages(profile.clone()));
    wait(
        &setup.events,
        |e| matches!(e, Event::GameData { address, state: DataState::Ready { .. } } if *address == images),
    );

    let (lines, converted, message) = convert(&setup, &profile.id);

    assert!(converted, "{message}");
    let given: Vec<&String> = lines.iter().filter(|l| l.starts_with("Images ")).collect();
    let [line] = given[..] else {
        panic!("{lines:?}")
    };
    let root = line
        .strip_prefix("Images ")
        .and_then(|l| l.strip_suffix(" copyInternal true"))
        .unwrap_or_else(|| panic!("{line}"));
    assert!(
        Path::new(root).join("bestiary/MM/Goblin.webp").is_file(),
        "{root}"
    );

    profile.images = false;
    setup.engine.send(Command::SaveProfile(profile.clone()));
    let (lines, converted, message) = convert(&setup, &profile.id);

    assert!(converted, "{message}");
    assert!(!lines.iter().any(|l| l.starts_with("Images ")), "{lines:?}");
    let file = std::fs::read_to_string(setup.engine.profile_file(&profile.id)).unwrap();
    assert!(!file.contains("internalRoot"), "{file}");
}

#[test]
fn a_statblock_switch_turned_on_by_hand_while_the_app_runs_passes_the_statblock_template() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    let file = setup.engine.profile_file(&id);
    let text = std::fs::read_to_string(&file).unwrap();
    let edited = text.replace("yamlStatblocks: false", "yamlStatblocks: true");
    assert_ne!(edited, text);
    std::fs::write(&file, edited).unwrap();

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    assert!(
        lines.iter().any(|l| l.starts_with("Template monster: ")
            && l.ends_with("monster2md-yamlStatblock-body.txt")),
        "{lines:?}"
    );
}

#[test]
fn a_statblock_switch_turned_off_by_hand_while_the_app_runs_drops_the_statblock_template() {
    let address = serve_game_data();
    let setup = setup(&address);
    let mut profile = setup.engine.profiles()[0].clone();
    profile.config.yaml_statblocks = true;
    setup.engine.send(Command::SaveProfile(profile.clone()));
    wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
    let file = setup.engine.profile_file(&profile.id);
    let text = std::fs::read_to_string(&file).unwrap();
    let edited = text.replace("yamlStatblocks: true", "yamlStatblocks: false");
    assert_ne!(edited, text);
    std::fs::write(&file, edited).unwrap();

    let (lines, converted, message) = convert(&setup, &profile.id);

    assert!(converted, "{message}");
    assert!(
        !lines.iter().any(|l| l.starts_with("Template monster")),
        "{lines:?}"
    );
    let config: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(config.get("template").is_none(), "{config:?}");
}

#[test]
fn a_compendium_folder_edited_by_hand_while_the_app_runs_is_still_checked() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    let file = setup.engine.profile_file(&id);
    let saved = std::fs::read_to_string(&file).unwrap();
    let edited = saved.replace("compendium: compendium/", "compendium: ../Documents/");
    assert_ne!(edited, saved);
    std::fs::write(&file, edited).unwrap();
    let before = files(&setup.vault);

    setup.engine.send(Command::Convert(id));

    let sent = until_refused(&setup.events);
    assert!(
        sent.iter().any(|e| matches!(e, Event::Failed(m)
            if m == "The compendium folder must be a folder inside the vault.")),
        "{sent:?}"
    );
    assert_eq!(files(&setup.vault), before);
}

#[test]
fn removing_the_last_template_leaves_the_profile_file_without_templates() {
    let address = serve_game_data();
    let setup = setup(&address);
    let templates = tempfile::tempdir().unwrap();
    std::fs::write(templates.path().join("spell2md.txt"), "{name}").unwrap();
    let mut profile = setup.engine.profiles()[0].clone();
    profile.templates = Some(templates.path().to_path_buf());
    setup.engine.send(Command::SaveProfile(profile.clone()));
    wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
    std::fs::remove_file(templates.path().join("spell2md.txt")).unwrap();

    let (lines, converted, message) = convert(&setup, &profile.id);

    assert!(converted, "{message}");
    assert!(
        !lines.iter().any(|l| l.starts_with("Template ")),
        "{lines:?}"
    );
    let file = setup.engine.profile_file(&profile.id);
    let config: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(config.get("template").is_none(), "{config:?}");
}

#[test]
fn a_conversion_writes_tags_with_the_ttrpg_cli_prefix() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    let note = std::fs::read_to_string(setup.vault.join("compendium/XPHB.md")).unwrap();
    let tag = "tags: [ttrpg-cli/compendium/XPHB]";
    assert!(note.contains(tag), "{note}\n{lines:?}");
}

#[test]
fn a_profile_file_without_a_tag_prefix_gains_it_before_a_conversion() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    let file = setup.engine.profile_file(&id);
    // A profile saved before the app wrote the key.
    let mut old: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    old.as_mapping_mut().unwrap().remove("tagPrefix");
    std::fs::write(&file, serde_yaml_ng::to_string(&old).unwrap()).unwrap();

    let (_, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    let note = std::fs::read_to_string(setup.vault.join("compendium/XPHB.md")).unwrap();
    assert!(note.contains("tags: [ttrpg-cli/compendium/XPHB]"), "{note}");
}

/// Waits for the Engine's answer about the profile's vault folder.
fn vault_found(setup: &Setup, id: &str) -> bool {
    let answer = wait(
        &setup.events,
        |e| matches!(e, Event::VaultChecked { id: i, .. } if i == id),
    );
    matches!(answer, Event::VaultChecked { found: true, .. })
}

/// The events up to and including the next `Failed` one, the reason a command was refused.
fn until_refused(events: &Receiver<Event>) -> Vec<Event> {
    let mut seen = Vec::new();
    loop {
        let event = events
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|e| panic!("no refusal: {e}; {seen:?}"));
        let refused = matches!(event, Event::Failed(_));
        seen.push(event);
        if refused {
            return seen;
        }
    }
}

/// Waits for the end of the profile's refused Convert, which follows the reason.
fn refusal_of(events: &Receiver<Event>, id: &str) {
    wait(
        events,
        |e| matches!(e, Event::ConvertRefused(refused) if refused == id),
    );
}

#[test]
fn a_missing_vault_folder_is_reported_and_holds_convert_until_it_is_back() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    std::fs::remove_dir(&setup.vault).unwrap();

    setup.engine.send(Command::CheckVault(id.clone()));
    assert!(!vault_found(&setup, &id));
    setup.engine.send(Command::Convert(id.clone()));
    let refused = until_refused(&setup.events).pop();
    assert!(
        matches!(&refused, Some(Event::Failed(m)) if m == "Find the vault folder first."),
        "{refused:?}"
    );
    assert!(!setup.vault.exists(), "Convert does not make the vault");

    // An unplugged drive: a save that keeps the vault still goes ahead, and makes no folder.
    choose(&setup, &id, &[]);
    wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
    assert!(
        !setup.vault.exists(),
        "saving does not make a vault it kept"
    );

    // Plugged back in: looking again finds it.
    std::fs::create_dir(&setup.vault).unwrap();
    setup.engine.send(Command::CheckVault(id.clone()));
    assert!(vault_found(&setup, &id));
}

#[test]
fn a_convert_refused_for_a_vault_gone_since_the_profile_opened_reports_it_missing() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    // Unplugged after the profile opened: nothing has looked since.
    std::fs::remove_dir(&setup.vault).unwrap();

    setup.engine.send(Command::Convert(id.clone()));

    let events = until_refused(&setup.events);
    let missing = events.iter().any(|e| {
        matches!(e, Event::VaultChecked { id: i, vault, found: false }
            if *i == id && *vault == setup.vault)
    });
    assert!(missing, "{events:?}");
    let refused = events
        .iter()
        .any(|e| matches!(e, Event::Failed(m) if m == "Find the vault folder first."));
    assert!(refused, "{events:?}");
    let started = events
        .iter()
        .any(|e| matches!(e, Event::ConversionStarted(_)));
    assert!(!started, "a refused Convert never shows as converting");
    refusal_of(&setup.events, &id);

    // Plugged back in: the refused one holds no conversion, so the next Convert goes ahead.
    std::fs::create_dir(&setup.vault).unwrap();
    let (_, converted, message) = convert(&setup, &id);
    assert!(converted, "{message}");
}

#[test]
fn a_gone_vault_is_the_reason_given_before_a_compendium_folder_outside_it() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    let file = setup.engine.profile_file(&id);
    let saved = std::fs::read_to_string(&file).unwrap();
    let edited = saved.replace("compendium: compendium/", "compendium: ../Documents/");
    assert_ne!(edited, saved);
    std::fs::write(&file, edited).unwrap();
    std::fs::remove_dir(&setup.vault).unwrap();

    setup.engine.send(Command::Convert(id));

    let refused = until_refused(&setup.events).pop();
    assert!(
        matches!(&refused, Some(Event::Failed(m)) if m == "Find the vault folder first."),
        "{refused:?}"
    );
}

#[test]
fn a_convert_refused_for_a_gone_vault_leaves_the_profile_file_as_it_was() {
    let address = serve_game_data();
    let setup = setup(&address);
    let templates = tempfile::tempdir().unwrap();
    std::fs::write(templates.path().join("monster2md.txt"), "{name}").unwrap();
    let mut profile = setup.engine.profiles()[0].clone();
    profile.templates = Some(templates.path().to_path_buf());
    setup.engine.send(Command::SaveProfile(profile.clone()));
    wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
    // Added since the save, so a conversion that went ahead would write it into the file.
    std::fs::write(templates.path().join("spell2md.txt"), "{name}").unwrap();
    let file = setup.engine.profile_file(&profile.id);
    let before = std::fs::read(&file).unwrap();
    std::fs::remove_dir(&setup.vault).unwrap();

    setup.engine.send(Command::Convert(profile.id.clone()));

    let refused = until_refused(&setup.events).pop();
    assert!(
        matches!(&refused, Some(Event::Failed(m)) if m == "Find the vault folder first."),
        "{refused:?}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn a_gone_vault_is_the_reason_given_before_a_missing_book() {
    let address = serve_game_data();
    let setup = setup(&address);
    let id = setup.engine.profiles()[0].id.clone();
    choose(&setup, &id, &[]);
    wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
    std::fs::remove_dir(&setup.vault).unwrap();

    setup.engine.send(Command::Convert(id.clone()));

    let mut events = until_refused(&setup.events);
    assert!(
        matches!(events.pop(), Some(Event::Failed(m)) if m == "Find the vault folder first."),
        "{events:?}"
    );
    let missing = events
        .iter()
        .any(|e| matches!(e, Event::VaultChecked { found: false, .. }));
    assert!(missing, "{events:?}");
}

#[test]
fn choosing_another_vault_folder_makes_it_and_reports_it_is_there() {
    let address = serve_game_data();
    let setup = setup(&address);
    let profile = setup.engine.profiles().remove(0);
    let elsewhere = setup.vault.with_file_name("elsewhere");

    setup
        .engine
        .send(Command::SaveProfile(vault_forge_engine::Profile {
            vault: elsewhere.clone(),
            ..profile.clone()
        }));
    assert!(vault_found(&setup, &profile.id));
    assert!(elsewhere.is_dir());

    setup
        .engine
        .send(Command::SaveProfile(vault_forge_engine::Profile {
            vault: setup.vault.clone(),
            ..profile.clone()
        }));
    assert!(vault_found(&setup, &profile.id));
}

/// Writes a homebrew file `<name>.json` beside the vault: the book `<name>` and the adventure
/// `<name>-ADV` when `titled`, otherwise only a monster. Returns its path.
fn brew(setup: &Setup, name: &str, titled: bool) -> PathBuf {
    let file = setup.vault.with_file_name(format!("{name}.json"));
    let titles = match titled {
        true => format!(
            r#""book": [{{"id": "{name}", "name": "Book {name}"}}],
            "adventure": [{{"id": "{name}-ADV", "name": "Adventure {name}"}}],"#
        ),
        false => String::new(),
    };
    let json =
        format!(r#"{{{titles} "monster": [{{"name": "Goblin King", "source": "MyBrew"}}]}}"#);
    std::fs::write(&file, json).unwrap();
    file
}

/// Adds the homebrew files to the setup's profile, ticking the homebrew titles named, and
/// returns the profile's id.
fn with_homebrew(setup: &Setup, files: &[&Path], ticked: &[&str]) -> String {
    let mut profile = setup.engine.profiles().remove(0);
    profile.config.sources.homebrew = files.iter().map(|f| f.to_path_buf()).collect();
    setup.engine.send(Command::SaveProfile(profile.clone()));
    wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
    let mut profile = setup.engine.profiles().remove(0);
    for book in profile.books(&[]) {
        profile.choose(&book, ticked.contains(&book.code.as_str()));
    }
    setup.engine.send(Command::SaveProfile(profile.clone()));
    wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
    profile.id
}

/// The homebrew files the converter was handed, from the stand-in's log.
fn homebrew_read(lines: &[String]) -> Vec<String> {
    let read = lines.iter().filter_map(|l| l.strip_prefix("Homebrew "));
    read.map(str::to_owned).collect()
}

fn as_config(file: &Path) -> String {
    file.display().to_string().replace('\\', "/")
}

#[test]
fn a_homebrew_file_with_a_ticked_title_is_converted_and_one_without_is_left_out() {
    let address = serve_game_data();
    let setup = setup(&address);
    let ticked = brew(&setup, "TICKED", true);
    let unticked = brew(&setup, "UNTICKED", true);
    let id = with_homebrew(&setup, &[&ticked, &unticked], &["TICKED"]);
    let before = std::fs::read(setup.engine.profile_file(&id)).unwrap();

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    assert_eq!(homebrew_read(&lines), [as_config(&ticked)]);
    // Only the game data's book is named as a book: the converter writes a homebrew book from
    // its file, and stops on a homebrew code under `book`.
    let written: Vec<&String> = lines
        .iter()
        .filter(|l| l.starts_with("Writing compendium"))
        .collect();
    assert_eq!(written, ["Writing compendium/XPHB.md"]);
    assert_eq!(setup.engine.last_run(&id).unwrap().homebrew, 1);
    // The profile file still lists both, as Setup shows them.
    assert_eq!(
        std::fs::read(setup.engine.profile_file(&id)).unwrap(),
        before
    );
}

/// Changes the id of the homebrew file's book `MYSUP` to `MYSUP2`, as an edit outside the app does.
fn change_id(file: &Path) {
    let json = std::fs::read_to_string(file).unwrap();
    let changed = json.replace(r#""id": "MYSUP""#, r#""id": "MYSUP2""#);
    assert_ne!(changed, json);
    std::fs::write(file, changed).unwrap();
}

#[test]
fn a_convert_is_refused_when_the_only_ticked_title_is_gone_from_its_homebrew_file() {
    let address = serve_game_data();
    let setup = setup(&address);
    let file = brew(&setup, "MYSUP", true);
    let id = with_homebrew(&setup, &[&file], &["MYSUP"]);
    choose(&setup, &id, &[]);
    change_id(&file);

    setup.engine.send(Command::Convert(id.clone()));

    let refused = refused_or_started(&setup.events);
    assert!(
        matches!(&refused, Event::Failed(m) if m == "Choose at least one book first."),
        "{refused:?}"
    );

    // The Books list shows the file's new title, and ticking it lets Convert run.
    let mut profile = setup.engine.profiles().remove(0);
    let renamed = profile.books(&[]).into_iter().find(|b| b.code == "MYSUP2");
    profile.choose(&renamed.expect("the new title is listed"), true);
    setup.engine.send(Command::SaveProfile(profile));
    let (lines, converted, message) = convert(&setup, &id);
    assert!(converted, "{message}");
    assert_eq!(homebrew_read(&lines), [as_config(&file)]);
}

#[test]
fn a_convert_refused_while_the_only_ticked_homebrew_file_is_gone_runs_once_it_is_back() {
    let address = serve_game_data();
    let setup = setup(&address);
    let file = brew(&setup, "MYSUP", true);
    let id = with_homebrew(&setup, &[&file], &["MYSUP"]);
    choose(&setup, &id, &[]);
    // As on an unplugged drive.
    let away = file.with_file_name("away.json");
    std::fs::rename(&file, &away).unwrap();

    setup.engine.send(Command::Convert(id.clone()));

    let refused = refused_or_started(&setup.events);
    assert!(
        matches!(&refused, Event::Failed(m) if m == "Choose at least one book first."),
        "{refused:?}"
    );

    // Plugged back in: no save is needed.
    std::fs::rename(&away, &file).unwrap();
    let (lines, converted, message) = convert(&setup, &id);
    assert!(converted, "{message}");
    assert_eq!(homebrew_read(&lines), [as_config(&file)]);
}

/// Converts the profile, which has only homebrew titles ticked, and runs `meanwhile` while the
/// conversion's first read of `file` waits, with `file` itself back as it was. Returns as
/// [`convert`] does.
#[cfg(unix)]
fn convert_changed_during_the_homebrew_read(
    setup: &Setup,
    id: &str,
    file: &Path,
    meanwhile: impl FnOnce(),
) -> (Vec<String>, bool, String) {
    let json = std::fs::read(file).unwrap();
    // A named pipe: a read of it waits until the test writes, and opening it to write waits until
    // that read has begun.
    std::fs::remove_file(file).unwrap();
    let made = std::process::Command::new("mkfifo").arg(file).status();
    assert!(made.unwrap().success());
    setup.engine.send(Command::Convert(id.into()));
    let (opened, pipe) = std::sync::mpsc::channel();
    let path = file.to_path_buf();
    std::thread::spawn(move || {
        let _ = opened.send(std::fs::OpenOptions::new().write(true).open(path));
    });
    let pipe = pipe.recv_timeout(Duration::from_secs(30));
    let mut pipe = pipe.expect("the homebrew file is read").unwrap();
    let back = file.with_extension("back");
    std::fs::write(&back, &json).unwrap();
    std::fs::rename(&back, file).unwrap();
    meanwhile();
    pipe.write_all(&json).unwrap();
    drop(pipe);
    let mut lines = Vec::new();
    loop {
        match wait(&setup.events, |e| !matches!(e, Event::Failed(_))) {
            Event::ConversionLog { line, .. } => lines.push(line),
            Event::ConversionEnded {
                converted, message, ..
            } => return (lines, converted, message),
            _ => {}
        }
    }
}

#[cfg(unix)]
#[test]
fn folders_changed_while_the_homebrew_is_read_get_the_new_notes_and_keep_the_old() {
    let address = serve_game_data();
    // Changed by a save in the app, then by hand in the profile's file.
    for by_hand in [false, true] {
        let setup = setup(&address);
        fill(&setup.vault);
        let file = brew(&setup, "MYSUP", true);
        let id = with_homebrew(&setup, &[&file], &["MYSUP"]);
        choose(&setup, &id, &[]);
        wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));

        let (_, converted, message) =
            convert_changed_during_the_homebrew_read(&setup, &id, &file, || {
                if by_hand {
                    let config = setup.engine.profile_file(&id);
                    let saved = std::fs::read_to_string(&config).unwrap();
                    let edited = saved.replace("rules: rules/", "rules: NewRules/");
                    assert_ne!(edited, saved);
                    std::fs::write(&config, edited).unwrap();
                } else {
                    let mut profile = setup.engine.profiles().remove(0);
                    profile.config.paths.rules = "NewRules/".into();
                    setup.engine.send(Command::SaveProfile(profile));
                    wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
                }
            });

        assert!(converted, "{message}");
        let vault = &setup.vault;
        assert!(vault.join("rules/old.md").is_file(), "by hand: {by_hand}");
        let new = vault.join("NewRules/conditions.md");
        assert!(new.is_file(), "by hand: {by_hand}");
    }
}

#[cfg(unix)]
#[test]
fn homebrew_changed_by_a_save_while_it_is_read_is_what_converts_and_is_listed() {
    let address = serve_game_data();
    for game_books in [vec![], vec!["XPHB".to_owned()]] {
        let setup = setup(&address);
        let file = brew(&setup, "MYSUP", true);
        let other = brew(&setup, "OTHER", true);
        let id = with_homebrew(&setup, &[&file], &["MYSUP"]);
        choose(&setup, &id, &[]);
        wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));

        let (lines, converted, message) =
            convert_changed_during_the_homebrew_read(&setup, &id, &file, || {
                let mut profile = setup.engine.profiles().remove(0);
                profile.config.sources.homebrew = vec![other.clone()];
                profile.config.sources.book = game_books.clone();
                profile.homebrew_chosen = vec!["OTHER".into()];
                setup.engine.send(Command::SaveProfile(profile));
                wait(&setup.events, |e| matches!(e, Event::ProfileSaved(_)));
            });

        assert!(converted, "{message}");
        assert_eq!(homebrew_read(&lines), [as_config(&other)]);
        let run = setup.engine.last_run(&id).unwrap();
        assert_eq!((run.books, run.homebrew), (game_books.len() + 1, 1));
        let listed = setup.engine.profiles().remove(0).homebrew_books;
        let listed: Vec<_> = listed.into_iter().map(|b| b.code).collect();
        assert_eq!(listed, ["OTHER", "OTHER-ADV"]);
    }
}

/// The Convert's refusal, or the first sign that it went ahead.
fn refused_or_started(events: &Receiver<Event>) -> Event {
    loop {
        let event = events.recv_timeout(Duration::from_secs(30)).unwrap();
        if matches!(event, Event::Failed(_) | Event::ConversionStarted(_)) {
            return event;
        }
    }
}

#[test]
fn a_conversion_does_not_count_a_ticked_title_gone_from_its_homebrew_file() {
    let address = serve_game_data();
    let setup = setup(&address);
    let file = brew(&setup, "MYSUP", true);
    let id = with_homebrew(&setup, &[&file], &["MYSUP"]);
    change_id(&file);

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    assert_eq!(homebrew_read(&lines), Vec::<String>::new());
    let run = setup.engine.last_run(&id).unwrap();
    assert_eq!((run.books, run.homebrew), (1, 0));
}

#[test]
fn a_homebrew_file_with_no_books_or_adventures_is_always_converted() {
    let address = serve_game_data();
    let setup = setup(&address);
    let monsters = brew(&setup, "monsters", false);
    let missing = setup.vault.with_file_name("missing.json");
    let id = with_homebrew(&setup, &[&monsters, &missing], &[]);

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    assert_eq!(
        homebrew_read(&lines),
        [as_config(&monsters), as_config(&missing)]
    );
}

/// Writes the homebrew file `wowaz.json` into its own folder `brew` beside the vault, its monster
/// linking each picture path given as an internal picture. Returns its path.
fn brew_with_pictures(setup: &Setup, pictures: &[&str]) -> PathBuf {
    let folder = setup.vault.with_file_name("brew");
    std::fs::create_dir_all(&folder).unwrap();
    let images: Vec<String> = pictures
        .iter()
        .map(|p| format!(r#"{{"type": "image", "href": {{"type": "internal", "path": "{p}"}}}}"#))
        .collect();
    let json = format!(
        r#"{{"monster": [{{"name": "Dracthyr", "source": "WOWAZ", "fluff": {{"images": [{}]}}}}]}}"#,
        images.join(", ")
    );
    let file = folder.join("wowaz.json");
    std::fs::write(&file, json).unwrap();
    file
}

/// Writes a picture file at `path` inside the homebrew folder `brew`, making its folders.
fn picture(setup: &Setup, path: &str) -> PathBuf {
    let file = setup.vault.with_file_name("brew").join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"webp").unwrap();
    file
}

/// The picture fallbacks the converter was handed, from the stand-in's log.
fn fallbacks(lines: &[String]) -> Vec<(String, PathBuf)> {
    let given = lines.iter().filter_map(|l| l.strip_prefix("Fallback "));
    given
        .map(|l| {
            let (key, path) = l.split_once(": ").unwrap();
            (key.to_owned(), PathBuf::from(path))
        })
        .collect()
}

#[test]
fn a_homebrew_files_pictures_are_found_by_name_in_its_folder() {
    let address = serve_game_data();
    let setup = setup(&address);
    let brew = brew_with_pictures(
        &setup,
        &["wowaz/a.webp", "wowaz/b c.webp", "wowaz/nowhere.webp"],
    );
    let a = picture(&setup, "art/a.webp");
    // A name a file: URL must escape, in a folder that needs escaping too.
    let b = picture(&setup, "My Art+1/b c.webp");
    let id = with_homebrew(&setup, &[&brew], &[]);
    let before = std::fs::read(setup.engine.profile_file(&id)).unwrap();

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap();
    let given: Vec<(String, PathBuf)> = fallbacks(&lines)
        .into_iter()
        .map(|(k, p)| (k, canonical(&p)))
        .collect();
    // The picture with no file of its name nearby is left as it was.
    assert_eq!(
        given,
        [
            ("wowaz/a.webp".to_owned(), canonical(&a)),
            ("wowaz/b c.webp".to_owned(), canonical(&b))
        ]
    );
    let run = setup.engine.last_run(&id).unwrap();
    assert!(
        run.warnings.iter().all(|w| !w.text.contains("wowaz/")),
        "{:?}",
        run.warnings
    );
    // Found for the run only: the profile file is left as the user saved it.
    assert_eq!(
        std::fs::read(setup.engine.profile_file(&id)).unwrap(),
        before
    );
}

#[test]
fn a_picture_already_copied_into_a_vault_inside_the_homebrew_folder_is_no_second_match() {
    let address = serve_game_data();
    let setup = setup(&address);
    // The homebrew file sits in the folder holding the vault, as a picture an earlier run copied.
    let brew = setup.vault.with_file_name("wowaz.json");
    std::fs::write(
        &brew,
        r#"{"monster": [{"name": "Dracthyr", "source": "WOWAZ", "fluff": {"images": [
            {"type": "image", "href": {"type": "internal", "path": "wowaz/a.webp"}}]}}]}"#,
    )
    .unwrap();
    let a = setup.vault.with_file_name("art").join("a.webp");
    let copied = setup.vault.join("compendium").join("img").join("a.webp");
    // And one the person keeps in a vault folder no conversion replaces.
    let kept = setup.vault.join("attachments").join("a.webp");
    for file in [&a, &copied, &kept] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"webp").unwrap();
    }
    let id = with_homebrew(&setup, &[&brew], &[]);

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    let given: Vec<(String, PathBuf)> = fallbacks(&lines)
        .into_iter()
        .map(|(k, p)| (k, std::fs::canonicalize(p).unwrap()))
        .collect();
    assert_eq!(
        given,
        [(
            "wowaz/a.webp".to_owned(),
            std::fs::canonicalize(&a).unwrap()
        )]
    );
}

#[test]
fn a_picture_an_earlier_run_copied_beside_a_homebrew_file_at_the_vaults_top_is_no_second_match() {
    let address = serve_game_data();
    let setup = setup(&address);
    // The homebrew file and its picture sit in the vault itself, with copies an earlier run made
    // in the compendium and rules folders the conversion replaces.
    let brew = setup.vault.join("wowaz.json");
    std::fs::write(
        &brew,
        r#"{"monster": [{"name": "Dracthyr", "source": "WOWAZ", "fluff": {"images": [
            {"type": "image", "href": {"type": "internal", "path": "wowaz/a.webp"}}]}}]}"#,
    )
    .unwrap();
    let a = setup.vault.join("art").join("a.webp");
    let compendium = setup.vault.join("compendium").join("img").join("a.webp");
    let rules = setup.vault.join("rules").join("img").join("a.webp");
    for file in [&a, &compendium, &rules] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"webp").unwrap();
    }
    let id = with_homebrew(&setup, &[&brew], &[]);

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    let given: Vec<(String, PathBuf)> = fallbacks(&lines)
        .into_iter()
        .map(|(k, p)| (k, std::fs::canonicalize(p).unwrap()))
        .collect();
    assert_eq!(
        given,
        [(
            "wowaz/a.webp".to_owned(),
            std::fs::canonicalize(&a).unwrap()
        )]
    );
    let run = setup.engine.last_run(&id).unwrap();
    let named = run.warnings.iter().filter(|w| w.text.contains("a.webp"));
    assert_eq!(named.count(), 0, "{:?}", run.warnings);
}

#[test]
fn two_homebrew_files_in_different_folders_with_a_picture_each_of_one_name_get_a_warning() {
    let address = serve_game_data();
    let setup = setup(&address);
    let first = brew_with_pictures(&setup, &["wowaz/a.webp"]);
    picture(&setup, "art/a.webp");
    let other = setup.vault.with_file_name("other");
    std::fs::create_dir_all(other.join("art")).unwrap();
    let second = other.join("more.json");
    std::fs::copy(&first, &second).unwrap();
    std::fs::write(other.join("art").join("a.webp"), b"webp").unwrap();
    let id = with_homebrew(&setup, &[&first, &second], &[]);

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    assert_eq!(fallbacks(&lines), []);
    let run = setup.engine.last_run(&id).unwrap();
    let named = run
        .warnings
        .iter()
        .filter(|w| w.text.contains("wowaz/a.webp"));
    assert_eq!(named.count(), 1, "{:?}", run.warnings);
}

#[test]
fn two_pictures_sharing_a_name_are_both_left_out_with_a_warning_naming_it() {
    let address = serve_game_data();
    let setup = setup(&address);
    let brew = brew_with_pictures(&setup, &["wowaz/a.webp"]);
    picture(&setup, "art/a.webp");
    picture(&setup, "old/art/a.webp");
    let id = with_homebrew(&setup, &[&brew], &[]);

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    assert_eq!(fallbacks(&lines), []);
    let run = setup.engine.last_run(&id).unwrap();
    let named = run
        .warnings
        .iter()
        .filter(|w| w.text.contains("wowaz/a.webp"));
    assert_eq!(named.count(), 1, "{:?}", run.warnings);
}

/// A homebrew file that cannot be read until the test writes into it stands in for a picture
/// search through a large folder: Convert returns while it runs, and a cancel meanwhile stops the
/// conversion before the converter starts, leaving the vault as it was.
#[cfg(unix)]
#[test]
fn convert_returns_while_the_homebrew_picture_search_runs_and_a_cancel_stops_it() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let address = serve_game_data();
    let setup = setup(&address);
    fill(&setup.vault);
    let before = files(&setup.vault);
    let brew = brew_with_pictures(&setup, &["wowaz/a.webp"]);
    let id = with_homebrew(&setup, &[&brew], &[]);
    // A named pipe: each read of it waits until something writes into it.
    std::fs::remove_file(&brew).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(&brew)
        .status()
        .unwrap();
    assert!(made.success());

    let engine = std::sync::Arc::new(setup.engine);
    let (returned, sent) = std::sync::mpsc::channel();
    let (sender, convert_id) = (engine.clone(), id.clone());
    std::thread::spawn(move || {
        sender.send(Command::Convert(convert_id));
        let _ = returned.send(());
    });
    sent.recv_timeout(Duration::from_secs(30))
        .expect("Convert waited for the homebrew file to be read");
    wait(&setup.events, |e| matches!(e, Event::ConversionStarted(_)));
    engine.send(Command::CancelConversion(id.clone()));
    // Now let every read of the homebrew file through, until the conversion has ended.
    let done = std::sync::Arc::new(AtomicBool::new(false));
    let (writing, pipe) = (done.clone(), brew.clone());
    let writer = std::thread::spawn(move || {
        while !writing.load(Ordering::SeqCst) {
            // A reader closing as this opens it breaks the pipe; the next read gets the next write.
            let _ = std::fs::write(&pipe, b"{}");
        }
    });
    let mut lines = Vec::new();
    let ended = loop {
        match wait(&setup.events, |e| {
            matches!(
                e,
                Event::ConversionLog { .. } | Event::ConversionEnded { .. }
            )
        }) {
            Event::ConversionLog { line, .. } => lines.push(line),
            ended => break ended,
        }
    };
    done.store(true, Ordering::SeqCst);
    // Opened both ways it never waits, and frees the writer waiting for a reader.
    let freed = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&brew)
        .unwrap();
    writer.join().unwrap();
    drop(freed);

    let Event::ConversionEnded {
        converted, message, ..
    } = ended
    else {
        unreachable!()
    };
    assert!(!converted);
    assert_eq!(
        message,
        "Conversion cancelled, so your vault was not changed."
    );
    // The converter never started, so it printed nothing.
    assert_eq!(lines, Vec::<String>::new());
    assert_eq!(files(&setup.vault), before);
}

/// A converter that cannot start ends the conversion it was started for, leaving the vault as it
/// was, and the next Convert is not refused as one already running.
#[test]
fn a_converter_that_cannot_start_ends_the_conversion_and_leaves_the_vault_as_it_was() {
    let address = serve_game_data();
    let missing = tempfile::tempdir().unwrap().path().join("no-converter");
    let setup = setup_with(&address, missing);
    fill(&setup.vault);
    let before = files(&setup.vault);
    let id = setup.engine.profiles()[0].id.clone();

    for _ in 0..2 {
        let (lines, converted, message) = convert(&setup, &id);

        assert!(!converted);
        assert!(
            message.starts_with("Could not start the converter"),
            "{message}"
        );
        assert_eq!(lines, Vec::<String>::new());
        assert_eq!(files(&setup.vault), before);
    }
}

#[test]
fn the_warning_for_a_picture_two_files_share_leads_the_log_beside_the_pictures_found() {
    let address = serve_game_data();
    let setup = setup(&address);
    let brew = brew_with_pictures(&setup, &["wowaz/a.webp", "wowaz/b.webp"]);
    let a = picture(&setup, "art/a.webp");
    picture(&setup, "old/b.webp");
    picture(&setup, "new/b.webp");
    let id = with_homebrew(&setup, &[&brew], &[]);

    let (lines, converted, message) = convert(&setup, &id);

    assert!(converted, "{message}");
    let given: Vec<(String, PathBuf)> = fallbacks(&lines)
        .into_iter()
        .map(|(k, p)| (k, std::fs::canonicalize(p).unwrap()))
        .collect();
    assert_eq!(
        given,
        [(
            "wowaz/a.webp".to_owned(),
            std::fs::canonicalize(&a).unwrap()
        )]
    );
    assert!(lines[0].contains("wowaz/b.webp"), "{lines:?}");
    assert_eq!(setup.engine.last_run(&id).unwrap().homebrew, 1);
}
