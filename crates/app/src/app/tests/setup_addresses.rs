//! The setup screen's address fields, against the form the profile saves an address in.

use super::*;

#[test]
fn a_github_page_link_for_the_saved_zip_address_is_not_a_new_address() {
    let dir = tempfile::tempdir().unwrap();
    let (mut harness, events) = harness_on_profile(dir.path(), 1280.0);
    harness.run();
    let data_page = "https://github.com/someone/data";
    let images_page = "https://github.com/someone/images";
    let data_zip = "https://github.com/someone/data/archive/HEAD.zip";
    let images_zip = "https://github.com/someone/images/archive/HEAD.zip";
    let profile = harness.state().engine.profiles().remove(0);
    harness.state().engine.send(Command::SaveProfile(Profile {
        address: data_page.into(),
        images: true,
        images_address: images_page.into(),
        ..profile
    }));
    let saved = harness.state().engine.profiles().remove(0);
    assert_eq!(
        (saved.address.as_str(), saved.images_address.as_str()),
        (data_zip, images_zip)
    );
    for address in [data_zip, images_zip] {
        let address = address.into();
        let state = ready();
        events.send(Event::GameData { address, state }).unwrap();
    }
    // The page links typed again, as a GM pasting them would leave the fields.
    let section = harness.state_mut().game_data.as_mut().unwrap();
    section.address = data_page.into();
    section.images_address = images_page.into();
    harness.run();
    harness.get_by_label("Check for update");
    assert!(harness.query_by_label("Download").is_none());
    assert!(harness.query_by_label("Download images").is_none());
}
