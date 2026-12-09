//! The setup screen's address fields, against the form the profile saves an address in.

use super::*;
use std::collections::HashMap;

use crate::game_data::GameDataSection;

#[test]
fn a_github_page_link_for_the_saved_zip_address_is_not_a_new_address() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, _heard) =
        Engine::start(dir.path().to_path_buf(), dir.path().join("local")).unwrap();
    engine.send(Command::CreateProfile(ProfileDraft {
        name: "Thursday".into(),
        rules: Rules::Dnd5e,
        address: "http://127.0.0.1:1/data.zip".into(),
        vault: dir.path().join("vault").display().to_string(),
    }));
    let data_zip = "https://github.com/someone/data/archive/HEAD.zip";
    let images_zip = "https://github.com/someone/images/archive/HEAD.zip";
    // The profile as the Engine saves those repositories' pages, kept off the Engine so its
    // check on saving never reaches github.com.
    let profile = Profile {
        address: data_zip.into(),
        images: true,
        images_address: images_zip.into(),
        ..engine.profiles().remove(0)
    };
    let data: HashMap<_, _> = [(data_zip.into(), ready()), (images_zip.into(), ready())].into();
    let mut section = GameDataSection::new(&profile);
    // The page links typed again, as a GM pasting them would leave the fields.
    section.address = "https://github.com/someone/data".into();
    section.images_address = "https://github.com/someone/images".into();
    let mut harness = Harness::builder()
        .with_size([1280.0, 820.0])
        .with_context_setup(theme::install)
        .build_ui_state(
            |ui, section: &mut GameDataSection| section.show(ui, &engine, &profile, &data),
            section,
        );
    harness.run();
    harness.get_by_label("Check for update");
    assert!(harness.query_by_label("Download").is_none());
    assert!(harness.query_by_label("Download images").is_none());
}
