//! The release workflow's version stamp, `installer/stamp-version.ps1`: the tag sets the shipped
//! version. Runs the real script with PowerShell 7 (`pwsh`), which every GitHub runner has.
//! It lives in the bundle crate, the one crate that is already a release build step.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const CARGO_TOML: &str = "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.package]\nversion = \"0.2.0\"\nedition = \"2024\"\n\n[workspace.dependencies]\nserde = { version = \"1.0.0\" }\n";

fn stamp(tag: &str) -> (Output, String, String, tempfile::TempDir) {
    stamp_manifest(tag, CARGO_TOML)
}

fn stamp_manifest(tag: &str, cargo_toml: &str) -> (Output, String, String, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let manifest = dir.join("Cargo.toml");
    std::fs::write(&manifest, cargo_toml).unwrap();
    let (output, github_env) = run_script(tag, &manifest, dir);
    let manifest = std::fs::read_to_string(&manifest).unwrap();
    (output, manifest, github_env, temp)
}

/// Runs the script on `manifest` with GITHUB_ENV and RUNNER_TEMP in `dir`, and returns what it
/// wrote to GITHUB_ENV.
fn run_script(tag: &str, manifest: &Path, dir: &Path) -> (Output, String) {
    let github_env = dir.join("github_env");
    std::fs::write(&github_env, "").unwrap();
    let script = workspace().join("installer/stamp-version.ps1");
    let output = Command::new("pwsh")
        .args(["-NoProfile", "-NonInteractive", "-File"])
        .arg(&script)
        .arg(manifest)
        .env("RELEASE_TAG", tag)
        .env("GITHUB_ENV", &github_env)
        .env("RUNNER_TEMP", dir)
        .output()
        .expect("pwsh runs");
    // PowerShell ends each GITHUB_ENV line with the platform's newline.
    let github_env = std::fs::read_to_string(&github_env)
        .unwrap()
        .replace("\r\n", "\n");
    (output, github_env)
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn a_release_tag_sets_the_workspace_version_and_the_installer_version() {
    let (output, manifest, github_env, dir) = stamp("v1.2.3");
    assert!(output.status.success(), "{output:?}");
    assert!(
        manifest.contains("[workspace.package]\nversion = \"1.2.3\"\n"),
        "{manifest}"
    );
    assert!(
        manifest.contains("serde = { version = \"1.0.0\" }"),
        "{manifest}"
    );
    assert!(github_env.contains("VERSION=1.2.3\n"), "{github_env}");
    assert!(github_env.contains("PRERELEASE=false\n"), "{github_env}");
    let installer = dir.path().join("Vault-Forge-Setup-1.2.3.exe");
    assert!(
        github_env.contains(&format!("INSTALLER={}\n", installer.display())),
        "{github_env}"
    );
}

#[test]
fn a_pre_release_tag_ships_its_dotted_base_version_flagged_as_a_pre_release() {
    let (output, manifest, github_env, dir) = stamp("v1.2.3-rc.1");
    assert!(output.status.success(), "{output:?}");
    assert!(
        manifest.contains("[workspace.package]\nversion = \"1.2.3\"\n"),
        "{manifest}"
    );
    assert!(github_env.contains("VERSION=1.2.3\n"), "{github_env}");
    assert!(github_env.contains("PRERELEASE=true\n"), "{github_env}");
    let installer = dir.path().join("Vault-Forge-Setup-1.2.3-rc.1.exe");
    assert!(
        github_env.contains(&format!("INSTALLER={}\n", installer.display())),
        "{github_env}"
    );
}

#[test]
fn a_malformed_tag_is_refused_and_nothing_is_stamped() {
    for tag in [
        "1.2.3",
        "V1.2.3",
        "v01.2.3",
        "v1.02.3",
        "v1.2.03",
        "v1.2",
        "v1.2.3.4",
        "vnext",
        "v1.2.3-",
        "v1.2.3 $(whoami)",
    ] {
        let (output, manifest, github_env, _) = stamp(tag);
        assert!(!output.status.success(), "{tag} was accepted");
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(said.contains("is not a release tag"), "{tag}: {said}");
        assert_eq!(manifest, CARGO_TOML, "{tag}");
        assert_eq!(github_env, "", "{tag}");
    }
}

#[test]
fn a_manifest_without_exactly_one_version_line_is_refused_and_left_unchanged() {
    let none = CARGO_TOML.replace("version = \"0.2.0\"\n", "");
    let two = CARGO_TOML.replace(
        "edition = \"2024\"\n",
        "edition = \"2024\"\nversion = \"0.3.0\"\n",
    );
    for cargo_toml in [none, two] {
        let (output, manifest, github_env, _) = stamp_manifest("v1.2.3", &cargo_toml);
        assert!(!output.status.success(), "stamped:\n{cargo_toml}");
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(
            said.contains("Expected one workspace version line"),
            "{said}"
        );
        assert_eq!(manifest, cargo_toml);
        assert_eq!(github_env, "");
    }
}

/// Stamps a copy of the real workspace's manifests and lock file, then checks cargo still
/// resolves it: a version pin on a path dependency would not match the stamped version.
#[test]
fn the_real_workspace_resolves_at_the_stamped_version() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let root = workspace();
    for file in ["Cargo.toml", "Cargo.lock"] {
        std::fs::copy(root.join(file), dir.join(file)).unwrap();
    }
    let mut crates = 0;
    for entry in std::fs::read_dir(root.join("crates")).unwrap() {
        let source = entry.unwrap().path();
        let manifest = source.join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let copy = dir.join("crates").join(source.file_name().unwrap());
        std::fs::create_dir_all(copy.join("src")).unwrap();
        std::fs::copy(&manifest, copy.join("Cargo.toml")).unwrap();
        // cargo metadata needs a target in each crate; an empty library is enough.
        std::fs::write(copy.join("src/lib.rs"), "").unwrap();
        crates += 1;
    }
    assert!(crates >= 3, "found {crates} crates");

    let (output, _) = run_script("v9.8.7", &dir.join("Cargo.toml"), dir);
    assert!(output.status.success(), "{output:?}");

    // Offline, cargo has only the sources this platform's build fetched, so read only its graph.
    let host = Command::new("rustc")
        .args(["--print", "host-tuple"])
        .output()
        .expect("rustc runs");
    let host = String::from_utf8(host.stdout).unwrap();
    let metadata = Command::new(env!("CARGO"))
        .args(["metadata", "--offline", "--format-version", "1"])
        .args(["--filter-platform", host.trim()])
        .arg("--manifest-path")
        .arg(dir.join("Cargo.toml"))
        .output()
        .expect("cargo runs");
    assert!(metadata.status.success(), "{metadata:?}");
    let json = String::from_utf8(metadata.stdout).unwrap();
    for name in ["vault-forge", "vault-forge-engine", "vault-forge-bundle"] {
        assert!(
            json.contains(&format!("#{name}@9.8.7\"")),
            "{name} is not at 9.8.7"
        );
    }
}
