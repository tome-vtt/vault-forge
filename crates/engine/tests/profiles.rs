//! Profiles through the Engine's front door: commands in, events and files out.
use std::path::Path;
use std::sync::mpsc::Receiver;

use vault_forge_engine::{Book, Command, Engine, Event, Group, Profile, ProfileDraft, Rules};

fn draft(name: &str) -> ProfileDraft {
    ProfileDraft {
        name: name.into(),
        rules: Rules::Dnd5e,
        address: "http://127.0.0.1:1/data.zip".into(),
        // A folder that is there, so saving makes none.
        vault: std::env::temp_dir().display().to_string(),
    }
}

fn start(dir: &Path) -> (Engine, Receiver<Event>) {
    Engine::start(dir.to_path_buf(), dir.join("local")).unwrap()
}

fn create(engine: &Engine, events: &Receiver<Event>, name: &str) -> Profile {
    engine.send(Command::CreateProfile(draft(name)));
    let created = events.try_iter().find_map(|e| match e {
        Event::ProfileCreated(id) => Some(id),
        _ => None,
    });
    engine
        .profiles()
        .into_iter()
        .find(|p| Some(&p.id) == created.as_ref())
        .unwrap()
}

fn yaml_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("profiles"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_created_profile_is_saved_as_a_valid_converter_config_file() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday campaign");

    assert_eq!(profile.name, "Thursday campaign");
    assert_eq!(profile.id, "thursday-campaign");
    let text = std::fs::read_to_string(dir.path().join("profiles/thursday-campaign.yaml")).unwrap();
    let config: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).unwrap();
    assert_eq!(config["paths"]["compendium"], "compendium/");
    assert_eq!(config["paths"]["rules"], "rules/");
}

#[test]
fn an_incomplete_profile_is_refused_and_nothing_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let mut incomplete = draft("Thursday");
    incomplete.address = "  ".into();
    assert!(!incomplete.is_complete());

    engine.send(Command::CreateProfile(incomplete));

    assert!(events.try_iter().any(|e| matches!(e, Event::Failed(_))));
    assert!(engine.profiles().is_empty());
}

#[test]
fn two_profiles_with_the_same_name_keep_separate_files() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let first = create(&engine, &events, "Thursday");
    let second = create(&engine, &events, "Thursday");

    assert_ne!(first.id, second.id);
    assert_eq!(engine.profiles().len(), 2);
}

#[test]
fn a_rename_persists_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday");
    engine.send(Command::RenameProfile {
        id: profile.id.clone(),
        name: "Friday".into(),
    });
    let names: Vec<_> = engine.profiles().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Friday"]);
    drop(engine);

    let (engine, _events) = start(dir.path());
    let profiles = engine.profiles();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].name, "Friday");
    assert_eq!(profiles[0].rules, Rules::Dnd5e);
    assert_eq!(profiles[0].address, "http://127.0.0.1:1/data.zip");
    assert_eq!(profiles[0].vault, std::env::temp_dir());
    assert!(!profiles[0].images);
}

#[test]
fn a_delete_removes_its_files_and_leaves_other_profiles_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let keep = create(&engine, &events, "Keep");
    let gone = create(&engine, &events, "Gone");
    let before = std::fs::read(dir.path().join(format!("profiles/{}.yaml", keep.id))).unwrap();

    engine.send(Command::DeleteProfile(gone.id.clone()));
    drop(engine);

    let files = yaml_files(dir.path());
    assert!(files.iter().all(|f| f.starts_with("keep")), "{files:?}");
    assert_eq!(
        std::fs::read(dir.path().join(format!("profiles/{}.yaml", keep.id))).unwrap(),
        before
    );
    let (engine, _events) = start(dir.path());
    let names: Vec<_> = engine.profiles().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Keep"]);
}

#[test]
fn a_corrupt_profile_file_does_not_stop_the_others_from_loading() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    create(&engine, &events, "Good");
    drop(engine);
    std::fs::write(dir.path().join("profiles/bad.forge.yaml"), "{ not: [valid").unwrap();

    let (engine, events) = start(dir.path());
    let names: Vec<_> = engine.profiles().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Good"]);
    let warnings = failed(&events);
    assert!(
        warnings.len() == 1 && warnings[0].contains("bad.forge.yaml"),
        "{warnings:?}"
    );
}

#[test]
fn a_profile_missing_its_config_file_can_still_be_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Half");
    std::fs::remove_file(dir.path().join("profiles/half.yaml")).unwrap();
    drop(engine);

    // A missing converter file reads as the defaults, as a new profile has, with no warning.
    let (engine, events) = start(dir.path());
    assert_eq!(failed(&events), Vec::<String>::new());
    let names: Vec<_> = engine.profiles().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Half"]);
    engine.send(Command::DeleteProfile(profile.id));

    assert!(engine.profiles().is_empty());
    assert!(yaml_files(dir.path()).is_empty());
}

#[test]
fn a_blank_rename_is_refused_and_the_name_and_file_stay_as_they_were() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday");
    let file = dir.path().join("profiles/thursday.forge.yaml");
    let before = std::fs::read(&file).unwrap();

    for blank in ["", "   \t"] {
        engine.send(Command::RenameProfile {
            id: profile.id.clone(),
            name: blank.into(),
        });

        assert!(events.try_iter().any(|e| matches!(e, Event::Failed(_))));
        assert_eq!(engine.profiles()[0].name, "Thursday");
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }
}

#[test]
fn the_sidebar_lists_profiles_by_name_whatever_their_case() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let alpha = create(&engine, &events, "alpha");
    create(&engine, &events, "Charlie");
    create(&engine, &events, "Beta");
    let names = || -> Vec<_> { engine.profiles().into_iter().map(|p| p.name).collect() };
    assert_eq!(names(), ["alpha", "Beta", "Charlie"]);

    engine.send(Command::RenameProfile {
        id: alpha.id,
        name: "delta".into(),
    });

    assert_eq!(names(), ["Beta", "Charlie", "delta"]);
}

#[test]
fn a_delete_that_fails_partway_keeps_the_config_and_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday");
    // A folder in place of the profile's own fields file, so removing it fails.
    let beside = dir.path().join("profiles/thursday.forge.yaml");
    std::fs::remove_file(&beside).unwrap();
    std::fs::create_dir(&beside).unwrap();

    engine.send(Command::DeleteProfile(profile.id));

    assert!(events.try_iter().any(|e| matches!(e, Event::Failed(_))));
    assert!(dir.path().join("profiles/thursday.yaml").exists());
    assert_eq!(engine.profiles().len(), 1);
}

#[test]
fn a_create_that_fails_partway_leaves_no_files_and_frees_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    // A folder where the fields file's temporary copy goes, so the second write fails.
    let blocker = dir.path().join("profiles/thursday.forge.tmp");
    std::fs::create_dir(&blocker).unwrap();

    engine.send(Command::CreateProfile(draft("Thursday")));

    assert!(events.try_iter().any(|e| matches!(e, Event::Failed(_))));
    assert_eq!(yaml_files(dir.path()), ["thursday.forge.tmp"]);
    std::fs::remove_dir(&blocker).unwrap();
    assert_eq!(create(&engine, &events, "Thursday").id, "thursday");
}

#[test]
fn a_profile_named_like_a_windows_device_gets_a_file_windows_can_open() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    // Windows' reserved device names, in mixed case as a user might type them.
    let mut names = vec!["Con".to_owned(), "PRN".into(), "aux".into(), "Nul".into()];
    for port in ["COM", "lpt"] {
        for n in [
            "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³",
        ] {
            names.push(format!("{port}{n}"));
        }
    }
    for name in &names {
        let id = create(&engine, &events, name).id;
        assert_ne!(id, name.to_lowercase(), "{name} saved as {id}");
    }
    drop(engine);

    let (engine, _events) = start(dir.path());
    assert_eq!(engine.profiles().len(), names.len());
}

#[test]
fn a_profile_with_a_very_long_name_saves_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    // Over the 255-byte file-name limit, in plain and three-byte characters.
    let names = ["a".repeat(300), "龍".repeat(300)];
    for name in &names {
        create(&engine, &events, name);
    }
    drop(engine);

    let (engine, _events) = start(dir.path());
    let mut saved: Vec<String> = engine.profiles().into_iter().map(|p| p.name).collect();
    saved.sort();
    assert_eq!(saved, names);
}

#[test]
fn chosen_books_round_trip_through_the_converter_config_file() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday");

    let mut chosen = profile;
    chosen.config.sources.book = vec!["XPHB".into(), "PS-Z".into()];
    chosen.config.sources.adventure = vec!["CoS".into()];
    engine.send(Command::SaveProfile(chosen));

    let text = std::fs::read_to_string(dir.path().join("profiles/thursday.yaml")).unwrap();
    let config: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).unwrap();
    let codes = |text: &str| serde_yaml_ng::from_str::<serde_yaml_ng::Value>(text).unwrap();
    assert_eq!(config["sources"]["book"], codes("[XPHB, PS-Z]"));
    assert_eq!(config["sources"]["adventure"], codes("[CoS]"));
    assert_eq!(config["paths"]["compendium"], "compendium/");
    drop(engine);
    let (engine, _) = start(dir.path());
    let reopened = &engine.profiles()[0];
    assert_eq!(reopened.config.sources.book, ["XPHB", "PS-Z"]);
    assert_eq!(reopened.config.sources.adventure, ["CoS"]);
}

#[test]
fn switching_game_rules_clears_the_chosen_books() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let profile = create(&engine, &events, "Thursday");
    let mut chosen = profile;
    chosen.config.sources.book = vec!["XPHB".into()];
    chosen.config.sources.adventure = vec!["CoS".into()];
    engine.send(Command::SaveProfile(chosen.clone()));

    engine.send(Command::SaveProfile(Profile {
        rules: Rules::Pf2e,
        ..chosen
    }));

    let saved = &engine.profiles()[0];
    assert_eq!(saved.rules, Rules::Pf2e);
    assert!(saved.config.sources.book.is_empty() && saved.config.sources.adventure.is_empty());
}

#[test]
fn the_bestiary_folder_is_inside_the_profiles_compendium_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let mut profile = create(&engine, &events, "Thursday");
    assert_eq!(
        profile.config.paths.bestiary_folder(),
        "compendium/bestiary"
    );

    profile.config.paths.compendium = "lore/5e/".into();
    assert_eq!(profile.config.paths.bestiary_folder(), "lore/5e/bestiary");
}

#[test]
fn a_bundled_file_is_named_inside_the_converters_folder() {
    let dir = tempfile::tempdir().unwrap();
    let converter = dir
        .path()
        .join("app")
        .join("converter")
        .join("ttrpg-convert");
    let (engine, _) =
        Engine::start_with_converter(dir.path().join("data"), dir.path().join("local"), converter)
            .unwrap();

    // Compared as text: Windows paths compare equal across '/' and '\', but Explorer does not.
    let expected = dir
        .path()
        .join("app")
        .join("converter")
        .join("examples")
        .join("admonitions")
        .join("admonitions-5e.json");
    assert_eq!(
        engine
            .bundled_file(vault_forge_engine::ADMONITIONS_STYLES)
            .to_str(),
        expected.to_str()
    );
}

#[test]
fn typed_codes_are_saved_under_their_own_key_each_once() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let mut typed = create(&engine, &events, "Thursday");

    typed.type_codes(Group::CoreRules, "XPHB, PS-Z XPHB");
    typed.type_codes(Group::Adventures, "CoS,,CoS");
    engine.send(Command::SaveProfile(typed));

    drop(engine);
    let (engine, _) = start(dir.path());
    let reopened = &engine.profiles()[0];
    assert_eq!(reopened.config.sources.book, ["XPHB", "PS-Z"]);
    assert_eq!(reopened.config.sources.adventure, ["CoS"]);
}

fn failed(events: &Receiver<Event>) -> Vec<String> {
    let failed = events.try_iter().filter_map(|e| match e {
        Event::Failed(message) => Some(message),
        _ => None,
    });
    failed.collect()
}

/// Rewrites one `key: value` line of a profile's own fields file, as a hand edit would.
fn hand_edit(dir: &Path, id: &str, key: &str, value: &str) {
    let path = dir.join(format!("profiles/{id}.forge.yaml"));
    let text = std::fs::read_to_string(&path).unwrap();
    let prefix = format!("{key}:");
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| !l.starts_with(&prefix))
        .map(String::from)
        .collect();
    lines.push(format!("{key}: {value}"));
    std::fs::write(&path, lines.join("\n")).unwrap();
}

#[test]
fn a_delete_of_an_unknown_id_is_refused_and_touches_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    create(&engine, &events, "Keep");
    for name in ["settings.yaml", "settings.forge.yaml"] {
        std::fs::write(dir.path().join(name), "appearance: dark").unwrap();
    }
    let before = yaml_files(dir.path());

    for id in ["../settings", "nobody"] {
        engine.send(Command::DeleteProfile(id.into()));
        let sent: Vec<Event> = events.try_iter().collect();
        assert!(
            !sent.iter().any(|e| matches!(e, Event::ProfileDeleted(_))),
            "{sent:?}"
        );
        assert!(
            sent.iter()
                .any(|e| matches!(e, Event::Failed(m) if m == "That profile no longer exists.")),
            "{sent:?}"
        );
    }

    assert!(dir.path().join("settings.yaml").exists());
    assert!(dir.path().join("settings.forge.yaml").exists());
    assert_eq!(yaml_files(dir.path()), before);
    assert_eq!(engine.profiles().len(), 1);
}

#[test]
fn a_profile_file_with_an_empty_address_does_not_block_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let keep = create(&engine, &events, "Keep");
    let odd = create(&engine, &events, "Odd");
    drop(engine);
    hand_edit(dir.path(), &odd.id, "address", "''");

    let (engine, events) = start(dir.path());
    engine.send(Command::RenameProfile {
        id: keep.id.clone(),
        name: "Kept".into(),
    });
    engine.send(Command::CreateProfile(draft("New")));

    assert_eq!(failed(&events), Vec::<String>::new());
    let names: Vec<_> = engine.profiles().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Kept", "New", "Odd"]);
}

#[test]
fn book_images_switched_off_still_reserve_their_address() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let thursday = create(&engine, &events, "Thursday");
    let spare = "http://127.0.0.1:1/images.zip".to_string();
    engine.send(Command::SaveProfile(Profile {
        images: false,
        images_address: spare.clone(),
        ..thursday
    }));
    assert_eq!(failed(&events), Vec::<String>::new());

    engine.send(Command::CreateProfile(ProfileDraft {
        address: spare,
        ..draft("Friday")
    }));

    assert_eq!(
        failed(&events),
        ["That address is used for book images, so it can't be game data."]
    );
    assert_eq!(engine.profiles().len(), 1);
}

#[test]
fn profiles_that_already_clash_can_still_be_renamed() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let thursday = create(&engine, &events, "Thursday");
    engine.send(Command::CreateProfile(ProfileDraft {
        address: "http://127.0.0.1:1/other.zip".into(),
        ..draft("Friday")
    }));
    drop(engine);
    // Saved before the rule: Friday's book images are Thursday's game data.
    hand_edit(dir.path(), "friday", "images", "true");
    hand_edit(dir.path(), "friday", "images_address", &thursday.address);
    // And Thursday's own book images are its own game data.
    hand_edit(dir.path(), "thursday", "images_address", &thursday.address);

    let (engine, events) = start(dir.path());
    for (id, name) in [("thursday", "Thu"), ("friday", "Fri")] {
        engine.send(Command::RenameProfile {
            id: id.into(),
            name: name.into(),
        });
    }

    assert_eq!(failed(&events), Vec::<String>::new());
    let names: Vec<_> = engine.profiles().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Fri", "Thu"]);
}

#[test]
fn game_data_cannot_move_to_the_profiles_own_book_images_address() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let thursday = create(&engine, &events, "Thursday");
    let images = "http://127.0.0.1:1/images.zip".to_string();
    engine.send(Command::SaveProfile(Profile {
        images: true,
        images_address: images.clone(),
        ..thursday.clone()
    }));
    assert_eq!(failed(&events), Vec::<String>::new());
    let saved = engine.profiles()[0].clone();
    let contents = || -> Vec<Vec<u8>> {
        let profiles = dir.path().join("profiles");
        let names = yaml_files(dir.path());
        names
            .iter()
            .map(|f| std::fs::read(profiles.join(f)).unwrap())
            .collect()
    };
    let before = contents();

    engine.send(Command::SaveProfile(Profile {
        address: images.clone(),
        ..saved
    }));

    let sent: Vec<Event> = events.try_iter().collect();
    assert!(
        !sent.iter().any(|e| matches!(e, Event::ProfileSaved(_))),
        "{sent:?}"
    );
    assert!(
        sent.iter().any(|e| matches!(e, Event::Failed(m)
            if m == "That address is used for game data, so it can't be book images.")),
        "{sent:?}"
    );
    let now = engine.profiles().remove(0);
    assert_eq!(
        (now.address, now.images_address),
        (thursday.address, images)
    );
    assert_eq!(contents(), before);
}

/// The address a profile created from `address` saves, after a restart.
fn saved_address(address: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    engine.send(Command::CreateProfile(ProfileDraft {
        address: address.into(),
        ..draft("Thursday")
    }));
    assert_eq!(failed(&events), Vec::<String>::new());
    drop(engine);
    let (engine, _events) = start(dir.path());
    engine.profiles()[0].address.clone()
}

#[test]
fn a_github_repository_page_saves_as_its_zip_download() {
    let head = "https://github.com/owner/repo/archive/HEAD.zip";
    let branch = "https://github.com/owner/repo/archive/refs/heads/dev.zip";
    for (typed, saved) in [
        ("https://github.com/owner/repo", head),
        (" https://github.com/owner/repo/ ", head),
        ("https://github.com/owner/repo.git", head),
        (
            "http://github.com/owner/repo",
            "http://github.com/owner/repo/archive/HEAD.zip",
        ),
        ("https://github.com/owner/repo/tree/dev", branch),
        ("https://github.com/owner/repo/tree/dev/", branch),
    ] {
        assert_eq!(saved_address(typed), saved, "{typed}");
    }
}

#[test]
fn other_addresses_save_as_typed() {
    for typed in [
        "https://github.com/owner/repo/archive/refs/heads/dev.zip",
        "https://github.com/owner/repo/releases/download/v1/data.zip",
        "https://github.com/owner/repo/releases",
        "https://github.com/owner",
        "https://github.com/owner/repo#readme",
        "https://github.com/owner/repo?tab=readme",
        "https://github.com/owner/repo/tree",
        "https://example.com/owner/repo",
        "http://127.0.0.1:1/data.zip",
    ] {
        assert_eq!(saved_address(typed), typed);
    }
}

#[test]
fn a_page_link_and_its_zip_link_are_one_address() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let zip = "https://github.com/owner/repo/archive/refs/heads/dev.zip";
    engine.send(Command::CreateProfile(ProfileDraft {
        address: zip.into(),
        ..draft("Thursday")
    }));
    engine.send(Command::CreateProfile(ProfileDraft {
        address: "https://github.com/owner/repo/tree/dev".into(),
        ..draft("Friday")
    }));
    assert_eq!(failed(&events), Vec::<String>::new());
    assert!(engine.profiles().iter().all(|p| p.address == zip));

    // The images address is rewritten too, so the rule keeping game data apart sees one form.
    let friday = engine
        .profiles()
        .into_iter()
        .find(|p| p.name == "Friday")
        .unwrap();
    engine.send(Command::SaveProfile(Profile {
        address: "http://127.0.0.1:1/data.zip".into(),
        images_address: "https://github.com/owner/repo/tree/dev/".into(),
        ..friday
    }));
    assert_eq!(
        failed(&events),
        ["That address is used for game data, so it can't be book images."]
    );
}

#[test]
fn a_stored_zip_address_loads_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let thursday = create(&engine, &events, "Thursday");
    drop(engine);
    let zip = "https://github.com/owner/repo/archive/refs/heads/main.zip";
    hand_edit(dir.path(), &thursday.id, "address", zip);

    let (engine, _events) = start(dir.path());

    assert_eq!(engine.profiles()[0].address, zip);
}

#[test]
fn a_profile_whose_converter_file_cannot_be_read_is_reported_and_never_saved_over() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let mut profile = create(&engine, &events, "Thursday");
    profile.config.sources.book = vec!["XPHB".into()];
    engine.send(Command::SaveProfile(profile.clone()));
    create(&engine, &events, "Other");
    drop(engine);
    let path = dir.path().join("profiles/thursday.yaml");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("tagPrefix: ttrpg-cli"), "{text}");
    let broken = text.replace("tagPrefix: ttrpg-cli", "tagPrefix: [ttrpg-cli]");
    std::fs::write(&path, &broken).unwrap();
    let beside = dir.path().join("profiles/thursday.forge.yaml");
    let beside_bytes = std::fs::read(&beside).unwrap();

    let (engine, events) = start(dir.path());
    let warnings = failed(&events);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("thursday.yaml"), "{warnings:?}");
    let names: Vec<_> = engine.profiles().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Other"]);

    engine.send(Command::SaveProfile(profile.clone()));
    engine.send(Command::RenameProfile {
        id: profile.id.clone(),
        name: "Renamed".into(),
    });
    engine.send(Command::DownloadGameData(profile.clone()));
    engine.send(Command::DownloadImages(profile.clone()));
    engine.send(Command::Convert(profile.id.clone()));
    engine.send(Command::CreateProfile(draft("Thursday")));
    engine.send(Command::DeleteProfile(profile.id.clone()));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    assert_eq!(std::fs::read(&beside).unwrap(), beside_bytes);
}

#[test]
fn a_profile_whose_converter_file_is_not_text_is_reported_and_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    create(&engine, &events, "Thursday");
    create(&engine, &events, "Other");
    drop(engine);
    let path = dir.path().join("profiles/thursday.yaml");
    let not_text = b"tagPrefix: \xff\xfe\n";
    std::fs::write(&path, not_text).unwrap();

    let (engine, events) = start(dir.path());

    let warnings = failed(&events);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("thursday.yaml"), "{warnings:?}");
    let names: Vec<_> = engine.profiles().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Other"]);
    assert_eq!(std::fs::read(&path).unwrap(), not_text);
}

/// A homebrew file holding a core book, a supplement and an adventure, in 5eTools homebrew format.
fn brew_file(dir: &Path) -> std::path::PathBuf {
    let file = dir.join("brew.json");
    let json = r#"{
        "_meta": {"sources": [{"json": "MyBrew", "full": "My Brew"}]},
        "book": [
            {"id": "MYCORE", "name": "My Core Rules", "group": "core", "published": "2025-03-01"},
            {"id": "MYSUP", "name": "My Supplement", "published": "2024-01-01"}
        ],
        "adventure": [{"id": "MYADV", "name": "My Adventure", "published": "2023-05-05"}],
        "monster": [{"name": "Goblin King", "source": "MyBrew"}]
    }"#;
    std::fs::write(&file, json).unwrap();
    file
}

/// Saves the profile, failing on any warning, and returns it as the Engine now has it.
fn save(engine: &Engine, events: &Receiver<Event>, profile: Profile) -> Profile {
    let id = profile.id.clone();
    engine.send(Command::SaveProfile(profile));
    let sent: Vec<Event> = events.try_iter().collect();
    assert!(
        sent.iter()
            .any(|e| matches!(e, Event::ProfileSaved(saved) if *saved == id)),
        "{sent:?}"
    );
    assert!(
        !sent.iter().any(|e| matches!(e, Event::Failed(_))),
        "{sent:?}"
    );
    engine.profiles().into_iter().find(|p| p.id == id).unwrap()
}

fn game_book() -> Book {
    Book {
        code: "XPHB".into(),
        name: "Player's Handbook".into(),
        year: "2024".into(),
        group: Group::CoreRules,
        homebrew: None,
    }
}

#[test]
fn a_homebrew_files_books_and_adventures_are_listed_in_their_groups_tagged_homebrew() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let mut profile = create(&engine, &events, "Thursday");
    profile.config.sources.homebrew = vec![brew_file(dir.path())];

    let profile = save(&engine, &events, profile);

    let listed: Vec<(String, Group, String, bool)> = profile
        .books(&[game_book()])
        .into_iter()
        .map(|b| (b.code, b.group, b.year, b.homebrew.is_some()))
        .collect();
    let row = |code: &str, group, year: &str, homebrew| (code.into(), group, year.into(), homebrew);
    assert_eq!(
        listed,
        [
            row("XPHB", Group::CoreRules, "2024", false),
            row("MYCORE", Group::CoreRules, "2025", true),
            row("MYSUP", Group::Supplements, "2024", true),
            row("MYADV", Group::Adventures, "2023", true),
        ]
    );
}

#[test]
fn a_ticked_homebrew_title_is_kept_beside_the_profile_not_in_the_converters_book_list() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let mut profile = create(&engine, &events, "Thursday");
    profile.config.sources.homebrew = vec![brew_file(dir.path())];
    let mut profile = save(&engine, &events, profile);
    let books = profile.books(&[]);
    let supplement = books.iter().find(|b| b.code == "MYSUP").unwrap();

    profile.choose(supplement, true);
    save(&engine, &events, profile);

    drop(engine);
    let (engine, _events) = start(dir.path());
    let profile = engine.profiles().remove(0);
    let books = profile.books(&[]);
    let ticked: Vec<&str> = books
        .iter()
        .filter(|b| profile.has(b))
        .map(|b| b.code.as_str())
        .collect();
    assert_eq!(ticked, ["MYSUP"]);
    assert_eq!(profile.book_count(), 1);
    // The pinned converter reads a code under `book` as a 5eTools book file, and stops without one.
    assert!(profile.config.sources.book.is_empty());
}

#[test]
fn removing_a_homebrew_file_removes_its_titles_and_their_ticks() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let mut profile = create(&engine, &events, "Thursday");
    profile.config.sources.homebrew = vec![brew_file(dir.path())];
    let mut profile = save(&engine, &events, profile);
    for book in profile.books(&[game_book()]) {
        profile.choose(&book, true);
    }
    let mut profile = save(&engine, &events, profile);
    assert_eq!(profile.book_count(), 4);

    profile.config.sources.homebrew.clear();
    let profile = save(&engine, &events, profile);

    assert_eq!(profile.books(&[game_book()]), [game_book()]);
    assert_eq!(
        profile.book_count(),
        1,
        "only the game data's book stays ticked"
    );
}

#[test]
fn a_listed_homebrew_file_that_cannot_be_read_keeps_its_ticks_until_it_is_back() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let brew = brew_file(dir.path());
    let mut profile = create(&engine, &events, "Thursday");
    profile.config.sources.homebrew = vec![brew.clone()];
    let mut profile = save(&engine, &events, profile);
    let supplement = profile.books(&[]).into_iter().find(|b| b.code == "MYSUP");
    profile.choose(&supplement.unwrap(), true);
    save(&engine, &events, profile);

    // On an unplugged drive: its titles go, and with them the chosen book, as with any save.
    let away = dir.path().join("away.json");
    std::fs::rename(&brew, &away).unwrap();
    let profile = save(&engine, &events, engine.profiles().remove(0));
    assert!(profile.books(&[]).is_empty());
    assert_eq!(profile.book_count(), 0);

    std::fs::rename(&away, &brew).unwrap();
    let profile = save(&engine, &events, profile);
    assert_eq!(profile.chosen().collect::<Vec<_>>(), ["MYSUP"]);
}

#[test]
fn switching_game_rules_clears_the_ticked_homebrew_titles_too() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let mut profile = create(&engine, &events, "Thursday");
    profile.config.sources.homebrew = vec![brew_file(dir.path())];
    let mut profile = save(&engine, &events, profile);
    for book in profile.books(&[]) {
        profile.choose(&book, true);
    }
    let mut profile = save(&engine, &events, profile);

    profile.rules = Rules::Pf2e;
    let profile = save(&engine, &events, profile);

    assert_eq!(profile.book_count(), 0);
}

#[test]
fn a_missing_or_broken_homebrew_file_adds_no_titles_and_the_profile_still_saves() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, events) = start(dir.path());
    let broken = dir.path().join("broken.json");
    std::fs::write(&broken, "{ not json").unwrap();
    let mut profile = create(&engine, &events, "Thursday");
    profile.config.sources.homebrew = vec![dir.path().join("missing.json"), broken];

    let profile = save(&engine, &events, profile);

    assert_eq!(profile.books(&[game_book()]), [game_book()]);
    assert_eq!(profile.config.sources.homebrew.len(), 2);
}
