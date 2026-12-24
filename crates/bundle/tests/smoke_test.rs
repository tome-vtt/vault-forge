//! The release smoke test, `installer/smoke-test.ps1`, on a folder with a font licence missing.
//! Runs the real script with PowerShell 7 (`pwsh`), which every GitHub runner has.
use std::path::Path;
use std::process::Command;

const FONT_LICENCES: [&str; 2] = ["IBM-Plex-OFL.txt", "Noto-Emoji-OFL.txt"];

/// Runs the smoke test on a folder holding only these font licences and no converter, which
/// always fails, and returns what it said.
fn smoke_test(licences: &[&str]) -> String {
    let app = tempfile::tempdir().unwrap();
    let folder = app.path().join("font-licences");
    std::fs::create_dir(&folder).unwrap();
    for name in licences {
        std::fs::write(folder.join(name), "a licence").unwrap();
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installer/smoke-test.ps1");
    let output = Command::new("pwsh")
        .args(["-NoProfile", "-NonInteractive", "-File"])
        .arg(script)
        .arg(app.path())
        .output()
        .expect("pwsh runs");
    assert!(!output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_missing_font_licence_fails_the_release() {
    for (missing, present) in [(0, 1), (1, 0)] {
        let said = smoke_test(&[FONT_LICENCES[present]]);
        let expected = format!("No font licence {}", FONT_LICENCES[missing]);
        assert!(said.contains(&expected), "{said}");
    }
}

#[test]
fn both_font_licences_pass_on_to_the_converter_check() {
    let said = smoke_test(&FONT_LICENCES);
    assert!(said.contains("No converter at"), "{said}");
}
